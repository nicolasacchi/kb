#!/usr/bin/env bash
# test-capture-stop-handover.sh - an attended Stop (Claude Code sets
# CLAUDE_CODE_SESSION_ATTENDED=1) records a capture INTENT, hands the capture to
# the detached worker and returns at once; every other Stop stays synchronous.
# Pinned here: no turn is lost when stops come close together, when the worker
# is killed, when the machine goes down before it ran, or when the project was
# moved meanwhile; captures never overlap; the intent carries no
# transcript text; a failing capture still ends in the private spool, never raw
# in the corpus. Real processes, a fake `kb`.
#
# DETERMINISM: "returned at once" is causal (the capture has not ended when Stop
# returns), counts are exact, and everything asynchronous is polled.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-capture-stop-handover.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-handover-test.XXXXXX")"
cleanup() { pkill -f "$TMPROOT" 2>/dev/null; rm -rf "$TMPROOT"; }
trap cleanup EXIT
. "$SCRIPT_DIR/lib-sandbox.sh"
kb_test_sandbox "$TMPROOT" || exit 1

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }
check() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (want '$2', got '$3')"; fi; }
wait_for() { # <desc> <cmd...>: poll up to 20 s
  local desc="$1" i=0
  shift
  while [ "$i" -lt 100 ]; do
    if "$@"; then ok "$desc"; return 0; fi
    sleep 0.2
    i=$((i + 1))
  done
  bad "$desc (timed out)"
  return 1
}

SECRET="do-not-store-this-answer"

setup_rig() {
  rig="$TMPROOT/$1"
  mkdir -p "$rig/hooks" "$rig/bin" "$rig/sessions" "$rig/cache"
  cp "$HOOKS_DIR"/kb-capture.sh "$HOOKS_DIR"/kb-capture-claude-seg.sh "$HOOKS_DIR"/kb-hook-lib.sh \
    "$HOOKS_DIR"/kb-wake.sh "$HOOKS_DIR"/memory-protocol.txt "$rig/hooks/"
  printf '#!/usr/bin/env bash\ncat >/dev/null\n' >"$rig/hooks/kb-beat.sh"
  # Reads the transcript at ITS START (like the real engine), sleeps, publishes.
  cat >"$rig/bin/kb" <<'KB'
#!/usr/bin/env bash
[ "$1 ${2:-}" = "sessions capture" ] || exit 2
T=""; O=""
while [ $# -gt 0 ]; do
  case "$1" in --transcript) T="$2"; shift ;; --out) O="$2"; shift ;; --replay-spool) exit 0 ;; esac
  shift
