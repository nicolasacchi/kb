#!/usr/bin/env bash
# Self-test for scripts/ci/docs-only.sh. Compile-free; run by `just
# ci-selfcheck` (supply-chain job).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
sut="$here/docs-only.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fail=0

regex="$("$sut" --regex)"

expect() { # expect <on|off> <path>: is the path on the allowlist?
  local rc=0
  grep -E "$regex" <<< "$2" >/dev/null || rc=$?
  case "$1 $rc" in
    "on 0"|"off 1") echo "ok: $2 is $1 the allowlist" ;;
    *) echo "SELFTEST FAIL: $2: want it $1 the allowlist (grep exit $rc)" >&2; fail=1 ;;
  esac
}

# 1. every allowlisted path is on it; a near miss is not.
entries="$(sed -n '/^\(PREFIXES\|EXACT\)=(/,/^)/p' "$sut" | grep -o '"[^"]*"' | tr -d '"')"
[ -n "$entries" ] || { echo "SELFTEST FAIL: could not read the script's lists" >&2; exit 1; }
while IFS= read -r p; do
  case "$p" in
    */) expect on "${p}x.md"; expect off "${p%/}x/a.md" ;;
    *)  expect on "$p"; expect off "$p.bak" ;;
  esac
  expect off "sub/$p"
done <<< "$entries"

# 2. no entry is an empty alternative, which would allow every path.
expect off ""
expect off crates/kb-core/src/lib.rs

# 3. paths a job or test CONSUMES must never be docs-only.
for p in README.md CLAUDE.md AGENTS.md THIRD-PARTY-LICENSES.md crates/kb-core/CLAUDE.md web-code/CLAUDE.md \
         docs/README.md docs/architecture-invariants.md docs/configuration.md docs/cli.md docs/api-routes.md \
         docs/http-api.md docs/public-mirror.md docs/web-ui.md docs/kb-code.md docs/protocols.md \
         plugins/kb-memory/skills/kb-verify/SKILL.md plugins/kb-code/README.md .github/workflows/ci.yml \
         justfile scripts/ci/docs-only.sh; do
  expect off "$p"
done
# ...and none of the top-level docs/*.md is allowlisted, whatever is added later.
for f in "$root"/docs/*.md; do
  expect off "docs/$(basename "$f")"
done

# 4. the regex is all it prints: anything else is refused, not read as a verdict.
for args in "" "--names-file x" "--skip-message"; do
  rc=0; out="$("$sut" $args 2>/dev/null)" || rc=$?
  if [ "$rc" = 2 ] && [ -z "$out" ]; then echo "ok: '$args' is refused"; else echo "SELFTEST FAIL: '$args' exited $rc and printed '$out'" >&2; fail=1; fi
done

exit "$fail"
