#!/usr/bin/env bash
# test-ask.sh — DISP41: self-contained test matrix for kb-ask.sh, the
# PreToolUse hook that lets an operator answer a Claude AskUserQuestion from
# outside the terminal.
#
# Runs the REAL script against a FAKE daemon (fake-ask-daemon.py, python3
# stdlib, 127.0.0.1 on a free port; never the prod port) and the real jq and
# curl. Every payload is synthetic. The properties pinned here:
#
#   * an answer prints EXACTLY the allow + updatedInput decision (golden);
#   * everything else prints NOTHING and exits 0, so the native dialog
#     decides: timeout (and the giveup call), pause, feature off, 404/403,
#     unreachable daemon, multi-select, a label the question did not offer,
#     KB_ASK_HOOK=0, another tool, a subagent's call, a malformed payload;
#   * the hook never exits 2 and never writes to stderr;
#   * KB_ASK_WAIT_SECS can only lower the daemon's wait;
#   * neither the token nor the question text reaches a curl command line, and
#     a daemon URL that is neither loopback nor the one stored beside the token
#     is never contacted.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-ask.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
ASK="$HOOKS_DIR/kb-ask.sh"
FAKE="$SCRIPT_DIR/fake-ask-daemon.py"
HOOKS_JSON="$HOOKS_DIR/hooks.json"

command -v jq >/dev/null 2>&1 || { echo "jq missing; skipping"; exit 0; }
command -v curl >/dev/null 2>&1 || { echo "curl missing; skipping"; exit 0; }
command -v python3 >/dev/null 2>&1 || { echo "python3 missing; skipping"; exit 0; }

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-ask-test.XXXXXX")"
FAKE_PID=""
stop_fake() {
  if [ -n "$FAKE_PID" ]; then kill "$FAKE_PID" 2>/dev/null; wait "$FAKE_PID" 2>/dev/null; fi
  FAKE_PID=""
}
cleanup() { stop_fake; rm -rf "$TMPROOT"; }
trap cleanup EXIT

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

export HOME="$TMPROOT/home"
export XDG_CONFIG_HOME="$TMPROOT/config"
mkdir -p "$HOME" "$XDG_CONFIG_HOME/kb"
unset KB_ASK_HOOK KB_ASK_WAIT_SECS KB_ASK_POLL_SECS KB_DAEMON_URL KB_TERM_DAEMON_URL KB_TERM_TOKEN_FILE
export KB_ASK_POLL_SECS=0.1

LOG="$TMPROOT/log.jsonl"
PORTF="$TMPROOT/port"

# A pass-through curl first on PATH: records every argument, then runs the real
# one with the same descriptors.
CURL_ARGV="$TMPROOT/curl-argv"
: >"$CURL_ARGV"
mkdir -p "$TMPROOT/bin"
printf '#!/usr/bin/env bash\nprintf '\''%%s\\n'\'' "$@" >>"%s"\nexec "%s" "$@"\n' \
  "$CURL_ARGV" "$(command -v curl)" >"$TMPROOT/bin/curl"
chmod +x "$TMPROOT/bin/curl"
export PATH="$TMPROOT/bin:$PATH"

# start_fake <config-json>: a fresh fake daemon; sets URL.
start_fake() {
  stop_fake
  : >"$LOG"
  rm -f "$PORTF"
  python3 -I "$FAKE" "$PORTF" "$LOG" "$1" &
  FAKE_PID=$!
  local i=0
  while [ ! -s "$PORTF" ] && [ "$i" -lt 100 ]; do sleep 0.05; i=$((i + 1)); done
  URL="http://127.0.0.1:$(cat "$PORTF")"
}

# run_ask <payload> [env assignments...]: prints stdout, sets RC and ERRLEN.
run_ask() {
  local payload="$1"
  shift
  local errf="$TMPROOT/stderr"
  OUT="$(printf '%s' "$payload" | env KB_DAEMON_URL="$URL" "$@" bash "$ASK" 2>"$errf")"
  RC=$?
  ERRLEN="$(wc -c <"$errf" | tr -d ' ')"
}

