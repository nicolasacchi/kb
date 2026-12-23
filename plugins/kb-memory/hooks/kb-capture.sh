#!/usr/bin/env bash
# Stop hook — capture the conversation transcript into the [kb.sessions]
# corpus when the agent finishes responding.
#
# Deterministic and LLM-free: NO extraction, NO summarisation. The wrap+write
# is `kb sessions capture` (the Rust engine,
# `kb-cli/src/commands/sessions_capture.rs`): the byte-identical `<pre>`
# envelope (`recover_jsonl_from_capture`'s round-trip invariant), the secrets
# scrub, plus an additive commit-resolution tail block. The daemon's watcher
# indexes the written file like any other artifact. (`Stop` — not
# `SessionEnd` — is the "agent finished" event; it carries `transcript_path`.)
#
# v0.44 X6 — there is NO bash envelope writer any more. The old fallback
# hand-wrapped the RAW transcript in HTML and so put unscrubbed bytes in the
# corpus whenever `kb` was missing or failed. Now a failed (or `kb`-less)
# capture parks the raw transcript in a private spool OUTSIDE every corpus
# (`kb-hook-lib.sh` hook_spool_put: dir 0700, files 0600, never indexed); the
# next successful capture — or `kb sessions capture --replay-spool` — pushes
# it through the scrubbed path and deletes it. A spool too large to land in the
# hook's own replay slice drains in a detached, locked, bounded background
# replay (`hook_spool_replay` in the lib), never blocking the hook.
#
# Deadlines: every `kb` call is bounded by the shared hook deadline
# (kb-hook-lib.sh). `KB_CAPTURE_BUDGET_SECS` (default 25) sits below the 30s
# hooks.json timeout, which is the last resort, not the design.
#
# CAPFIX - three additions, no change of posture:
#   * ONE per-transcript lock (kb-hook-lib.sh hook_capture_lock_run) wraps the
#     `kb sessions capture` call, which reads the transcript AND publishes, so
#     a Stop capture and a detached mid-turn one serialize and the corpus file
#     can never go backwards. Stop waits for it up to KB_CAPTURE_LOCK_WAIT_SECS
#     (default 8) and, when the lock stays busy or the capture times out, HANDS
#     THE SAME PAYLOAD to a detached `--worker` (KB_CAPTURE_DETACHED_BUDGET_SECS,
#     default 120) instead of dropping it.
#   * `--worker [--nowait]` is that detached mode (kb-capture-throttle.sh spawns
#     it for the mid-turn trigger with --nowait: a held lock means a capture is
#     already running, so the trigger exits).
#   * A refused (transcript over the 48 MiB cap: no kb call, no spool) or
#     failed capture is recorded as a typed, content-free outcome (marker for
#     `kb doctor --hooks`, plus one `status.capture` beat the daemon serves to
#     the Conversation view). The cap is NOT raised and --allow-oversized is
#     never passed.
#
# CAPSEG - a Claude transcript past one segment (16 MiB, KB_CAPTURE_SEGMENT_BYTES)
# is captured as an ORDERED CHAIN of ordinary sessions by the sourced
# kb-capture-claude-seg.sh (closed parts landed once, only the open tail
# re-landed, all under the same per-transcript lock; part 1 keeps the bare id).
# A session below the threshold takes the unchanged single path. The CAPFIX
# over-cap refusal now fires only when segmentation itself is impossible (no
# usable planner, or a stretch with no legal cut that still exceeds the cap).
# KB_CAPTURE_CLAUDE_SEGMENTS=0 is the kill switch (CAPFIX behaviour exactly).
#
# A LONG TRANSCRIPT is not captured while the session waits. Over
# KB_CAPTURE_STOP_SYNC_BYTES (default 1048576, 1 MiB) Stop hands its payload to
# the detached `--worker` at once and returns; the worker writes the outcome
# marker and spools on failure, exactly as Stop does for a short transcript.
#   KB_CAPTURE_STOP_SYNC_BYTES=0   always capture inside the hook. Set this where
#                                  the harness is the last process of a container
#                                  or a job (`claude -p` as the main process): a
#                                  detached worker is killed with it and the
#                                  capture would be lost.
# Several Stops on one session queue several workers on the transcript lock. A
# queued worker that finds the transcript and its subagent files unchanged since
# the last worker landed them (capture_fingerprint) captures nothing.
#
# Set KB_SESSIONS_DIR to the [kb.sessions] source path. Unset → no-op.
mode=stop
nowait=0
for _a in "$@"; do
  case "$_a" in
    --worker) mode=worker ;;
    --nowait) nowait=1 ;;
  esac
