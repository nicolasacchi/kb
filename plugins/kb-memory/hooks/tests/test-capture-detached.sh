#!/usr/bin/env bash
# test-capture-detached.sh - CAPFIX: the mid-turn capture (PostToolUse/PreCompact
# throttle) runs DETACHED so a slow capture is never killed by the harness' hook
# deadline; it is single-flight per transcript; and Stop + the detached worker
# share ONE per-transcript lock around `kb sessions capture`'s read AND publish
# so the corpus file can never go backwards. Real processes, a fake `kb`.
#
# DETERMINISM: a slow capture is held open until the scenario has seen what it
# waits for, then released. Counts are exact and polled with a deadline. "Nothing
# more happened" is checked once every process the hook left has exited
# (`settled`), so no process is left that could still do it.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-capture-detached.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-detached-test.XXXXXX")"
cleanup() { pkill -f "$TMPROOT" 2>/dev/null; rm -rf "$TMPROOT"; }
trap cleanup EXIT
. "$SCRIPT_DIR/lib-sandbox.sh"
kb_test_sandbox "$TMPROOT" || exit 1

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }
check() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (want '$2', got '$3')"; fi; }

# wait_for <desc> <cmd...>: poll up to 20 s.
wait_for() {
  local desc="$1" i=0
  shift
  while [ "$i" -lt 400 ]; do
    if "$@"; then ok "$desc"; return 0; fi
    sleep 0.05
    i=$((i + 1))
  done
  bad "$desc (timed out)"
  return 1
}
calls() { wc -l <"$MOCK_KB_LOG" 2>/dev/null | tr -d ' '; }
calls_is() { [ "$(calls)" = "$1" ]; }
now_ms() { date +%s%3N; }
# mono_ms: a clock a wall-clock step (NTP slew on a CI VM) cannot move; used by
# the early-return detector. Falls back to the wall clock where /proc is absent.
mono_ms() {
  local up
  if [ -r /proc/uptime ] && read -r up _ </proc/uptime && [ -n "${up#*.}" ]; then
    printf '%s' "$(( ${up%.*} * 1000 + 10#${up#*.} * 10 ))"
  else
    now_ms
  fi
}
# judge_wait <elapsed_ms> <wait_ms> <holder_ended 0|1>: the verdict on a bounded
# lock wait, causal rather than a wall-clock window. A wait that returned
# earlier than (wait - 100 ms) WHILE the holder was still running is an early
# return (a product defect); a holder that ended before the wait returned means
# the rig was starved, not the hook, and is reported as such.
judge_wait() {
  if [ "$3" = 1 ]; then echo "holder-ended-first"
  elif [ "$1" -lt $(( $2 - 100 )) ]; then echo "early"
  else echo "ok"; fi
}

setup_rig() {
  rig="$TMPROOT/$1"
  mkdir -p "$rig/hooks" "$rig/bin" "$rig/sessions"
  cp "$HOOKS_DIR/kb-capture.sh" "$HOOKS_DIR/kb-capture-throttle.sh" "$HOOKS_DIR/kb-hook-lib.sh" "$rig/hooks/"
  printf '#!/usr/bin/env bash\ncat >/dev/null\n' >"$rig/hooks/kb-beat.sh"
  # The fake kb reads the transcript at ITS START (like the real engine), stays
  # open until $MOCK_KB_RELEASE exists (MOCK_KB_SLEEP seconds at most), then
  # publishes what it read: a slow capture publishes old bytes late.
  cat >"$rig/bin/kb" <<'KB'
#!/usr/bin/env bash
T=""; O=""
while [ $# -gt 0 ]; do
  case "$1" in --transcript) T="$2"; shift ;; --out) O="$2"; shift ;; esac
  shift
