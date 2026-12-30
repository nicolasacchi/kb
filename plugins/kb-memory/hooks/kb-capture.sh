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
# `StopFailure` runs it too: Claude Code sends that one instead of `Stop` when an
# API error ends the turn, and that transcript is worth keeping as well.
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
# STOP HAND-OVER - Claude Code waits for a Stop hook before the user can go on,
# and a capture takes seconds (tens on a long session). When a person attends the
# session (CLAUDE_CODE_SESSION_ATTENDED=1) Stop therefore writes a capture intent
# (kb-hook-lib.sh, "capture intents"), hands over to the detached worker and
# returns. The intent is what makes that safe: it is on disk before Stop returns,
# it is cleared only when a capture that read the transcript later has landed (or
# the spool holds the raw copy), and one left behind by a killed worker or a
# reboot is picked up by the next landed capture or session start on this host.
# Stop stays SYNCHRONOUS, as before, in every other case: a headless run
# (`claude -p`, an SDK) or a Claude Code too old to say, because its container or
# process tree - and the disk with the intent - may be gone the moment it ends;
# no setsid(1), because the worker would stay in the hook's process group; no
# `kb`; an intent that cannot be written. KB_CAPTURE_STOP_DETACH=0 always waits,
# =1 always hands over.
#   --intent  (worker) leave when no intent is waiting: a later capture covered it.
#   --sweep   only restart what an earlier worker left behind (kb-wake.sh).
# A worker whose transcript and subagent files have not changed since a worker
# landed them (capture_fingerprint) captures nothing and clears its intent.
#
# Set KB_SESSIONS_DIR to the [kb.sessions] source path. Unset → no-op.
mode=stop
nowait=0
intent=0
for _a in "$@"; do
  case "$_a" in
    --worker) mode=worker ;;
    --nowait) nowait=1 ;;
    --intent) intent=1 ;;
    --sweep) mode=sweep ;;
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
  hook_detach_run() { return 0; }
  hook_intent_put() { return 1; }
  hook_intent_claim() { return 1; }
  hook_intent_done() { :; }
  hook_intent_release() { :; }
  hook_intent_forget() { :; }
  hook_intent_sweep() { :; }
  HOOK_CAPTURE_CAP_BYTES=50331648
}
if [ "$mode" = sweep ]; then
  command -v kb >/dev/null 2>&1 && hook_intent_sweep "$0"
  exit 0
fi
if [ "$mode" = worker ]; then
  det="${KB_CAPTURE_DETACHED_BUDGET_SECS:-120}"
  case "$det" in '' | *[!0-9]*) det=120 ;; esac
  KB_HOOK_BUDGET_SECS="$det"
  kb_cap_secs="$det"
  # Nobody waits for this one: `kb` may read more agents of workflows at once.
  export KB_CAPTURE_DETACHED=1
