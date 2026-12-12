#!/usr/bin/env bash
# test-capture-refusal.sh - CAPFIX: a refused (transcript over the 48 MiB cap) or
# failed capture is no longer silent. The capture hook records a typed,
# content-free outcome (marker for `kb doctor --hooks`) and sends ONE status
# beat (`status.capture`) on a change into refused/failed and on the first ok
# after one; a routine ok sends nothing. Fake `kb` and fake `kb-beat.sh` only.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-capture-refusal.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$HOOKS_DIR/../../.." && pwd)"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-refusal-test.XXXXXX")"
cleanup() { rm -rf "$TMPROOT"; }
trap cleanup EXIT
. "$SCRIPT_DIR/lib-sandbox.sh"
kb_test_sandbox "$TMPROOT" || exit 1

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }
check() { # <desc> <expected> <got>
  if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (want '$2', got '$3')"; fi
}

SENTINEL="SENTINEL-DO-NOT-LEAK-7f3a"

# One isolated rig: the real capture hook + lib beside a recording fake
# kb-beat.sh and a fake `kb` first on PATH.
setup_rig() {
  rig="$TMPROOT/$1"
  mkdir -p "$rig/hooks" "$rig/bin" "$rig/sessions"
  cp "$HOOKS_DIR/kb-capture.sh" "$HOOKS_DIR/kb-hook-lib.sh" "$rig/hooks/"
  cat >"$rig/hooks/kb-beat.sh" <<'BEAT'
#!/usr/bin/env bash
{ printf '%s ' "$*"; printf 'min=%s ' "${KB_STATUS_MIN_INTERVAL_SECS:-}"; cat; printf '\n'; } >>"$MOCK_BEAT_LOG"
BEAT
  cat >"$rig/bin/kb" <<'KB'
#!/usr/bin/env bash
echo "$*" >>"$MOCK_KB_LOG"
echo "stderr says $KB_TEST_SENTINEL" >&2
[ -z "${MOCK_KB_SLEEP:-}" ] || sleep "$MOCK_KB_SLEEP"
exit "${MOCK_KB_RC:-0}"
KB
  chmod +x "$rig/bin/kb" "$rig/hooks/kb-beat.sh"
  export MOCK_BEAT_LOG="$rig/beats.log" MOCK_KB_LOG="$rig/kb.log" KB_TEST_SENTINEL="$SENTINEL"
  : >"$MOCK_BEAT_LOG"
  : >"$MOCK_KB_LOG"
  export KB_SESSIONS_DIR="$rig/sessions" KB_CAPTURE_SPOOL="$rig/spool" KB_CAPTURE_LOCKS="$rig/locks"
  export KB_CAPTURE_SYNC=1
  # CAPFIX's own cases: the kill switch keeps the over-cap behaviour exactly as
  # CAPFIX shipped it (CAPSEG's segmented path has its own test file).
  export KB_CAPTURE_CLAUDE_SEGMENTS=0
  unset MOCK_KB_RC MOCK_KB_SLEEP KB_CAPTURE_BUDGET_SECS KB_CAPTURE_DETACHED_BUDGET_SECS
  marker="$XDG_CACHE_HOME/kb/capture-state-sess-r1"
  rm -f "$marker"
  tr="$rig/t.jsonl"
  printf '{"sessionId":"sess-r1","type":"user","message":"%s"}\n' "$SENTINEL" >"$tr"
  payload="{\"session_id\":\"sess-r1\",\"transcript_path\":\"$tr\",\"cwd\":\"$rig\"}"
}
stop() { printf '%s' "$payload" | PATH="$rig/bin:$PATH" bash "$rig/hooks/kb-capture.sh"; }
mval() { sed -n "s/^$1=//p" "$marker" 2>/dev/null | head -1; }
nlines() { wc -l <"$1" | tr -d ' '; }

echo "== the hook's cap literal matches the engine's =="
if [ -f "$REPO_ROOT/crates/kb-core/src/sessions.rs" ]; then
  grep -q 'CAPTURE_MAX_TRANSCRIPT_BYTES: u64 = 48 \* 1024 \* 1024;' "$REPO_ROOT/crates/kb-core/src/sessions.rs" \
    && ok "sessions.rs still says 48 * 1024 * 1024" || bad "sessions.rs cap changed: update HOOK_CAPTURE_CAP_BYTES"
  check "HOOK_CAPTURE_CAP_BYTES is 48 MiB" "50331648" "$(. "$HOOKS_DIR/kb-hook-lib.sh"; printf '%s' "$HOOK_CAPTURE_CAP_BYTES")"
else
  ok "sessions.rs absent (standalone copy): drift check skipped"
fi

