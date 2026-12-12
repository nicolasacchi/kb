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

. "$(dirname "$0")/kb-hook-lib.sh" 2>/dev/null || {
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
hook_deadline_init

input="$(cat)"
tpath="$(printf '%s' "$input" | jq -r '.transcript_path // empty' 2>/dev/null)"
[ -n "$tpath" ] && [ -f "$tpath" ] || exit 0

# Raw (un-sanitised) hint values for `kb sessions capture` — it recovers the
# canonical session id from the transcript's own `sessionId` itself
# (invariant #11) and only falls back to `--session-id` when that's absent,
# so this need not be sanitised here.
raw_sid="$(printf '%s' "$input" | jq -r '.session_id // "session"' 2>/dev/null)"
cwd="$(printf '%s' "$input" | jq -r '.cwd // empty' 2>/dev/null)"

# CAPFIX: a transcript over the engine's cap is REFUSED by `kb sessions capture`
# (and by the spool); say so without calling kb or spooling.
size="$(stat -c %s "$tpath" 2>/dev/null || wc -c <"$tpath" 2>/dev/null | tr -d ' ')"
case "$size" in '' | *[!0-9]*) size="" ;; esac
if [ -n "$size" ] && [ "$size" -gt "$HOOK_CAPTURE_CAP_BYTES" ]; then
  hook_capture_record "$raw_sid" "$tpath" refused over_cap "$size" 0 "$cwd"
  exit 0
fi

# The one `kb sessions capture` call, run under the per-transcript lock.
capture_attempt() {
  run_to "$kb_cap_secs" kb sessions capture \
    --transcript "$tpath" \
    --session-id "$raw_sid" \
    ${cwd:+--cwd "$cwd"} \
    --out "$KB_SESSIONS_DIR" \
    >/dev/null 2>&1
}

# Hand the same payload to a detached, lock-waiting worker.
handover() {
  hook_detach_run "$input" bash "$0" --worker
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
  hook_capture_lock_run "$tpath" "$wait_ms" capture_attempt || rc=$?
  dur=$(($(hook_now_ms) - t0))
  if [ "$rc" = 0 ]; then
    hook_capture_record "$raw_sid" "$tpath" ok "" "${size:-0}" "$dur" "$cwd"
    # This session's own spooled snapshot is now stale: drop it so the replay
    # cannot overwrite the newer capture. Other sessions' items still land.
    hook_spool_drop "$raw_sid"
    # A prior failure may have left spooled transcripts: land them now.
    if hook_spool_pending; then
      hook_spool_replay
    fi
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

# Capture failed or `kb` is absent: spool the raw transcript privately. A Stop
# hook must never fail the session — a refused/failed spool is a stderr line
# and exit 0, never a raw write into the corpus.
if ! hook_spool_put "$tpath" "$raw_sid" "$cwd"; then
  echo "kb-capture.sh: capture failed and the transcript could not be spooled: $tpath" >&2
fi
exit 0
