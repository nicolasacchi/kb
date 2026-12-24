#!/usr/bin/env bash
# Self-test for scripts/dco-check.sh (a step of .github/workflows/repo-hygiene.yml).
#
# Builds a scratch repo and asserts that the check REJECTS an unresolvable
# range, an empty range, a missing sign-off, a sign-off naming someone else and
# sign-off text outside the trailer block, and ACCEPTS a matching one. The
# Dependabot exception is pinned from both sides. A check that passes having
# read no commit goes red here.
set -euo pipefail
check="$(cd "$(dirname "$0")/.." && pwd)/dco-check.sh"
work="$(mktemp -d)"
out="$(mktemp)"
trap 'rm -rf "$work" "$out"' EXIT
cd "$work"
git init -q .
git config user.name "Test Author"
git config user.email "author@example.invalid"
git commit -q --allow-empty -m "base"
base="$(git rev-parse HEAD)"

expect() {  # expect <pass|fail> <label> <base> <head>
  local want="$1" label="$2" b="$3" h="$4" rc=0
  BASE_SHA="$b" HEAD_SHA="$h" "$check" >"$out" 2>&1 || rc=$?
  if [ "$want" = pass ] && [ "$rc" -ne 0 ]; then
    echo "SELFTEST FAIL: '$label' should pass, exited $rc"; cat "$out"; exit 1
  fi
  if [ "$want" = fail ] && [ "$rc" -eq 0 ]; then
    echo "SELFTEST FAIL: '$label' should be rejected but passed (vacuous pass?)"; cat "$out"; exit 1
  fi
  echo "ok: $label ($want, exit $rc)"
}

# 1. matching sign-off -> accepted
git commit -q --allow-empty -s -m "good commit"
good="$(git rev-parse HEAD)"
expect pass "matching sign-off" "$base" "$good"

# 2. unresolvable base -> must FAIL, not pass with zero commits
expect fail "unresolvable base sha" "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef" "$good"

# 3. empty range -> must FAIL
expect fail "empty range" "$good" "$good"

# 4. no sign-off -> rejected
git commit -q --allow-empty -m "unsigned commit"
unsigned="$(git rev-parse HEAD)"
expect fail "missing sign-off" "$good" "$unsigned"

# 5. sign-off naming someone else -> rejected
git commit -q --allow-empty -m "forged

Signed-off-by: Someone Else <else@example.invalid>"
forged="$(git rev-parse HEAD)"
expect fail "sign-off by another person" "$unsigned" "$forged"

# 6. sign-off text only in the body, not a trailer -> rejected
git commit -q --allow-empty -m "pasted

here is a log excerpt: Signed-off-by: Test Author <author@example.invalid> and more text
still body"
pasted="$(git rev-parse HEAD)"
expect fail "sign-off text outside the trailer block" "$forged" "$pasted"

# 7. the Dependabot exception (scripts/dco-check.sh): authored as
#    the noreply bot address, signed as support@github.com -> ACCEPTED
git commit -q --allow-empty --author="dependabot[bot] <49699333+dependabot[bot]@users.noreply.github.com>" -m "bump x

Signed-off-by: dependabot[bot] <support@github.com>"
dep="$(git rev-parse HEAD)"
expect pass "dependabot author with its support@github.com sign-off" "$pasted" "$dep"

# 8. near miss: the same sign-off on a bot-lookalike author with a
#    different numeric id -> REJECTED (the exception names one pair)
git commit -q --allow-empty --author="dependabot[bot] <12345+dependabot[bot]@users.noreply.github.com>" -m "bump y

Signed-off-by: dependabot[bot] <support@github.com>"
lookalike="$(git rev-parse HEAD)"
expect fail "dependabot-lookalike author id" "$dep" "$lookalike"

# 9. near miss: a HUMAN author with the support@github.com sign-off
#    -> REJECTED
git commit -q --allow-empty -m "human

Signed-off-by: dependabot[bot] <support@github.com>"
human="$(git rev-parse HEAD)"
expect fail "human author signed off as dependabot" "$lookalike" "$human"
