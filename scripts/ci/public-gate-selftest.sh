#!/usr/bin/env bash
# Self-test for scripts/ci/public-gate.sh (run by `just ci-selfcheck`).
#
# The gate's whole value is a few promises: an empty pattern is only OK when
# the run does not require one, an invalid regex is a hard failure (never "no
# hits"), the pattern and the matched text never reach the log, a log of main
# does not even say where a hit is, file names and commit messages count, and a
# pull request cannot excuse its own files. Each is asserted against a scratch
# git repo that carries a copy of the script (the script greps the repo it
# lives in).
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/scripts/ci"
cp "$here/public-gate.sh" "$work/scripts/ci/"
cd "$work" || exit 1
git init -q .
git config user.email t@example.invalid
git config user.name t
git config commit.gpgsign false
printf 'harmless line\nthis has SECRETWORD42 inside\n' > leak.txt
printf 'clean\n' > clean.txt
git add -A && git commit -q -m fixture

fail=0
run() { # run <label> <want-rc> <env...> ; sets OUT
  local label="$1" want="$2"; shift 2
  OUT="$(env -u PUBLIC_GATE_BASE "$@" bash scripts/ci/public-gate.sh 2>&1)"; local rc=$?
  if [ "$rc" -ne "$want" ]; then
    echo "SELFTEST FAIL: $label: want exit $want, got $rc" >&2; echo "$OUT" >&2; fail=1
  else
    echo "ok: $label (exit $rc)"
  fi
}
says() { # says <label> <text>
  case "$OUT" in *"$2"*) ;; *) echo "SELFTEST FAIL: $1: the output lacks '$2'" >&2; echo "$OUT" >&2; fail=1 ;; esac
}
hides() { # hides <label> <text>
  case "$OUT" in *"$2"*) echo "SELFTEST FAIL: $1: the output holds '$2'" >&2; echo "$OUT" >&2; fail=1 ;; esac
}
secret='PUBLIC_GATE_PATTERNS=SECRETWORD[0-9]+'
pr='PUBLIC_GATE_REQUIRED=0'
main='PUBLIC_GATE_REQUIRED=1'

run "empty pattern, not required -> skip" 0 PUBLIC_GATE_PATTERNS= "$pr"
says "skip" skipped
run "empty pattern, required -> FAIL" 1 PUBLIC_GATE_PATTERNS= "$main"
run "unset pattern, required -> FAIL" 1 -u PUBLIC_GATE_PATTERNS "$main"
run "invalid regex -> exit 2, nothing checked" 2 'PUBLIC_GATE_PATTERNS=SECRETWORD(' "$main"
hides "invalid pattern" SECRETWORD

run "a hit on a pull request -> exit 1" 1 "$secret" "$pr"
says "hit on a pull request" leak.txt:2
hides "hit on a pull request" SECRETWORD
hides "hit on a pull request" "this has"
run "a hit on main -> exit 1" 1 "$secret" "$main"
says "hit on main" "1 line(s)"
hides "hit on main" leak.txt
hides "hit on main" SECRETWORD
run "no hit -> clean" 0 'PUBLIC_GATE_PATTERNS=NOSUCHTHING[0-9]+' "$main"

# ---- the exclusion list ----------------------------------------------------------
before="$(git rev-parse HEAD)"
printf '# blobs\nleak.txt\n' > scripts/ci/public-gate.allow
git add -A && git commit -q -m allow
run "allow-listed blob is excluded on main" 0 "$secret" "$main" PUBLIC_GATE_BASE="$before"
run "a pull request cannot add its own exclusion" 1 "$secret" "$pr" PUBLIC_GATE_BASE="$before"
says "own exclusion" leak.txt:2
listed="$(git rev-parse HEAD)"
rm scripts/ci/public-gate.allow
git add -A && git commit -q -m "drop the list"
run "the exclusion list of the base counts" 0 "$secret" "$pr" PUBLIC_GATE_BASE="$listed"
run "an unknown base is an error, not a pass" 2 "$secret" "$pr" PUBLIC_GATE_BASE=0123456789abcdef0123456789abcdef01234567

# ---- file names --------------------------------------------------------------------
git rm -q leak.txt && git commit -q -m "no leak"
start="$(git rev-parse HEAD)"
printf 'clean\n' > "about-SECRETWORD7.txt"
git add -A && git commit -q -m "a file"
run "a file name is a hit" 1 "$secret" "$pr" PUBLIC_GATE_BASE="$start"
says "file name" "1 file name(s)"
says "file name" "$(printf '\n  1')"
hides "file name" SECRETWORD
hides "file name" about-
run "a file name on main is counted, not placed" 1 "$secret" "$main" PUBLIC_GATE_BASE="$start"
hides "file name on main" ls-files
printf 'also SECRETWORD8\n' > "about-SECRETWORD7.txt"
git add -A && git commit -q -m "content too"
run "a content hit does not print a matching file name" 1 "$secret" "$pr" PUBLIC_GATE_BASE="$start"
says "content under a matching name" "and 1 in files whose name matches too"
hides "content under a matching name" SECRETWORD
git rm -q "about-SECRETWORD7.txt" && git commit -q -m "gone"

# ---- commit messages ---------------------------------------------------------------
start="$(git rev-parse HEAD)"
git commit -q --allow-empty -m "$(printf 'a change\n\nSigned-off-by: SECRETWORD9 <x@example.invalid>\nCo-Authored-By: SECRETWORD9 <x@example.invalid>')"
run "sign-off and co-author lines are the author's identity" 0 "$secret" "$pr" PUBLIC_GATE_BASE="$start"
says "messages" "1 commit message(s)"
git commit -q --allow-empty -m "$(printf 'a change\n\nfor SECRETWORD9')"
hit="$(git rev-parse HEAD)"
run "a commit message is a hit" 1 "$secret" "$pr" PUBLIC_GATE_BASE="$start"
says "commit message" "${hit:0:12}"
hides "commit message" SECRETWORD
run "a commit message on main is counted, not placed" 1 "$secret" "$main" PUBLIC_GATE_BASE="$start"
hides "commit message on main" "${hit:0:12}"
run "commits before the base are not checked again" 0 "$secret" "$pr" PUBLIC_GATE_BASE="$hit"
run "without a base the run says that no message was checked" 0 "$secret" "$main"
says "no base" "no commit messages"
exit "$fail"
