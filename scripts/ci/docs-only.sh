#!/usr/bin/env bash
# The ONE docs-only list of ci.yml. This script decides nothing: it prints the
# list as an ERE, and the two scripts that decide read it:
#   scripts/ci/no-rust.sh   adds the SPA directories to it, for the four
#                           Rust-only lanes (workspace-lint, workspace-test,
#                           embedder-lint, embedder-test)
#   scripts/ci/impact.py    skips every lane of ci/impact.toml (the e2e shards,
#                           term-e2e, term-int, web-unit, ...) on a change made
#                           only of allowlisted paths, but for a lane that
#                           lists one of them in `reads`
# Both skip only on a pull request whose EVERY changed path is allowed. The
# kb-code lanes have a list of what they read (scripts/ci/code-changed.sh), and
# none of these paths is on it.
#
# The allowlist is therefore the whole risk surface, and it is kept
# to paths NO job consumes. A file is on it only because a repo-wide search
# (justfile, scripts/, ci/, crates/*/tests, build.rs, web*/src, ui/, tests/,
# plugins/, Dockerfile, .dockerignore) found no reader of it:
#   docs/research/        frozen design record; scripts/check-doc-anchors.sh
#                         excludes it by design; only the nightly bench (its own
#                         workflow) indexes it
#   docs/bench/           dated bench output, never read
#   docs/guide/           the user guide (html), never read by a test
#   packaging/release-notes/  read only by release.yml, at tag time
#   SECURITY.md CLA.md CONTRIBUTING.md   no reader (dco-check.sh only NAMES the
#                         last two in an error string)
# Deliberately NOT on it, because a job or test consumes them: the top-level
# docs/*.md (doc-anchor gate, api-docs-check <- docs/api-routes.md +
# http-api.md, docs/configuration.md, docs/cli.md and docs/self-host.md
# asserted by kb-core, kb-code-server, kb-cli and kb-server tests,
# docs/public-mirror.md include_str!'d,
# architecture-invariants.md / invariant-test-map.md read by check-invariants
# and the kb-server/kb-cli test harnesses, web-ui.md by check-kt-amendments),
# README.md, CLAUDE.md (any depth), AGENTS.md, THIRD-PARTY-LICENSES.md (the
# NOTICE drift gate), plugin and skill markdown (kb-code-cli parses the skills).
# The always-on `supply-chain` job runs the doc gates themselves, so a change
# to those docs is still checked even though it also runs the compile jobs.
# This list alone decides a change made ONLY of documentation. Beside code, the wider
# `[prose]` class of ci/impact.toml applies: no-rust.sh and impact.py let such a
# path ride along with a change that skips a lane, never cause the skip.
#
# Usage:
#   scripts/ci/docs-only.sh --regex   the ERE; Python's `re` must read it the
#       same way.
set -euo pipefail

PREFIXES=(
  "docs/research/"
  "docs/bench/"
  "docs/guide/"
  "packaging/release-notes/"
)
EXACT=(
  "SECURITY.md"
  "CLA.md"
  "CONTRIBUTING.md"
)

esc() { printf '%s' "$1" | sed -e 's/[][\.*^$+?(){}|]/\\&/g'; }

build_regex() {
  local alts=() p
  for p in "${PREFIXES[@]}"; do alts+=("$(esc "$p")"); done
  for p in "${EXACT[@]}"; do alts+=("$(esc "$p")\$"); done
  local IFS='|'
  printf '^(%s)' "${alts[*]}"
}

case "${1:-}" in
  --regex) build_regex; echo ;;
  *) echo "usage: docs-only.sh --regex" >&2; exit 2 ;;
esac
