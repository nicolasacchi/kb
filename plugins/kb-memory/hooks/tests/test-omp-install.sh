#!/usr/bin/env bash
# test-omp-install.sh — `--check` of the two omp hook installers
# (plugins/kb-memory/hooks/install-omp-hooks.sh and
# plugins/kb-code/hooks/install-omp-hook.sh) reports and writes nothing.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-omp-install.sh
# Needs no omp and no bun; works in a temp dir only.
set -u

PLUGINS_DIR="$(cd "$(dirname "$0")/../../.." && pwd)"
TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-omp-install-test.XXXXXX")"
trap 'rm -rf "$TMPROOT"' EXIT

# A forgotten --agent-dir must not reach the real agent directory.
export HOME="$TMPROOT/home"
unset PI_CODING_AGENT_DIR OMP_AGENT_DIR
mkdir -p "$HOME"

PASS=0
FAIL=0
check() { # check <desc> <expected> <actual>
  if [ "$2" = "$3" ]; then
    PASS=$((PASS + 1))
    printf 'ok      - %s\n' "$1"
  else
    FAIL=$((FAIL + 1))
    printf 'FAIL    - %s (expected [%s], got [%s])\n' "$1" "$2" "$3"
  fi
}

# Every path under $1 with its type, mode, mtime, size and link target.
snapshot() { find "$1" -printf '%p %y %m %T@ %s %l\n' | LC_ALL=C sort; }

# run_check <installer> <agent-dir> — sets rc and out, and asserts the agent
# directory (its parent, so a created directory shows too) is unchanged.
run_check() {
  local before parent
  parent="$(dirname "$2")"
  before="$(snapshot "$parent")"
  out="$("$1" --check --agent-dir "$2" 2>&1)"
  rc=$?
  check "$3: --check leaves the file system unchanged" "$before" "$(snapshot "$parent")"
}

lines() { printf '%s\n' "$out" | grep -c -- "$1"; }

for spec in \
  "kb-memory/hooks/install-omp-hooks.sh 3 extensions/kb-memory.ts" \
  "kb-code/hooks/install-omp-hook.sh 2 extensions/kb-code.ts"; do
  # shellcheck disable=SC2086
  set -- $spec
  installer="$PLUGINS_DIR/$1"
  targets="$2"
  first="$3"
  name="$(basename "$1")"
  agent="$TMPROOT/$name/agent"
  mkdir -p "$TMPROOT/$name"

  run_check "$installer" "$agent" "$name, nothing installed"
  check "$name, nothing installed: exit 1" 1 "$rc"
  check "$name, nothing installed: every target is missing" "$targets" "$(lines ' missing ')"

  "$installer" --agent-dir "$agent" >"$TMPROOT/install.log" 2>&1
  check "$name: the install itself succeeds" 0 "$?"
  run_check "$installer" "$agent" "$name, installed"
  check "$name, installed: exit 0" 0 "$rc"
  check "$name, installed: every target is installed" "$targets" "$(lines ' installed ')"

  # Somebody else's file on one target.
  rm "$agent/$first"
  echo "// mine" >"$agent/$first"
  run_check "$installer" "$agent" "$name, foreign file"
  check "$name, foreign file: exit 1" 1 "$rc"
  check "$name, foreign file: one target is foreign" 1 "$(lines ' foreign ')"
  check "$name, foreign file: the others are installed" "$((targets - 1))" "$(lines ' installed ')"

  # --check wins over --uninstall: it never writes.
  before="$(snapshot "$TMPROOT/$name")"
  "$installer" --check --uninstall --agent-dir "$agent" >/dev/null 2>&1
  check "$name: --check --uninstall removes nothing" "$before" "$(snapshot "$TMPROOT/$name")"
done

echo
echo "== $PASS passed, $FAIL failed =="
[ "$FAIL" -eq 0 ]
