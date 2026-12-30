#!/usr/bin/env bash
# test-wake-tell.sh - kb-wake.sh tells an agent in a kb terminal how to send the
# operator one line (`kb tell`).
#
# The sentence is advice to call a verb, so it is given only when that works: the
# agent is in a kb terminal (KB_TERM_ID) and this kb knows the verb. In every
# other case the context is byte for byte what it was.
#
# Fake `kb` on PATH; `jq` is real.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-wake-tell.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WAKE="$(cd "$SCRIPT_DIR/.." && pwd)/kb-wake.sh"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-wake-tell-test.XXXXXX")"
trap 'rm -rf "$TMPROOT"' EXIT
. "$SCRIPT_DIR/lib-sandbox.sh" || exit 1
# Not the state of who runs this: with KB_SESSIONS_DIR set the hook would start
# a sweep of the real captures, with the fake kb below.
kb_test_sandbox "$TMPROOT" || exit 1

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

mkdir -p "$TMPROOT/bin"
# Without this machine's own kb-term, whose sentence has its own test (test-wake-turn.sh).
PATH="$TMPROOT/bin:$(printf '%s' "$PATH" | tr ':' '\n' | while IFS= read -r d; do
  [ -n "$d" ] && [ ! -e "$d/kb-term" ] && printf '%s:' "$d"
done)"
export PATH
unset KB_TERM_ID CLAUDE_JOB_DIR

# Answers `tell --help` as told: 0 knows the verb, 2 is an older one. A line sent
# by the hook itself would leave a trace.
cat >"$TMPROOT/bin/kb" <<EOF
#!/usr/bin/env bash
[ "\$1" = version ] && echo 1
# No \`desk\`: that sentence has its own test (test-wake-desk.sh).
[ "\$1" = desk ] && exit 2
if [ "\$1" = tell ]; then
  [ "\$*" = "tell --help" ] || touch "$TMPROOT/sent"
  exit "\${FAKE_TELL_RC:-0}"
fi
exit 0
EOF
chmod +x "$TMPROOT/bin/kb"

# wake [NAME=value ...]: the context of one session start, with these variables.
wake() {
  printf '%s' '{"session_id":"wake-tell-sid","cwd":"/tmp/wake-tell-proj"}' \
    | env XDG_CACHE_HOME="$TMPROOT/cache" "$@" "$WAKE" | jq -r '.hookSpecificOutput.additionalContext'
}

echo "== kb-wake.sh sentence on kb tell =="

WANT='When he asked to be told, or what he waits for is ready (a deploy is live, a long build is done): `kb tell "<one line>"` sends it to his phone. Once for each thing, never for progress.'

plain="$(wake)"
case "$plain" in *"kb memory is available"*) ok "the protocol is there without a terminal" ;; *) bad "the protocol is there without a terminal" ;; esac
case "$plain" in *"kb tell"*) bad "outside of a terminal: nothing" ;; *) ok "outside of a terminal: nothing" ;; esac

out="$(wake KB_TERM_ID=abcd1234)"
if [ "$(printf '%s\n' "$out" | grep -cxF "$WANT")" = 1 ]; then ok "an agent in a terminal is told once"; else bad "an agent in a terminal is told once"; fi
# Nothing else of the text changes, and it stays one short paragraph.
if [ "$((${#out} - ${#plain}))" = "$((${#WANT} + 2))" ]; then ok "it adds that sentence and no more"; else bad "it adds that sentence and no more"; fi

[ "$(wake KB_TERM_ID=abcd1234 FAKE_TELL_RC=2)" = "$plain" ] && ok "a kb without the verb: nothing" || bad "a kb without the verb: nothing"
# `/fork` of Claude Code: a session of its own, in no terminal, with the id of one.
[ "$(wake KB_TERM_ID=abcd1234 CLAUDE_JOB_DIR="$TMPROOT")" = "$plain" ] && ok "a session in the background: nothing" || bad "a session in the background: nothing"
[ ! -e "$TMPROOT/sent" ] && ok "the hook sends nothing itself" || bad "the hook sends nothing itself"

echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
