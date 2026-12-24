#!/usr/bin/env bash
# test-capture-omp-lifecycle.sh - the LIFECYCLE of kb-capture-omp.sh (v0.45 OC):
# per-session exclusion + coalescing, freshness, cancellation that reaps every
# owned descendant, recovery, the fingerprint shortcut, and the translator's
# linear leaf-chain walk. Real subprocesses throughout: a `jq` shim (logs the
# start/end of every TRANSLATE run and can hold it open) stands in front of the
# real jq, and a fake `kb` (tests/fixtures/fake-capture-kb.sh) lands the HTML.
#
# Every process this test starts is recorded; cleanup kills only those (never a
# name-based kill) and the run ends by asserting nothing of ours is left.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-capture-omp-lifecycle.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
CAPTURE="$HOOKS_DIR/kb-capture-omp.sh"
FIX="$SCRIPT_DIR/fixtures"
export HOOKS_DIR

for need in jq flock setsid ps timeout; do
  if ! command -v "$need" >/dev/null 2>&1; then
    # CI (GitHub sets CI=true) has all of them: a missing tool there must fail,
    # not skip, or the lane would silently pin nothing.
    if [ -n "${CI:-}" ]; then echo "not ok  - $need is required in CI"; exit 1; fi
    echo "SKIP: $need is required"; echo "passed=0 failed=0 skipped=1"; exit 0
  fi
done

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-omp-lifecycle.XXXXXX")"
STARTED_PIDS=()
cleanup() {
  local p
  for p in "${STARTED_PIDS[@]+"${STARTED_PIDS[@]}"}"; do
    # Our own captures are session leaders: reap their session, then the pid.
    for q in $(ps -s "$p" -o pid= 2>/dev/null); do kill -KILL "$q" 2>/dev/null; done
    kill -KILL "$p" 2>/dev/null
  done
  rm -rf "$TMPROOT"
}
trap cleanup EXIT

REAL_JQ="$(command -v jq)"
export REAL_JQ
mkdir -p "$TMPROOT/shim" "$TMPROOT/kbbin" "$TMPROOT/tmp" "$TMPROOT/home"
export TMPDIR="$TMPROOT/tmp" HOME="$TMPROOT/home"
export XDG_CACHE_HOME="$TMPROOT/home/.cache"
unset KB_CACHE_DIR KB_STATE_DIR KB_CONFIG_DIR
export KB_CAPTURE_LOCKS="$TMPROOT/locks"
export KB_CAPTURE_SPOOL="$TMPROOT/spool"
export KB_SESSIONS_DIR="$TMPROOT/sessions"
mkdir -p "$KB_SESSIONS_DIR"

# jq shim: every TRANSLATE run (the only invocation carrying `--arg file`) is
# logged "start|end <pid> <source-file>" and held open for $SHIM_SLEEP seconds.
cat >"$TMPROOT/shim/jq" <<'SHIM'
#!/usr/bin/env bash
file=""
args=("$@")
for ((i = 0; i < ${#args[@]}; i++)); do
  if [ "${args[i]}" = "--arg" ] && [ "${args[i + 1]:-}" = "file" ]; then file="${args[i + 2]:-}"; fi
done
case " $* " in
  *" --arg file "*)
    echo "start $$ $file" >>"$SHIM_LOG"
    [ -n "${SHIM_SLEEP:-}" ] && sleep "$SHIM_SLEEP"
    "$REAL_JQ" "$@"
    rc=$?
    echo "end $$ $file" >>"$SHIM_LOG"
    # SHIM_TRANSLATE_RC: the translation emitted its records, then jq died with
    # a data-error exit status (as it does on a record it cannot index).
    [ -n "${SHIM_TRANSLATE_RC:-}" ] && [ "$rc" = 0 ] && rc="$SHIM_TRANSLATE_RC"
    exit "$rc"
    ;;
  *) exec "$REAL_JQ" "$@" ;;
esac
SHIM
chmod +x "$TMPROOT/shim/jq"

# grep shim: a call that carries the watchdog's KB_CAPTURE_RUN marker is logged
# (so a test can count how many processes the orphan scan forks) and, with
# GREP_SLOW set, delayed (a slow /proc on a loaded host). Everything else passes.
REAL_GREP="$(command -v grep)"
export REAL_GREP
cat >"$TMPROOT/shim/grep" <<'SHIM'
#!/usr/bin/env bash
case " $* " in
  *KB_CAPTURE_RUN*)
    echo "scan $$" >>"$GREP_LOG"
    [ -n "${GREP_SLOW:-}" ] && sleep "$GREP_SLOW"
    ;;
esac
exec "$REAL_GREP" "$@"
SHIM
chmod +x "$TMPROOT/shim/grep"
export GREP_LOG="$TMPROOT/grep.log"
: >"$GREP_LOG"

# fake kb: lands through the fixture stand-in unless the fail flag exists.
cat >"$TMPROOT/kbbin/kb" <<'KB'
#!/usr/bin/env bash
if [ -e "$KB_FAIL_FLAG" ] && [ "${1:-}" = "sessions" ] && [ "${2:-}" = "capture" ]; then exit 1; fi
if [ "${1:-}" = "sessions" ] && [ "${2:-}" = "capture" ]; then
  echo "kbstart $$" >>"$KB_LOG"
  # A kb that is mid-write and ignores TERM (only KILL stops it) for a while,
  # then publishes what it was started with.
  if [ -n "${KB_ORPHAN_STALL:-}" ]; then trap '' TERM; sleep "$KB_ORPHAN_STALL"; fi