reqs() { wc -l <"$LOG" | tr -d ' '; }
calls() { jq -r --arg m "$1" --arg p "$2" 'select(.method == $m and (.path | test($p))) | .path' "$LOG" | wc -l | tr -d ' '; }

ONE='{"session_id":"sess-1","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Pick a color?","header":"Color","multiSelect":false,"options":[{"label":"Red","description":"r"},{"label":"Green","description":"g"}]}]}}'
TWO='{"session_id":"sess-1","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Pick a color?","header":"Color","multiSelect":false,"options":[{"label":"Red"},{"label":"Green"}]},{"question":"Proceed?","header":"Go","multiSelect":false,"options":[{"label":"Yes"},{"label":"No"}]}]}}'

PENDING='{"id":"d-1","state":"pending"}'
ANS_GREEN='{"id":"d-1","state":"answered","answers":[{"question":"Pick a color?","label":"Green"}]}'

echo "== kb-ask.sh (DISP41) test matrix =="

# --- 1. an answer prints the exact golden decision -------------------------
start_fake "{\"polls\":[$PENDING,$PENDING,$ANS_GREEN]}"
run_ask "$ONE"
GOLD='{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":{"questions":[{"question":"Pick a color?","header":"Color","multiSelect":false,"options":[{"label":"Red","description":"r"},{"label":"Green","description":"g"}]}],"answers":{"Pick a color?":"Green"}}}}'
if [ "$OUT" = "$GOLD" ] && [ "$RC" -eq 0 ] && [ "$ERRLEN" -eq 0 ]; then
  ok "an operator answer prints the exact allow + updatedInput golden"
else
  bad "answer golden (rc=$RC err=$ERRLEN out=$OUT)"
fi
rec="$(jq -c 'select(.method == "POST" and .path == "/api/dispatch/question") | .body | fromjson' "$LOG" | head -1)"
if [ "$rec" = '{"session_id":"sess-1","questions":[{"header":"Color","question":"Pick a color?","options":["Red","Green"]}]}' ]; then
  ok "the record carries the question SHAPE (header, text, labels), not descriptions"
else
  bad "record body (got: $rec)"
fi
if [ "$(calls GET '^/api/dispatch/question/d-1\?session_id=sess-1$')" -eq 3 ] \
   && [ "$(calls POST giveup)" -eq 0 ]; then
  ok "it polled the question with its session id until answered and never gave up"
else
  bad "poll/giveup counts: $(cat "$LOG")"
fi

# --- 2. two questions -> both keys, in the daemon's order ------------------
ANS2='{"id":"d-1","state":"answered","answers":[{"question":"Pick a color?","label":"Red"},{"question":"Proceed?","label":"No"}]}'
start_fake "{\"polls\":[$ANS2]}"
run_ask "$TWO"
if [ "$(printf '%s' "$OUT" | jq -c '.hookSpecificOutput.updatedInput.answers')" = '{"Pick a color?":"Red","Proceed?":"No"}' ]; then
  ok "two questions answer as one answers map keyed by question text"
else
  bad "two-question answers (got: $OUT)"
fi

# --- 3. no answer in time: nothing, one giveup, bounded --------------------
start_fake '{"polls":[{"id":"d-1","state":"pending"}],"record_body":{"id":"d-1","wait_secs":2,"enabled":true}}'
t0="$(date +%s)"
run_ask "$ONE"
t1="$(date +%s)"
if [ -z "$OUT" ] && [ "$RC" -eq 0 ] && [ "$ERRLEN" -eq 0 ] \
   && [ "$(calls POST '/giveup$')" -eq 1 ] && [ $((t1 - t0)) -le 8 ]; then
  ok "a timeout prints nothing, calls giveup once and returns within the wait"
