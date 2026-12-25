#!/usr/bin/env bash
# install-git-trailer.sh — per-repo installer for the kb-memory
# Kb-Session commit trailer (W0.3).
#
# Copies git-dispatch/ (the fail-open passthrough dispatcher farm next to
# this script) to a stable per-user directory,
#   ${XDG_DATA_HOME:-~/.local/share}/kb/git-dispatch
# and sets `core.hooksPath` (a LOCAL, per-repo git config key — this script
# never touches global config) on each given repo to point there. The copy
# matters: git runs NO hook at all, not even the repo's own, when
# core.hooksPath names a directory that does not exist, and a checkout or a
# versioned plugin directory can go away.
#
# While core.hooksPath is set, git ignores the repo's own `.git/hooks`. The
# dispatcher runs them instead, for every hook name it has an entry for. The
# installer refuses, and changes nothing in the repo, when a hook would stop
# running anyway: an own hook the dispatcher has no entry for, or a
# core.hooksPath that already points somewhere else (local or global — e.g. a
# Husky-style JS hooks manager).
#
# Idempotent. Re-run it to refresh the copy after an update, or to repair a
# repo that still points at an earlier location of the farm, existing or not.
# `--uninstall` clears core.hooksPath; the copy stays, other repos may use it.
#
# Usage:
#   install-git-trailer.sh <repo-path>...
#   install-git-trailer.sh --uninstall <repo-path>...
set -u

self_dir="$(cd "$(dirname "$0")" && pwd)"
src_dir="$self_dir/git-dispatch"
case "${XDG_DATA_HOME:-}" in
  /*) data_home="$XDG_DATA_HOME" ;;
  *) data_home="${HOME:?}/.local/share" ;;
esac
farm_dir="$data_home/kb/git-dispatch"

# Every name git looks up in the hooks directory (githooks(5)). The farm has no
# entry for reference-transaction and post-index-change on purpose: git runs
# them on every ref update and index write, a process each time for nothing.
# fsmonitor-watchman is not one: core.fsmonitor names its path directly.
GIT_HOOKS="applypatch-msg pre-applypatch post-applypatch pre-commit
  pre-merge-commit prepare-commit-msg commit-msg post-commit pre-rebase
  post-checkout post-merge pre-push pre-receive update proc-receive
  post-receive post-update reference-transaction push-to-checkout pre-auto-gc
  post-rewrite sendemail-validate p4-changelist p4-prepare-changelist
  p4-post-changelist p4-pre-submit post-index-change"

usage() {
  echo "usage: $(basename "$0") [--uninstall] <repo-path>..." >&2
  exit 2
}

# is_ours <core.hooksPath> — a dispatcher farm of ours, wherever an earlier
# install put it. A farm whose directory is gone counts: it is a dead pointer.
is_ours() {
  [ "$1" = "$farm_dir" ] && return 0
  case "$1" in
    /*/git-dispatch) [ ! -e "$1" ] || [ -f "$1/trailer-logic.sh" ] ;;
    *) return 1 ;;
  esac
}

# Copy the farm file by file, each with a rename: repos already point at this
# directory, and git must never find it missing or half written.
publish_farm() {
  mkdir -p "$farm_dir" || return 1
  local f tmp="$farm_dir/.new.$$"
  for f in "$src_dir"/*; do
    if ! { cp -Pp "$f" "$tmp" && mv -f "$tmp" "$farm_dir/$(basename "$f")"; }; then
      rm -f "$tmp"
      return 1
    fi
  done
}

# unchained_hooks <repo> — the repo's own active hooks the farm cannot run.
unchained_hooks() {
  local common name
  common="$(cd "$1" && cd "$(git rev-parse --git-common-dir)" && pwd)" || return 0
  for name in $GIT_HOOKS; do
    if [ -f "$common/hooks/$name" ] && [ -x "$common/hooks/$name" ] && [ ! -e "$src_dir/$name" ]; then
      printf ' %s' "$name"
    fi
  done
}

uninstall=0
if [ "${1:-}" = "--uninstall" ]; then
  uninstall=1
  shift
fi

[ "$#" -ge 1 ] || usage

if [ "$uninstall" -eq 0 ]; then
  if [ ! -d "$src_dir" ]; then
    echo "error: dispatcher dir not found: $src_dir" >&2
    exit 1
  fi
  if ! publish_farm; then
    echo "error: could not copy the dispatcher to $farm_dir" >&2
    exit 1
  fi
fi

status=0
for repo in "$@"; do
  if [ ! -d "$repo" ]; then
    echo "skip: $repo — not a directory"
    status=1
    continue
  fi

  if ! git -C "$repo" rev-parse --git-dir >/dev/null 2>&1; then
    echo "skip: $repo — not a git repository"
    status=1
    continue
  fi

  current="$(git -C "$repo" config --local --get core.hooksPath 2>/dev/null)" || current=""

  if [ "$uninstall" -eq 1 ]; then
    if [ -z "$current" ]; then
      echo "ok (already unset): $repo"
    elif is_ours "$current"; then
      git -C "$repo" config --local --unset core.hooksPath
      echo "uninstalled: $repo (core.hooksPath cleared)"
    else
      echo "skip: $repo — core.hooksPath is '$current' (not ours); leaving it alone"
      status=1
    fi
    continue
  fi

  # The value git uses, from any scope: a global hooks directory is shadowed
  # by a local core.hooksPath just like the repo's own hooks are.
  effective="$(git -C "$repo" config --get core.hooksPath 2>/dev/null)" || effective=""
  if [ -n "$effective" ] && ! is_ours "$effective"; then
    origin="$(git -C "$repo" config --show-origin --get core.hooksPath 2>/dev/null | cut -f1)"
    cat >&2 <<EOF
refuse: $repo already has core.hooksPath = '$effective'
  (set in $origin)
  A different hooks manager is likely installed here (e.g. Husky).
  Overwriting it would silently disable it. Instead, either:
    - point THAT manager's dispatch at our git-dispatch/ directory as
      its own passthrough target ($farm_dir), or
    - merge our prepare-commit-msg trailer logic
      ($farm_dir/trailer-logic.sh) into that manager's config by hand.
EOF
    status=1
    continue
  fi

  unchained="$(unchained_hooks "$repo")"
  if [ -n "$unchained" ]; then
    cat >&2 <<EOF
refuse: $repo has its own hook(s) our dispatcher cannot run:$unchained
  With core.hooksPath set, git would silently stop running them. Instead, call
  the trailer logic from the repo's own prepare-commit-msg hook:
    bash "$farm_dir/trailer-logic.sh" "\$@" </dev/null || true
  If the trailer is already installed here, --uninstall re-enables the hook(s).
EOF
    status=1
    continue
  fi

  if [ "$current" = "$farm_dir" ]; then
    echo "ok (already installed): $repo"
    continue
  fi

  git -C "$repo" config --local core.hooksPath "$farm_dir"
  if [ -n "$current" ]; then
    echo "repaired: $repo -> core.hooksPath=$farm_dir (was $current)"
  else
    echo "installed: $repo -> core.hooksPath=$farm_dir (the repo's own hooks still run)"
  fi
done

exit "$status"