done
snap="$(cat "$T")"
echo "$(basename "$T")" >>"$MOCK_KB_LOG"
echo "$(basename "$T"):${KB_CAPTURE_TERM-unset}" >>"$MOCK_KB_LOG.term"
echo "$(basename "$T"):${KB_CAPTURE_PARENT-unset}" >>"$MOCK_KB_LOG.parent"
echo "${KB_CAPTURE_DETACHED:-0}" >>"$MOCK_KB_LOG.detached"
[ -z "${MOCK_KB_SLEEP:-}" ] || sleep "$MOCK_KB_SLEEP"
[ "${MOCK_KB_RC:-0}" = 0 ] || exit "$MOCK_KB_RC"
p="$O/$(basename "$T").txt"
printf '%s' "$snap" >"$p.tmp.$$" && mv -f "$p.tmp.$$" "$p"
echo end >>"$MOCK_KB_LOG.end"
KB
  chmod +x "$rig/bin/kb" "$rig/hooks/kb-beat.sh"
  export MOCK_KB_LOG="$rig/kb.log"
  : >"$MOCK_KB_LOG"
  : >"$MOCK_KB_LOG.end"
  : >"$MOCK_KB_LOG.term"
  : >"$MOCK_KB_LOG.parent"
  : >"$MOCK_KB_LOG.detached"
  export KB_SESSIONS_DIR="$rig/sessions" KB_CAPTURE_SPOOL="$rig/spool" KB_CAPTURE_LOCKS="$rig/locks"
  export XDG_CACHE_HOME="$rig/cache" CLAUDE_CODE_SESSION_ATTENDED=1
  unset MOCK_KB_SLEEP MOCK_KB_RC KB_CAPTURE_STOP_DETACH KB_CAPTURE_SEGMENT_BYTES KB_CAPTURE_NO_FLOCK
  tr="$rig/a.jsonl"
  printf 'v1' >"$tr"
}
payload_for() { # <sid> <transcript>
  printf '{"session_id":"%s","transcript_path":"%s","cwd":"%s","last_assistant_message":"%s"}' "$1" "$2" "$rig" "$SECRET"
}
stop() { payload_for sess-a "$tr" | PATH="${RIG_PATH:-$rig/bin:$PATH}" bash "$rig/hooks/kb-capture.sh"; }
stop_other() { # another session of the same host
  printf 'other' >"$rig/b.jsonl"
  payload_for sess-b "$rig/b.jsonl" | PATH="$rig/bin:$PATH" bash "$rig/hooks/kb-capture.sh"
}
sweep() { PATH="$rig/bin:$PATH" bash "$rig/hooks/kb-capture.sh" --sweep </dev/null; }
calls() { wc -l <"$MOCK_KB_LOG" | tr -d ' '; }
calls_is() { [ "$(calls)" = "$1" ]; }
ended() { [ -s "$MOCK_KB_LOG.end" ]; }
pub_is() { [ "$(cat "$rig/sessions/a.jsonl.txt" 2>/dev/null)" = "$1" ]; }
intents() { find "$rig/locks" -name '*.intent*' 2>/dev/null | wc -l | tr -d ' '; }
intents_is() { [ "$(intents)" = "$1" ]; }
age_intents() { find "$rig/locks" -name '*.intent*' -exec touch -d "@$(($(date +%s) - 900))" {} +; }
spooled() { [ -f "$rig/spool/sess-a.jsonl" ]; }
state_failed() { grep -q '^state=failed' "$rig/cache/kb/capture-state-sess-a" 2>/dev/null; }
# Every worker of this rig has ended (the rig's path is on its command line).
workers_gone() { ! pgrep -f "$rig/hooks/kb-capture.sh" >/dev/null 2>&1; }

for mode in flock mkdir; do
  echo "== attended Stop ($mode lock) =="
  setup_rig "fast-$mode"
  [ "$mode" = mkdir ] && export KB_CAPTURE_NO_FLOCK=1
  export MOCK_KB_SLEEP=6
  out="$(stop 2>&1)"
  if ended; then bad "Stop waited for the capture"; else ok "Stop returned while the capture was still running"; fi
  check "Stop printed nothing" "" "$out"
  wait_for "the worker started" calls_is 1
  wait_for "kb is told that nobody waits for it" grep -qx 1 "$MOCK_KB_LOG.detached"

  echo "-- stops while a capture runs: one more capture covers them all, the newest wins --"
  unset MOCK_KB_SLEEP
  printf 'v2' >"$tr"; stop
  printf 'v3' >"$tr"; stop
  printf 'v4' >"$tr"; stop
  ended && bad "the rig was starved: the first capture ended before the later stops"
  wait_for "the newest turn landed" pub_is v4
  wait_for "no intent is left" intents_is 0
  sleep 1
  check "two captures for four stops" "2" "$(calls)"
  pub_is v4 && ok "and it stays the newest" || bad "an older capture landed last"
done

echo "== every other Stop stays synchronous =="
for how in unattended unset off no-setsid; do
  setup_rig "sync-$how"
  RIG_PATH=""
  case "$how" in
    unattended) export CLAUDE_CODE_SESSION_ATTENDED=0 ;;
    unset) unset CLAUDE_CODE_SESSION_ATTENDED ;;
    off) export KB_CAPTURE_STOP_DETACH=0 ;;
    no-setsid)
      mkdir "$rig/usrbin"
      find /usr/bin/ /bin/ -maxdepth 1 ! -type d ! -name setsid -exec ln -sf -t "$rig/usrbin" {} + 2>/dev/null
      RIG_PATH="$rig/bin:$rig/usrbin"
      ;;
  esac
  export MOCK_KB_SLEEP=1
  stop
  pub_is v1 && ok "$how: the capture had landed when Stop returned" || bad "$how: Stop returned before the capture landed"
  check "$how: no intent" "0" "$(intents)"
  check "$how: kb is told that someone waits" "0" "$(cat "$MOCK_KB_LOG.detached")"
  RIG_PATH=""
