#!/usr/bin/env bash
# test-omp-install.sh — `--check` of the two omp hook installers
# (plugins/kb-memory/hooks/install-omp-hooks.sh and
# plugins/kb-code/hooks/install-omp-hook.sh) reports and writes nothing, and
# install-omp-hooks.sh links every skill and command of the plugins.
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

# The skills and commands the folders hold: the installer's list is never fixed.
n_skills=$(find "$PLUGINS_DIR" -path '*/skills/*/SKILL.md' | wc -l)
n_commands=$(find "$PLUGINS_DIR" -path '*/commands/*.md' | wc -l)

for spec in \
  "kb-memory/hooks/install-omp-hooks.sh $((3 + n_skills + n_commands)) extensions/kb-memory.ts" \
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

# ---------------------------------------------- skills and commands for omp
# On a copy of the plugins, so a new skill can be added to it.
COPY="$TMPROOT/copy"
mkdir -p "$COPY"
cp -R "$PLUGINS_DIR" "$COPY/plugins"
INSTALLER="$COPY/plugins/kb-memory/hooks/install-omp-hooks.sh"
AGENT="$TMPROOT/skills/agent"
SHARED="$HOME/.agents/skills"
mkdir -p "$TMPROOT/skills" "$SHARED"

run() { # run <args...> — sets out and rc
  out="$("$INSTALLER" "$@" --agent-dir "$AGENT" 2>&1)"
  rc=$?
}
points_to() { # <link> <path> -> yes when <link> is a symlink to <path>
  if [ -L "$1" ] && [ "$(readlink -f "$1")" = "$(readlink -f "$2")" ]; then echo yes; else echo no; fi
}
exists() { if [ -e "$1" ] || [ -L "$1" ]; then echo yes; else echo no; fi; }

run
check "fresh install succeeds" 0 "$rc"
unlinked=""
for f in "$COPY"/plugins/*/skills/*/SKILL.md; do
  d="${f%/SKILL.md}"
  [ "$(points_to "$AGENT/skills/${d##*/}" "$d")" = yes ] || unlinked="$unlinked ${d##*/}"
done
for f in "$COPY"/plugins/*/commands/*.md; do
  [ "$(points_to "$AGENT/commands/${f##*/}" "$f")" = yes ] || unlinked="$unlinked ${f##*/}"
done
check "fresh install links every skill and command" "" "$unlinked"
check "the shared skills folder gets nothing" 0 "$(find "$SHARED" -mindepth 1 | wc -l)"

# The closing lines name every tool the extension registers.
missing_tools=""
for t in $(grep -oE 'name: "(kb_|kbcode_)[a-z_]+"' "$COPY/plugins/kb-memory/hooks/kb-omp.ts" | cut -d'"' -f2 | sort -u); do
  printf '%s\n' "$out" | grep -qw -- "$t" || missing_tools="$missing_tools $t"
done
check "the installer names every registered tool" "" "$missing_tools"
check "install says the backend does nothing" 1 "$(lines 'does nothing on omp')"
run --check
check "--check says the backend does nothing" 1 "$(lines 'does nothing on omp')"

before="$(snapshot "$TMPROOT/skills")"
run
check "a second run succeeds" 0 "$rc"
check "a second run changes nothing" "$before" "$(snapshot "$TMPROOT/skills")"

# A skill added to the plugins is reported, then linked.
mkdir -p "$COPY/plugins/kb-memory/skills/kb-new-thing"
printf -- '---\nname: kb-new-thing\ndescription: new\n---\n' >"$COPY/plugins/kb-memory/skills/kb-new-thing/SKILL.md"
run --check
check "new skill: --check exits 1" 1 "$rc"
check "new skill: --check names it" 1 "$(lines 'skill kb-new-thing missing ')"
run
check "new skill: the next run links it" yes "$(points_to "$AGENT/skills/kb-new-thing" "$COPY/plugins/kb-memory/skills/kb-new-thing")"

# Each missing one is named.
rm "$AGENT/skills/kb-distill" "$AGENT/commands/kb-setup.md"
run --check
check "two missing: exit 1" 1 "$rc"
check "two missing: the skill is named" 1 "$(lines 'skill kb-distill missing ')"
check "two missing: the command is named" 1 "$(lines 'command kb-setup.md missing ')"
check "two missing: nothing else is" 2 "$(lines ' missing ')"

