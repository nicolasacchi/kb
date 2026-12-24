#!/usr/bin/env bash
# BPH-B3 guard: every Playwright spec under tests/e2e must take `test` from the suite's base
# (tests/e2e/test.ts), which fails a spec on any uncaught page error. A spec that imports
# `test` straight from "@playwright/test" silently runs without that guard, so it is refused
# here. Type-only imports and `expect`-only imports from "@playwright/test" are fine.
#
# Usage: scripts/ci/e2e-base-test.sh [dir]   (default: tests/e2e; exit 1 on an offender)
set -uo pipefail
dir="${1:-tests/e2e}"
[ -d "$dir" ] || { echo "e2e-base-test: no such dir: $dir" >&2; exit 2; }
bad=0
while IFS= read -r -d '' f; do
  # Collapse the file so a multi-line import is one line, then look for a value import of
  # `test` (not `import type`) from @playwright/test.
  if tr '\n' ' ' < "$f" | grep -qE "import[[:space:]]+\{[^}]*(^|[{,[:space:]])test([[:space:]]+as[[:space:]]+[A-Za-z_]+)?[[:space:]]*(,[^}]*)?\}[[:space:]]+from[[:space:]]+['\"]@playwright/test['\"]"; then
    echo "e2e-base-test: $f imports test from @playwright/test; import it from ./test (the page-error guard)" >&2
    bad=1
  fi
done < <(find "$dir" -type f -name '*.spec.ts' -not -path '*/node_modules/*' -print0)
[ "$bad" -eq 0 ] && echo "e2e-base-test: ok"
exit "$bad"