else
  bad "timeout (rc=$RC out=$OUT giveups=$(calls POST '/giveup$') secs=$((t1 - t0)))"
fi

# --- 4. an answer that lands with the giveup is still used -----------------
start_fake "{\"polls\":[$PENDING],\"record_body\":{\"id\":\"d-1\",\"wait_secs\":1,\"enabled\":true},\"giveup_body\":$ANS_GREEN}"
run_ask "$ONE"
if [ "$OUT" = "$GOLD" ]; then
  ok "the giveup is a final poll: a last-second answer is delivered"
else
  bad "giveup answered (got: $OUT)"
fi

# --- 5. KB_ASK_WAIT_SECS only lowers the daemon's wait ----------------------
start_fake '{"polls":[{"id":"d-1","state":"pending"}],"record_body":{"id":"d-1","wait_secs":1,"enabled":true}}'
t0="$(date +%s)"
run_ask "$ONE" KB_ASK_WAIT_SECS=100
t1="$(date +%s)"
if [ -z "$OUT" ] && [ $((t1 - t0)) -le 8 ]; then
  ok "KB_ASK_WAIT_SECS=100 cannot raise a 1 s daemon wait"
else
  bad "env cannot raise (secs=$((t1 - t0)) out=$OUT)"
fi
start_fake '{"polls":[{"id":"d-1","state":"pending"}],"record_body":{"id":"d-1","wait_secs":60,"enabled":true}}'
t0="$(date +%s)"
run_ask "$ONE" KB_ASK_WAIT_SECS=1
t1="$(date +%s)"
if [ -z "$OUT" ] && [ $((t1 - t0)) -le 8 ] && [ "$(calls POST '/giveup$')" -eq 1 ]; then
  ok "KB_ASK_WAIT_SECS=1 lowers a 60 s daemon wait"
else
  bad "env lowers (secs=$((t1 - t0)) out=$OUT)"
fi
start_fake '{}'
run_ask "$ONE" KB_ASK_WAIT_SECS=0
if [ -z "$OUT" ] && [ "$(reqs)" -eq 0 ]; then
  ok "KB_ASK_WAIT_SECS=0 never records and never waits"
else
  bad "wait 0 (reqs=$(reqs))"
fi

# --- 6. refusals and feature-off: nothing printed, no poll ------------------
for st in 404 403 503 429 500; do
  start_fake "{\"record_status\":$st}"
  run_ask "$ONE"
  if [ -z "$OUT" ] && [ "$RC" -eq 0 ] && [ "$ERRLEN" -eq 0 ] && [ "$(calls GET question)" -eq 0 ]; then
    ok "record answered $st: nothing printed, exit 0, nothing polled"
  else
    bad "record $st (rc=$RC out=$OUT)"
  fi
done

# --- 7. unreachable daemon ---------------------------------------------------
URL="http://127.0.0.1:9"
run_ask "$ONE"
if [ -z "$OUT" ] && [ "$RC" -eq 0 ] && [ "$ERRLEN" -eq 0 ]; then
  ok "an unreachable daemon prints nothing and exits 0"
else
  bad "unreachable (rc=$RC out=$OUT err=$ERRLEN)"
fi