done
snap="$(cat "$T")"
echo "start $$" >>"$MOCK_KB_LOG"
echo "start $$ $(date +%s%3N)" >>"${MOCK_KB_LOG}.events"
i=0
while [ "$i" -lt $((${MOCK_KB_SLEEP:-0} * 50)) ] && [ ! -e "$MOCK_KB_RELEASE" ]; do sleep 0.02; i=$((i + 1)); done
echo "end $$ $(date +%s%3N)" >>"${MOCK_KB_LOG}.events"
printf '%s' "$snap" >"$O/published.tmp.$$" && mv -f "$O/published.tmp.$$" "$O/published.txt"
exit "${MOCK_KB_RC:-0}"
KB
  chmod +x "$rig/bin/kb" "$rig/hooks/kb-beat.sh"
  export MOCK_KB_LOG="$rig/kb.log" MOCK_KB_RELEASE="$rig/release"
  : >"$MOCK_KB_LOG"
  : >"${MOCK_KB_LOG}.events"
  export KB_SESSIONS_DIR="$rig/sessions" KB_CAPTURE_SPOOL="$rig/spool" KB_CAPTURE_LOCKS="$rig/locks"
  export KB_CAPTURE_LIVE=1 KB_CAPTURE_MIN_INTERVAL_SECS=0
  unset KB_CAPTURE_SYNC MOCK_KB_SLEEP MOCK_KB_RC KB_CAPTURE_NO_FLOCK KB_CAPTURE_LOCK_WAIT_SECS \
    KB_CAPTURE_BUDGET_SECS KB_CAPTURE_DETACHED_BUDGET_SECS
  tr="$rig/t.jsonl"
  printf 'v1' >"$tr"
  payload="{\"session_id\":\"sess-d1\",\"transcript_path\":\"$tr\",\"cwd\":\"$rig\"}"
}
# Every hook runs with a shared lock on the file $alive ($rig/alive unless the
# caller names another), and each process it leaves behind inherits that lock.
trigger() {
  (
    flock -s 7
    printf '%s' "$payload" | PATH="$rig/bin:$PATH" bash "$rig/hooks/kb-capture-throttle.sh"
  ) 7>>"${alive:-$rig/alive}"
}
# stop_traced: the same Stop, with an xtrace (EPOCHREALTIME-stamped) kept in
# $rig/stop.xtrace so a failure can print where the time went.
stop_traced() {
  (
    flock -s 7
    printf '%s' "$payload" | PS4='+ ${EPOCHREALTIME:-?} ' BASH_XTRACEFD=8 PATH="$rig/bin:$PATH" \
      bash -x "$rig/hooks/kb-capture.sh" 8>"$rig/stop.xtrace" 2>/dev/null
  ) 7>>"${alive:-$rig/alive}"
}
# settled <desc> [file]: the last process that inherited the lock has exited.
settled() {
  if flock -w 20 "${2:-$rig/alive}" true; then ok "$1"; else bad "$1 (timed out)"; fi
}
# The traced Stop found the lock held: it is in flock's wait, or in the mkdir
# lock's retry sleep.
stop_waits() { grep -qE ' flock -w |sleep 0\.2' "$rig/stop.xtrace" 2>/dev/null; }
release() { : >"$MOCK_KB_RELEASE"; }
holder_ended() { grep -q '^end ' "${MOCK_KB_LOG}.events" 2>/dev/null; }
stop() { printf '%s' "$payload" | PATH="$rig/bin:$PATH" bash "$rig/hooks/kb-capture.sh"; }
published() { cat "$rig/sessions/published.txt" 2>/dev/null; }
pub_is() { [ "$(published)" = "$1" ]; }