done
setup_rig forced
unset CLAUDE_CODE_SESSION_ATTENDED
export KB_CAPTURE_STOP_DETACH=1 MOCK_KB_SLEEP=4
stop
ended && bad "KB_CAPTURE_STOP_DETACH=1 did not hand over" || ok "KB_CAPTURE_STOP_DETACH=1 hands over without the variable"
setup_rig nolocks
: >"$rig/file"
export KB_CAPTURE_LOCKS="$rig/file/locks"
stop
pub_is v1 && ok "an intent that cannot be written keeps Stop synchronous" || bad "no intent and no capture"

echo "== the worker is killed mid-capture: the turn lands from another session's Stop =="
setup_rig killed
export MOCK_KB_SLEEP=30
stop
wait_for "the worker started" calls_is 1
pkill -9 -f "$rig" 2>/dev/null
unset MOCK_KB_SLEEP
wait_for "its intent survived it" intents_is 1
f="$(find "$rig/locks" -name '*.intent*')"
grep -q "$SECRET" "$f" && bad "the intent holds message text" || ok "the intent holds no message text"
check "the intent is private" "600" "$(stat -c %a "$f")"
stop_other
wait_for "the other session landed" test -f "$rig/sessions/b.jsonl.txt"
sleep 1
check "a fresh intent is left to its own worker" "1" "$(intents)"
age_intents
stop_other
wait_for "the lost turn landed" pub_is v1
wait_for "and its intent is gone" intents_is 0

echo "== the machine went down before the worker ran: --sweep and session start =="
for via in sweep wake; do
  setup_rig "down-$via"
  (. "$rig/hooks/kb-hook-lib.sh"; hook_intent_put "$tr" sess-a "$rig")
  check "$via: an intent is waiting" "1" "$(intents)"
  age_intents
  if [ "$via" = sweep ]; then
    sweep
  else
    printf '{"session_id":"sess-c","cwd":"%s"}' "$rig" | PATH="$rig/bin:$PATH" bash "$rig/hooks/kb-wake.sh" >/dev/null 2>&1
  fi
  wait_for "$via: the turn landed" pub_is v1
  wait_for "$via: the intent is gone" intents_is 0
done
setup_rig other-corpus
# The next session on this host may use another sessions corpus.
(. "$rig/hooks/kb-hook-lib.sh"; hook_intent_put "$tr" sess-a "$rig")
age_intents
mkdir -p "$rig/sessions-b"
KB_SESSIONS_DIR="$rig/sessions-b" sweep
wait_for "a left-behind turn lands in the corpus of its own session" pub_is v1
wait_for "its intent is gone" intents_is 0
check "and not in the corpus of the session that swept" "0" "$(find "$rig/sessions-b" -type f | wc -l | tr -d ' ')"
setup_rig gone
(. "$rig/hooks/kb-hook-lib.sh"; hook_intent_put "$tr" sess-a "$rig")
age_intents
rm -f "$tr"
sweep
check "an intent whose transcript is gone is dropped" "0" "$(intents)"
check "without a capture" "0" "$(calls)"

echo "== an intent whose transcript path now leads to another file =="
# The project directory was moved and a link left in its place: the path still
# works, but the key of the lock and of the intent is made from the real one.
move_project() { mv "$rig/proj" "$rig/proj-new" && ln -s proj-new "$rig/proj"; }
put_intent() { (. "$rig/hooks/kb-hook-lib.sh"; hook_intent_put "$1" "$2" "$rig"); }
in_project() {
  mkdir "$rig/proj"
  mv "$tr" "$rig/proj/a.jsonl"
  tr="$rig/proj/a.jsonl"
}
setup_rig moved
in_project
put_intent "$tr" sess-a
age_intents
move_project
printf 'other' >"$rig/b.jsonl"
put_intent "$rig/b.jsonl" sess-b
find "$rig/locks" -name '*.intent' -newermt '-1 minute' -exec touch -d "@$(($(date +%s) - 600))" {} +
sweep
wait_for "its turn lands" pub_is v1
wait_for "and it does not hold back the next one" test -f "$rig/sessions/b.jsonl.txt"
wait_for "no intent is left" intents_is 0
wait_for "the workers end" workers_gone
setup_rig moved-again
in_project
put_intent "$tr" sess-a
move_project
put_intent "$tr" sess-a
age_intents
check "a turn after the move left an intent of its own" "2" "$(intents)"
sweep
wait_for "the turn lands" pub_is v1
wait_for "no intent is left" intents_is 0
wait_for "the worker ends" workers_gone
check "one capture for both" "1" "$(calls)"