fi
if [ -n "${SIDECAR_DUMP:-}" ] && [ "${1:-}" = "sessions" ] && [ "${2:-}" = "capture" ]; then
  prev=""
  for a in "$@"; do
    [ "$prev" = "--transcript" ] && ls "$(dirname "$a")"/*/subagents 2>/dev/null >>"$SIDECAR_DUMP"
    prev="$a"
  done
fi
exec bash "$FAKE_CAPTURE_KB" "$@"
KB
chmod +x "$TMPROOT/kbbin/kb"
export FAKE_CAPTURE_KB="$FIX/fake-capture-kb.sh"
export KB_FAIL_FLAG="$TMPROOT/kb-fail"
export SHIM_LOG="$TMPROOT/shim.log"
export KB_LOG="$TMPROOT/kb.log"
: >"$KB_LOG"
export PATH="$TMPROOT/shim:$TMPROOT/kbbin:$PATH"
: >"$SHIM_LOG"

# --- helpers -----------------------------------------------------------------
# mk_session <path> <session-id> <title>: the real on-disk shape - a fixed
# 256-byte title slot, then the fixture body with its session id swapped.
mk_session() {
  local path="$1" sid="$2" title="$3" slot
  slot="$(printf '{"type":"title","v":1,"title":"%s"}' "$title")"
  {
    printf '%s%*s\n' "$slot" $((256 - ${#slot} - 1)) ''
    sed "s/fx01a034-0000-0000-0000-000000000001/$sid/g" "$FIX/omp-session-commit.jsonl"
  } >"$path"
}
append_marker() { # <path> <marker>
  local last
  last="$("$REAL_JQ" -r 'select(.id != null) | .id' "$1" | tail -1)"
  printf '{"type":"message","id":"zz-%s","parentId":"%s","timestamp":"2026-08-24T10:09:00.000Z","message":{"role":"user","content":[{"type":"text","text":"%s"}]}}\n' \
    "$2" "$last" "$2" >>"$1"
}
hook_input() { printf '{"session_file":"%s","session_id":"%s","cwd":"%s"}' "$1" "$2" "$TMPROOT"; }
# hook_bg <session-file> <sid>: start a hook-mode capture exactly the way the
# pre-OC kb-omp.ts did (plain non-detached spawn); records its pid.
HOOK_N=0
hook_bg() {
  HOOK_N=$((HOOK_N + 1))
  hook_input "$1" "$2" >"$TMPROOT/in.$HOOK_N"
  bash "$CAPTURE" <"$TMPROOT/in.$HOOK_N" >/dev/null 2>&1 &
  LAST_PID=$!
  STARTED_PIDS+=("$LAST_PID")
}
hook_fg() { hook_input "$1" "$2" | bash "$CAPTURE" >/dev/null 2>&1; }
starts() { grep -c "^start .* $1\$" "$SHIM_LOG" 2>/dev/null || true; }
wait_for() { # <seconds> <cmd...> - poll until cmd succeeds
  local n=$(($1 * 20)) i
  shift
  for ((i = 0; i < n; i++)); do "$@" && return 0; sleep 0.05; done
  return 1
}
log_has_start() { grep -q "^start .* $1\$" "$SHIM_LOG"; }
html_of() { ls "$KB_SESSIONS_DIR"/session-*-"$1".html 2>/dev/null | head -1; }
max_concurrency() { # over the shim log
  awk '/^start/{c++; if(c>m)m=c} /^end/{c--} END{print m+0}' "$SHIM_LOG"
}
lock_free() { # <session-file>: its lock can be taken right now
  local f
  for f in "$KB_CAPTURE_LOCKS"/*.lock; do
    [ -e "$f" ] || continue
    ( flock -n 8 ) 8>"$f" || return 1
  done
  return 0
}
no_scratch() { ! ls -d "$TMPDIR"/tmp.* >/dev/null 2>&1; }

echo "== kb-capture-omp.sh lifecycle (v0.45 OC) =="

# ---------------------------------------------------------------------------
# 1. Overlapping captures of ONE session: one conversion at a time, the newest
#    state is published, nothing coalesced is dropped, and a CLI backfill waits.
S1="$TMPROOT/s1.jsonl"; SID1="a1000000-0000-0000-0000-000000000001"
mk_session "$S1" "$SID1" "one"
: >"$SHIM_LOG"
export SHIM_SLEEP=3
hook_bg "$S1" "$SID1"; A=$LAST_PID
if wait_for 10 log_has_start "$S1"; then
  append_marker "$S1" "APPENDED-MARKER-ONE"
  t0=$SECONDS
  hook_bg "$S1" "$SID1"; B=$LAST_PID
  hook_bg "$S1" "$SID1"; C=$LAST_PID
  hook_bg "$S1" "$SID1"; D=$LAST_PID
  wait "$B" "$C" "$D"
  if kill -0 "$A" 2>/dev/null; then
    ok "overlapping requests return at once while the owner is still converting"
  else
    bad "the owner had already finished - the overlap was not exercised"
  fi
  # a CLI backfill of the same file blocks on the lock instead of overlapping
  bash "$CAPTURE" "$S1" >/dev/null 2>&1 &
  CLI=$!; STARTED_PIDS+=("$CLI")
  wait "$A" "$CLI"
else
  bad "the first conversion never started"
fi
unset SHIM_SLEEP
if [ "$(max_concurrency)" = "1" ]; then
  ok "never more than one conversion alive for one session"
else
  bad "conversions overlapped (max concurrency $(max_concurrency))"
fi
h="$(html_of "$SID1")"
if [ -n "$h" ] && grep -q 'APPENDED-MARKER-ONE' "$h"; then
  ok "the newest source state was published (an append during conversion is not lost)"
else
  bad "the published capture is stale (no APPENDED-MARKER-ONE)"
fi
if [ "$(starts "$S1")" -ge 2 ]; then
  ok "the request that arrived mid-conversion was coalesced into a fresh pass, not dropped"
else
  bad "no second pass ran (starts=$(starts "$S1"))"
fi
if no_scratch && lock_free; then
  ok "scratch removed and lock released after the overlap run"
else
  bad "leftover scratch or a held lock after the overlap run"
fi

# ---------------------------------------------------------------------------
# 2. Independent sessions never contend.
S2="$TMPROOT/s2.jsonl"; SID2="a2000000-0000-0000-0000-000000000002"
S3="$TMPROOT/s3.jsonl"; SID3="a3000000-0000-0000-0000-000000000003"
mk_session "$S2" "$SID2" "two"; mk_session "$S3" "$SID3" "three"
: >"$SHIM_LOG"
export SHIM_SLEEP=1.2
hook_bg "$S2" "$SID2"; P2=$LAST_PID
hook_bg "$S3" "$SID3"; P3=$LAST_PID
wait "$P2" "$P3"
unset SHIM_SLEEP
if [ "$(max_concurrency)" = "2" ]; then
  ok "two different sessions convert concurrently"
else
  bad "independent sessions were serialised (max concurrency $(max_concurrency))"
fi
if [ -n "$(html_of "$SID2")" ] && [ -n "$(html_of "$SID3")" ]; then
  ok "both independent sessions were captured"
else
  bad "an independent session was not captured"
fi

# ---------------------------------------------------------------------------
# 3. SIGTERM mid-conversion (what the pre-OC kb-omp.ts sent: TERM to the shell
#    pid only): every owned descendant dies, lock released, scratch removed,
#    the previous capture is untouched, and the fingerprint is NOT advanced.
S4="$TMPROOT/s4.jsonl"; SID4="a4000000-0000-0000-0000-000000000004"
mk_session "$S4" "$SID4" "four"
hook_fg "$S4" "$SID4"
h4="$(html_of "$SID4")"
before_sum="$(sha256sum "$h4" | cut -d' ' -f1)"
done_before="$(cat "$KB_CAPTURE_LOCKS"/*.done 2>/dev/null | sha256sum)"
append_marker "$S4" "NEVER-LANDS"
: >"$SHIM_LOG"
export SHIM_SLEEP=60
hook_bg "$S4" "$SID4"; K=$LAST_PID
if wait_for 10 log_has_start "$S4"; then
  sleep 0.3
  members="$(ps -s "$K" -o pid= | tr -d ' ' | grep -vx "$K" | tr '\n' ' ')"
  shim_pids="$(awk -v f="$S4" '$1=="start" && $3==f {print $2}' "$SHIM_LOG")"
  STARTED_PIDS+=($shim_pids)
  if [ -n "$(echo "$members" | tr -d ' ')" ]; then
    ok "the capture runs as a session leader with owned children ($(echo "$members" | wc -w) processes)"
  else
    bad "no owned children were found to terminate"
  fi
  kill -TERM "$K"
  gone=0
  for _ in $(seq 1 100); do kill -0 "$K" 2>/dev/null || { gone=1; break; }; sleep 0.05; done
  wait "$K" 2>/dev/null
  [ "$gone" = 1 ] && ok "the capture exited promptly on SIGTERM" || bad "the capture ignored SIGTERM"
  left=""
  for p in $members $shim_pids; do kill -0 "$p" 2>/dev/null && left="$left $p"; done
  left="$left $(ps -s "$K" -o pid= | tr -d ' ' | tr '\n' ' ')"
  if [ -z "$(echo "$left" | tr -d ' ')" ]; then
    ok "no owned descendant (jq shim, sleep, ...) survives the SIGTERM"
  else
    bad "descendants survived:$left"
  fi
else
  bad "the long conversion never started"
fi
unset SHIM_SLEEP
if no_scratch; then ok "scratch files removed on SIGTERM"; else bad "scratch leaked on SIGTERM: $(ls "$TMPDIR")"; fi
if lock_free; then ok "lock released on SIGTERM"; else bad "lock still held after SIGTERM"; fi
if [ "$(sha256sum "$h4" | cut -d' ' -f1)" = "$before_sum" ] && ! grep -q NEVER-LANDS "$h4"; then
  ok "the previous valid capture is byte-identical after the interrupted run"
else
  bad "the previous capture changed"
fi
if [ "$(cat "$KB_CAPTURE_LOCKS"/*.done 2>/dev/null | sha256sum)" = "$done_before" ]; then
  ok "an interrupted run records nothing as captured"
else
  bad "the fingerprint advanced although nothing landed"
fi

# 4. Recovery: the very next capture succeeds and publishes the new state.
hook_fg "$S4" "$SID4"
if grep -q NEVER-LANDS "$(html_of "$SID4")" && lock_free && no_scratch; then
  ok "recovery: the next capture after an interrupted one lands the newest state"
else
  bad "the capture after an interruption did not land"
fi

# ---------------------------------------------------------------------------
# 5. The hard deadline makes the caller's timeout real: a conversion that never
#    ends is stopped, its children reaped, nothing recorded, previous capture kept.
append_marker "$S4" "DEADLINE-MARKER"
before_sum="$(sha256sum "$(html_of "$SID4")" | cut -d' ' -f1)"
: >"$SHIM_LOG"
export SHIM_SLEEP=60
hook_input "$S4" "$SID4" >"$TMPROOT/in.dl"
t0=$SECONDS
KB_CAPTURE_HARD_SECS=2 timeout -k 5 40 bash "$CAPTURE" <"$TMPROOT/in.dl" >/dev/null 2>&1 &
DL=$!; STARTED_PIDS+=("$DL")
wait "$DL"; elapsed=$((SECONDS - t0))
unset SHIM_SLEEP
leftover="$(ps -s "$DL" -o pid= | tr -d ' ' | tr '\n' ' ')"
if [ "$elapsed" -le 15 ] && [ -z "$(echo "$leftover" | tr -d ' ')" ]; then
  ok "KB_CAPTURE_HARD_SECS bounds a stuck conversion (${elapsed}s) and leaves no process behind"
else
  bad "deadline not enforced: ${elapsed}s, leftover:$leftover"
fi
if [ "$(sha256sum "$(html_of "$SID4")" | cut -d' ' -f1)" = "$before_sum" ] && lock_free && no_scratch; then
  ok "deadline expiry keeps the previous capture, frees the lock and removes scratch"
else
  bad "state after a deadline expiry is wrong"
fi

# ---------------------------------------------------------------------------
# 6. Fingerprint shortcut: skips only when nothing changed.
S5="$TMPROOT/s5.jsonl"; SID5="a5000000-0000-0000-0000-000000000005"
mk_session "$S5" "$SID5" "five"
: >"$SHIM_LOG"
hook_fg "$S5" "$SID5"; hook_fg "$S5" "$SID5"
if [ "$(starts "$S5")" = "1" ]; then
  ok "an unchanged session is not converted twice"
else
  bad "unchanged session converted $(starts "$S5") times"
fi
# in-place title rewrite at identical length (omp rewrites the slot in place)
slot="$(printf '{"type":"title","v":1,"title":"%s"}' "five-renamed")"
size_before="$(stat -c %s "$S5")"
printf '%s%*s\n' "$slot" $((256 - ${#slot} - 1)) '' | dd of="$S5" conv=notrunc status=none
sleep 0.05
hook_fg "$S5" "$SID5"
if [ "$(stat -c %s "$S5")" = "$size_before" ] && [ "$(starts "$S5")" = "2" ] \
  && grep -q 'five-renamed' "$(html_of "$SID5")"; then
  ok "an in-place title rewrite (same size) is recaptured"
else
  bad "in-place retitle missed (starts=$(starts "$S5"))"
fi
# subagent sidecar appears next to the session
mkdir -p "${S5%.jsonl}"
cp "$FIX/omp-subagent.jsonl" "${S5%.jsonl}/Explorer.jsonl"
n_before="$(starts "$S5")"
hook_fg "$S5" "$SID5"
if [ "$(starts "$S5")" -gt "$n_before" ]; then
  ok "a new subagent sidecar triggers a recapture"
else
  bad "sidecar add did not recapture"
fi
n_before="$(starts "$S5")"
hook_fg "$S5" "$SID5"
[ "$(starts "$S5")" = "$n_before" ] && ok "...and the following unchanged run is skipped again" || bad "unchanged run after sidecar recaptured"
# sidecar content change with the parent untouched
printf '{"type":"message","id":"sx9","parentId":"s3","timestamp":"2026-08-24T11:06:00.000Z","message":{"role":"user","content":[{"type":"text","text":"more"}]}}\n' >>"${S5%.jsonl}/Explorer.jsonl"
hook_fg "$S5" "$SID5"
[ "$(starts "$S5")" -gt "$n_before" ] && ok "a sidecar-only change recaptures" || bad "sidecar-only change missed"
# the capture file vanished: never skip
rm -f "$(html_of "$SID5")"
n_before="$(starts "$S5")"
hook_fg "$S5" "$SID5"
if [ "$(starts "$S5")" -gt "$n_before" ] && [ -n "$(html_of "$SID5")" ]; then
  ok "a deleted capture is recreated even though the input is unchanged"
else
  bad "deleted capture was not recreated"
fi
# failed landing is NOT recorded as captured
append_marker "$S5" "AFTER-FAIL"
: >"$KB_FAIL_FLAG"
hook_fg "$S5" "$SID5"
rm -f "$KB_FAIL_FLAG"
n_before="$(starts "$S5")"
hook_fg "$S5" "$SID5"
if [ "$(starts "$S5")" -gt "$n_before" ] && grep -q AFTER-FAIL "$(html_of "$SID5")"; then
  ok "a failed (spooled) landing is not recorded as captured - the retry converts and lands"
else
  bad "a failed landing was treated as done"
fi

# ---------------------------------------------------------------------------
# 6b. SIGKILL of the capture itself (an external kill, the OOM killer, the
#     caller's group-kill backstop): no trap runs, and timeout(1) regroups its
#     child, so a group kill misses jq. The lock must still die with the owner,
#     the watchdog must reap the survivors + remove the scratch, and a request
#     that arrives meanwhile must NOT be lost.
kill_case() { # <label> <owner|group>
  local label="$1" how="$2" S sid K members shim_pids q left
  S="$TMPROOT/k-$label.jsonl"; sid="$(printf 'b%s0000-0000-0000-0000-000000000009' "$label" | cut -c1-36)"
  mk_session "$S" "$sid" "kill-$label"
  : >"$SHIM_LOG"
  export SHIM_SLEEP=60
  hook_bg "$S" "$sid"; K=$LAST_PID
  if ! wait_for 10 log_has_start "$S"; then bad "[$label] the long conversion never started"; unset SHIM_SLEEP; return; fi
  sleep 0.3
  members="$(ps -s "$K" -o pid= | tr -d ' ' | grep -vx "$K" | tr '\n' ' ')"
  shim_pids="$(awk -v f="$S" '$1=="start" && $3==f {print $2}' "$SHIM_LOG")"
  STARTED_PIDS+=($members $shim_pids)
  if [ "$how" = group ]; then kill -KILL -- "-$K" 2>/dev/null; else kill -KILL "$K" 2>/dev/null; fi
  wait "$K" 2>/dev/null
  unset SHIM_SLEEP
  # (1) the lock is NOT free while an orphan may still run: the watchdog holds
  #     it until every survivor is dead, then releases it
  if lock_free; then bad "[$label] SIGKILL: the lock was free at once, while the orphaned conversion could still run"; else ok "[$label] SIGKILL: the lock stays held by the watchdog while the orphans are alive"; fi
  if wait_for 8 lock_free; then ok "[$label] SIGKILL: the lock is released once the orphans are reaped"; else bad "[$label] SIGKILL: the lock was never released"; fi
  # (2) a request arriving in that window is served, not dropped
  append_marker "$S" "KILL-WINDOW-$label"
  hook_fg "$S" "$sid"
  if grep -q "KILL-WINDOW-$label" "$(html_of "$sid")" 2>/dev/null; then
    ok "[$label] SIGKILL: the next request publishes the newest state (not lost)"
  else
    bad "[$label] SIGKILL: the request after the kill was lost"
  fi
  # (3) the watchdog reaps every survivor and removes the scratch
  for _ in $(seq 1 100); do
    left=""
    for q in $members $shim_pids; do kill -0 "$q" 2>/dev/null && left="$left $q"; done
    [ -z "$left" ] && no_scratch && break
    sleep 0.1
  done
  if [ -z "$left" ]; then ok "[$label] SIGKILL: no orphaned jq/timeout/sleep survives"; else bad "[$label] SIGKILL: orphans survived:$left"; fi
  if no_scratch; then ok "[$label] SIGKILL: scratch removed"; else bad "[$label] SIGKILL: scratch leaked: $(ls "$TMPDIR")"; fi
}
kill_case owner owner
kill_case group group

# 6b2. The stale-publish race: after an owner SIGKILL an orphaned `kb` (here:
#      one that ignores TERM for a while, as a kb mid-write would) must not be
#      able to publish AFTER a fresher conversion. The watchdog holds the lock
#      until the orphan is dead, so a new request only starts once the orphan
#      has finished or been killed - and its (newer) publication is the last.
S7="$TMPROOT/s7.jsonl"; SID7="a7000000-0000-0000-0000-000000000007"
mk_session "$S7" "$SID7" "stale"
append_marker "$S7" "MARK0"
: >"$KB_LOG"
KB_ORPHAN_STALL=1.5 hook_bg "$S7" "$SID7"; K7=$LAST_PID
if wait_for 10 grep -q kbstart "$KB_LOG"; then
  sleep 0.2
  members="$(ps -s "$K7" -o pid= | tr -d ' ' | grep -vx "$K7" | tr '\n' ' ')"
  STARTED_PIDS+=($members)
  kill -KILL "$K7" 2>/dev/null; wait "$K7" 2>/dev/null
  append_marker "$S7" "MARK9"
  hook_fg "$S7" "$SID7"
  sleep 3 # long enough for any orphan to wake up and publish
  h="$(html_of "$SID7")"
  # (MARK9 is only in the newer transcript; the stale one ends at MARK0)
  if [ -n "$h" ] && grep -q MARK9 "$h"; then
    ok "an orphaned conversion cannot publish after a fresher one (final capture holds the newest state)"
  else
    bad "stale orphan overwrote the fresh capture (html: ${h:-none})"
  fi
else
  bad "the orphan kb never started"
fi

# 6b2b. The orphan scan is ONE process and never delays the TERM. The old
#       watchdog forked tr + grep for every /proc/<pid>/environ BEFORE it sent
#       any signal, so its cleanup time (and the time the per-session lock
#       stayed held, and the time orphans kept burning CPU) grew with the
#       number of processes on the host. Here the scan is made slow (GREP_SLOW):
#       the owner's own session must be TERMed long before the scan returns,
#       and the whole scan must be a single grep invocation.
S8="$TMPROOT/s8.jsonl"; SID8="a8000000-0000-0000-0000-000000000008"
mk_session "$S8" "$SID8" "scan"
: >"$SHIM_LOG"; : >"$GREP_LOG"
export SHIM_SLEEP=60
hook_bg "$S8" "$SID8"; K8=$LAST_PID
if wait_for 10 log_has_start "$S8"; then
  sleep 0.3
  jqpid="$(awk -v f="$S8" '$1=="start" && $3==f {print $2}' "$SHIM_LOG" | head -1)"
  STARTED_PIDS+=($(ps -s "$K8" -o pid= | tr -d ' ' | grep -vx "$K8") $jqpid)
  unset SHIM_SLEEP
  export GREP_SLOW=3
  kill -KILL "$K8" 2>/dev/null; wait "$K8" 2>/dev/null
  t0=$(date +%s.%N); dead=""
  for _ in $(seq 1 60); do
    kill -0 "$jqpid" 2>/dev/null || { dead=1; break; }
    sleep 0.05
  done
  t1=$(date +%s.%N)
  if [ -n "$dead" ] && awk -v a="$t0" -v b="$t1" 'BEGIN{exit !((b-a) < 2.0)}'; then
    ok "orphans are TERMed before the (slow) environ scan finishes"
  else
    bad "orphan still alive $(awk -v a="$t0" -v b="$t1" 'BEGIN{printf "%.1f", b-a}')s after the owner SIGKILL while the scan was slow"
  fi
  wait_for 12 lock_free
  unset GREP_SLOW
  n_scans="$(wc -l <"$GREP_LOG" | tr -d ' ')"
  if [ "$n_scans" -le 2 ]; then ok "the orphan scan forks O(1) processes ($n_scans), not one per /proc entry"; else bad "the orphan scan forked $n_scans greps (one per process)"; fi
else
  unset SHIM_SLEEP
  bad "[scan] the long conversion never started"
fi

# 6b3. A jq data error on a malformed record must not lose the session.
mal_session() { # <path> <sid> <bad-toolcall-json-fragment>
  local path="$1" sid="$2" bad="$3" last
  mk_session "$path" "$sid" "mal"
  last="$("$REAL_JQ" -r 'select(.id != null) | .id' "$path" | tail -1)"
  printf '{"type":"message","id":"w1","parentId":"%s","timestamp":"2026-08-24T10:08:00.000Z","message":{"role":"assistant","content":[{"type":"toolCall","id":"c1","name":"write","arguments":{"path":"/tmp/good-path.txt","content":"x"}}]}}\n' "$last" >>"$path"
  printf '{"type":"message","id":"w2","parentId":"w1","timestamp":"2026-08-24T10:08:01.000Z","message":{"role":"assistant","content":[{"type":"toolCall","id":"c2",%s}]}}\n' "$bad" >>"$path"
  printf '{"type":"message","id":"w3","parentId":"w2","timestamp":"2026-08-24T10:08:02.000Z","message":{"role":"user","content":[{"type":"text","text":"AFTER-BAD-RECORD"}]}}\n' >>"$path"
}
n=0
for bad in '"name":"write","arguments":"oops"' '"name":"write","arguments":[1]' '"name":7,"arguments":{}' '"name":"write","arguments":{"path":5}'; do
  n=$((n + 1))
  SM="$TMPROOT/m$n.jsonl"; SIDM="a8000000-0000-0000-0000-00000000008$n"
  mal_session "$SM" "$SIDM" "$bad"
  hook_fg "$SM" "$SIDM"
  h="$(html_of "$SIDM")"
  if [ -n "$h" ] && grep -q AFTER-BAD-RECORD "$h" && grep -q 'good-path.txt' "$h"; then
    ok "malformed record #$n ($bad): the capture still lands, complete, with the edited-set snapshot"
  else
    bad "malformed record #$n ($bad) lost or truncated the capture (html: ${h:-none})"
  fi
done
# Even a data error the translator does NOT guard against lands the partial
# output (jq -s streams): only a deadline kill / TERM drops the pass.
SM="$TMPROOT/m5.jsonl"; SIDM="a8000000-0000-0000-0000-000000000085"
mk_session "$SM" "$SIDM" "partial"
append_marker "$SM" "PARTIAL-MARK"
SHIM_TRANSLATE_RC=5 hook_fg "$SM" "$SIDM"
h="$(html_of "$SIDM")"
if [ -n "$h" ] && grep -q PARTIAL-MARK "$h"; then
  ok "a translator data-error exit still lands what was translated"
else
  bad "a translator data-error exit dropped the whole session (html: ${h:-none})"
fi

# ---------------------------------------------------------------------------
# 6c. One poisoned subagent sidecar must not take the whole capture down: the
#     main transcript and the healthy sidecars still land.
S6="$TMPROOT/s6.jsonl"; SID6="a6000000-0000-0000-0000-000000000006"
mk_session "$S6" "$SID6" "six"
mkdir -p "${S6%.jsonl}"
cp "$FIX/omp-subagent.jsonl" "${S6%.jsonl}/Alpha.jsonl"
n=0
for poison in '{"type":"message","id":"p1","parentId":null,"message":"str"}' '[1,2]' '"justastring"' \
  '{"type":"message","id":"p1","parentId":null,"message":{"role":"assistant","content":[1,"a"]}}' \
  '{"type":"compaction","id":"p1","parentId":null,"summary":5}'; do
  n=$((n + 1))
  printf '%s\n' "$poison" >"${S6%.jsonl}/Poison.jsonl"
  rm -f "$(html_of "$SID6")"; : >"$TMPROOT/sidecars.txt"
  append_marker "$S6" "POISON-$n"
  SIDECAR_DUMP="$TMPROOT/sidecars.txt" hook_fg "$S6" "$SID6"
  if grep -q "POISON-$n" "$(html_of "$SID6")" 2>/dev/null && grep -q 'agent-Alpha.jsonl' "$TMPROOT/sidecars.txt"; then
    ok "poison sidecar #$n cannot break the capture; the main transcript and the healthy sidecar still land"
  else
    bad "poison sidecar #$n broke the capture (html: $(html_of "$SID6"), sidecars: $(tr '\n' ' ' <"$TMPROOT/sidecars.txt"))"
  fi
done

# ---------------------------------------------------------------------------
# 6d. The sidecar translation cache of an ordinary (unsegmented) capture: a
#     finished subagent is translated once. The kb stand-in keeps the staged
#     sidecars, so what a capture was handed can be compared byte for byte.
SCREC="$TMPROOT/screc"
mkdir -p "$TMPROOT/screcbin"
cat >"$TMPROOT/screcbin/kb" <<'KB'
#!/usr/bin/env bash
if [ "${1:-}" = "sessions" ] && [ "${2:-}" = "capture" ]; then
  prev=""
  for a in "$@"; do
    if [ "$prev" = "--transcript" ]; then
      rm -rf "$SCREC"; mkdir -p "$SCREC"
      cp "$(dirname "$a")"/*/subagents/*.jsonl "$SCREC/" 2>/dev/null
    fi
    prev="$a"
  done
fi
exec bash "$FAKE_CAPTURE_KB" "$@"
KB
chmod +x "$TMPROOT/screcbin/kb"
export SCREC
OLD_PATH="$PATH"
export PATH="$TMPROOT/screcbin:$PATH"

lock_base() { ( . "$HOOKS_DIR/kb-hook-lib.sh"; printf '%s/%s' "$KB_CAPTURE_LOCKS" "$(hook_capture_key "$1")" ); }
# <session> <sid>: a new session with two finished subagents
sc_session() {
  mk_session "$1" "$2" "cache"
  mkdir -p "${1%.jsonl}"
  cp "$FIX/omp-subagent.jsonl" "${1%.jsonl}/Alpha.jsonl"
  sed 's/investigate the widget module/check the other module/' "$FIX/omp-subagent.jsonl" >"${1%.jsonl}/Web UI.jsonl"
}
sub_msg() { # <sidecar> <id> <text>
  printf '{"type":"message","id":"%s","parentId":"s4","timestamp":"2026-08-24T11:06:00.000Z","message":{"role":"user","content":[{"type":"text","text":"%s"}]}}\n' "$2" "$3" >>"$1"
}
# <session>: what kb was handed equals a direct translation of every sidecar
sc_exact() {
  local d="${1%.jsonl}"
  cmp -s "$SCREC/agent-Alpha.jsonl" <(sc_direct "$d/Alpha.jsonl") \
    && cmp -s "$SCREC/agent-Web-UI.jsonl" <(sc_direct "$d/Web UI.jsonl")
}
sc_direct() {
  "$REAL_JQ" -R -c 'fromjson? // empty' "$1" | "$REAL_JQ" -c -s --arg file "$1" "$SC_PROG"
}
SC_PROG="$(eval "$(sed -n "/^TRANSLATE='/,/^'\$/p" "$CAPTURE")"; printf '%s' "$TRANSLATE")"

SC="$TMPROOT/sc.jsonl"; SIDC="ac000000-0000-0000-0000-000000000001"
SCA="${SC%.jsonl}/Alpha.jsonl"; SCW="${SC%.jsonl}/Web UI.jsonl"
sc_session "$SC" "$SIDC"
SCBASE="$(lock_base "$SC")"
: >"$SHIM_LOG"
hook_fg "$SC" "$SIDC"
if [ "$(starts "$SCA") $(starts "$SCW")" = "1 1" ] && sc_exact "$SC" \
  && [ "$(ls "$SCBASE.sc" | wc -l)" = 2 ] && [ "$(stat -c %a "$SCBASE.sc")" = 700 ]; then
  ok "the first capture translates each subagent once and keeps the result in a private cache"
else
  bad "first capture: starts=$(starts "$SCA")/$(starts "$SCW") cache=$(ls -la "$SCBASE.sc" 2>&1 | tr '\n' ' ')"
fi
append_marker "$SC" "SC-TURN-2"
hook_fg "$SC" "$SIDC"
if [ "$(starts "$SC")" = 2 ] && [ "$(starts "$SCA") $(starts "$SCW")" = "1 1" ] && sc_exact "$SC" \
  && grep -q SC-TURN-2 "$(html_of "$SIDC")"; then
  ok "the next turn translates no finished subagent again, and kb gets the same bytes as from a direct translation"
else
  bad "second capture: parent=$(starts "$SC") subagents=$(starts "$SCA")/$(starts "$SCW")"
fi
hook_fg "$SC" "$SIDC"
if [ "$(grep -c '^start' "$SHIM_LOG")" = 4 ]; then
  ok "a stop with no change translates nothing at all"
else
  bad "an unchanged stop translated something ($(grep -c '^start' "$SHIM_LOG") runs, want 4)"
fi
sub_msg "$SCA" sx1 "ALPHA-GREW"
hook_fg "$SC" "$SIDC"
if [ "$(starts "$SCA") $(starts "$SCW")" = "2 1" ] && sc_exact "$SC" \
  && grep -q ALPHA-GREW "$SCREC/agent-Alpha.jsonl" && [ "$(ls "$SCBASE.sc" | wc -l)" = 2 ]; then
  ok "a subagent file that grew is translated again, alone, and replaces its old entry"
else
  bad "grown sidecar: starts=$(starts "$SCA")/$(starts "$SCW") cache=$(ls "$SCBASE.sc" | tr '\n' ' ')"
fi

# The job id is written into the first translated line, so it is part of the key.
append_marker "$SC" "SC-JOB"
KB_JOB_ULID=01JOBAAA hook_fg "$SC" "$SIDC"
if [ "$(starts "$SCA") $(starts "$SCW")" = "3 2" ] && grep -q '"job_ulid":"01JOBAAA"' "$SCREC/agent-Alpha.jsonl"; then
  ok "a different job id does not get the cached translation of another one"
else
  bad "job id: starts=$(starts "$SCA")/$(starts "$SCW")"
fi

# A new translator version drops every old entry.
mkdir -p "$TMPROOT/newver"
cp "$HOOKS_DIR/kb-hook-lib.sh" "$TMPROOT/newver/"
sed 's#^CAP_VERSION="\(.*\)"$#CAP_VERSION="\1-next"#' "$CAPTURE" >"$TMPROOT/newver/kb-capture-omp.sh"
append_marker "$SC" "SC-WARM"
hook_fg "$SC" "$SIDC" # back to no job id
a_before="$(starts "$SCA")"; w_before="$(starts "$SCW")"; ls "$SCBASE.sc" >"$TMPROOT/sc.before"
hook_input "$SC" "$SIDC" | bash "$TMPROOT/newver/kb-capture-omp.sh" >/dev/null 2>&1
if [ "$(starts "$SCA") $(starts "$SCW")" = "$((a_before + 1)) $((w_before + 1))" ] \
  && [ "$(ls "$SCBASE.sc" | wc -l)" = 2 ] && ! ls "$SCBASE.sc" | grep -qxFf "$TMPROOT/sc.before"; then
  ok "a new translator version translates every subagent again and drops the old entries"
else
  bad "version change: $a_before/$w_before -> $(starts "$SCA")/$(starts "$SCW"), cache=$(ls "$SCBASE.sc" | tr '\n' ' ')"
fi

# Two captures at once: the cache holds whole translations only.
SC2="$TMPROOT/sc2.jsonl"; SIDC2="ac000000-0000-0000-0000-000000000002"
sc_session "$SC2" "$SIDC2"
SC2BASE="$(lock_base "$SC2")"
: >"$SHIM_LOG"
export SHIM_SLEEP=0.3
hook_bg "$SC2" "$SIDC2"; C1=$LAST_PID
if wait_for 10 log_has_start "$SC2"; then
  append_marker "$SC2" "SC2-MID"
  hook_bg "$SC2" "$SIDC2"; C2=$LAST_PID
  bash "$CAPTURE" "$SC2" >/dev/null 2>&1 &
  C3=$!; STARTED_PIDS+=("$C3")
  wait "$C1" "$C2" "$C3"
else
  bad "the cached capture never started"
fi
unset SHIM_SLEEP
if [ "$(max_concurrency)" = 1 ] && sc_exact "$SC2" \
  && [ "$(starts "${SC2%.jsonl}/Alpha.jsonl") $(starts "${SC2%.jsonl}/Web UI.jsonl")" = "1 1" ] \
  && cmp -s <(cat "$SC2BASE.sc"/Alpha.*.jsonl) <(sc_direct "${SC2%.jsonl}/Alpha.jsonl") \
  && [ "$(ls "$SC2BASE.sc" | wc -l)" = 2 ] && grep -q SC2-MID "$(html_of "$SIDC2")"; then
  ok "overlapping captures share one whole cache entry per subagent, with no temp file left"
else
  bad "overlapping captures: conc=$(max_concurrency) starts=$(starts "${SC2%.jsonl}/Alpha.jsonl") cache=$(ls "$SC2BASE.sc" 2>&1 | tr '\n' ' ')"
fi

# A failure that says nothing about the file (exit 2: a full disk) must not
# hide the subagent for good; a data error (exit 5) is remembered.
SC3="$TMPROOT/sc3.jsonl"; SIDC3="ac000000-0000-0000-0000-000000000003"
sc_session "$SC3" "$SIDC3"
SHIM_TRANSLATE_RC=2 hook_fg "$SC3" "$SIDC3"
append_marker "$SC3" "SC3-NEXT"
hook_fg "$SC3" "$SIDC3"
if sc_exact "$SC3"; then
  ok "a passing failure is not remembered: the next capture has the subagent"
else
  bad "a passing failure hid the subagent: $(ls "$SCREC" "$(lock_base "$SC3").sc" 2>&1 | tr '\n' ' ')"
fi
printf '%s\n' '{"type":"message","id":"p1","parentId":null,"message":"str"}' >"${SC3%.jsonl}/Poison.jsonl"
hook_fg "$SC3" "$SIDC3"
append_marker "$SC3" "SC3-AGAIN"
: >"$SHIM_LOG"
hook_fg "$SC3" "$SIDC3"
if [ "$(starts "$SC3")" = 1 ] && [ "$(starts "${SC3%.jsonl}/Poison.jsonl")" = 0 ] && sc_exact "$SC3"; then
  ok "a subagent that cannot be translated is not tried again while its file is unchanged"
else
  bad "untranslatable subagent: parent=$(starts "$SC3") tries=$(starts "${SC3%.jsonl}/Poison.jsonl")"
fi

# No usable cache: exactly the former behaviour, nothing is lost.
SC4="$TMPROOT/sc4.jsonl"; SIDC4="ac000000-0000-0000-0000-000000000004"
sc_session "$SC4" "$SIDC4"
SC4BASE="$(lock_base "$SC4")"
: >"$SC4BASE.sc" # a file where the cache directory belongs
hook_fg "$SC4" "$SIDC4"
if sc_exact "$SC4" && [ -n "$(html_of "$SIDC4")" ]; then
  ok "a cache that cannot be opened loses no subagent"
else
  bad "unusable cache: kb got $(ls "$SCREC" 2>&1 | tr '\n' ' ')"
fi
rm -f "$SC4BASE.sc"
mkdir -p "$TMPROOT/nolock"
cp "$CAPTURE" "$TMPROOT/nolock/"
{ cat "$HOOKS_DIR/kb-hook-lib.sh"; printf '\nhook_capture_lock_dir() { return 1; }\n'; } >"$TMPROOT/nolock/kb-hook-lib.sh"
: >"$SHIM_LOG"
for _ in 1 2; do hook_input "$SC4" "$SIDC4" | bash "$TMPROOT/nolock/kb-capture-omp.sh" >/dev/null 2>&1; done
if [ "$(starts "${SC4%.jsonl}/Alpha.jsonl")" = 2 ] && sc_exact "$SC4" && [ ! -e "$SC4BASE.sc" ]; then
  ok "without a lock dir every subagent is translated each time and no cache is written"
else
  bad "no lock dir: starts=$(starts "${SC4%.jsonl}/Alpha.jsonl") cache=$(ls -d "$SC4BASE.sc" 2>&1)"
fi

# Unused caches go after 14 days. Everything that must stay is as old as what
# must go, except the one that is just younger than the limit.
SC5="$TMPROOT/sc5.jsonl"; SIDC5="ac000000-0000-0000-0000-000000000005"
sc_session "$SC5" "$SIDC5"
hook_fg "$SC5" "$SIDC5"
SC5BASE="$(lock_base "$SC5")"
L="$KB_CAPTURE_LOCKS"
pk() { printf '%s/%024d' "$L" "$1"; } # <n>: the lock base of a made-up session
OUTSIDE="$TMPROOT/outside"
for d in "$(pk 1).sc" "$(pk 2).sc" "$(pk 3).sc" "$(pk 4).sc.gone.77" "$L/notakey.sc" "$(pk 6).parts" "$OUTSIDE"; do
  mkdir -p "$d"; echo x >"$d/Alpha.1.jsonl"
done
echo x >"$(pk 1).sc.tsv"
ln -s "$OUTSIDE" "$(pk 5).sc"
touch -d '15 days ago' "$(pk 1).sc" "$(pk 1).sc.tsv" "$(pk 3).sc" "$(pk 4).sc.gone.77" "$L/notakey.sc" "$(pk 6).parts" "$OUTSIDE" "$SC5BASE.sc"
touch -h -d '15 days ago' "$(pk 5).sc"
touch -d '13 days ago' "$(pk 2).sc"
exec 7>"$(pk 3).lock"; flock -n 7 # session 3 is being captured right now
append_marker "$SC5" "SC5-NOTHING-NEW"
: >"$SHIM_LOG"
hook_fg "$SC5" "$SIDC5"
if [ "$(starts "$SC5")" = 1 ] && [ "$(starts "${SC5%.jsonl}/Alpha.jsonl")" = 0 ] \
  && [ -d "$(pk 1).sc" ] && [ -n "$(find "$SC5BASE.sc" -maxdepth 0 -mmin -60)" ]; then
  ok "a capture that finds everything cached marks its cache as used and does not search for old ones"
else
  bad "cached pass: starts=$(starts "${SC5%.jsonl}/Alpha.jsonl") old cache: $(ls -d "$(pk 1).sc" 2>&1)"
fi
touch -d '15 days ago' "$SC5BASE.sc"
sub_msg "${SC5%.jsonl}/Alpha.jsonl" sx1 "SC5-GREW"
hook_fg "$SC5" "$SIDC5"
exec 7>&-
if [ ! -e "$(pk 1).sc" ] && [ ! -e "$(pk 4).sc.gone.77" ] && [ -z "$(ls -d "$L"/*.gone.* 2>/dev/null)" ]; then
  ok "a cache unused for more than 14 days is removed, and so is one a killed run had set aside"
else
  bad "old caches survived: $(ls -d "$L"/*.sc* | tr '\n' ' ')"
fi
if [ -f "$(pk 2).sc/Alpha.1.jsonl" ] && [ -f "$(pk 3).sc/Alpha.1.jsonl" ] && sc_exact "$SC5" \
  && [ "$(ls "$SC5BASE.sc" | wc -l)" = 2 ] && [ "$(starts "${SC5%.jsonl}/Web UI.jsonl")" = 0 ]; then
  ok "a fresh cache, one whose session is being captured, and the running session's own stay"
else
  bad "a cache in use was removed: $(ls -d "$L"/*.sc | tr '\n' ' ')"
fi
if [ -f "$OUTSIDE/Alpha.1.jsonl" ] && [ -L "$(pk 5).sc" ] && [ -f "$L/notakey.sc/Alpha.1.jsonl" ] \
  && [ -f "$(pk 6).parts/Alpha.1.jsonl" ] && [ -f "$(pk 1).sc.tsv" ]; then
  ok "nothing else is touched: no link target outside, no other name, no other state of the lock dir"
else
  bad "the pruning removed something that is not a cache"
fi
export PATH="$OLD_PATH"

# ---------------------------------------------------------------------------
# 7. Translator: the linear leaf-chain walk is byte-identical to the former
#    quadratic reduce and does not blow up with chain length.
eval "$(sed -n "/^TRANSLATE='/,/^'\$/p" "$CAPTURE")"
NEWJQ="$TMPROOT/new.jq"; OLDJQ="$TMPROOT/old.jq"
printf '%s\n' "$TRANSLATE" >"$NEWJQ"
awk '
  /# Linear walk \(v0\.45 OC\)/ { skip = 1;
    print "  (reduce range(($n - 1); -1; -1) as $i (";
    print "     {cur: ($es[$n - 1].id // null), keep: []};";
    print "     if .cur != null and ($es[$i].id // null) == .cur";
    print "     then {cur: ($es[$i].parentId // null), keep: ([$es[$i]] + .keep)}";
    print "     else . end)).keep as $chain |" }
  skip && /as \$chain \|/ { skip = 0; next }
  !skip { print }' "$NEWJQ" >"$OLDJQ"
translate_with() { # <prog> <file>
  "$REAL_JQ" -R -c 'fromjson? // empty' "$2" | "$REAL_JQ" -c -s --arg file "$2" -f "$1"
}
same=1
for f in "$FIX"/omp-*.jsonl; do
  a="$(translate_with "$OLDJQ" "$f" | sha256sum)"
  b="$(translate_with "$NEWJQ" "$f" | sha256sum)"
  [ "$a" = "$b" ] || { same=0; echo "  differs: $f"; }
done
if command -v python3 >/dev/null 2>&1; then
  python3 "$FIX/gen-omp-chain.py" 3000 "$TMPROOT/chain3k.jsonl" >/dev/null 2>&1
  a="$(translate_with "$OLDJQ" "$TMPROOT/chain3k.jsonl" | sha256sum)"
  b="$(translate_with "$NEWJQ" "$TMPROOT/chain3k.jsonl" | sha256sum)"
  [ "$a" = "$b" ] || { same=0; echo "  differs: synthetic 3000-record chain"; }
fi
if [ "$same" = 1 ] && [ -n "$(translate_with "$NEWJQ" "$FIX/omp-session-ok4.jsonl")" ]; then
  ok "translator output is byte-identical to the former reduce (fixtures, edge cases, linked 3k chain)"
else
  bad "translator output changed"
fi
if command -v python3 >/dev/null 2>&1; then
  python3 "$FIX/gen-omp-chain.py" 14000 "$TMPROOT/chain14k.jsonl" >/dev/null 2>&1
  "$REAL_JQ" -R -c 'fromjson? // empty' "$TMPROOT/chain14k.jsonl" >"$TMPROOT/chain14k.clean"
  t0=$(date +%s%N)
  timeout -k 5 120 "$REAL_JQ" -c -s --arg file x -f "$NEWJQ" "$TMPROOT/chain14k.clean" >"$TMPROOT/n.out"
  t_new=$((($(date +%s%N) - t0) / 1000000))
  t0=$(date +%s%N)
  timeout -k 5 240 "$REAL_JQ" -c -s --arg file x -f "$OLDJQ" "$TMPROOT/chain14k.clean" >"$TMPROOT/o.out"
  t_old=$((($(date +%s%N) - t0) / 1000000))
  echo "        14k-record chain: new ${t_new} ms, former reduce ${t_old} ms"
  if cmp -s "$TMPROOT/n.out" "$TMPROOT/o.out" && [ "$((t_new * 2))" -lt "$t_old" ]; then
    ok "the leaf-chain walk is linear: at least 2x faster than the former reduce on a 14k-record chain"
  else
    bad "no speed-up on a long chain (new ${t_new} ms vs old ${t_old} ms) or outputs differ"
  fi
fi

# ---------------------------------------------------------------------------
# Nothing of ours is left running.
left=""
for p in "${STARTED_PIDS[@]+"${STARTED_PIDS[@]}"}"; do
  kill -0 "$p" 2>/dev/null && left="$left $p"
  left="$left $(ps -s "$p" -o pid= 2>/dev/null | tr -d ' ' | tr '\n' ' ')"
done
if [ -z "$(echo "$left" | tr -d ' ')" ]; then
  ok "no process started by this test remains"
else
  bad "processes remain:$left"
fi

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