for mode in flock mkdir; do
  echo "== lock implementation: $mode =="
  if [ "$mode" = mkdir ]; then export KB_CAPTURE_NO_FLOCK=1; fi

  echo "-- the trigger returns at once while a slow capture runs on --"
  setup_rig "slow-$mode"
  [ "$mode" = mkdir ] && export KB_CAPTURE_NO_FLOCK=1
  export MOCK_KB_SLEEP=4
  t0="$(now_ms)"
  trigger
  el=$(( $(now_ms) - t0 ))
  [ "$el" -lt 2000 ] && ok "throttle returned in ${el} ms with a 4 s capture" || bad "throttle waited ${el} ms"
  wait_for "the detached capture started" calls_is 1
  release
  wait_for "and published" pub_is v1

  echo "-- single-flight: a second trigger finding the lock held exits, one capture only --"
  setup_rig "single-$mode"
  [ "$mode" = mkdir ] && export KB_CAPTURE_NO_FLOCK=1
  export MOCK_KB_SLEEP=20
  trigger
  wait_for "first capture running" calls_is 1
  alive="$rig/alive-extra" trigger
  alive="$rig/alive-extra" trigger
  settled "the workers of two more triggers have exited" "$rig/alive-extra"
  if holder_ended; then bad "the first capture ended before the extra workers did"; else ok "and the first capture still runs"; fi
  check "two more triggers started nothing" "1" "$(calls)"
  release
  wait_for "the one capture published" pub_is v1
  settled "its worker has exited"
  check "still exactly one capture" "1" "$(calls)"
  unset MOCK_KB_SLEEP
  trigger
  wait_for "after the lock is free a trigger captures again" calls_is 2

  echo "-- slow detached capture, then a fast Stop: the final content is the NEWER --"
  setup_rig "order-$mode"
  [ "$mode" = mkdir ] && export KB_CAPTURE_NO_FLOCK=1
  export MOCK_KB_SLEEP=20
  trigger
  wait_for "slow capture of v1 running" calls_is 1
  printf 'v2' >"$tr"
  unset MOCK_KB_SLEEP
  KB_CAPTURE_LOCK_WAIT_SECS=15 stop_traced &
  stop_pid=$!
  wait_for "Stop found the lock held" stop_waits
  # Longer than the 1 s wait "handover" sets: a Stop cut to that would be gone.
  sleep 1.5
  if kill -0 "$stop_pid" 2>/dev/null; then ok "and still waits 1.5 s later"; else bad "Stop gave up its 15 s wait within 1.5 s"; fi
  release
  wait "$stop_pid"
  check "Stop waited for the lock, then captured v2: final is v2" "v2" "$(published)"
  settled "every capture process has exited"
  check "and v1 never overwrote it afterwards" "v2" "$(published)"
  check "two captures ran" "2" "$(calls)"

  echo "-- Stop with the lock held for longer than its wait hands over, exact counts --"
  setup_rig "handover-$mode"
  [ "$mode" = mkdir ] && export KB_CAPTURE_NO_FLOCK=1
  # The holder is released only after Stop has returned, so load can never push
  # Stop's return past the holder's end: the upper bound is the CAUSAL "the
  # holder has not ended when Stop returns", not a wall-clock window.
  export MOCK_KB_SLEEP=20
  trigger
  wait_for "slow capture running" calls_is 1
  printf 'v2' >"$tr"
  unset MOCK_KB_SLEEP
  w0="$(now_ms)"
  t0="$(mono_ms)"
  KB_CAPTURE_LOCK_WAIT_SECS=1 stop_traced
  el=$(( $(mono_ms) - t0 ))
  wel=$(( $(now_ms) - w0 ))
  ended=0
  holder_ended && ended=1
  verdict="$(judge_wait "$el" 1000 "$ended")"
  if [ "$verdict" = ok ]; then
    ok "Stop waited its bounded second (${el} ms monotonic) and returned while the holder still ran"
  else
    bad "Stop wait verdict '$verdict': ${el} ms monotonic, ${wel} ms wall, holder ended=${ended}"
    echo "--- holder events (start/end <pid> <wall ms>) ---"; cat "${MOCK_KB_LOG}.events"
    echo "--- stop xtrace ---"; cat "$rig/stop.xtrace" 2>/dev/null
  fi
  check "Stop itself captured nothing yet" "1" "$(calls)"
  release
  wait_for "the handed-over worker captured once the lock freed" calls_is 2
  wait_for "and the final content is v2" pub_is v2
  settled "every capture process has exited"
  check "exactly one extra capture" "2" "$(calls)"
done
unset KB_CAPTURE_NO_FLOCK

echo "== the bounded lock wait never returns early (flock, repeated) =="
# Negative control: a Stop stand-in that returns at once while the holder runs
# MUST be judged early, else the detector above is vacuous.
c0="$(mono_ms)"
true
cel=$(( $(mono_ms) - c0 ))
check "negative control: an immediate return is judged early" "early" "$(judge_wait "$cel" 1000 0)"
check "negative control: a full wait is judged ok" "ok" "$(judge_wait 1000 1000 0)"
check "negative control: a starved rig is not blamed on the hook" "holder-ended-first" "$(judge_wait 5 1000 1)"
# The product function itself, against a real flock holder, N times: a wait of
# 300 ms must last >= 200 ms every time and report busy (126). The waits do not
# affect each other, so ten run at a time.
setup_rig loop
lockdir="$(. "$rig/hooks/kb-hook-lib.sh"; hook_capture_lock_dir)"
lkey="$(. "$rig/hooks/kb-hook-lib.sh"; hook_capture_key "$tr")"
mkdir -p "$lockdir"
# The holder announces it holds the lock (readiness file), so no sleep guesses it.
rm -f "$rig/holder.ready"
( exec 9>"$lockdir/$lkey.cap.lock"; flock 9; : >"$rig/holder.ready"; exec sleep 60 ) &
holder_pid=$!
wait_for "the lock holder is ready" test -e "$rig/holder.ready"
bounded_wait() { # prints "ok", or what went wrong
  local l0 lel lrc=0
  l0="$(mono_ms)"
  ( . "$rig/hooks/kb-hook-lib.sh"; hook_capture_lock_run "$tr" 300 true ) || lrc=$?
  lel=$(( $(mono_ms) - l0 ))
  if [ "$lrc" = 126 ] && [ "$(judge_wait "$lel" 300 0)" = ok ]; then echo ok; else echo "rc=$lrc elapsed=${lel} ms"; fi
}
loop_n="${HOOK_LOCK_LOOP:-20}"
loop_pids=()
for i in $(seq 1 "$loop_n"); do
  bounded_wait >"$rig/loop.$i" &
  loop_pids+=("$!")
  if [ $((i % 10)) = 0 ] || [ "$i" = "$loop_n" ]; then
    wait "${loop_pids[@]}"
    loop_pids=()
  fi
