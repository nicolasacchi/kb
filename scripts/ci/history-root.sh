#!/usr/bin/env bash
# The history of this repository has exactly one root, the one in scripts/ci/history-root.txt.
# A branch made from an old copy of the project has another root: such a branch must not come in.
# Needs the whole history (fetch-depth: 0). Any doubt is a failure.
set -uo pipefail
want=$(tr -d '[:space:]' < scripts/ci/history-root.txt) || exit 1
[ "${#want}" = 40 ] || { echo "::error::history root: no commit id in the file"; exit 1; }
[ "$(git rev-parse --is-shallow-repository)" = false ] || { echo "::error::history root: shallow clone"; exit 1; }
got=$(git rev-list --max-parents=0 "${1:-HEAD}") || { echo "::error::history root: the history cannot be read"; exit 1; }
[ "$got" = "$want" ] || { echo "::error::history root: this branch does not grow from the one root of this repository only"; exit 1; }
echo "history root: ok"
