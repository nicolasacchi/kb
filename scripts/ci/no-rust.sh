#!/usr/bin/env bash
# The no-Rust fast path behind the five UNFILTERED lanes of ci.yml that only
# compile and test Rust (workspace-lint, workspace-test, drift, embedder-lint,
# embedder-test; ci-gate reads workspace-test's verdict for the witness). It is
# scripts/ci/docs-only.sh's verdict widened by the SPA and Playwright sources:
# a PR that touches only web/, web-code/, ui/ or tests/e2e/ compiles no Rust
# test, while build-fast (still on docs-only.sh) builds the binaries the e2e
# lanes need and every node lane runs. Built like its two siblings
# (docs-only.sh, code-changed.sh): no third-party paths-filter action, the name
# list is matched from a FILE (SIGPIPE-proof, see code-changed.sh's header),
# and the jobs gate their STEPS on the verdict -- never the job -- so every job
# still reports and `ci-gate` and the required checks keep working.
#
# The verdict is `run=false` ONLY when ALL of these hold:
#   * the event is a pull_request (push to main and workflow_dispatch ALWAYS
#     run everything);
#   * the diff against the base is non-empty and resolvable;
#   * NO changed path is on the deny list below (RUST_READ_*);
#   * EVERY changed path is on docs-only.sh's allowlist (read from that script
#     with `--regex`, so there is ONE docs list) or under one of PREFIXES.
# Anything else -- an unknown file, an empty list, an unresolvable base -- is
# run=true.
#
# WHY these lanes may skip: they compile Rust and run Rust tests, nothing
# else, and neither SPA is embedded in a binary -- kb-server and
# kb-code-server resolve the built bundle from the filesystem at run time
# (KB_SPA_DIST, then `web/dist` / `web-code/dist` next to the cwd or under the
# install prefix); there is no rust-embed / include_dir in crates/. An audit
# of every crate, build.rs, justfile recipe and script those lanes run found
# exactly the readers listed as the deny list below, and none under ui/ or
# tests/e2e/. The one compile-free reader, scripts/check-invariants.sh (greps
# web/ and tests/e2e/ for `invariant:N` pins), runs unconditionally in
# workspace-lint instead of sitting behind this verdict.
#
# WHAT KEEPS THE LIST HONEST: scripts/ci/selfcheck.py (`just ci-selfcheck`,
# always-on supply-chain job) scans every string literal of crates/**/*.rs for
# a path under PREFIXES and every TS_RS_EXPORT_DIR of the justfile, and fails
# unless this script's deny list covers it. A new include_str! of an SPA file
# therefore cannot land without its deny entry.
#
# RESIDUAL RISK: a reader the literal scan cannot see (a test that walks the
# whole repository, a path assembled segment by segment) skips these lanes on
# the PR that changes its input. Push to main always runs everything, so such
# a break surfaces on the merge commit -- the same residue docs-only.sh has.
#
# `git diff --no-renames`: with rename detection a file MOVED from a consumed
# path into an allowlisted directory lists only its destination, and the lane
# that reads the old path would skip.
#
# Usage:
#   EVENT_NAME=pull_request BASE_SHA=... HEAD_SHA=... scripts/ci/no-rust.sh
#       appends run=true|false to $GITHUB_OUTPUT (stdout when unset).
#   scripts/ci/no-rust.sh --names-file FILE   verdict from a name list
#       (the self-test; ignores the event).
#   scripts/ci/no-rust.sh --skip-message      the "Skipped ..." sentence.
#   scripts/ci/no-rust.sh --regex             the allow ERE (docs + PREFIXES).
#   scripts/ci/no-rust.sh --deny-regex        the deny ERE; also what
#       `code-changed.sh --lane rust` counts under web/, web-code/ and ui/.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"

# Allowed on top of the docs-only list. Exactly the directories the audit
# covered: selfcheck.py scans the crates for these roots, and widening the
# list means auditing the new directory first (tests/fixtures/, for one, is
# include_str!'d by kb-server and kb-code-server).
PREFIXES=(
  "web/"
  "web-code/"
  "ui/"
  "tests/e2e/"
)

