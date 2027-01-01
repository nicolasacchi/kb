#!/usr/bin/env bash
# check-plugin-versions.sh BASE — a plugin whose files differ between BASE and
# HEAD has another version in its plugin.json. `claude plugin update` compares
# versions only, so without a new one the change never reaches an installed
# plugin. A plugin's tests are not counted: they change nothing for who has it.
#
#   scripts/check-plugin-versions.sh origin/main   check the commits of a branch
#   scripts/check-plugin-versions.sh --self-test   prove that it fails (scratch repo)
#
# A step of .github/workflows/repo-hygiene.yml, on pull requests.
set -euo pipefail

version_at() { # version_at <rev> <plugin.json>: empty when it is not there
  git cat-file -e "$1:$2" 2>/dev/null || return 0
  git show "$1:$2" | python3 -I -c 'import json, sys; print(json.load(sys.stdin)["version"])'
}

check() {
  local base="$1" bad=0 changed name file was now
  base="$(git rev-parse --verify --quiet "$base^{commit}")" || { echo "::error::no such base: $1"; return 1; }
  changed="$(git diff --name-only --no-renames "$base" HEAD -- plugins ':(exclude,glob)plugins/*/**/tests/**')"
  for name in $(printf '%s\n' "$changed" | cut -d/ -f2 | sort -u); do
    file="plugins/$name/.claude-plugin/plugin.json"
    was="$(version_at "$base" "$file")" || return 1
    now="$(version_at HEAD "$file")" || return 1
    if [ -n "$now" ] && [ "$was" = "$now" ]; then
      echo "::error file=$file::plugins/$name changed and its version is still $now; raise it, or an installed plugin never gets the change"
      bad=1
    fi
  done
  return "$bad"
}

self_test() {
  local rc
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT # not local: read at the exit
  cd "$work"
  git init -q .
  git config user.name t
  git config user.email t@example.invalid
  put() { mkdir -p "$(dirname "$1")"; printf '%s\n' "$2" >"$1"; }
  save() { git add . && git commit -q -m x; }
  expect() { # expect <0|1> <label>: what the last commit gives
    rc=0
    (check 'HEAD^1') >/dev/null 2>&1 || rc=$?
    [ "$rc" = "$1" ] || { echo "SELFTEST FAIL: $2 (exit $rc)"; exit 1; }
  }
  put plugins/a/.claude-plugin/plugin.json '{"version": "1"}'
  put plugins/a/hooks/h.sh one
  save
  put plugins/a/hooks/h.sh two
  save
  expect 1 "a hook changed, the version did not"
  put plugins/a/hooks/h.sh three
  put plugins/a/.claude-plugin/plugin.json '{"version": "2"}'
  save
  expect 0 "both changed"
  put plugins/a/hooks/tests/t.sh one
  put README.md one
  save
  expect 0 "only a test and a file elsewhere"
  put plugins/b/.claude-plugin/plugin.json '{"version": "1"}'
  save
  expect 0 "a new plugin"
  rm -r plugins/b
  save
  expect 0 "a plugin that is gone"
  if (check nowhere) >/dev/null 2>&1; then echo "SELFTEST FAIL: an unknown base passes"; exit 1; fi
  echo "ok: check-plugin-versions self-test"
}

case "${1:?usage: check-plugin-versions.sh BASE | --self-test}" in
  --self-test) self_test ;;
  *) check "$1" ;;
esac
