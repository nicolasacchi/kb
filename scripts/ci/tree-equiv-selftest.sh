#!/usr/bin/env bash
# Self-test of the tree-equivalence promotion decision (BPH-A5): the pure
# decision function over fixtures, plus the structural guarantees around it
# (release.yml still demands main's own push run; no secrets in the promoter).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$here/../.."
python3 -I "$here/tree-equiv.py" --self-test
# release.yml's verify-ci must stay on a green PUSH run: a promotion is for
# deploy speed, never for tagging.
grep -q -- '--event push --status success' "$root/.github/workflows/release.yml" \
  || { echo "release.yml verify-ci no longer requires a push run" >&2; exit 1; }
if grep -q 'tree-equiv\|promote' "$root/.github/workflows/release.yml"; then
  echo "release.yml must not know about promotion" >&2; exit 1
fi
p="$root/.github/workflows/promote-by-tree.yml"
# The promoter triggers on push to main only, never on a pull request.
grep -qE '^on:' "$p"
if grep -nE '^\s+(pull_request|pull_request_target|workflow_run):' "$p"; then
  echo "promote-by-tree.yml must trigger on push to main only" >&2; exit 1
fi
if grep -nE '^[^#]*secrets\.' "$p" | grep -v 'GITHUB_TOKEN'; then
  echo "promote-by-tree.yml must use no secrets" >&2; exit 1
fi
echo "tree-equiv-selftest: ok"
