#!/usr/bin/env bash
# kb-capture-claude-seg.sh - SEGMENTED capture of a long Claude Code transcript
# (CAPSEG). SOURCED by kb-capture.sh (Stop and its detached --worker), never
# executed, and only ever called INSIDE the per-transcript capture lock
# (kb-hook-lib.sh hook_capture_lock_run), so a Stop capture and a mid-turn one
# serialize and every part lands under that one lock.
#
# A transcript past one segment target (16 MiB, KB_CAPTURE_SEGMENT_BYTES) - or
# one that already has a chain - is captured as an ORDERED CHAIN of ordinary
# capture sessions (V0045 `segment_of`/`segment_idx`, the same chain omp uses):
#
#   * `kb sessions segment-plan --harness claude` plans BYTE-CONTIGUOUS slices
#     of the transcript, cut only before a human prompt on the live chain (never
#     between a tool call and its result, never mid-record);
#   * part 1 keeps the bare session id (the artifact id never changes) and is
#     the first slice VERBATIM (no header at all); part k >= 2 is `<id>-pNN`,
#     the verbatim slice behind ONE leading `adapter-meta` header carrying
#     `segmentOf`/`segmentIdx`, which `kb sessions recover --chain` drops, so the
#     chain reproduces the original JSONL byte for byte (what `claude -r` reads);
#   * only the open TAIL part is re-landed at each capture: a closed (frozen)
#     part is landed once and never again, keyed (first uuid, last uuid, line
#     count), so a capture costs the tail, not the session;
#   * subagent sidecars go to the part whose time range holds their first
#     timestamp;
#   * the agents of the session's workflows are counted in the last part only.
#     There can be a thousand of them, so they are not staged: that part is told
#     where the session's own folder is (KB_CAPTURE_SESSION_DIR), and no other
#     part is, or they would count twice.
#
# Return codes of cap_claude_seg_run:
#   0   everything the plan names is landed
#   10  progress made, more parts still to land: the caller hands over to a
#       detached worker (never a spool: a big transcript is never copied)
#   9   not segmented (below the threshold, or the plan has one part): the
#       caller runs the unchanged single-capture path
#   8   segmentation is not possible (kill switch, no kb planner, planner error,
#       a part that still exceeds the capture cap): the caller refuses an
#       over-cap transcript and runs the single path for any other
#   1 / 124  a landing failed / timed out
#
# NOTHING of the transcript ever reaches stderr, a marker or a beat from here:
# every kb call's stderr goes to /dev/null, the staged slices live in a private
# scratch directory removed at the end of the pass, and nothing is echoed.

CAP_CSEG_VER="claude-seg1"
CAP_CSEG_MORE_FILE=""

cap_cseg_target() {
  local t="${KB_CAPTURE_SEGMENT_BYTES:-}"
  case "$t" in '' | *[!0-9]*) t=16777216 ;; esac
  [ "$t" -gt 0 ] 2>/dev/null || t=16777216
  printf '%s' "$t"
}

# --- the per-transcript table: one `<idx><TAB><key>` line per landed part -------
cap_cseg_tab_get() { # <file> <idx>
  awk -F'\t' -v i="$2" '$1 == i { print $2; exit }' "$1" 2>/dev/null
}
cap_cseg_tab_set() { # <file> <idx> <key>
  local tmp="$1.tmp.$$"
  { awk -F'\t' -v i="$2" '$1 != i' "$1" 2>/dev/null; printf '%s\t%s\n' "$2" "$3"; } >"$tmp" 2>/dev/null \
    && mv -f "$tmp" "$1" 2>/dev/null
  rm -f "$tmp" 2>/dev/null
}
cap_cseg_tab_max() { # <file>: the highest recorded idx (0 when none)
  awk -F'\t' 'BEGIN { m = 0 } $1 + 0 > m { m = $1 + 0 } END { print m }' "$1" 2>/dev/null
}
cap_cseg_tab_del() { # <file> <idx>
  local tmp="$1.tmp.$$"
  awk -F'\t' -v i="$2" '$1 != i' "$1" >"$tmp" 2>/dev/null && mv -f "$tmp" "$1" 2>/dev/null
  rm -f "$tmp" 2>/dev/null
}