# Already there by the shared folder: not linked twice, and not missing.
ln -s "$COPY/plugins/kb-memory/skills/kb-distill" "$SHARED/kb-distill"
run
check "shared link: install succeeds" 0 "$rc"
check "shared link: says already there" 1 "$(lines 'skill kb-distill already there ')"
check "shared link: no second link" no "$(exists "$AGENT/skills/kb-distill")"
run --check
check "shared link: --check exits 0" 0 "$rc"
check "shared link: --check says already there" 1 "$(lines 'skill kb-distill already there ')"

# Somebody else's folder, in either place, is left alone and reported.
rm "$AGENT/skills/kb-audit" "$AGENT/skills/kb-claims"
mkdir -p "$AGENT/skills/kb-audit" "$SHARED/kb-claims"
echo mine >"$AGENT/skills/kb-audit/SKILL.md"
echo mine >"$SHARED/kb-claims/SKILL.md"
run
check "foreign: install succeeds" 0 "$rc"
check "foreign: the agent folder is reported" 1 "$(lines 'skill kb-audit left alone ')"
check "foreign: the shared folder is reported" 1 "$(lines 'skill kb-claims left alone ')"
check "foreign: the agent folder is untouched" mine "$(cat "$AGENT/skills/kb-audit/SKILL.md")"
check "foreign: no backup is made" 0 "$(find "$AGENT/skills" -name '*.bak.*' | wc -l)"
check "foreign: no link beside the shared one" no "$(exists "$AGENT/skills/kb-claims")"
run --check
check "foreign: --check exits 0 (an install would change nothing)" 0 "$rc"
check "foreign: --check reports both" 2 "$(lines ' foreign ')"

# A link left dangling by a moved checkout is ours and is renewed.
rm "$AGENT/skills/kb-verify"
ln -s "$TMPROOT/gone/plugins/x/skills/kb-verify" "$AGENT/skills/kb-verify"
run --check
check "moved checkout: --check reports it missing" 1 "$(lines 'skill kb-verify missing ')"
run
check "moved checkout: the link is renewed" yes "$(points_to "$AGENT/skills/kb-verify" "$COPY/plugins/kb-memory/skills/kb-verify")"

# --uninstall removes our links only, also one whose skill left the plugins.
rm -rf "$COPY/plugins/kb-memory/skills/kb-new-thing"
ln -s "$TMPROOT/elsewhere" "$AGENT/skills/theirs"
run --uninstall
check "uninstall succeeds" 0 "$rc"
check "uninstall leaves the foreign folder" mine "$(cat "$AGENT/skills/kb-audit/SKILL.md")"
check "uninstall leaves a foreign link" yes "$(exists "$AGENT/skills/theirs")"
check "uninstall leaves the shared folder" yes "$(exists "$SHARED/kb-distill")"
check "uninstall removes the link of a removed skill" no "$(exists "$AGENT/skills/kb-new-thing")"
check "uninstall leaves only what is not ours" "kb-audit theirs" "$(find "$AGENT/skills" -mindepth 1 -maxdepth 1 -printf '%f\n' | LC_ALL=C sort | tr '\n' ' ' | sed 's/ $//')"
check "uninstall removes every command" no "$(exists "$AGENT/commands")"

# A checkout with the hooks alone (a sparse one) has no skills to link.
BARE="$TMPROOT/bare/plugins"; mkdir -p "$BARE/kb-memory"
cp -R "$PLUGINS_DIR/kb-memory/hooks" "$BARE/kb-memory/hooks"
for times in once twice; do
  bash "$BARE/kb-memory/hooks/install-omp-hooks.sh" --agent-dir "$TMPROOT/bare-agent" >/dev/null 2>&1
  check "hooks alone, $times: install succeeds" 0 "$?"
done
check "hooks alone: nothing but the hooks is made" "agents extensions" "$(find "$TMPROOT/bare-agent" -mindepth 1 -maxdepth 1 -printf '%f\n' | LC_ALL=C sort | tr '\n' ' ' | sed 's/ $//')"

echo
echo "== $PASS passed, $FAIL failed =="
[ "$FAIL" -eq 0 ]