# --- 8. payloads the hook must not act on: no request at all -----------------
start_fake '{}'
MULTI='{"session_id":"sess-1","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Pick?","header":"H","multiSelect":true,"options":[{"label":"A"},{"label":"B"}]}]}}'
MIXED='{"session_id":"sess-1","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Pick?","multiSelect":false,"options":[{"label":"A"}]},{"question":"Many?","multiSelect":true,"options":[{"label":"A"}]}]}}'
OTHER='{"session_id":"sess-1","tool_name":"Bash","tool_input":{"command":"ls"}}'
SUB='{"session_id":"sess-1","agent_id":"agent-9","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Pick?","options":[{"label":"A"}]}]}}'
NOSID='{"tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Pick?","options":[{"label":"A"}]}]}}'
NOOPT='{"session_id":"sess-1","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Pick?","options":[]}]}}'
FIVE="$(jq -cn '{session_id:"sess-1",tool_name:"AskUserQuestion",tool_input:{questions:[range(0;5)|{question:"Q\(.)?",options:[{label:"A"}]}]}}')"
for case_name in MULTI MIXED OTHER SUB NOSID NOOPT FIVE; do
  run_ask "${!case_name}"
  if [ -z "$OUT" ] && [ "$RC" -eq 0 ] && [ "$ERRLEN" -eq 0 ] && [ "$(reqs)" -eq 0 ]; then
    ok "$case_name payload: nothing printed and no request sent"
  else
    bad "$case_name payload (rc=$RC out=$OUT reqs=$(reqs))"
  fi
done
for junk in '' 'not json' '[]' '{"tool_name":'; do
  run_ask "$junk"
  if [ -z "$OUT" ] && [ "$RC" -eq 0 ] && [ "$ERRLEN" -eq 0 ] && [ "$(reqs)" -eq 0 ]; then
    ok "malformed stdin (${junk:-empty}): nothing printed, no request"
  else
    bad "malformed stdin '$junk' (rc=$RC out=$OUT)"
  fi
done
for off in 0 false no; do
  run_ask "$ONE" KB_ASK_HOOK="$off"
  if [ -z "$OUT" ] && [ "$RC" -eq 0 ] && [ "$(reqs)" -eq 0 ]; then
    ok "KB_ASK_HOOK=$off: inert, no request"
  else
    bad "KB_ASK_HOOK=$off (out=$OUT reqs=$(reqs))"
  fi
done

# --- 9. a reply the payload cannot honour: nothing printed ------------------
BAD_LABEL='{"id":"d-1","state":"answered","answers":[{"question":"Pick a color?","label":"Purple"}]}'
BAD_COUNT='{"id":"d-1","state":"answered","answers":[{"question":"Pick a color?","label":"Red"},{"question":"x","label":"Red"}]}'
for reply in "$BAD_LABEL" "$BAD_COUNT" '{"id":"d-1","state":"answered"}' '{"id":"d-1","state":"answered","answers":"x"}'; do
  start_fake "{\"polls\":[$reply]}"
  run_ask "$ONE"
  if [ -z "$OUT" ] && [ "$RC" -eq 0 ] && [ "$ERRLEN" -eq 0 ]; then
    ok "an answer the payload did not offer prints nothing ($(printf '%s' "$reply" | cut -c1-40))"
  else
    bad "unhonourable answer (out=$OUT)"
  fi
done
for st in stale expired; do
  start_fake "{\"polls\":[{\"id\":\"d-1\",\"state\":\"$st\"}]}"
  run_ask "$ONE"
  if [ -z "$OUT" ] && [ "$(calls POST '/giveup$')" -eq 0 ]; then
    ok "a $st question ends the wait quietly, with no giveup"
  else
    bad "$st (out=$OUT)"
  fi
done
start_fake '{"poll_status":404}'
run_ask "$ONE"
if [ -z "$OUT" ] && [ "$RC" -eq 0 ]; then
  ok "a poll the daemon refuses ends the wait quietly"
else
  bad "poll 404 (out=$OUT)"
fi

# --- 10. the bearer token rides when one exists -----------------------------
printf 'tok-synthetic\n' >"$XDG_CONFIG_HOME/kb/token"
start_fake "{\"polls\":[$ANS_GREEN]}"
: >"$CURL_ARGV"
run_ask "$ONE"
if [ "$OUT" = "$GOLD" ] && [ "$(jq -r '.auth' "$LOG" | sort -u)" = "Bearer tok-synthetic" ]; then
  ok "the daemon token is sent as a bearer on every request"
else
  bad "bearer (out=$OUT auth=$(jq -r '.auth' "$LOG" | sort -u | tr '\n' ' '))"
