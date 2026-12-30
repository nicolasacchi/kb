#!/usr/bin/env bash
# install-omp-hooks.sh — wire kb memory into Oh My Pi (omp) by symlinking
# hooks/kb-omp.ts into the omp agent extensions directory, where omp's
# native auto-discovery loads every *.ts as an extension module, AND
# hooks/omp-agents/kb-librarian.md into the omp agents directory, where
# omp discovers every *.md as a task-agent definition. Also symlinks
# hooks/kb-omp-memory-backend.ts alongside kb-omp.ts — a second, independent
# extension that registers kb as a selectable `memory.backend: "kb"` via the
# PROPOSED `pi.registerMemoryBackend` API (a byte-silent no-op on any omp
# build that lacks it, which is every release as of writing; see that
# file's header for the double-coverage note against kb-omp.ts's own lane).
#
# It also links the skills and commands Claude gets from the plugins: each
# plugins/*/skills/<name> with a SKILL.md into <agent-dir>/skills/<name>, and
# each plugins/*/commands/<name>.md into <agent-dir>/commands/<name>.md. The
# list is read from the folders, never written here. omp alone reads these
# two directories. A name already in ~/.agents (which other agents read too)
# or in the agent directory is left as it is.
#
# The symlink (not a copy) is deliberate: omp's extension loader resolves
# the entry's realpath before importing and cache-busts on mtime, so edits
# to this repo propagate to the next session with no reinstall — the same
# operator-managed relationship ~/.config/opencode/plugin/kb-memory.ts has.
# Agent definitions are re-read per dispatch, so the same holds for them.
#
# Idempotent; backs up any pre-existing different extension or agent file (a
# skill or command of somebody else's is never moved); --uninstall removes
# only what this script installed.
#
# Usage:
#   plugins/kb-memory/hooks/install-omp-hooks.sh [--agent-dir DIR] [--check]
#   plugins/kb-memory/hooks/install-omp-hooks.sh --uninstall [--agent-dir DIR]
#
# --check reports each target as installed, missing, foreign or already
# there (in ~/.agents), writes nothing, and exits 1 when an install is needed.
#
# The extension shells out to its sibling scripts (kb-recall.sh,
# kb-wake.sh, kb-capture-omp.sh, kb-distill-nudge-omp.sh, kb-beat*.sh) via
# the resolved symlink target's directory, so it keeps working if THIS REPO
# moves; re-run after moving to refresh nothing — only the symlink source
# matters, which is inside the same directory tree anyway.
set -eu

AGENT_DIR="${PI_CODING_AGENT_DIR:-${OMP_AGENT_DIR:-$HOME/.omp/agent}}"
HERE="$(cd "$(dirname "$0")" && pwd)"
SRC="$HERE/kb-omp.ts"
TARGET_NAME="kb-memory.ts"
BACKEND_SRC="$HERE/kb-omp-memory-backend.ts"
BACKEND_TARGET_NAME="kb-memory-backend.ts"
AGENT_SRC="$HERE/omp-agents/kb-librarian.md"
AGENT_TARGET_NAME="kb-librarian.md"
PLUGINS="$(cd "$HERE/../.." && pwd)"

usage() {
  sed -n '2,41p' "$0" | sed 's/^# \{0,1\}//'
  exit "${1:-0}"
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --agent-dir) AGENT_DIR="$2"; shift 2 ;;
    --uninstall) UNINSTALL=1; shift ;;
    --check) CHECK=1; shift ;;
    -h|--help) usage 0 ;;
    *) echo "install-omp-hooks.sh: unknown option: $1" >&2; usage 1 ;;
  esac
done

EXT_DIR="$AGENT_DIR/extensions"
TARGET="$EXT_DIR/$TARGET_NAME"
BACKEND_TARGET="$EXT_DIR/$BACKEND_TARGET_NAME"
AGENTS_DIR="$AGENT_DIR/agents"
AGENT_TARGET="$AGENTS_DIR/$AGENT_TARGET_NAME"
SKILLS_DIR="$AGENT_DIR/skills"
COMMANDS_DIR="$AGENT_DIR/commands"
BACKEND_NOTE="omp: note — the memory-backend extension does nothing on omp 19.9.0 (that omp has no pi.registerMemoryBackend); memory works through the hooks of the first extension."

is_ours() { # <path> <src> -> 0 when <path> is our symlink to <src>
  [ -L "$1" ] && [ "$(readlink -f "$1")" = "$(readlink -f "$2")" ]
}