# The deny list: paths under PREFIXES a Rust lane reads. Any hit is run=true.
# Each entry names its reader.
RUST_READ_PREFIXES=(
  # `just types-check` (job drift): deletes the directory, regenerates it from
  # the Rust wire types (TS_RS_EXPORT_DIR) and fails on a `git status` diff
  "web/src/api/generated/"
  # `just gen-ts-code-check` (job code-drift): the same, for kb-code-server
  "web-code/src/api/generated/"
)
RUST_READ_EXACT=(
  # include_str! in crates/kb-server/src/terminal/command_store.rs (production
  # code: every lane that compiles kb-server, and kb-code-server through its
  # path dependency), in src/terminal/commands.rs and in tests/terms_gate.rs
  "web/src/terminal/commands/defaults.json"
  # include_str! in the unit tests of the same command_store.rs
  "web/src/terminal/commands/merge.golden.json"
  # read by a unit test of crates/kb-server/src/routes/artifact.rs (the web
  # key whitelist must equal the server's)
  "web/src/lib/artifactKeys.ts"
  # read by a unit test of crates/kb-code-server/src/spa.rs (no inline script)
  "web-code/index.html"
)

esc() { printf '%s' "$1" | sed -e 's/[][\.*^$+?(){}|]/\\&/g'; }

deny_regex() {
  local alts=() p
  for p in "${RUST_READ_PREFIXES[@]}"; do alts+=("$(esc "$p")"); done
  for p in "${RUST_READ_EXACT[@]}"; do alts+=("$(esc "$p")\$"); done
  local IFS='|'
  printf '^(%s)' "${alts[*]}"
}

allow_regex() {
  local docs alts=() p
  docs="$("$here/docs-only.sh" --regex)" || { echo "docs-only.sh --regex failed" >&2; return 1; }
  # An empty alternative would match EVERY path, i.e. allow everything.
  case "$docs" in
    '^('?*')') ;;
    *) echo "unusable docs-only.sh --regex: '$docs'" >&2; return 1 ;;
  esac
  for p in "${PREFIXES[@]}"; do alts+=("$(esc "$p")"); done
  local IFS='|'
  printf '^(%s)|%s' "${alts[*]}" "$docs"
}

skip_message() {
  local out="" p
  for p in "${PREFIXES[@]}"; do out+="${out:+, }$p"; done
  printf 'No Rust-relevant change (every changed path is on the docs-only allowlist of scripts/ci/docs-only.sh or under: %s -- and none is a file a Rust lane reads) -- compile and test steps skipped; the job still reports.' "$out"
}

emit() {
  if [ -n "${GITHUB_OUTPUT:-}" ]; then echo "run=$1" >> "$GITHUB_OUTPUT"; else echo "run=$1"; fi
}

# verdict FILE -> prints true when a Rust lane has to run (or the list is empty)
verdict() {
  [ -s "$1" ] || { echo true; return 0; }
  local deny allow rc=0
  deny="$(deny_regex)" || return 1
  allow="$(allow_regex)" || return 1
  grep -E "$deny" "$1" >/dev/null || rc=$?
  case "$rc" in
    0) echo true; return 0 ;;  # a file a Rust lane reads
    1) ;;
    *) echo "grep failed ($rc)" >&2; return "$rc" ;;
  esac
  rc=0
  grep -vE "$allow" "$1" >/dev/null || rc=$?
  case "$rc" in
    0) echo true ;;   # a line that is not on the allowlist
    1) echo false ;;  # every line is on it
    *) echo "grep failed ($rc)" >&2; return "$rc" ;;
  esac
}

# A failed verdict must fail the step: assigned first, because a command
# substitution in an argument position would hide its exit status and emit an
# empty `run=`, which every `if:` of the job reads as "skip".
decide() {
  local v
  v="$(verdict "$1")" || exit 1
  emit "$v"
}

case "${1:-}" in
  --regex) allow_regex; echo; exit 0 ;;
  --deny-regex) deny_regex; echo; exit 0 ;;
  --skip-message) skip_message; echo; exit 0 ;;
  --names-file) decide "${2:?--names-file needs a path}"; exit 0 ;;
  "") ;;
  *) echo "unknown argument: $1" >&2; exit 2 ;;
esac

if [ "${EVENT_NAME:-}" != pull_request ]; then
  emit true  # push to main, workflow_dispatch, anything unknown: never skip
  exit 0
fi
if [ -z "${BASE_SHA:-}" ] || ! git cat-file -e "${BASE_SHA}^{commit}" 2>/dev/null; then
  emit true
  exit 0
fi
names="$(mktemp)"
trap 'rm -f "$names"' EXIT
git diff --name-only --no-renames "${BASE_SHA}" "${HEAD_SHA:-HEAD}" > "$names"
decide "$names"
