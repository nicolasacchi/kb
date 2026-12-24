#!/usr/bin/env bash
# Self-test for scripts/ci/e2e-base-test.sh (run by `just ci-selfcheck`).
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"; trap 'rm -rf "$work"' EXIT
fail=0
check() { # check <label> <want-rc> <file body>
  rm -rf "$work/e2e"; mkdir -p "$work/e2e"; printf '%s\n' "$3" > "$work/e2e/x.spec.ts"
  bash "$here/e2e-base-test.sh" "$work/e2e" >/dev/null 2>&1; local rc=$?
  if [ "$rc" -ne "$2" ]; then echo "SELFTEST FAIL: $1: want $2, got $rc" >&2; fail=1; else echo "ok: $1"; fi
}
check "base import passes" 0 'import { test, expect } from "./test";'
check "type-only import passes" 0 'import type { Page } from "@playwright/test";'
check "expect-only import passes" 0 'import { expect } from "@playwright/test";'
check "testInfo-like names do not match" 0 'import { type TestInfo } from "@playwright/test";'
check "direct test import fails" 1 'import { test, expect } from "@playwright/test";'
check "aliased test import fails" 1 "import { expect, test as base } from '@playwright/test';"
check "multi-line import fails" 1 'import {
  expect,
  test,
} from "@playwright/test";'
exit "$fail"
