#!/usr/bin/env bash
# The no-Rust fast path behind the four UNFILTERED lanes of ci.yml that only
# compile and test Rust (workspace-lint, workspace-test, embedder-lint,
# embedder-test; ci-gate reads workspace-test's verdict for the witness). It is
# scripts/ci/docs-only.sh's allowlist widened by the SPA and Playwright sources:
# a PR that touches only web/, web-code/, ui/ or tests/e2e/ compiles no Rust
# test, while build-fast (on impact.py) builds the binaries the e2e
# lanes need and every node lane runs. Built like its sibling
# code-changed.sh: no third-party paths-filter action, the name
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
#     with `--regex`, so there is ONE docs list), under one of PREFIXES, or
#     prose (the `[prose]` class of ci/impact.toml, `impact.py prose-regex`);
#   * when a prose path outside the first two is among them, so is at least one
#     path under PREFIXES that is not markdown. Prose beside an SPA change does
#     not keep the Rust lanes running; a change made only of documentation is
#     decided by docs-only.sh's narrower list alone.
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
# therefore cannot land without its deny entry. RUST_READ_PROSE is held the same
# way: the scan covers the crates these lanes compile and the recipes and
# scripts their steps run, and a prose file (or a directory above one, resolved
# from the repository root) that is read there and not listed fails.
#
# RESIDUAL RISK: a reader the literal scan cannot see (a test that walks the
# whole repository, a path assembled segment by segment) skips these lanes on
# the PR that changes its input. Push to main always runs everything, so such
# a break surfaces on the merge commit.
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
#   scripts/ci/no-rust.sh --deny-regex        the deny ERE under PREFIXES
#       (without RUST_READ_PROSE); also what `code-changed.sh --lane rust`
#       counts under web/, web-code/ and ui/.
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
  # `just types-check` (job workspace-test): deletes the directory, regenerates it from
  # the Rust wire types (TS_RS_EXPORT_DIR) and fails on a `git status` diff
  "web/src/api/generated/"
  # `just gen-ts-code-check` (job code-test): the same, for kb-code-server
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
  # include_str! in a unit test of crates/kb-server/src/routes/spa.rs (the
  # manifest link that the page of a group or project has replaced)
  "web/index.html"
  # read by a unit test of crates/kb-code-server/src/spa.rs (no inline script)
  "web-code/index.html"
)
# The prose a Rust lane reads. Kept apart from the two lists above because
# `--deny-regex` feeds code-changed.sh, which names the documents its own lanes
# read. An entry that ends with `/` is a prefix.
RUST_READ_PROSE=(
  # written by crates/kb-server/tests/api_docs.rs and diffed by `just
  # api-docs-check`; include_str! in kb-server's tests/public_mirror_allowlist.rs
  "docs/api-routes.md"
  # unit tests of crates/kb-cli/src/commands/doctor.rs and tools.rs
  "docs/cli.md"
  # include_str! in the unit tests of crates/kb-core/src/config.rs
  "docs/configuration.md"
  # include_str! in kb-cli's tests/cli_offline/public_mirror.rs and kb-server's
  # tests/public_mirror_allowlist.rs
  "docs/public-mirror.md"
  # include_str! in the unit tests of crates/kb-server/src/middleware.rs
  "docs/self-host.md"
  # a unit test of crates/kb-cli/src/commands/tools.rs walks every plugin and
  # parses the `kb` commands its markdown cites. It opens no README.md, but
  # that is a condition inside the walk: the whole tree counts as read
  "plugins/"
)

esc() { printf '%s' "$1" | sed -e 's/[][\.*^$+?(){}|]/\\&/g'; }

deny_regex() {
  local alts=() p
  for p in "${RUST_READ_PREFIXES[@]}"; do alts+=("$(esc "$p")"); done
  for p in "${RUST_READ_EXACT[@]}"; do alts+=("$(esc "$p")\$"); done
  local IFS='|'
  printf '^(%s)' "${alts[*]}"
}

# The prose class of ci/impact.toml; verdict() matches RUST_READ_PROSE first.
prose_regex() {
  local prose
  prose="$(python3 "$here/impact.py" prose-regex)" || { echo "impact.py prose-regex failed" >&2; return 1; }
  # As in allow_regex: an empty alternative would match every path.
  case "$prose" in
    '^('?*')') printf '%s' "$prose" ;;
    *) echo "unusable impact.py prose-regex: '$prose'" >&2; return 1 ;;
  esac
}

prose_deny_regex() {
  local alts=() p
  for p in "${RUST_READ_PROSE[@]}"; do
    case "$p" in */) alts+=("$(esc "$p")") ;; *) alts+=("$(esc "$p")\$") ;; esac
  done
  local IFS='|'
  printf '^(%s)' "${alts[*]}"
}

# The PREFIXES alone.
spa_regex() {
  local alts=() p
  for p in "${PREFIXES[@]}"; do alts+=("$(esc "$p")"); done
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
  printf 'No Rust-relevant change (every changed path is on the docs-only allowlist of scripts/ci/docs-only.sh or under: %s -- and none is a file a Rust lane reads; documentation beside such a change does not count) -- compile and test steps skipped; the job still reports.' "$out"
}

emit() {
  if [ -n "${GITHUB_OUTPUT:-}" ]; then echo "run=$1" >> "$GITHUB_OUTPUT"; else echo "run=$1"; fi
}

# hit GREP_ARGS... -> prints true when a line is selected, false when none is
hit() {
  local rc=0
  grep "$@" >/dev/null || rc=$?
  case "$rc" in
    0) echo true ;;
    1) echo false ;;
    *) echo "grep failed ($rc)" >&2; return "$rc" ;;
  esac
}

# verdict FILE -> prints true when a Rust lane has to run (or the list is empty)
verdict() {
  [ -s "$1" ] || { echo true; return 0; }
  local deny read allow prose spa v
  deny="$(deny_regex)" || return 1
  read="$(prose_deny_regex)" || return 1
  allow="$(allow_regex)" || return 1
  v="$(hit -E "$deny|$read" "$1")" || return 1
  if [ "$v" = true ]; then echo true; return 0; fi  # a file a Rust lane reads
  v="$(hit -vE "$allow" "$1")" || return 1
  if [ "$v" = false ]; then echo false; return 0; fi  # every line is allowed
  prose="$(prose_regex)" || return 1
  v="$(hit -vE "$allow|$prose" "$1")" || return 1
  if [ "$v" = true ]; then echo true; return 0; fi  # neither allowed nor prose
  # Prose makes up the rest: skip only beside a change to SPA sources.
  spa="$(spa_regex)" || return 1
  if grep -E "$spa" "$1" | grep -vE '\.md$' >/dev/null; then echo false; else echo true; fi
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