done
kill "$holder_pid" 2>/dev/null
grep -vx ok "$rig"/loop.*
check "hook_capture_lock_run: $loop_n bounded waits all busy and none early" "$loop_n" "$(cat "$rig"/loop.* | grep -cx ok)"

echo "== a stale mkdir lock is reclaimed =="
setup_rig stale
export KB_CAPTURE_NO_FLOCK=1
key="$(. "$rig/hooks/kb-hook-lib.sh"; hook_capture_key "$tr")"
mkdir -p "$rig/locks/$key.cap.lockd"
( sleep 0 ) & dead=$!
wait "$dead"
printf '%s' "$dead" >"$rig/locks/$key.cap.lockd/pid"
trigger
wait_for "a lock whose owner is dead is reclaimed and the capture runs" calls_is 1
setup_rig stale-old
export KB_CAPTURE_NO_FLOCK=1
key="$(. "$rig/hooks/kb-hook-lib.sh"; hook_capture_key "$tr")"
mkdir -p "$rig/locks/$key.cap.lockd"
printf '%s' "$$" >"$rig/locks/$key.cap.lockd/pid"
touch -d "@$(( $(date +%s) - 1000 ))" "$rig/locks/$key.cap.lockd"
KB_CAPTURE_DETACHED_BUDGET_SECS=120 trigger
wait_for "a live-pid lock older than 2x the budget is reclaimed" calls_is 1
setup_rig held-fresh
export KB_CAPTURE_NO_FLOCK=1
key="$(. "$rig/hooks/kb-hook-lib.sh"; hook_capture_key "$tr")"
mkdir -p "$rig/locks/$key.cap.lockd"
printf '%s' "$$" >"$rig/locks/$key.cap.lockd/pid"
trigger
settled "the worker has exited"
check "a fresh lock held by a live pid is respected" "0" "$(calls)"
unset KB_CAPTURE_NO_FLOCK

echo "== flag off: nothing runs, nothing is spawned =="
setup_rig off
unset KB_CAPTURE_LIVE
trigger
settled "nothing the trigger started is left"
check "KB_CAPTURE_LIVE unset: no capture" "0" "$(calls)"
export KB_CAPTURE_LIVE=1

echo "== the detached worker's own budget, never the 20 s run_to =="
setup_rig budget
export MOCK_KB_SLEEP=30 KB_CAPTURE_DETACHED_BUDGET_SECS=2
export XDG_CACHE_HOME="$rig/cache"
trigger
wait_for "capture started" calls_is 1
sk="$XDG_CACHE_HOME/kb/capture-state-sess-d1"
i=0
while [ "$i" -lt 240 ] && [ ! -f "$sk" ]; do sleep 0.05; i=$((i + 1)); done
check "the worker was cut at its own 2 s budget: failed/timeout" "failed/timeout" "$(sed -n 's/^state=//p;s/^reason=//p' "$sk" 2>/dev/null | paste -sd/)"

echo "== Stop stays synchronous within its budget when nothing contends =="
setup_rig sync
stop
check "Stop captured inline" "1" "$(calls)"
pub_is v1 && ok "and published" || bad "not published"

