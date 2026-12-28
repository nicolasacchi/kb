#!/usr/bin/env bash
# The ONE path filter behind the path-filtered `code-*` jobs of ci.yml.
# code-lint, code-test and code-spa call it and gate their steps on it;
# build-fast calls it for code-e2e, which is skipped as a whole job. It used to
# be pasted five times, and the five copies' "Skipped" messages drifted from the
# regex.
# Now the prefix list lives in exactly one place (below) and both the regex and
# the human skip message are BUILT from it.
#
# Usage:
#   BASE_SHA=... HEAD_SHA=... scripts/ci/code-changed.sh
#       decides run=true|false from `git diff --name-only BASE HEAD`, appends
#       it to $GITHUB_OUTPUT (stdout when unset). No usable base -> run=true.
#   scripts/ci/code-changed.sh --names-file FILE
#       decides from an explicit name list (the self-test uses this).
#   scripts/ci/code-changed.sh --skip-message
#       prints the "Skipped ..." sentence for the skip step.
#   scripts/ci/code-changed.sh --regex
#       prints the ERE (the self-check compares it against ci.yml).
#   scripts/ci/code-changed.sh --lane rust [any of the above]
#       the filter of the two jobs that only compile and test Rust
#       (code-lint, code-test): a path under SPA_PREFIXES counts
#       only when a Rust lane reads it, i.e. when it matches
#       `scripts/ci/no-rust.sh --deny-regex`. Everything else counts as in
#       the default mode, which code-spa and code-e2e keep.
#
# BPH-A3: ci.yml passes BASE_SHA only for pull_request runs. A push run gets no
# base on purpose (=> run=true): main is no longer cancelled, so one run covers
# a BATCH of merged commits and `github.event.before` is not the last tested
# commit; diffing against it would skip a kb-code change folded into the batch.
#
# SIGPIPE: the name list is written to a FILE and matched with
# `grep -E ... FILE >/dev/null`. The old `git diff | grep -qE` form exits grep
# at the first match; on a name list bigger than the pipe buffer git then dies
# with SIGPIPE (141) and, under `set -o pipefail`, the `if` took the SKIP
# branch -- the bigger the change, the likelier every code-* job went green
# without running. Reading from a file has no writer to kill.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"

# Directory-style prefixes (matched at the start of a path).
PREFIXES=(
  "crates/kb-code-server/"
  "crates/kb-code-cli/"
  "crates/kb-core/"
  "crates/kb-server/"
  "crates/kb-lip/"
  # kb-code-cli path-depends on it (crates/kb-code-cli/Cargo.toml); it fills
  # the version stamp `kb-code --version` prints
  "crates/kb-buildstamp/"
  "plugins/kb-code/"
  # code-test parses every kb-code command these skills cite (AH5)
  "plugins/kb-memory/skills/kb-verify/"
  "plugins/kb-memory/skills/kb-distill/"
  "web-code/"
  "web/"
  "ui/"
  "scripts/review-store/"
  # code-test validates real kb-code-server values against the registered
  # schema files (crates/kb-code-server/tests/common/mod.rs: schemas_root)
  "schemas/"
  # the two wire fixtures it holds are include_str!'d by kb-code-server
  # (src/join/kb_client.rs: live-touches-v1.json, src/session_card.rs:
  # session-card-v1.json)
  "tests/fixtures/"
)
# The entries of PREFIXES that are there for the node lanes (code-spa,
# code-e2e) alone: web/ and web-code/ both import the shared ui/ sources. The
# Rust jobs read nothing under them except the files on no-rust.sh's deny list
# (an include_str!'d defaults.json, the generated wire types code-test
# regenerates, web-code/index.html), so `--lane rust` drops these three and
# counts that deny list instead. This array only NAMES entries of PREFIXES;
# kb-cli's code_lane_filter test parses PREFIXES and EXACT themselves.
SPA_PREFIXES=(
  "web-code/"
  "web/"
  "ui/"
)
# Exact file paths.
EXACT=(
  "Cargo.toml"
  "Cargo.lock"
  "justfile"
  "rust-toolchain.toml"
  ".github/workflows/ci.yml"
  ".github/actions/setup-rust/action.yml"
  # the system packages of code-e2e's browser
  ".github/actions/browser-deps/action.yml"
  # the profile code-test compiles this workspace's crates with
  "ci/dev-profile.toml"
  # the profile build-fast compiles code-e2e's binaries with
  "ci/fast-profile.toml"
  "scripts/ci/code-changed.sh"
  # `--lane rust` takes its SPA carve-outs from this script's deny list
  "scripts/ci/no-rust.sh"
  "ci/test-floors.toml"
  "scripts/ci/witness.py"
  ".config/nextest.toml"
  "scripts/ci/selfcheck.py"
  # code-test runs as matrix legs; these two decide which targets each leg builds
  "ci/nextest-legs.toml"
  "scripts/ci/nextest-legs.py"
  # code-e2e runs as shards; the first two decide which specs each one runs, the
  # third runs them
  "ci/e2e-durations.json"
  "scripts/ci/e2e-shards.py"
  "scripts/ci/e2e-pair.py"
  # decides whether code-e2e gets freshly built binaries or an earlier run's
  "scripts/ci/fast-bins-key.py"
  # steps of the Rust code-* jobs (code-test alone calls free-disk.sh --aggressive)
  "scripts/ci/free-disk.sh"
  "scripts/ci/install-protoc.sh"
  # kb-code-server's config::docs_coverage_tests include_str! this file
  # (crates/kb-code-server/src/config.rs)
  "docs/configuration.md"
  # the first line of `just ci-code-spa` (code-spa) runs these two gates,
  # each against its committed ratchet file
  "scripts/check-ts-shadows.sh"
  "scripts/ci/ts-shadow-allowlist.txt"
  "scripts/check-wire-ratchet.sh"
  "scripts/ci/wire-ratchet.toml"
)