cap_cseg_exists() { compgen -G "$KB_SESSIONS_DIR/session-*-$(hook_sid_key "$1").html" >/dev/null 2>&1; }
cap_cseg_part_id() { if [ "$2" -le 1 ]; then printf '%s' "$1"; else printf '%s-p%02d' "$1" "$2"; fi; }

# One `kb` call under the hook's deadline model; stderr never read.
cap_cseg_kb() { # <cap-secs> <kb args...>
  local secs="$1"
  shift
  run_to "$secs" kb "$@" 2>/dev/null
}

# Drop the parts beyond <n> (a chain that shrank). rc 0 when none is left.
cap_cseg_drop_orphans() { # <tab> <n> <rawsid>
  local tab="$1" n="$2" rawsid="$3" max i bad=0
  max="$(cap_cseg_tab_max "$tab")"
  case "$max" in '' | *[!0-9]*) return 0 ;; esac
  i=$((n + 1))
  while [ "$i" -le "$max" ]; do
    if [ -n "$(cap_cseg_tab_get "$tab" "$i")" ]; then
      if cap_cseg_kb 20 sessions drop-part --session-id "$(cap_cseg_part_id "$rawsid" "$i")" \
        --segment-of "$rawsid" --out "$KB_SESSIONS_DIR" >/dev/null; then
        cap_cseg_tab_del "$tab" "$i"
      else
        bad=1
      fi
    fi
    i=$((i + 1))
  done
  return "$bad"
}

# Does the capture of <part-id> start at the record <first-id> (a JSON string)?
# The first line of its <pre> is the continuation header, the second the prompt
# the part was cut at.
cap_cseg_starts_at() { # <part-id> <first-id>
  local f
  for f in "$KB_SESSIONS_DIR"/session-*-"$(hook_sid_key "$1")".html; do
    [ -f "$f" ] || continue
    awk 'p { print; exit } index($0, "<pre>{") { p = 1 }' "$f" 2>/dev/null \
      | grep -qF -e "\"uuid\":$2" -e "\"uuid\": $2" || return 1
  done
  return 0
}