# big_transcript: 2 MiB, past the size up to which Stop captures inline.
big_transcript() { head -c 2097152 /dev/zero | tr '\0' 'x' >"$tr"; }
pub_size() { wc -c <"$rig/sessions/published.txt" 2>/dev/null | tr -d ' '; }
pub_big() { [ "$(pub_size)" = 2097152 ]; }
spooled() { ls "$KB_CAPTURE_SPOOL"/*.jsonl 2>/dev/null; }
# Every detached worker of this rig has ended (the rig's path is on its command line).
workers_gone() { ! pgrep -f "$rig/hooks/kb-capture.sh" >/dev/null 2>&1; }

echo "== Stop over 1 MiB hands over at once: no wait, no spool copy =="
setup_rig big
big_transcript
export MOCK_KB_SLEEP=4
stop
holder_ended && bad "Stop waited for a 2 MiB capture" || ok "Stop returned before the capture ended"
[ -z "$(spooled)" ] && ok "and copied nothing into the spool" || bad "Stop spooled a transcript that is being captured"
wait_for "the detached worker publishes all of it" pub_big
wait_for "the worker ends" workers_gone
check "exactly one capture" "1" "$(calls)"
[ -z "$(spooled)" ] && ok "still nothing in the spool" || bad "a landed capture left a spool item"

echo "== KB_CAPTURE_STOP_SYNC_BYTES=0 captures inside the hook, whatever the size =="
setup_rig big-sync
big_transcript
KB_CAPTURE_STOP_SYNC_BYTES=0 stop
check "captured when Stop returned" "1" "$(calls)"
pub_big && ok "and published" || bad "not published"

echo "== a handed-over capture that fails is recorded and spooled by the worker =="
setup_rig big-fail
big_transcript
export XDG_CACHE_HOME="$rig/cache" MOCK_KB_RC=3
stop
wait_for "the worker ends" workers_gone
check "failed/error is in the outcome marker" "failed/error" \
  "$(sed -n 's/^state=//p;s/^reason=//p' "$rig/cache/kb/capture-state-sess-d1" 2>/dev/null | paste -sd/)"
[ -n "$(spooled)" ] && ok "and the transcript is parked in the spool" || bad "a failed capture was lost"

echo "== queued Stops on one unchanged session: one capture =="
setup_rig queue
big_transcript
export MOCK_KB_SLEEP=2
stop
wait_for "the first worker is capturing" calls_is 1
stop
stop
wait_for "all three workers end" workers_gone
check "the two that waited had nothing new to capture" "1" "$(calls)"
unset MOCK_KB_SLEEP
mkdir -p "$rig/sess-d1/subagents"
printf '{"a":1}\n' >"$rig/sess-d1/subagents/agent-1.jsonl"
stop
wait_for "worker after a new subagent file ends" workers_gone
check "a new subagent file is captured although the transcript did not change" "2" "$(calls)"
printf '{"a":2}\n' >>"$rig/sess-d1/subagents/agent-1.jsonl"
stop
wait_for "worker after a longer subagent file ends" workers_gone
check "so is one that grew" "3" "$(calls)"
printf 'x' >>"$tr"
stop
wait_for "worker after a longer transcript ends" workers_gone
check "and a transcript that grew" "4" "$(calls)"
printf '{"b":1}\n' >"$rig/elsewhere.jsonl"
ln -s "$rig/elsewhere.jsonl" "$rig/sess-d1/subagents/agent-2.jsonl"
stop
wait_for "worker after a linked subagent file ends" workers_gone
check "a linked subagent file counts" "5" "$(calls)"
printf '{"b":2}\n' >>"$rig/elsewhere.jsonl"
stop
wait_for "worker after the link's target grew ends" workers_gone
check "and so does growth behind the link" "6" "$(calls)"

echo "== what the end of a long turn costs =="
# shellcheck source=lib-exec-count.sh
. "$SCRIPT_DIR/lib-exec-count.sh"
setup_rig cost
big_transcript
export EXEC_LOG="$rig/exec.log"
exec_shims "$rig/ex"
cp "$rig/bin/kb" "$rig/ex/kb"
# The worker itself is not started here: only what the session waits for is
# counted, plus the detaching program.
printf '#!%s\nread -r _\necho setsid >>"$EXEC_LOG"\n' "$BASH" >"$rig/ex/setsid"
: >"$EXEC_LOG"
printf '%s' "$payload" | env PATH="$rig/ex" "$rig/hooks/kb-capture.sh"
detached_logged() { grep -q '^setsid$' "$EXEC_LOG"; }
wait_for "the worker was handed over" detached_logged
check "a 2 MiB Stop starts bash, jq and stat before it detaches" "bash jq setsid stat" "$(exec_names)"

printf '\n%s passed, %s failed\n' "$PASS" "$FAIL"
[ "$FAIL" = 0 ]