# check_one <src> <target> <what> — read-only; 0 when <target> is our symlink.
check_one() {
  if is_ours "$2" "$1"; then
    echo "omp: $3 installed — $2"
    return 0
  fi
  if [ -e "$2" ] || [ -L "$2" ]; then
    echo "omp: $3 foreign — $2 is not our symlink to $1 (an install backs it up)"
  else
    echo "omp: $3 missing — $2"
  fi
  return 1
}

# link_one <src> <dir> <target> <what> — idempotent symlink install,
# backing up anything already sitting on the target path.
link_one() {
  src="$1"; dir="$2"; target="$3"; what="$4"
  if is_ours "$target" "$src"; then
    echo "omp: $what already installed — $target -> $(readlink "$target")"
    return 0
  fi
  mkdir -p "$dir"
  if [ -e "$target" ] || [ -L "$target" ]; then
    backup="$target.bak.$(date -u +%Y%m%dT%H%M%SZ)"
    mv "$target" "$backup"
    echo "omp: backed up existing $what to $backup"
  fi
  ln -s "$src" "$target"
  echo "omp: installed $what $target -> $src"
}

# unlink_one <src> <dir> <target> <what> — removes ONLY our own symlink.
unlink_one() {
  src="$1"; dir="$2"; target="$3"; what="$4"
  if [ ! -e "$target" ] && [ ! -L "$target" ]; then
    echo "omp: $target not installed — nothing to uninstall."
    return 0
  fi
  if is_ours "$target" "$src"; then
    rm -f "$target"
    rmdir "$dir" 2>/dev/null || true
    echo "omp: removed $what $target"
    return 0
  fi
  echo "omp: refusing to remove $target — not installed by this script." >&2
  return 1
}

# The skills and commands of every plugin, one "<kind> <name> <source>" per
# line, tab separated. <name> is the entry's name in skills/ or commands/.
list_entries() {
  for f in "$PLUGINS"/*/skills/*/SKILL.md; do
    [ -f "$f" ] || continue
    d="${f%/SKILL.md}"
    printf 'skill\t%s\t%s\n' "${d##*/}" "$d"
  done
  for f in "$PLUGINS"/*/commands/*.md; do
    [ -f "$f" ] || continue
    printf 'command\t%s\t%s\n' "${f##*/}" "$f"
  done
}