echo "== a capture whose hook was killed keeps the lock =="
# Only the hook's main shell is killed. What it started is an orphan and works
# on in both lock modes; a second capture must not start beside it.
worker() { payload_for sess-a "$tr" >"$rig/in"; PATH="$rig/bin:$PATH" exec bash "$rig/hooks/kb-capture.sh" --worker "$@" <"$rig/in"; }
lock_free() { [ ! -e "$(find "$rig/locks" -name '*.cap.lockd')" ]; }
for mode in flock mkdir; do
  setup_rig "hook-killed-$mode"
  [ "$mode" = mkdir ] && export KB_CAPTURE_NO_FLOCK=1
  export MOCK_KB_SLEEP=6
  worker &
  main=$!
  wait_for "$mode: the capture runs" calls_is 1
  { kill -9 "$main" && wait "$main"; } 2>/dev/null
  unset MOCK_KB_SLEEP
  (worker --nowait)
  check "$mode: no second capture beside it" "1" "$(calls)"
  calls_is 1 && ended && bad "the rig was starved: the first capture ended before the second trigger"
  wait_for "$mode: the orphan lands" pub_is v1
  wait_for "$mode: and frees the lock" lock_free
  printf 'v2' >"$tr"
  (worker --nowait)
  pub_is v2 && ok "$mode: the next capture runs" || bad "$mode: the lock stayed behind"
done

echo "== a failing capture =="
setup_rig failing
export MOCK_KB_RC=1
stop
wait_for "the worker parks the transcript in the spool" spooled
wait_for "the spool holds it, so no intent is left" intents_is 0
check "nothing reached the corpus" "0" "$(find "$rig/sessions" -type f | wc -l | tr -d ' ')"

setup_rig failing-big
# Past one segment a transcript is never copied to the spool: the intent is
# what remembers it, for three attempts in all.
export MOCK_KB_RC=1 KB_CAPTURE_SEGMENT_BYTES=1
stop
wait_for "first attempt" calls_is 1
wait_for "recorded as failed" state_failed
sleep 0.5
spooled && bad "a segment-sized transcript was spooled" || ok "a segment-sized transcript is not spooled"
check "the intent stays for a retry" "1" "$(intents)"
age_intents; sweep
wait_for "second attempt" calls_is 2
sleep 0.5
age_intents; sweep
wait_for "third attempt" calls_is 3
wait_for "then the intent is given up" intents_is 0
sweep
sleep 0.5
check "no fourth attempt" "3" "$(calls)"

echo "== every worker of a turn was killed: giving up leaves a failed record =="
# What the last of them leaves behind: a claimed intent with no try left.
used_up() {
  (. "$rig/hooks/kb-hook-lib.sh"; b="$(hook_intent_base "$tr")"; mkdir -p "$rig/locks"
    _hook_intent_write "$b.intent-run.999999" "$(_hook_intent_json "$tr" sess-a "$rig" 3)")
  age_intents
}
setup_rig used-up
used_up
KB_SESSIONS_DIR="$rig/sessions-b" sweep
wait_for "recorded as failed" state_failed
wait_for "the transcript is parked in the spool" spooled
check "for its own corpus" "sessions_dir=$rig/sessions" "$(tail -n 1 "$rig/spool/sess-a.meta" 2>/dev/null)"
wait_for "and the intent is gone" intents_is 0
wait_for "its worker ends" workers_gone
check "without a fourth capture" "0" "$(calls)"