# Drop the continuation parts that do not start where the plan's part of the same
# number starts, or that the plan no longer has (a rewind behind a closed part, or
# a lost checkpoint planned again with other cuts). BEFORE anything is landed: a
# new part beside an old one that starts inside it would show turns twice, and a
# pass can be cut short between the two. An unchanged chain costs no file read.
# The table may be lost too, so the corpus itself is asked. Highest first, so an
# interrupted drop leaves no hole that would hide the rest. rc 1 = one is left,
# 124 = no time to finish (a Stop hands over to its worker, as for a landing).
cap_cseg_drop_stale() { # <tab> <n> <rawsid>   (PFIRST[] holds each part's first id)
  local tab="$1" n="$2" rawsid="$3" i=2 max pid row rc
  local -a stale=()
  max="$(cap_cseg_tab_max "$tab")"
  case "$max" in '' | *[!0-9]*) max=0 ;; esac
  while :; do
    pid="$(cap_cseg_part_id "$rawsid" "$i")"
    if cap_cseg_exists "$pid"; then
      row="$(cap_cseg_tab_get "$tab" "$i")"
      if [ "$i" -gt "$n" ]; then
        stale+=("$i")
      elif [ -n "$row" ]; then
        row="${row#*|}"
        [ "${row%%|*}" = "${PFIRST[$i]}" ] || stale+=("$i")
      else
        cap_cseg_starts_at "$pid" "${PFIRST[$i]}" || stale+=("$i")
      fi
    elif [ "$i" -gt "$n" ] && [ "$i" -gt "$max" ]; then
      break
    fi
    i=$((i + 1))
  done
  for ((i = ${#stale[@]} - 1; i >= 0; i--)); do
    cap_cseg_kb 20 sessions drop-part --session-id "$(cap_cseg_part_id "$rawsid" "${stale[$i]}")" \
      --segment-of "$rawsid" --out "$KB_SESSIONS_DIR" >/dev/null
    rc=$?
    [ "$rc" = 124 ] && return 124
    [ "$rc" = 0 ] || return 1
    cap_cseg_tab_del "$tab" "${stale[$i]}"
  done
  return 0
}

# The sidecar -> part assignment of this pass: CSEG_SC_FILE[] / CSEG_SC_PART[].
cap_cseg_assign_sidecars() { # <sdir> <n>   (PTS[] holds each part's first timestamp)
  CSEG_SC_FILE=()
  CSEG_SC_PART=()
  local sdir="$1" n="$2" f ts k pick
  [ -d "$sdir" ] || return 0
  for f in "$sdir"/*.jsonl; do
    [ -f "$f" ] || continue
    ts="$(head -n 20 -- "$f" 2>/dev/null | jq -r 'select(.timestamp != null) | .timestamp' 2>/dev/null | head -1)"
    pick=1
    if [ -n "$ts" ]; then
      for ((k = 2; k <= n; k++)); do
        [ -n "${PTS[$k]:-}" ] || continue
        # ISO-8601 UTC strings compare as strings.
        if [[ "$ts" > "${PTS[$k]}" || "$ts" == "${PTS[$k]}" ]]; then pick="$k"; fi
      done
    fi
    CSEG_SC_FILE+=("$f")
    CSEG_SC_PART+=("$pick")
  done
  return 0
}

# Land ONE part: stage its slice (plus, for k >= 2, the continuation header),
# its sidecars, and hand it to the unchanged capture engine. rc 0 = landed.
cap_cseg_land() { # <k> <pid> <rawsid> <n>
  local k="$1" pid="$2" rawsid="$3" n="$4" dir part i rc sdir=""
  dir="$CSEG_SCRATCH/p$k"
  rm -rf "$dir" 2>/dev/null
  mkdir -p "$dir/$pid/subagents" 2>/dev/null || return 1
  part="$dir/part-$(printf '%02d' "$k").jsonl"
  : >"$part" || return 1
  if [ "$k" -ge 2 ]; then
    jq -cn --arg pid "$pid" --arg of "$rawsid" --argjson idx "$k" \
      '{sessionId: $pid, type: "adapter-meta", harness: "claude", segmentOf: $of, segmentIdx: $idx, rawSessionId: $of}' \
      >"$part" 2>/dev/null || return 1
  fi
  cap_cseg_kb "$kb_cap_secs" sessions segment-plan --harness claude --source "$CSEG_TPATH" \
    --state "$CSEG_PLAN" --target-bytes "$CSEG_TARGET" --adapter-ver "$CAP_CSEG_VER" \
    --emit "$k" --no-write >>"$part"
  rc=$?
  [ "$rc" = 0 ] || { rm -rf "$dir" 2>/dev/null; return "$rc"; }
  for i in "${!CSEG_SC_FILE[@]}"; do
    [ "${CSEG_SC_PART[$i]}" = "$k" ] || continue
    ln -- "${CSEG_SC_FILE[$i]}" "$dir/$pid/subagents/" 2>/dev/null \
      || cp -p -- "${CSEG_SC_FILE[$i]}" "$dir/$pid/subagents/" 2>/dev/null
  done
  [ "$k" = "$n" ] && sdir="$(cd "$(dirname "$CSEG_TPATH")" 2>/dev/null && pwd)/$rawsid"
  KB_CAPTURE_SESSION_DIR="$sdir" cap_cseg_kb "$kb_cap_secs" sessions capture --transcript "$part" --session-id "$pid" \
    ${CSEG_CWD:+--cwd "$CSEG_CWD"} --out "$KB_SESSIONS_DIR" >/dev/null
  rc=$?
  rm -rf "$dir" 2>/dev/null
  return "$rc"
}

cap_claude_seg_run() { # <transcript> <hook-session-id> <cwd> <size>
  local tpath="$1" rawhint="$2" cwd="$3" size="$4"
  [ "${KB_CAPTURE_CLAUDE_SEGMENTS:-1}" != 0 ] || return 8
  command -v kb >/dev/null 2>&1 && command -v jq >/dev/null 2>&1 || return 8
  case "$size" in '' | *[!0-9]*) return 8 ;; esac
  local ldir key base target tab
  ldir="$(hook_capture_lock_dir 2>/dev/null)" && key="$(hook_capture_key "$tpath" 2>/dev/null)" \
    && mkdir -p "$ldir" 2>/dev/null || return 8
  chmod 700 "$ldir" 2>/dev/null || true
  base="$ldir/$key"
  tab="$base.cseg"
  target="$(cap_cseg_target)"
  # Enabled only when the transcript outgrew one segment or already has a chain.
  if [ "$size" -le "$target" ] && [ -z "$(cap_cseg_tab_get "$tab" 2)" ]; then
    return 9
  fi

  CSEG_TPATH="$tpath"
  CSEG_PLAN="$base.cplan"
  CSEG_TARGET="$target"
  CSEG_CWD="$cwd"
  # Private scratch for the staged slices; stale ones (a killed pass) are swept.
  find "$ldir" -maxdepth 1 -name 'seg.*' -type d -mmin +120 -exec rm -rf {} + 2>/dev/null
  CSEG_SCRATCH="$(mktemp -d "$ldir/seg.XXXXXX" 2>/dev/null)" || return 8
  chmod 700 "$CSEG_SCRATCH" 2>/dev/null || true
  local rc
  cap_cseg_pass "$tpath" "$rawhint" "$size" "$tab"
  rc=$?
  rm -rf "$CSEG_SCRATCH" 2>/dev/null
  return "$rc"
}

cap_cseg_pass() { # <transcript> <hook-session-id> <size> <tab>
  local tpath="$1" rawhint="$2" size="$3" tab="$4"
  local planj="$CSEG_SCRATCH/plan.json" prc n rawsid i
  cap_cseg_kb "$kb_cap_secs" sessions segment-plan --harness claude --source "$tpath" \
    --state "$CSEG_PLAN" --target-bytes "$CSEG_TARGET" --adapter-ver "$CAP_CSEG_VER" >"$planj"
  prc=$?
  if [ "$prc" -ne 0 ] || [ "$(jq -r '.schema // empty' "$planj" 2>/dev/null)" != "segment-plan/1" ] \
    || [ "$(jq -r '.harness // empty' "$planj" 2>/dev/null)" != "claude" ]; then
    # An old kb (no --harness), a planner failure or a timeout: the over-cap
    # caller refuses, any other transcript is captured whole as before.
    [ "$prc" = 124 ] && return 124
    return 8
  fi
  n="$(jq -r '.parts | length' "$planj" 2>/dev/null)"
  case "$n" in '' | *[!0-9]*) return 8 ;; esac
  rawsid="$(jq -r '.session_id // empty' "$planj" 2>/dev/null)"
  { [ -n "$rawsid" ] && [ "$rawsid" != unknown ]; } || rawsid="$rawhint"

  if [ "$n" -le 1 ]; then
    # One part: the unchanged single-capture path lands the whole transcript
    # under the bare id. A chain that shrank (a rewrite) loses its extra parts
    # first, also when the table is lost; not when the whole is refused anyway,
    # because then nothing would replace them.
    [ "$size" -gt "$HOOK_CAPTURE_CAP_BYTES" ] && return 8
    cap_cseg_drop_stale "$tab" 1 "$rawsid" || return $?
    rm -f "$tab" 2>/dev/null
    return 9
  fi

  local -a PID=() PKEY=() PSTATE=() PBYTES=() PTS=() PFIRST=()
  local pidx pstate pfirst plast pcount pbytes pts
  while IFS=$'\t' read -r pidx pstate pfirst plast pcount pbytes pts; do
    PID[$pidx]="$(cap_cseg_part_id "$rawsid" "$pidx")"
    PSTATE[$pidx]="$pstate"
    PBYTES[$pidx]="$pbytes"
    PTS[$pidx]="$pts"
    PFIRST[$pidx]="$pfirst"
    if [ "$pstate" = live ]; then
      PKEY[$pidx]="live|$pfirst|$plast|$pcount|b$pbytes"
    else
      PKEY[$pidx]="frozen|$pfirst|$plast|$pcount"
    fi
  done < <(jq -r '.parts[] | [(.idx | tostring), .state, (.first_id | tojson), (.last_id | tojson),
      (.n_entries | tostring), (.bytes | tostring), (.first_ts // "")] | @tsv' "$planj" 2>/dev/null)
  [ "${#PID[@]}" -eq "$n" ] || return 8
  for ((i = 1; i <= n; i++)); do
    # A part the capture engine cannot take (still over the cap: no legal cut).
    case "${PBYTES[$i]}" in '' | *[!0-9]*) return 8 ;; esac
    [ "${PBYTES[$i]}" -le "$HOOK_CAPTURE_CAP_BYTES" ] || return 8
  done

  cap_cseg_drop_stale "$tab" "$n" "$rawsid" || return $?

  cap_cseg_assign_sidecars "$(dirname "$tpath")/$rawsid/subagents" "$n"

  local -a NEED=()
  local needed=0
  for ((i = 1; i <= n; i++)); do
    if [ "$(cap_cseg_tab_get "$tab" "$i")" != "${PKEY[$i]}" ] || ! cap_cseg_exists "${PID[$i]}"; then
      NEED[$i]=1
      needed=$((needed + 1))
    fi
  done
  # (A session captured whole before it crossed the threshold holds EVERY turn
  # in its bare-id file until part 1 is re-landed as the first slice; the
  # ascending order below lands part 1 first.)
  # ORDER is always ASCENDING and a pass stops at the first part it cannot land
  # (the per-pass freeze budget, the deadline): a chain read takes the
  # contiguous prefix of landed parts, so a stale part N-1 (the old live tail,
  # longer than its new frozen form) is rewritten BEFORE the new part N lands,
  # and an interrupted pass leaves a shorter conversation (a tail gap that the
  # next pass fills), never the same turns twice.
  local per="${KB_CAPTURE_SEG_FREEZE_PER_PASS:-4}" frozen_done=0 landed=0 more=0 k rc
  case "$per" in '' | *[!0-9]*) per=4 ;; esac
  for ((k = 1; k <= n; k++)); do
    [ -n "${NEED[$k]:-}" ] || continue
    if [ "$k" -lt "$n" ] && [ "$frozen_done" -ge "$per" ]; then more=1; break; fi
    if [ "$(hook_left_ms)" -lt 3000 ]; then more=1; break; fi
    cap_cseg_land "$k" "${PID[$k]}" "$rawsid" "$n"
    rc=$?
    if [ "$rc" -ne 0 ]; then
      [ "$landed" -gt 0 ] && return 10
      return "$rc"
    fi
    cap_cseg_tab_set "$tab" "$k" "${PKEY[$k]}"
    landed=$((landed + 1))
    [ "$k" -lt "$n" ] && frozen_done=$((frozen_done + 1))
  done
  if [ "$more" = 1 ]; then
    # Nothing landed yet but parts are still needed: hand over to the detached
    # worker (124 in Stop mode), never a bare failure.
    [ "$landed" -gt 0 ] && return 10
    return 124
  fi
  # Everything the plan names is landed: drop what the plan no longer reaches.
  cap_cseg_drop_orphans "$tab" "$n" "$rawsid" || return 1
  return 0
}