done

[ -n "${KB_SESSIONS_DIR:-}" ] || exit 0

hook_dir="${0%/*}"
[ "$hook_dir" != "$0" ] || hook_dir=.
. "$hook_dir/kb-hook-lib.sh" 2>/dev/null || {
  # Standalone copy without the shared lib: no spool, no lock, unbounded kb calls.
  run_to() { shift; "$@"; }
  hook_spool_put() { return 1; }
  hook_spool_pending() { return 1; }
  hook_spool_drop() { :; }
  hook_spool_replay() { :; }
  hook_deadline_init() { :; }
  hook_left_ms() { printf '%s' 25000; }
  hook_now_ms() { printf '%s' "$(($(date +%s) * 1000))"; }
  hook_capture_lock_run() { shift 2; "$@"; }
  hook_capture_record() { return 0; }
  hook_detach_run() { return 1; }
  HOOK_CAPTURE_CAP_BYTES=50331648
}
if [ "$mode" = worker ]; then
  det="${KB_CAPTURE_DETACHED_BUDGET_SECS:-120}"
  case "$det" in '' | *[!0-9]*) det=120 ;; esac
  KB_HOOK_BUDGET_SECS="$det"
  kb_cap_secs="$det"
else
  KB_HOOK_BUDGET_SECS="${KB_CAPTURE_BUDGET_SECS:-25}"
  kb_cap_secs=20
fi

# The segmented-capture engine (CAPSEG); without it (or without the lib it needs)
# every call answers "not possible" and the CAPFIX behaviour stands.
cap_claude_seg_run() { return 8; }
if [ "$(type -t hook_capture_lock_dir)" = function ] && [ -f "$hook_dir/kb-capture-claude-seg.sh" ]; then
  . "$hook_dir/kb-capture-claude-seg.sh" 2>/dev/null
fi

# ONE jq, reading the hook's stdin itself: the three fields this script needs,
# then the same three as the JSON a worker is handed. Joined by the ASCII unit
# separator, which a JSON text never holds unescaped.
# session_id and cwd are raw (un-sanitised) hint values for `kb sessions capture`
# — it recovers the canonical session id from the transcript's own `sessionId`
# itself (invariant #11) and only falls back to `--session-id` when that's
# absent, so this need not be sanitised here.
fields="$(jq -r '
  def s: if . == null or . == false then "" else tostring | gsub("\u001f"; "") end;
  [ (.transcript_path | s), (.session_id // "session" | s), (.cwd | s),
    ({transcript_path, session_id, cwd} | tojson) ] | join("\u001f")' 2>/dev/null)" || true
tpath="" raw_sid="" cwd="" input=""
IFS=$'\x1f' read -r -d '' tpath raw_sid cwd input <<<"$fields" || true
[ -n "$tpath" ] && [ -f "$tpath" ] || exit 0

# CAPFIX: a transcript over the engine's cap is REFUSED by `kb sessions capture`
# (and by the spool); say so without calling kb or spooling.
size="$(stat -c %s "$tpath" 2>/dev/null || wc -c <"$tpath" 2>/dev/null | tr -d ' ')"
case "$size" in '' | *[!0-9]*) size="" ;; esac
over_cap=0
if [ -n "$size" ] && [ "$size" -gt "$HOOK_CAPTURE_CAP_BYTES" ]; then
  over_cap=1
  # CAPSEG: an over-cap transcript is segmented when it can be; refused
  # up front only when the segmented path cannot even be tried.
  if [ "${KB_CAPTURE_CLAUDE_SEGMENTS:-1}" = 0 ] || ! command -v kb >/dev/null 2>&1 \
    || ! command -v jq >/dev/null 2>&1; then
    hook_capture_record "$raw_sid" "$tpath" refused over_cap "$size" 0 "$cwd"
    exit 0
  fi