fi
if grep -q '/api/dispatch/question' "$CURL_ARGV" && ! grep -q 'tok-synthetic\|Pick a color' "$CURL_ARGV"; then
  ok "neither the token nor the question text is on a curl command line"
else
  bad "curl argv leaks: $(tr '\n' ' ' <"$CURL_ARGV")"
fi

# --- 10b. a daemon the operator did not choose is never asked ----------------
: >"$CURL_ARGV"
run_ask "$ONE" KB_DAEMON_URL="https://other.example"
if [ -z "$OUT" ] && [ "$RC" -eq 0 ] && [ "$ERRLEN" -eq 0 ] && [ ! -s "$CURL_ARGV" ]; then
  ok "a KB_DAEMON_URL that is neither loopback nor stored gets no request and no token"
else
  bad "untrusted daemon (rc=$RC out=$OUT argv=$(tr '\n' ' ' <"$CURL_ARGV"))"
fi

# The terminals on a daemon of their own: the question goes there and only
# there, without the token of the other daemon.
start_fake "{\"polls\":[$ANS_GREEN]}"
: >"$CURL_ARGV"
run_ask "$ONE" KB_DAEMON_URL=http://127.0.0.1:9 KB_TERM_DAEMON_URL="$URL"
if [ "$OUT" = "$GOLD" ] && ! grep -q '127.0.0.1:9/' "$CURL_ARGV" \
  && [ "$(jq -r '.auth // empty' "$LOG" | grep -c .)" = 0 ]; then
  ok "KB_TERM_DAEMON_URL is asked instead, without the other daemon's token"
else
  bad "second daemon (rc=$RC out=$OUT log=$(head -c 300 "$LOG"))"
fi
: >"$CURL_ARGV"
run_ask "$ONE" KB_TERM_DAEMON_URL=http://203.0.113.1:9
if [ -z "$OUT" ] && [ "$RC" -eq 0 ] && [ ! -s "$CURL_ARGV" ]; then
  ok "a KB_TERM_DAEMON_URL off this host: nobody is asked, not even the first daemon"
else
  bad "second daemon off host (rc=$RC out=$OUT)"
fi
rm -f "$XDG_CONFIG_HOME/kb/token"

# --- 11. hooks.json wiring ----------------------------------------------------
if jq -e '
     (.hooks.PreToolUse | length) >= 2
     and (.hooks.PreToolUse[0] | has("matcher") | not)
     and (.hooks.PreToolUse[0].hooks[0].command == "\"${CLAUDE_PLUGIN_ROOT}/hooks/kb-beat-pretool.sh\" claude")
     and ([.hooks.PreToolUse[] | select(.matcher == "AskUserQuestion")] | length) == 1
     and ([.hooks.PreToolUse[] | select(.matcher == "AskUserQuestion")][0].hooks | length) == 1
     and ([.hooks.PreToolUse[] | select(.matcher == "AskUserQuestion")][0].hooks[0].command == "\"${CLAUDE_PLUGIN_ROOT}/hooks/kb-ask.sh\"")
     and ([.hooks.PreToolUse[] | select(.matcher == "AskUserQuestion")][0].hooks[0].timeout == 130)
   ' "$HOOKS_JSON" >/dev/null 2>&1; then
  ok "hooks.json: the existing beat group is first and unchanged, kb-ask.sh has its own AskUserQuestion group (timeout 130)"
else
  bad "hooks.json PreToolUse wiring"
fi
if [ "$(jq -r '[.hooks.PreToolUse[] | select(.matcher == "AskUserQuestion")][0].hooks[0].timeout' "$HOOKS_JSON")" -gt 120 ]; then
  ok "the hook timeout (130) is above the daemon's largest wait (120)"
else
  bad "hook timeout must exceed the 120 s wait cap"
fi

echo
echo "passed: $PASS  failed: $FAIL"
[ "$FAIL" -eq 0 ]
