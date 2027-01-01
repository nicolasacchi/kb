#!/usr/bin/env bash
# test-wake-desk.sh - kb-wake.sh tells an agent in a kb terminal how to show the
# operator a page (`kb desk`).
#
# The sentence is advice to call a verb, so it is given only when that works: the
# agent is in a kb terminal (KB_TERM_ID) and this kb knows the verb. In every
# other case the context is byte for byte what it was. Claude Code and omp run
# this same script, so both are run here, each as it calls it.
#
# When the daemon names a corpus for the desk (`kb desk where` prints it), the
# command is the one without --kb.
#
# Fake `kb` on PATH; `jq` is real.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-wake-desk.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WAKE="$(cd "$SCRIPT_DIR/.." && pwd)/kb-wake.sh"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-wake-desk-test.XXXXXX")"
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
# A kb-term that knows no `turn`, ahead of any real one: that sentence has its
# own test (test-wake-turn.sh).
printf '#!/usr/bin/env bash\nexit 2\n' >"$TMPROOT/bin/kb-term"
chmod +x "$TMPROOT/bin/kb-term"
export PATH="$TMPROOT/bin:$PATH"
unset KB_TERM_ID KB_HARNESS KB_SESSION_ID KB_DAEMON_URL CLAUDE_PLUGIN_ROOT

# Answers `desk --help` as told: 0 knows the verb, 2 is an older one. Every
# `desk` call of the hook leaves its arguments behind. `desk where` prints the
# corpus of FAKE_DESK_HOME; without one it fails, as a kb or a daemon that is too
# old for it does. `tell` has its own test.
cat >"$TMPROOT/bin/kb" <<EOF2
#!/usr/bin/env bash
[ "\$1" = version ] && echo 1
[ "\$1" = tell ] && exit 2
if [ "\$1" = desk ]; then
  printf '%s\n' "\$*" >>"$TMPROOT/desk-calls"
  [ "\$2" != where ] || { [ -n "\${FAKE_DESK_HOME:-}" ] && echo "\$FAKE_DESK_HOME"; exit; }
  exit "\${FAKE_DESK_RC:-0}"
fi
exit 0
EOF2
chmod +x "$TMPROOT/bin/kb"

# wake HARNESS [NAME=value ...]: the context of one session start. Claude Code
# sends hook_event_name; omp's extension sends the id and the folder, and has
# exported KB_HARNESS and KB_SESSION_ID.
wake() {
  local harness="$1" input
  shift
  if [ "$harness" = omp ]; then
    input='{"session_id":"wake-desk-omp","cwd":"/tmp/wake-desk-proj"}'
    set -- KB_HARNESS=omp KB_SESSION_ID=wake-desk-omp "$@"
  else
    input='{"session_id":"wake-desk-claude","cwd":"/tmp/wake-desk-proj","hook_event_name":"SessionStart","source":"startup"}'
  fi
  printf '%s' "$input" \
    | env XDG_CACHE_HOME="$TMPROOT/cache-$harness" "$@" "$WAKE" | jq -r '.hookSpecificOutput.additionalContext'
}

echo "== kb-wake.sh sentence on kb desk =="

WANT='To show him a page or a note: `kb desk offer FILE --as NAME --kb KB` (HTML or Markdown). It appears in the Files tab of this terminal; offer it again under the same NAME to replace it. A picture or another file: save it in the working folder and name it in your answer, and it appears there too.'

SHORT="${WANT/ --kb KB/}"

for harness in claude omp; do
  rm -f "$TMPROOT/desk-calls"
  plain="$(wake "$harness")"
  case "$plain" in *"kb memory is available"*) ok "$harness: the protocol is there without a terminal" ;; *) bad "$harness: the protocol is there without a terminal" ;; esac
  case "$plain" in *"kb desk offer FILE"*) bad "$harness: outside of a terminal, nothing" ;; *) ok "$harness: outside of a terminal, nothing" ;; esac
  [ ! -e "$TMPROOT/desk-calls" ] && ok "$harness: outside of a terminal the verb is not asked" || bad "$harness: outside of a terminal the verb is not asked"

  out="$(wake "$harness" KB_TERM_ID=abcd1234)"
  if [ "$(printf '%s\n' "$out" | grep -cxF "$WANT")" = 1 ]; then ok "$harness: an agent in a terminal is told once"; else bad "$harness: an agent in a terminal is told once"; fi
  # Nothing else of the text changes, and it stays one short paragraph.
  if [ "$((${#out} - ${#plain}))" = "$((${#WANT} + 2))" ]; then ok "$harness: it adds that sentence and no more"; else bad "$harness: it adds that sentence and no more"; fi
  [ "$(cat "$TMPROOT/desk-calls" 2>/dev/null)" = "$(printf 'desk where\ndesk --help')" ] && ok "$harness: the hook offers nothing itself" || bad "$harness: the hook offers nothing itself"

  [ "$(wake "$harness" KB_TERM_ID=abcd1234 FAKE_DESK_RC=2)" = "$plain" ] && ok "$harness: a kb without the verb, nothing" || bad "$harness: a kb without the verb, nothing"

  rm -f "$TMPROOT/desk-calls"
  out="$(wake "$harness" KB_TERM_ID=abcd1234 FAKE_DESK_HOME=notes)"
  if [ "$(printf '%s\n' "$out" | grep -cxF "$SHORT")" = 1 ]; then ok "$harness: with a desk corpus the command has no --kb"; else bad "$harness: with a desk corpus the command has no --kb"; fi
  if [ "$((${#out} - ${#plain}))" = "$((${#SHORT} + 2))" ]; then ok "$harness: and the longer text is gone"; else bad "$harness: and the longer text is gone"; fi
  [ "$(cat "$TMPROOT/desk-calls" 2>/dev/null)" = "desk where" ] && ok "$harness: one question is enough" || bad "$harness: one question is enough"
done

echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