# A dangling link to the same entry of another checkout (this repo moved).
is_stale() { # <path> <kind> <name>
  [ -L "$1" ] && [ ! -e "$1" ] || return 1
  case "$(readlink "$1")" in
    */plugins/*/"$2"s/"$3") return 0 ;;
  esac
  return 1
}

# entry_state <kind> <name> <src> — sets STATE and WHERE:
#   installed  our link is in the agent directory
#   stale      our link, pointing at a checkout that is gone
#   foreign    something else has the name in the agent directory
#   taken      something else has the name in ~/.agents or ~/.agent
#   shared     the same entry is already linked there
#   missing    nothing has the name
entry_state() {
  WHERE="$AGENT_DIR/$1s/$2"
  if is_ours "$WHERE" "$3"; then STATE=installed; return 0; fi
  if is_stale "$WHERE" "$1" "$2"; then
    stale=1
  elif [ -e "$WHERE" ] || [ -L "$WHERE" ]; then
    STATE=foreign; return 0
  else
    stale=0
  fi
  same=""
  for shared in "$HOME/.agents/$1s/$2" "$HOME/.agent/$1s/$2"; do
    [ -e "$shared" ] || continue
    if [ "$(readlink -f "$shared")" = "$(readlink -f "$3")" ]; then
      same="$shared"
    else
      STATE=taken; WHERE="$shared"; return 0
    fi
  done
  if [ -n "$same" ]; then STATE=shared; WHERE="$same"; return 0; fi
  if [ "$stale" = 1 ]; then STATE=stale; else STATE=missing; fi
}

check_entries() { # 0 unless an install would add one
  missing=0
  while IFS="$(printf '\t')" read -r kind name src; do
    # A checkout with the hooks alone has no entries: one empty line.
    [ -n "$name" ] || continue
    entry_state "$kind" "$name" "$src"
    case "$STATE" in
      installed) echo "omp: $kind $name installed — $WHERE" ;;
      shared) echo "omp: $kind $name already there — $WHERE" ;;
      foreign|taken) echo "omp: $kind $name foreign — $WHERE is not ours; left alone" ;;
      *) echo "omp: $kind $name missing — $WHERE"; missing=1 ;;
    esac
  done <<EOF
$(list_entries)
EOF
  return "$missing"
}

install_entries() {
  while IFS="$(printf '\t')" read -r kind name src; do
    # A checkout with the hooks alone has no entries: one empty line.
    [ -n "$name" ] || continue
    entry_state "$kind" "$name" "$src"
    case "$STATE" in
      shared) echo "omp: $kind $name already there — $WHERE" ;;
      foreign|taken) echo "omp: $kind $name left alone — $WHERE is not ours" ;;
      *)
        [ "$STATE" != stale ] || rm -f "$WHERE"
        link_one "$src" "$AGENT_DIR/${kind}s" "$AGENT_DIR/${kind}s/$name" "$kind $name"
        ;;
    esac
  done <<EOF
$(list_entries)
EOF
}

# Removes our links only: those to an entry of this checkout (also one that has
# since left it), and stale ones to another checkout.
uninstall_entries() {
  while IFS="$(printf '\t')" read -r kind name src; do
    # A checkout with the hooks alone has no entries: one empty line.
    [ -n "$name" ] || continue
    entry_state "$kind" "$name" "$src"
    case "$STATE" in
      installed) unlink_one "$src" "$AGENT_DIR/${kind}s" "$WHERE" "$kind $name" ;;
      *) is_stale "$AGENT_DIR/${kind}s/$name" "$kind" "$name" && rm -f "$AGENT_DIR/${kind}s/$name" || true ;;
    esac
  done <<EOF
$(list_entries)
EOF
  for link in "$SKILLS_DIR"/* "$COMMANDS_DIR"/*; do
    [ -L "$link" ] || continue
    case "$(readlink "$link")" in
      "$PLUGINS"/*) rm -f "$link"; echo "omp: removed $link" ;;
    esac
  done
  rmdir "$SKILLS_DIR" "$COMMANDS_DIR" 2>/dev/null || true
}

if [ "${CHECK:-0}" = 1 ]; then
  rc=0
  check_one "$SRC" "$TARGET" "extension" || rc=1
  check_one "$BACKEND_SRC" "$BACKEND_TARGET" "memory-backend extension" || rc=1
  check_one "$AGENT_SRC" "$AGENT_TARGET" "task agent" || rc=1
  check_entries || rc=1
  echo "$BACKEND_NOTE"
  exit "$rc"
fi

if [ "${UNINSTALL:-0}" = 1 ]; then
  rc=0
  unlink_one "$SRC" "$EXT_DIR" "$TARGET" "extension" || rc=1
  unlink_one "$BACKEND_SRC" "$EXT_DIR" "$BACKEND_TARGET" "memory-backend extension" || rc=1
  unlink_one "$AGENT_SRC" "$AGENTS_DIR" "$AGENT_TARGET" "task agent" || rc=1
  uninstall_entries
  exit "$rc"
fi

[ -f "$SRC" ] || { echo "install-omp-hooks.sh: missing $SRC" >&2; exit 1; }
[ -f "$BACKEND_SRC" ] || { echo "install-omp-hooks.sh: missing $BACKEND_SRC" >&2; exit 1; }
[ -f "$AGENT_SRC" ] || { echo "install-omp-hooks.sh: missing $AGENT_SRC" >&2; exit 1; }

link_one "$SRC" "$EXT_DIR" "$TARGET" "extension"
link_one "$BACKEND_SRC" "$EXT_DIR" "$BACKEND_TARGET" "memory-backend extension"
link_one "$AGENT_SRC" "$AGENTS_DIR" "$AGENT_TARGET" "task agent"
install_entries

echo "omp: loads on the NEXT session start (extensions load at startup)."
echo "omp: kb tools = kb_context, kb_recall, kb_remember, kb_why, kb_search, kb_slate_open, kb_slate_delta, kb_slate_post, kb_slate_show, kb_slate_history, kb_slate_stats, kb_slate_ls, kbcode_search, kbcode_usages, kbcode_why, kbcode_pack; commands = /kb-context, /kb-desk, /kb-slate, /kb-distill and the plugins' own, linked above; kill switch = --kb-off."
echo "$BACKEND_NOTE"
echo "omp: sessions corpus gate: KB_SESSIONS_DIR=${KB_SESSIONS_DIR:-$HOME/kb/sessions} (export it in your shell profile if you use another dir)."