else
  export KB_CAPTURE_DETACHED=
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
# then the same three as the JSON a worker is handed, which is also a finished
# capture intent (hook_intent_put). Joined by the ASCII unit separator, which a
# JSON text never holds unescaped.
# session_id and cwd are raw (un-sanitised) hint values for `kb sessions capture`
# — it recovers the canonical session id from the transcript's own `sessionId`
# itself (invariant #11) and only falls back to `--session-id` when that's
# absent, so this need not be sanitised here.
# The kb terminal of the session goes to `kb` in KB_CAPTURE_TERM, not as a flag:
# an older `kb` would refuse a flag it does not know. A capture intent (it has
# `tries`) can belong to another session than the one whose hook runs now, so its
# own record counts there and never this environment. The same holds for the
# session whose agent started this one, in KB_CAPTURE_PARENT (kb-hook-lib.sh
# hook_capture_parent, whose rule this is): this environment names the session
# itself or the one it was started from.
fields="$(jq -r '
  def s: if . == null or . == false then "" else tostring | gsub("\u001f"; "") end;
  def term: if type == "string" and test("\\A[a-z0-9]{1,32}\\z") then . else "" end;
  def sid: if type == "string" and test("\\A[A-Za-z0-9][A-Za-z0-9._:-]{0,127}\\z") then . else "" end;
  ((if has("tries") then .term else $ENV.KB_TERM_ID end) | term) as $term |
  .session_id as $own |
  ((if has("tries") then .parent else
      first(($ENV.KB_SESSION_ID, $ENV.CLAUDE_CODE_SESSION_ID, $ENV.GROK_SESSION_ID, $ENV.CODEX_THREAD_ID)
        | select(sid != "" and . != $own)) // "" end) | sid) as $parent |
  [ (.transcript_path | s), (.session_id // "session" | s), (.cwd | s), $term, $parent,
    ({session_id: (.session_id // "session"), transcript_path, cwd,
      sessions_dir: ($ENV.KB_SESSIONS_DIR // ""), tries: 0}
      + (if $term == "" then {} else {term: $term} end)
      + (if $parent == "" then {} else {parent: $parent} end) | tojson) ] | join("\u001f")' 2>/dev/null)" || true
tpath="" raw_sid="" cwd="" term="" parent="" input=""
IFS=$'\x1f' read -r -d '' tpath raw_sid cwd term parent input <<<"$fields" || true
export KB_CAPTURE_TERM="$term" KB_CAPTURE_PARENT="$parent"
[ -n "$tpath" ] && [ -f "$tpath" ] || exit 0

# Hand the same payload to a detached, lock-waiting worker. rc 1 = no intent
# could be written (the worker was still started, without that protection).
handover() {
  if hook_intent_put "$tpath" "$raw_sid" "$cwd" "$input"; then
    hook_detach_run "$input" bash "$0" --worker --intent
    return 0
  fi
  hook_detach_run "$input" bash "$0" --worker
  return 1
}

# May this Stop return before the capture has landed? (STOP HAND-OVER above.)
stop_may_detach() {
  command -v kb >/dev/null 2>&1 || return 1
  case "${KB_CAPTURE_STOP_DETACH:-}" in
    0) return 1 ;;
    1) return 0 ;;
  esac
  [ "${CLAUDE_CODE_SESSION_ATTENDED:-}" = 1 ] && command -v setsid >/dev/null 2>&1
}

# First of all, because a person waits for it: the size check, the deadline and
# everything below start programs the worker can start as well.
if [ "$mode" = stop ] && stop_may_detach && hook_intent_put "$tpath" "$raw_sid" "$cwd" "$input"; then
  hook_detach_run "$input" bash "$0" --worker --intent
  exit 0
fi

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
    hook_intent_forget "$tpath"
    exit 0
  fi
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

# What runs under the lock: claim the intent BEFORE the transcript is looked at,
# then capture. rc 11 = an --intent worker found none: a later capture covered it.
#
# A worker skips a transcript that is unchanged since a worker landed it. That
# may clear the intent, because the fingerprint in <key>.landed is written only
# when the capture landed, and was taken before that capture read anything: the
# corpus holds at least what the intent stands for. A failed or partial capture
# writes none. A mid-turn trigger (--nowait without an intent) has its own
# interval and always captures; it only records what it landed.
capture_locked() {
  local crc base fp="" landed=""
  hook_intent_claim "$tpath" "$raw_sid" "$cwd" || { [ "$intent" = 1 ] && return 11; }
  if [ "$mode" = worker ] && base="$(hook_intent_base "$tpath" 2>/dev/null)" && fp="$(capture_fingerprint)"; then
    landed="$base.landed"
    if { [ "$nowait" = 0 ] || [ "$intent" = 1 ]; } && [ -r "$landed" ] \
      && [ "$(cat "$landed" 2>/dev/null)" = "$fp" ]; then
      hook_intent_done "$tpath"
      return 0
    fi
  fi
  # A sweep's worker (--nowait --intent) gives up an intent whose every worker
  # was killed: rc 1 is recorded and spooled below. A turn's own capture always
  # tries.
  if [ "$nowait$intent" = 11 ] && [ "${hook_intent_tries:-0}" -gt "$HOOK_INTENT_MAX_TRIES" ]; then
    return 1
  fi
  capture_attempt
  crc=$?
  case "$crc" in
    0)
      [ -z "$landed" ] || { printf '%s\n' "$fp" >"$landed"; } 2>/dev/null
      hook_intent_done "$tpath"
      ;;
    7) hook_intent_done "$tpath" ;;
    # More parts to land: a new intent (progress resets the try count).
    10) hook_intent_put "$tpath" "$raw_sid" "$cwd" "$input" && hook_intent_done "$tpath" ;;
  esac
  return "$crc"
}

rc=1
lock_lost=0
if command -v kb >/dev/null 2>&1; then
  if [ "$mode" = worker ]; then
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
  hook_capture_lock_run "$tpath" "$wait_ms" capture_locked || rc=$?
  dur=$(($(hook_now_ms) - t0))
  [ "$rc" = 11 ] && exit 0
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
    # Turns a killed worker or a reboot left behind, of any session.
    hook_intent_sweep "$0"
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
    # The intent is still there (or the holder claimed it): nothing to park.
    [ "$intent" = 1 ] && exit 0
    lock_lost=1
  fi
  if [ "$rc" = 124 ] && [ "$mode" = stop ]; then
    # Stop's own deadline: the detached worker retries with its own budget (no
    # outcome is recorded here, the worker records its own). The raw transcript
    # is ALSO spooled below, as before; the worker's success drops that item.
    handover && hook_intent_done "$tpath"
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
  hook_intent_release "$tpath"
  exit 0
fi

# Capture failed or `kb` is absent: spool the raw transcript privately. A Stop
# hook must never fail the session — a refused/failed spool is a stderr line
# and exit 0, never a raw write into the corpus.
if ! hook_spool_put "$tpath" "$raw_sid" "$cwd"; then
  hook_intent_release "$tpath"
  echo "kb-capture.sh: capture failed and the transcript could not be spooled: $tpath" >&2
elif command -v kb >/dev/null 2>&1; then
  hook_intent_done "$tpath"
else
  hook_intent_forget "$tpath" # never claimed: no `kb`, no capture was tried
fi
exit 0
