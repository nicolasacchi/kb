#!/usr/bin/env bash
# Public-repo leak gate.
#
# Looks for a private extended-regex that names things which must never reach
# this public repo, in three places:
#   1. the content of the WHOLE tracked tree (root files and scripts/ included);
#   2. the NAMES of the tracked files;
#   3. the messages of the commits a pull request or a push adds. Sign-off and
#      co-author lines are left out: they are the public identity of the author,
#      and the DCO check demands them.
#
# The pattern list is itself private (it names private projects), so it is NOT
# in the repository. It arrives in the environment:
#
#   PUBLIC_GATE_PATTERNS   an extended regex (grep -E syntax)
#   PUBLIC_GATE_REQUIRED   "1" => push to main: an empty/unset pattern is a
#                          FAILURE. Anything else => skip with a notice (fork
#                          PRs and Dependabot PRs cannot read repository
#                          secrets).
#   PUBLIC_GATE_BASE       the commit before the ones to check (the base of the
#                          pull request, the previous head of main). Empty: no
#                          messages are checked, and the run says so.
#
# WHAT IT PRINTS. Never the pattern, never the matched text. On a pull request:
# where to look (file:line; the position of a file name in `git ls-files`; the
# commit). On main only HOW MANY hits: what is on main is public already, and a
# public log must not point a reader to the exact private line. Run the script
# locally with the pattern to see the places. The shell never runs with xtrace,
# and git's own stderr is discarded (an invalid regex would otherwise be echoed
# back).
#
# Paths in scripts/ci/public-gate.allow (one pathspec per line, `#` comments)
# are excluded from 1: generated or vendored blobs whose bytes match by accident
# (base64 images, lockfile integrity hashes). Keep it to blobs, never to prose.
# A pull request is checked against the list of its BASE, so it cannot excuse
# its own files: a new entry has to be merged first.
#
# NOT seen: binary files, content that a pull request adds and removes again,
# and a pull request that edits this script.
#
# Usage (local): PUBLIC_GATE_PATTERNS='<regex>' [PUBLIC_GATE_BASE=origin/main] scripts/ci/public-gate.sh
set -uo pipefail
set +x

pattern="${PUBLIC_GATE_PATTERNS-}"
required="${PUBLIC_GATE_REQUIRED-0}"
base="${PUBLIC_GATE_BASE-}"
allow_path="scripts/ci/public-gate.allow"

if [ -z "$pattern" ]; then
  if [ "$required" = "1" ]; then
    echo "::error::public gate: PUBLIC_GATE_PATTERNS is empty, and this run requires it (push to main). Set the repository secret."
    exit 1
  fi
  echo "::notice::public gate skipped: PUBLIC_GATE_PATTERNS is not available to this run (fork or Dependabot PR). It is enforced on push to main."
  exit 0
fi

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$here/../.." || exit 2

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

broken() { # broken <what failed>: nothing may read as clean after this
  echo "::error::public gate: $1. Nothing was checked."
  exit 2
}
grep_failed="grep failed - most likely the pattern is not a valid extended regex"

if [ -n "$base" ] && ! git rev-parse --verify --quiet "${base}^{commit}" >/dev/null; then
  broken "the base commit is not in this checkout (fetch the full history)"
fi

# The exclusion list: the base's for a pull request, else the tree's own.
: > "$work/allow"
if [ -n "$base" ] && [ "$required" != "1" ]; then
  if git cat-file -e "${base}:${allow_path}" 2>/dev/null; then
    git show "${base}:${allow_path}" > "$work/allow" || broken "the exclusion list of the base cannot be read"
  fi
elif [ -f "$allow_path" ]; then
  cat "$allow_path" > "$work/allow"
fi
excludes=()
while IFS= read -r line || [ -n "$line" ]; do
  line="${line%%#*}"
  line="$(echo "$line" | tr -d '[:space:]')"
  [ -n "$line" ] && excludes+=(":(exclude)$line")
done < "$work/allow"

# ---- 1. content ----------------------------------------------------------------
git grep -nIE -e "$pattern" -- . "${excludes[@]}" 2>/dev/null | cut -d: -f1,2 > "$work/content"
rc=${PIPESTATUS[0]}
[ "$rc" -le 1 ] || broken "git $grep_failed"

# ---- 2. file names -------------------------------------------------------------
# As `<position>:<name>` first, positions only in the end: the name of a hit IS
# matched text.
git -c core.quotePath=false ls-files > "$work/files" || broken "git ls-files failed"
grep -nE -e "$pattern" "$work/files" 2>/dev/null | cut -d: -f1 > "$work/names"
rc=${PIPESTATUS[0]}
[ "$rc" -le 1 ] || broken "$grep_failed"

# ---- 3. commit messages ----------------------------------------------------------
: > "$work/commits"
checked=0
if [ -n "$base" ]; then
  git rev-list "${base}..HEAD" > "$work/range" || broken "the commits since the base cannot be listed"
  while IFS= read -r commit; do
    checked=$((checked + 1))
    git log -1 --format=%B "$commit" > "$work/message" || broken "a commit message cannot be read"
    grep -viE '^(signed-off-by|co-authored-by|acked-by|reviewed-by|tested-by|reported-by):' "$work/message" > "$work/body"
    grep -E -e "$pattern" "$work/body" >/dev/null 2>&1
    rc=$?
    [ "$rc" -le 1 ] || broken "$grep_failed"
    [ "$rc" -eq 1 ] || printf '%s\n' "${commit:0:12}" >> "$work/commits"
  done < "$work/range"
fi

# ---- the verdict -----------------------------------------------------------------
count() { wc -l < "$work/$1" | tr -d ' '; }
n_content="$(count content)"
n_names="$(count names)"
n_commits="$(count commits)"

if [ "$n_content$n_names$n_commits" != 000 ]; then
  echo "::error::public gate: $n_content line(s), $n_names file name(s) and $n_commits commit message(s) match the private pattern list."
  if [ "$required" = "1" ]; then
    echo "The places are not printed for main. To see them, run scripts/ci/public-gate.sh locally with PUBLIC_GATE_PATTERNS set."
    exit 1
  fi
  if [ "$n_content" != 0 ]; then
    echo "Lines (file:line):"
    # A path that matches would print matched text.
    grep -vE -e "$pattern" "$work/content" | sed 's/^/  /'
    hidden="$(grep -cE -e "$pattern" "$work/content")"
    [ "$hidden" = 0 ] || echo "  and $hidden in files whose name matches too"
  fi
  if [ "$n_names" != 0 ]; then
    echo "File names (position in \`git ls-files\`; show one with: git ls-files | sed -n <N>p):"
    sed 's/^/  /' "$work/names"
  fi
  if [ "$n_commits" != 0 ]; then
    echo "Commit messages:"
    sed 's/^/  /' "$work/commits"
  fi
  exit 1
fi

if [ -n "$base" ]; then messages="$checked commit message(s)"; else messages="no commit messages (PUBLIC_GATE_BASE is not set)"; fi
echo "public gate: clean (whole tracked tree, all file names, $messages, ${#excludes[@]} allow-listed path(s))."