LANE=""

esc() { printf '%s' "$1" | sed -e 's/[][\.*^$+?(){}|]/\\&/g'; }

# dropped PREFIX -> 0 when the current lane does not count that prefix as a whole
dropped() {
  local s
  [ "$LANE" = rust ] || return 1
  for s in "${SPA_PREFIXES[@]}"; do
    if [ "$s" = "$1" ]; then return 0; fi
  done
  return 1
}

build_regex() {
  local alts=() p deny=""
  for p in "${PREFIXES[@]}"; do
    if dropped "$p"; then continue; fi
    alts+=("$(esc "$p")")
  done
  for p in "${EXACT[@]}"; do alts+=("$(esc "$p")\$"); done
  if [ "$LANE" = rust ]; then
    deny="$("$here/no-rust.sh" --deny-regex)" || { echo "no-rust.sh --deny-regex failed" >&2; return 1; }
    # An empty alternative would match EVERY path; a missing one would let a
    # change to a Rust-read SPA file skip the Rust jobs.
    case "$deny" in
      '^('?*')') ;;
      *) echo "unusable no-rust.sh --deny-regex: '$deny'" >&2; return 1 ;;
    esac
  fi
  local IFS='|'
  printf '^(%s)%s' "${alts[*]}" "${deny:+|$deny}"
}

skip_message() {
  local out="" spa="" p
  for p in "${PREFIXES[@]}"; do
    if dropped "$p"; then continue; fi
    out+="${out:+, }$p"
  done
  for p in "${EXACT[@]}"; do out+="${out:+, }$p"; done
  if [ "$LANE" = rust ]; then
    for p in "${SPA_PREFIXES[@]}"; do spa+="${spa:+, }$p"; done
    printf 'No changes under or to: %s, nor to a file a Rust lane reads under %s (scripts/ci/no-rust.sh --deny-regex) -- skipping.' "$out" "$spa"
  else
    printf 'No changes under or to: %s -- skipping.' "$out"
  fi
}

emit() {
  if [ -n "${GITHUB_OUTPUT:-}" ]; then echo "run=$1" >> "$GITHUB_OUTPUT"; else echo "run=$1"; fi
}

matches() { # matches FILE -> 0 when any line matches
  local regex rc=0
  # `exit`, not `return`: this runs as an `if` condition, where a failure
  # would otherwise read as "no match" and skip the job.
  regex="$(build_regex)" || exit 1
  grep -E "$regex" "$1" >/dev/null || rc=$?
  case "$rc" in 0) return 0 ;; 1) return 1 ;; *) echo "grep failed ($rc)" >&2; exit "$rc" ;; esac
}

mode=diff
file=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --lane)
      LANE="${2:?--lane needs a name}"
      [ "$LANE" = rust ] || { echo "unknown lane: $LANE" >&2; exit 2; }
      shift 2 ;;
    --regex) mode=regex; shift ;;
    --skip-message) mode=skip-message; shift ;;
    --names-file) mode=names-file; file="${2:?--names-file needs a path}"; shift 2 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

case "$mode" in
  regex) build_regex; echo; exit 0 ;;
  skip-message) skip_message; echo; exit 0 ;;
  names-file)
    if matches "$file"; then emit true; else emit false; fi
    exit 0 ;;
esac

if [ -z "${BASE_SHA:-}" ] || ! git cat-file -e "${BASE_SHA}^{commit}" 2>/dev/null; then
  # No usable base (first push to a branch, all-zero SHA): run rather than skip.
  emit true
  exit 0
fi
names="$(mktemp)"
trap 'rm -f "$names"' EXIT
# --no-renames: a rename lists only its destination, so a file MOVED out of a
# watched path would otherwise not count.
git diff --name-only --no-renames "${BASE_SHA}" "${HEAD_SHA:-HEAD}" > "$names"
if matches "$names"; then emit true; else emit false; fi
