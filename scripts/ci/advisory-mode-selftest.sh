#!/usr/bin/env bash
# Proves scripts/ci/advisory-mode.sh: blocking only on a PR that touches a
# dependency manifest or lockfile; alert-only everywhere else.
set -euo pipefail
sut="$(cd "$(dirname "$0")" && pwd)/advisory-mode.sh"
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
web='^web/package(-lock)?\.json$'
cargo='(^|/)Cargo\.(toml|lock)$|^deny\.toml$'

check() { # check WANT NAMES... -- run with a names file
  local want="$1"; shift
  printf '%s\n' "$@" > "$tmp/names"
  local got; got="$(GITHUB_OUTPUT= "$sut" --names-file "$tmp/names" "$web" "$cargo")"
  [ "$got" = "blocking=$want" ] || { echo "FAIL: [$*] got $got want blocking=$want" >&2; exit 1; }
}
check true  web/package-lock.json README.md
check true  crates/kb-core/Cargo.toml
check true  Cargo.lock
check true  deny.toml
check false web/src/app.tsx docs/self-host.md
check false web-code/package-lock.json   # not in this scan's patterns

# Non-PR events never block.
for ev in push workflow_dispatch schedule ""; do
  got="$(GITHUB_OUTPUT= EVENT_NAME="$ev" "$sut" "$web")"
  [ "$got" = "blocking=false" ] || { echo "FAIL: event '$ev' got $got" >&2; exit 1; }
done
# A PR with no usable base fails SAFE (blocking).
got="$(GITHUB_OUTPUT= EVENT_NAME=pull_request BASE_SHA= HEAD_SHA= "$sut" "$web")"
[ "$got" = "blocking=true" ] || { echo "FAIL: PR without base got $got" >&2; exit 1; }
echo "advisory-mode selftest OK"
