#!/usr/bin/env bash
# test-wake-secret.sh - kb-wake.sh passes on the line of `kb secret ls --hint`:
# how an agent uses a key without seeing it.
#
# The CLI decides whether there is a line (a password manager, or a
# configuration for one). Without one the context is byte for byte what it was.
#
# Fake `kb` on PATH; `jq` is real.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-wake-secret.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WAKE="$(cd "$SCRIPT_DIR/.." && pwd)/kb-wake.sh"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-wake-secret-test.XXXXXX")"
trap 'rm -rf "$TMPROOT"' EXIT
. "$SCRIPT_DIR/lib-sandbox.sh" || exit 1
kb_test_sandbox "$TMPROOT" || exit 1

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

mkdir -p "$TMPROOT/bin"
PATH="$TMPROOT/bin:$PATH"
export PATH

LINE='Keys and passwords: `kb secret run ENV=NAME -- COMMAND` gives one to that program.'
# Any other call of the verb by the hook would leave a trace.
cat >"$TMPROOT/bin/kb" <<EOF
#!/usr/bin/env bash
[ "\$1" = version ] && echo 1
if [ "\$1" = secret ]; then
  [ "\$*" = "secret ls --hint" ] || touch "$TMPROOT/asked"
  printf '%s\n' "\${KB_CONFIG_DIR:-none}" >"$TMPROOT/config-dir"
  case "\${FAKE_SECRET:-line}" in
    line) printf '%s\nsecond line\n' '$LINE' ;;
    old) echo "error: unrecognized subcommand 'secret'" >&2; exit 2 ;;
  esac
fi
exit 0
EOF
chmod +x "$TMPROOT/bin/kb"

# wake [NAME=value ...]: the context of one session start, with these variables.
wake() {
  printf '%s' '{"session_id":"wake-secret-sid","cwd":"/tmp/wake-secret-proj"}' \
    | env XDG_CACHE_HOME="$TMPROOT/cache" "$@" "$WAKE" | jq -r '.hookSpecificOutput.additionalContext'
}

echo "== kb-wake.sh line on kb secret =="

plain="$(wake FAKE_SECRET=none)"
case "$plain" in *"kb memory is available"*) ok "the protocol is there without the line" ;; *) bad "the protocol is there without the line" ;; esac
case "$plain" in *"kb secret"*) bad "no password manager: nothing" ;; *) ok "no password manager: nothing" ;; esac

# As Claude Code and as omp start it.
for harness in claude omp; do
  base="$(wake FAKE_SECRET=none KB_HARNESS=$harness)"
  out="$(wake KB_HARNESS=$harness)"
  if [ "$(printf '%s\n' "$out" | grep -cxF "$LINE")" = 1 ]; then ok "$harness: told once, outside of a terminal too"; else bad "$harness: told once, outside of a terminal too"; fi
  if [ "$((${#out} - ${#base}))" = "$((${#LINE} + 2))" ]; then ok "$harness: that line and no more"; else bad "$harness: that line and no more"; fi
done

[ "$(wake FAKE_SECRET=old)" = "$plain" ] && ok "a kb without the verb: nothing" || bad "a kb without the verb: nothing"
# For a daemon the operator did not choose the hook hides the configuration
# folder, where the token is. The line on keys comes from this machine's own.
wake KB_DAEMON_URL=https://kb.example.com >/dev/null
[ "$(cat "$TMPROOT/config-dir")" = none ] && ok "asked with the configuration of this machine" || bad "asked with the configuration of this machine"
[ ! -e "$TMPROOT/asked" ] && ok "the hook asks for nothing else" || bad "the hook asks for nothing else"

echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