setup_rig used-up-big
export KB_CAPTURE_SEGMENT_BYTES=1
used_up
sweep
wait_for "a segment-sized one is recorded as failed" state_failed
wait_for "and its intent is gone" intents_is 0
wait_for "its worker ends" workers_gone
spooled && bad "a segment-sized transcript was spooled" || ok "but not spooled"
check "without a fourth capture" "0" "$(calls)"

setup_rig used-up-live
# The last try is slow, not dead: it holds the lock while another session sweeps.
export MOCK_KB_SLEEP=4
stop
wait_for "the last try is running" calls_is 1
used_up
sweep
swept_gone() { [ "$(pgrep -fc "$rig/hooks/kb-capture.sh --worker --nowait")" = 0 ]; }
sleep 0.5
wait_for "the swept worker ends" swept_gone
ended && bad "the rig was starved: the last try ended first" || ok "while the last try still runs"
[ -n "$(find "$rig/locks" -name '*.intent-run.999999')" ] && ok "its intent is not taken from it" || bad "the sweep dropped the intent of a running try"
state_failed && bad "a running try was recorded as failed" || ok "nor is it recorded as failed"
wait_for "it lands" pub_is v1

setup_rig used-up-turn
# A new turn is no retry of the old one: it always captures.
used_up
CLAUDE_CODE_SESSION_ATTENDED=0 stop
pub_is v1 && ok "a synchronous Stop still captures" || bad "a synchronous Stop gave up on its own turn"
check "and clears the intent" "0" "$(intents)"

echo "== a turn end with nothing new captures nothing, and its intent is cleared =="
turn() { # <desc> <captures so far>: one attended Stop, its worker, its intent
  stop
  wait_for "$1: the worker ends" workers_gone
  check "$1" "$2" "$(calls)"
  check "$1: no intent is left" "0" "$(intents)"
}
setup_rig unchanged
turn "the first turn is captured" 1
turn "an unchanged session is not captured again" 1
# A worker killed after its capture landed, before it cleared the intent.
(. "$rig/hooks/kb-hook-lib.sh"; hook_intent_put "$tr" sess-a "$rig")
age_intents
sweep
wait_for "an intent the landed capture covers is cleared" intents_is 0
wait_for "its worker ends" workers_gone
check "without a capture" "1" "$(calls)"
mkdir -p "$rig/sess-a/subagents"
printf '{"a":1}\n' >"$rig/sess-a/subagents/agent-1.jsonl"
turn "a new subagent file is captured although the transcript did not change" 2
printf '{"a":2}\n' >>"$rig/sess-a/subagents/agent-1.jsonl"
turn "so is one that grew" 3
printf 'x' >>"$tr"
turn "and a transcript that grew" 4
printf '{"b":1}\n' >"$rig/elsewhere.jsonl"
ln -s "$rig/elsewhere.jsonl" "$rig/sess-a/subagents/agent-2.jsonl"
turn "a linked subagent file counts" 5
printf '{"b":2}\n' >>"$rig/elsewhere.jsonl"
turn "and so does growth behind the link" 6

echo "== a capture that failed is no reason to skip the next one =="
setup_rig failed-then-same
export MOCK_KB_RC=1
turn "the capture fails" 1
spooled && ok "the spool holds the transcript" || bad "a failed capture was lost"
unset MOCK_KB_RC
turn "the same transcript is captured again" 2
pub_is v1 && ok "and lands" || bad "the turn never reached the corpus"
spooled && bad "the landed capture left a stale spool item" || ok "and its spool item is gone"
# The same with the intent as the only memory of the turn: a transcript past one
# segment never goes to the spool.
setup_rig failed-then-same-big
export MOCK_KB_RC=1 KB_CAPTURE_SEGMENT_BYTES=1
stop
wait_for "the capture failed" workers_gone
check "the intent stays" "1" "$(intents)"
unset MOCK_KB_RC
age_intents
sweep
wait_for "the retry lands the unchanged transcript" pub_is v1
wait_for "and only then is the intent cleared" intents_is 0

echo "== the kb terminal of a session goes with its own capture =="
terms() { sort "$MOCK_KB_LOG.term" | tr '\n' ' '; }
setup_rig term-direct
export CLAUDE_CODE_SESSION_ATTENDED=0
KB_TERM_ID=ab12cd34ef stop
KB_TERM_ID="Not an id" stop
KB_TERM_ID=ab12cd34ef$'\n' stop
stop
check "an id is passed on, other text and no terminal are not" \
  "a.jsonl: a.jsonl: a.jsonl: a.jsonl:ab12cd34ef " "$(terms)"