fi

# Hand the same payload to a detached, lock-waiting worker. Fails only in a
# standalone copy without the shared lib, which cannot detach.
handover() {
  hook_detach_run "$input" bash "$0" --worker
}

# A long transcript never makes the end of the turn wait (see the header).
sync_bytes="${KB_CAPTURE_STOP_SYNC_BYTES:-1048576}"
case "$sync_bytes" in '' | *[!0-9]*) sync_bytes=1048576 ;; esac
if [ "$mode" = stop ] && [ "$sync_bytes" -gt 0 ] && [ -n "$size" ] && [ "$size" -gt "$sync_bytes" ] \
  && command -v kb >/dev/null 2>&1 && handover; then
  exit 0
fi

hook_deadline_init

# capture_fingerprint - what a capture of this session would read: the corpus it
# writes to, the transcript (inode, size, mtime) and every file under
# <session>/subagents (agent transcripts, workflow journals). A subagent can
# finish after the last line of its parent, so the transcript alone would not
# do. Links are followed, as the capture follows them: a link itself never
# changes. rc 1 when anything cannot be read: then nothing is ever skipped.
capture_fingerprint() {
  local t s="" dir=.
  case "$tpath" in */*) dir="${tpath%/*}" ;; esac
  t="$(stat -L -c '%i %s %y' "$tpath" 2>/dev/null)" || return 1
  if [ -d "$dir/$raw_sid/subagents" ]; then
    s="$(find -L "$dir/$raw_sid/subagents" -type f -printf '%P %s %T@\n' 2>/dev/null)" || return 1
    s="$(printf '%s\n' "$s" | LC_ALL=C sort)" || return 1
  fi
  printf '%s\n%s\n%s' "$KB_SESSIONS_DIR" "$t" "$s"
}

# worker_attempt - capture_attempt for a detached worker, called while holding the
# transcript lock. The fingerprint is taken BEFORE the capture, so a line
# written during it counts as new. A mid-turn trigger (--nowait) has its own
# interval and always captures; it only records what it landed.
worker_attempt() {
  local fp="" landed="" arc ldir key
  if ldir="$(hook_capture_lock_dir 2>/dev/null)" && key="$(hook_capture_key "$tpath" 2>/dev/null)" \
    && fp="$(capture_fingerprint)"; then
    landed="$ldir/$key.landed"
    if [ "$nowait" = 0 ] && [ -r "$landed" ] && [ "$(cat "$landed" 2>/dev/null)" = "$fp" ]; then
      return 0
    fi
  fi
  capture_attempt
  arc=$?
  if [ "$arc" = 0 ] && [ -n "$landed" ]; then
    { printf '%s\n' "$fp" >"$landed"; } 2>/dev/null || true
  fi
  return "$arc"
}

# The one capture, run under the per-transcript lock: the segmented chain when
# the transcript calls for it (rc 10 = progress, more parts to land; rc 7 = an
# over-cap transcript that cannot be segmented), else the single
# `kb sessions capture` call.
capture_attempt() {
  local srcrc
  cap_claude_seg_run "$tpath" "$raw_sid" "$cwd" "${size:-0}"
  srcrc=$?
  case "$srcrc" in
    0) return 0 ;;
    10) return 10 ;;
    9) ;;
    8) [ "$over_cap" = 1 ] && return 7 ;;
    *) return "$srcrc" ;;
  esac
  [ "$over_cap" = 1 ] && return 7
  run_to "$kb_cap_secs" kb sessions capture \
    --transcript "$tpath" \
    --session-id "$raw_sid" \
    ${cwd:+--cwd "$cwd"} \
    --out "$KB_SESSIONS_DIR" \
    >/dev/null 2>&1
}

rc=1
lock_lost=0
attempt=capture_attempt
if command -v kb >/dev/null 2>&1; then
  if [ "$mode" = worker ]; then
    attempt=worker_attempt
    if [ "$nowait" = 1 ]; then
      wait_ms=0
    else
      wait_ms=$(($(hook_left_ms) / 2))
    fi
  else
    wait_ms=$(( ${KB_CAPTURE_LOCK_WAIT_SECS:-8} * 1000 ))
    left="$(hook_left_ms)"
    [ "$wait_ms" -le "$left" ] || wait_ms="$left"
  fi
  t0="$(hook_now_ms)"
  rc=0
  hook_capture_lock_run "$tpath" "$wait_ms" "$attempt" || rc=$?
  dur=$(($(hook_now_ms) - t0))
  if [ "$rc" = 7 ]; then
    hook_capture_record "$raw_sid" "$tpath" refused over_cap "${size:-0}" "$dur" "$cwd"
    exit 0
  fi
  if [ "$rc" = 0 ] || [ "$rc" = 10 ]; then
    hook_capture_record "$raw_sid" "$tpath" ok "" "${size:-0}" "$dur" "$cwd"
    # This session's own spooled snapshot is now stale: drop it so the replay
    # cannot overwrite the newer capture. Other sessions' items still land.
    hook_spool_drop "$raw_sid"
    # A prior failure may have left spooled transcripts: land them now.
    if hook_spool_pending; then
      hook_spool_replay
    fi
    # CAPSEG: parts still to land go to a detached worker (progress was made).
    [ "$rc" = 10 ] && handover
    exit 0
  fi
  if [ "$rc" = 126 ]; then
    # Lock busy: another capture of this transcript is running. Stop hands its
    # payload to a lock-waiting worker; a single-flight trigger (--nowait) just
    # leaves; a worker that waited out its budget parks the raw transcript in
    # the private spool (below) rather than losing it.
    if [ "$mode" = stop ]; then
      handover
      exit 0
    fi
    [ "$nowait" = 1 ] && exit 0
    lock_lost=1
  fi
  if [ "$rc" = 124 ] && [ "$mode" = stop ]; then
    # Stop's own deadline: the detached worker retries with its own budget (no
    # outcome is recorded here, the worker records its own). The raw transcript
    # is ALSO spooled below, as before; the worker's success drops that item.
    handover
  elif [ "$rc" = 124 ]; then
    hook_capture_record "$raw_sid" "$tpath" failed timeout "${size:-0}" "$dur" "$cwd"
  elif [ "$lock_lost" != 1 ]; then
    hook_capture_record "$raw_sid" "$tpath" failed error "${size:-0}" "$dur" "$cwd"
  fi
else
  hook_capture_record "$raw_sid" "$tpath" failed error "${size:-0}" 0 "$cwd"
fi

# CAPSEG: a transcript big enough to be segmented is never copied into the spool
# (the next capture re-reads the live file); the failure is already recorded.
if [ "${KB_CAPTURE_CLAUDE_SEGMENTS:-1}" != 0 ] && [ "$(type -t cap_cseg_target)" = function ] \
  && [ -n "$size" ] && [ "$size" -gt "$(cap_cseg_target)" ]; then
  exit 0
fi

# Capture failed or `kb` is absent: spool the raw transcript privately. A Stop
# hook must never fail the session — a refused/failed spool is a stderr line
# and exit 0, never a raw write into the corpus.
if ! hook_spool_put "$tpath" "$raw_sid" "$cwd"; then
  echo "kb-capture.sh: capture failed and the transcript could not be spooled: $tpath" >&2
fi
exit 0