echo "== a transcript over the cap is refused: no kb call, no spool, marker + one beat =="
setup_rig over
truncate -s 50331649 "$tr"
stop
check "kb was never called" "0" "$(nlines "$MOCK_KB_LOG")"
[ -z "$(ls "$KB_CAPTURE_SPOOL" 2>/dev/null)" ] && ok "nothing was spooled" || bad "something was spooled"
check "marker state" "refused" "$(mval state)"
check "marker reason" "over_cap" "$(mval reason)"
check "marker bytes" "50331649" "$(mval bytes)"
check "marker names the transcript for doctor" "$tr" "$(mval transcript)"
check "one beat" "1" "$(nlines "$MOCK_BEAT_LOG")"
beat="$(cat "$MOCK_BEAT_LOG")"
case "$beat" in "claude status min=0 "*) ok "beat is a claude status beat with the 5 s floor off" ;; *) bad "beat argv/env: $beat" ;; esac
check "beat capture.state" "refused" "$(printf '%s' "$beat" | sed 's/^[^{]*//' | jq -r '.status.capture.state')"
check "beat capture.reason" "over_cap" "$(printf '%s' "$beat" | sed 's/^[^{]*//' | jq -r '.status.capture.reason')"
check "beat capture.bytes" "50331649" "$(printf '%s' "$beat" | sed 's/^[^{]*//' | jq -r '.status.capture.bytes')"
stop
check "the same refusal again sends no second beat" "1" "$(nlines "$MOCK_BEAT_LOG")"

echo "== exactly at the cap is NOT refused =="
setup_rig atcap
truncate -s 50331648 "$tr"
stop
check "kb was called" "1" "$(nlines "$MOCK_KB_LOG")"
check "marker ok" "ok" "$(mval state)"

echo "== a timeout is failed/timeout, any other failure failed/error =="
setup_rig fail
MOCK_KB_RC=124 stop
check "rc 124 -> failed" "failed" "$(mval state)"
check "rc 124 -> timeout" "timeout" "$(mval reason)"
beat="$(tail -1 "$MOCK_BEAT_LOG" | sed 's/^[^{]*//')"
check "beat says failed/timeout" "failed/timeout" "$(printf '%s' "$beat" | jq -r '.status.capture | "\(.state)/\(.reason)"')"
MOCK_KB_RC=3 stop
check "rc 3 -> failed/error" "failed/error" "$(mval state)/$(mval reason)"
check "a changed reason is a change: second beat" "2" "$(nlines "$MOCK_BEAT_LOG")"
[ -f "$KB_CAPTURE_SPOOL"/*.jsonl ] 2>/dev/null && ok "the failed capture is still spooled (unchanged behaviour)" || bad "failed capture was not spooled"

echo "== no kb on PATH is failed/error =="
setup_rig nokb
printf '%s' "$payload" | PATH="/usr/bin:/bin" bash "$rig/hooks/kb-capture.sh" 2>/dev/null
check "no kb -> failed/error" "failed/error" "$(mval state)/$(mval reason)"

echo "== ok after a refusal sends ONE clearing beat; a routine ok sends none =="
setup_rig clear
MOCK_KB_RC=1 stop
check "failure beat" "1" "$(nlines "$MOCK_BEAT_LOG")"
stop
check "first ok after the failure: one more beat" "2" "$(nlines "$MOCK_BEAT_LOG")"
beat="$(tail -1 "$MOCK_BEAT_LOG" | sed 's/^[^{]*//')"
check "the clearing beat says ok" "ok" "$(printf '%s' "$beat" | jq -r '.status.capture.state')"
check "an ok beat carries no reason or bytes" "null/null" "$(printf '%s' "$beat" | jq -r '.status.capture | "\(.reason)/\(.bytes)"')"
stop
stop
check "routine oks send nothing" "2" "$(nlines "$MOCK_BEAT_LOG")"
setup_rig routine
stop
check "an ok with no prior state sends nothing" "0" "$(nlines "$MOCK_BEAT_LOG")"

echo "== nothing from the transcript or kb's stderr ever reaches the marker or a beat =="
setup_rig leak
MOCK_KB_RC=1 stop
truncate -s 50331649 "$tr"
stop
if grep -rq "$SENTINEL" "$marker" "$MOCK_BEAT_LOG"; then bad "sentinel leaked into the marker or a beat"; else ok "sentinel absent from marker and beats"; fi
if grep -q "$SENTINEL" "$marker"; then bad "sentinel in marker"; else ok "marker holds only state fields"; fi

echo "== KB_BEAT=0 still records the marker but sends no beat =="
setup_rig nobeat
truncate -s 50331649 "$tr"
KB_BEAT=0 stop
check "marker still written" "refused" "$(mval state)"
check "no beat" "0" "$(nlines "$MOCK_BEAT_LOG")"

printf '\n%s passed, %s failed\n' "$PASS" "$FAIL"
[ "$FAIL" = 0 ]