# Both captures fail, so both intents stay; then a third terminal sweeps them.
setup_rig term-intent
export MOCK_KB_RC=1 KB_CAPTURE_SEGMENT_BYTES=1
KB_TERM_ID=ab12cd34ef stop
stop_other
wait_for "both captures failed" workers_gone
check "both intents stay" "2" "$(intents)"
check "one names its terminal, the other has no such field" "ab12cd34ef none " \
  "$(find "$rig/locks" -name '*.intent' -exec jq -r '.term // "none"' {} \; | sort | tr '\n' ' ')"
unset MOCK_KB_RC
: >"$MOCK_KB_LOG.term"
age_intents
KB_TERM_ID=zz99yy88xx sweep
wait_for "the sweep of another terminal clears them" intents_is 0
wait_for "and its worker ends" workers_gone
check "each session keeps its own terminal, never the sweeper's" \
  "a.jsonl:ab12cd34ef b.jsonl: " "$(terms)"

echo "== the session that started a run goes with its own capture =="
parents() { sort "$MOCK_KB_LOG.parent" | tr '\n' ' '; }
setup_rig parent-direct
export CLAUDE_CODE_SESSION_ATTENDED=0
CLAUDE_CODE_SESSION_ID=sess-a stop # a session a person opened
KB_SESSION_ID=boss-1 CLAUDE_CODE_SESSION_ID=sess-a stop
CLAUDE_CODE_SESSION_ID=boss-2 stop
CODEX_THREAD_ID=boss-3 stop
KB_SESSION_ID='not an id' stop
check "only a session that is not itself is passed on" \
  "a.jsonl: a.jsonl: a.jsonl:boss-1 a.jsonl:boss-2 a.jsonl:boss-3 " "$(parents)"

setup_rig parent-intent
export MOCK_KB_RC=1 KB_CAPTURE_SEGMENT_BYTES=1
KB_SESSION_ID=boss-1 stop
stop_other
wait_for "both captures failed" workers_gone
check "one intent names who started it, the other has no such field" "boss-1 none " \
  "$(find "$rig/locks" -name '*.intent' -exec jq -r '.parent // "none"' {} \; | sort | tr '\n' ' ')"
unset MOCK_KB_RC
: >"$MOCK_KB_LOG.parent"
age_intents
KB_SESSION_ID=somebody sweep
wait_for "the sweep of another session clears them" intents_is 0
wait_for "and its worker ends" workers_gone
check "each session keeps its own, never the sweeper's" "a.jsonl:boss-1 b.jsonl: " "$(parents)"

echo "== the programs an attended Stop starts =="
# shellcheck source=lib-exec-count.sh
. "$SCRIPT_DIR/lib-exec-count.sh"
setup_rig cost
mkdir -p "$rig/locks" # made by the first capture of a host
export EXEC_LOG="$rig/exec.log"
exec_shims "$rig/ex"
cp "$rig/bin/kb" "$rig/ex/kb"
# The worker itself is not started here: only what the session waits for is
# counted, plus the detaching program.
printf '#!%s\nread -r _\necho setsid >>"$EXEC_LOG"\n' "$BASH" >"$rig/ex/setsid"
: >"$EXEC_LOG"
payload_for sess-a "$tr" | env PATH="$rig/ex" "$rig/hooks/kb-capture.sh"
detached_logged() { grep -q '^setsid$' "$EXEC_LOG"; }
wait_for "the worker was handed over" detached_logged
check "one jq, the intent's key and its rename, then the worker" \
  "bash jq mv realpath setsid sha256sum" "$(exec_names)"
check "the intent is on disk" "1" "$(intents)"
check "and holds what the worker needs" "sess-a|$tr|$rig|$rig/sessions|0" \
  "$(jq -r '[.session_id, .transcript_path, .cwd, .sessions_dir, .tries] | join("|")' "$rig"/locks/*.intent)"

printf '\n%s passed, %s failed\n' "$PASS" "$FAIL"
[ "$FAIL" = 0 ]
