#!/usr/bin/env bash
# test-wake-turn.sh - kb-wake.sh tells an agent in a kb terminal how to run heavy
# work one after the other (`kb-term turn`).
#
# The sentence is advice to call a program, so it is given only when that works:
# the agent is in a kb terminal (KB_TERM_ID), kb-term is on PATH, and this
# kb-term knows the verb. In every other case the context is byte for byte what
# it was.
#
# Fake `kb` and `kb-term` on PATH; `jq` is real.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-wake-turn.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WAKE="$(cd "$SCRIPT_DIR/.." && pwd)/kb-wake.sh"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-wake-turn-test.XXXXXX")"
trap 'rm -rf "$TMPROOT"' EXIT
. "$SCRIPT_DIR/lib-sandbox.sh" || exit 1
# Not the state of who runs this: with KB_SESSIONS_DIR set the hook would start
# a sweep of the real captures, with the fake kb below.
kb_test_sandbox "$TMPROOT" || exit 1

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

mkdir -p "$TMPROOT/bin" "$TMPROOT/term"
# Without the programs of this machine's own ~/.local/bin, where a real kb-term may be.
PATH="$TMPROOT/bin:$(printf '%s' "$PATH" | tr ':' '\n' | while IFS= read -r d; do
  [ -n "$d" ] && [ ! -e "$d/kb-term" ] && printf '%s:' "$d"
done)"
export PATH
unset KB_TERM_ID

# This kb has no `tell` and no `desk`: those sentences have their own tests
# (test-wake-tell.sh, test-wake-desk.sh).
printf '#!/usr/bin/env bash\n[ "$1" = version ] && echo 1\ncase "$1" in tell | desk) exit 2 ;; esac\nexit 0\n' >"$TMPROOT/bin/kb"
# Answers `turn --help` as told: 0 knows the verb, 2 is an older one.
printf '#!/usr/bin/env bash\n[ "$*" = "turn --help" ] || exit 9\nexit "${FAKE_TURN_RC:-0}"\n' >"$TMPROOT/term/kb-term"
chmod +x "$TMPROOT/bin/kb" "$TMPROOT/term/kb-term"

# wake [NAME=value ...]: the context of one session start, with these variables.
wake() {
  printf '%s' '{"session_id":"wake-turn-sid","cwd":"/tmp/wake-turn-proj"}' \
    | env XDG_CACHE_HOME="$TMPROOT/cache" "$@" "$WAKE" | jq -r '.hookSpecificOutput.additionalContext'
}

echo "== kb-wake.sh heavy work sentence =="

WITH="$TMPROOT/term:$PATH"
WANT='Heavy work (builds, big copies, benchmarks): run it as `kb-term turn -- <command>`; it waits until the machine is free.'

plain="$(wake)"
case "$plain" in *"kb memory is available"*) ok "the protocol is there without a terminal" ;; *) bad "the protocol is there without a terminal" ;; esac

out="$(wake PATH="$WITH" KB_TERM_ID=abcd1234)"
if [ "$(printf '%s\n' "$out" | grep -cxF "$WANT")" = 1 ]; then ok "an agent in a terminal is told once"; else bad "an agent in a terminal is told once"; fi
# Nothing else of the text changes, and it stays one short paragraph.
if [ "$((${#out} - ${#plain}))" = "$((${#WANT} + 2))" ]; then ok "it adds that sentence and no more"; else bad "it adds that sentence and no more"; fi

[ "$(wake PATH="$WITH")" = "$plain" ] && ok "outside of a terminal: nothing" || bad "outside of a terminal: nothing"
[ "$(wake KB_TERM_ID=abcd1234)" = "$plain" ] && ok "no kb-term on PATH: nothing" || bad "no kb-term on PATH: nothing"
[ "$(wake PATH="$WITH" KB_TERM_ID=abcd1234 FAKE_TURN_RC=2)" = "$plain" ] && ok "a kb-term without the verb: nothing" || bad "a kb-term without the verb: nothing"

echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
