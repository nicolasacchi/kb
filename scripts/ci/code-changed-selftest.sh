#!/usr/bin/env bash
# Self-test for scripts/ci/code-changed.sh. Compile-free; run by `just
# ci-selfcheck` (supply-chain job).
#
# The load-bearing case is the 200 KB name list: the match is on the FIRST
# line, so the old `printf list | grep -qE` form (grep exits at once, the
# writer is still blocked on a full 64 KB pipe and dies of SIGPIPE, 141, which
# `pipefail` turns into "no match") reports SKIP, while the script must say
# RUN. The old form is exercised too, but only as a printed note -- whether it
# really misfires is a kernel-pipe property, the script's verdict is not.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
sut="$here/code-changed.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fail=0

verdict() { GITHUB_OUTPUT= "$sut" --names-file "$1"; }
expect() { # expect <run=true|run=false> <label> <names-file>
  local got
  got="$(verdict "$3")"
  if [ "$got" != "$1" ]; then
    echo "SELFTEST FAIL: $2: want $1, got $got" >&2
    fail=1
  else
    echo "ok: $2 ($got)"
  fi
}

# 1. big list, match first.
{ echo "crates/kb-core/src/lib.rs"; for i in $(seq 1 4000); do printf 'docs/research/padding-%06d-aaaaaaaaaaaaaaaaaaaaaaaaaaaa.md\n' "$i"; done; } > "$work/big-first"
size="$(wc -c < "$work/big-first")"
[ "$size" -gt 200000 ] || { echo "fixture too small ($size)" >&2; exit 1; }
expect run=true "200 KB list, relevant path first" "$work/big-first"
# The old form, with a writer that is still mid-stream when grep -q exits
# (the first line is flushed, the rest follows after a pause): the writer is
# killed by SIGPIPE and pipefail turns that into "no match" -> SKIP.
old=run
if ( set -o pipefail; { head -n 1 "$work/big-first"; sleep 0.3; tail -n +2 "$work/big-first"; } | grep -qE '^crates/kb-core/' ) 2>/dev/null; then :; else old=skip; fi
if [ "$old" != skip ]; then
  echo "SELFTEST FAIL: the reproduction no longer reproduces the SIGPIPE skip; fixture is stale" >&2
  fail=1
else
  echo "ok: old 'writer | grep -q' form wrongly says skip on the same list (the bug this script removes)"
fi

# 2. big list, no relevant path -> skip.
grep -v '^crates/' "$work/big-first" > "$work/big-none"
expect run=false "200 KB list, nothing relevant" "$work/big-none"

# 3. every declared prefix / exact path triggers; a near miss does not.
while IFS= read -r p; do
  printf '%s\n' "${p}x" > "$work/one"
  case "$p" in */) expect run=true "prefix $p" "$work/one" ;; esac
done < <(sed -n '/^PREFIXES=(/,/^)/p' "$sut" | grep -o '"[^"]*"' | tr -d '"')
while IFS= read -r p; do
  printf '%s\n' "$p" > "$work/one"; expect run=true "exact $p" "$work/one"
  printf '%s\n' "${p}.bak" > "$work/one"; expect run=false "near miss ${p}.bak" "$work/one"
done < <(sed -n '/^EXACT=(/,/^)/p' "$sut" | grep -o '"[^"]*"' | tr -d '"')
# the CI machinery the code lanes depend on (F1 carry): named, so dropping one fails here
for p in ci/test-floors.toml scripts/ci/witness.py .config/nextest.toml scripts/ci/selfcheck.py ci/nextest-legs.toml scripts/ci/nextest-legs.py ci/e2e-durations.json scripts/ci/e2e-shards.py scripts/ci/fast-bins-key.py scripts/ci/no-rust.sh scripts/ci/free-disk.sh scripts/ci/install-protoc.sh; do
  printf '%s\n' "$p" > "$work/one"; expect run=true "ci machinery $p" "$work/one"
done
# a neighbour of the leg files is not the leg files (EXACT entries are anchored at both ends)
printf 'ci/nextest-legs.toml.orig\nscripts/ci/nextest-legs.pyc\ndocs/ci/nextest-legs.toml\n' > "$work/one"; expect run=false "near misses of the nextest leg files" "$work/one"
printf 'ui/src/probe.ts\n' > "$work/one"; expect run=true "ui-only change runs the code lanes" "$work/one"
printf 'README.md\ndocs/foo.md\n' > "$work/one"; expect run=false "docs-only change" "$work/one"

# 3b. `--lane rust` (code-lint, code-test, code-drift): a path under the SPA
#     prefixes counts only when a Rust lane reads it; the default mode
#     (code-spa, code-e2e) counts every one of them.
rust() { GITHUB_OUTPUT= "$sut" --lane rust --names-file "$1"; }
expect_rust() { # expect_rust <run=true|run=false> <label> <names-file>
  local got
  got="$(rust "$3")"
  if [ "$got" != "$1" ]; then
    echo "SELFTEST FAIL: --lane rust: $2: want $1, got $got" >&2
    fail=1
  else
    echo "ok: --lane rust: $2 ($got)"
  fi
}
while read -r want p; do
  printf '%s\n' "$p" > "$work/one"
  expect_rust "run=$want" "$p" "$work/one"
  expect run=true "default mode: $p" "$work/one"
done <<'EOF'
false web/src/App.tsx
false ui/src/x.ts
false web-code/src/main.tsx
false web/src/api/generated.ts
true web/src/terminal/commands/defaults.json
true web/src/terminal/commands/merge.golden.json
true web/src/lib/artifactKeys.ts
true web/src/api/generated/SearchHit.ts
true web-code/src/api/generated/TreeNode.ts
true web-code/index.html
true crates/kb-code-server/src/x.rs
EOF
printf 'web/src/App.tsx\nui/src/x.ts\nweb-code/src/main.tsx\n' > "$work/one"; expect_rust run=false "SPA-only list" "$work/one"
printf 'web/src/App.tsx\nui/src/x.ts\nweb-code/index.html\n' > "$work/one"; expect_rust run=true "SPA list with a Rust-read file last" "$work/one"
# SPA_PREFIXES only names entries of PREFIXES, and the lane drops nothing else:
# every other prefix and every exact path still triggers it.
list() { sed -n "/^$1=(/,/^)/p" "$sut" | grep -o '"[^"]*"' | tr -d '"'; }
prefixes=" $(list PREFIXES | tr '\n' ' ')"
spa=" $(list SPA_PREFIXES | tr '\n' ' ')"
[ "$spa" != " " ] || { echo "SELFTEST FAIL: SPA_PREFIXES is empty" >&2; fail=1; }
while IFS= read -r p; do
  case "$prefixes" in
    *" $p "*) echo "ok: SPA prefix $p is a PREFIXES entry" ;;
    *) echo "SELFTEST FAIL: SPA_PREFIXES names $p, which PREFIXES does not list" >&2; fail=1 ;;
  esac
done < <(list SPA_PREFIXES)
while IFS= read -r p; do
  case "$spa" in *" $p "*) continue ;; esac
  printf '%s\n' "${p}x" > "$work/one"; expect_rust run=true "prefix $p" "$work/one"
done < <(list PREFIXES)
while IFS= read -r p; do
  printf '%s\n' "$p" > "$work/one"; expect_rust run=true "exact $p" "$work/one"
done < <(sed -n '/^EXACT=(/,/^)/p' "$sut" | grep -o '"[^"]*"' | tr -d '"')
# the two scripts the Rust code-* jobs execute as steps: named, so dropping one fails here
for p in scripts/ci/free-disk.sh scripts/ci/install-protoc.sh; do
  printf '%s\n' "$p" > "$work/one"; expect_rust run=true "step script $p" "$work/one"
done
printf 'scripts/ci/free-disk.sh.orig\nscripts/ci/install-protoc.sha256\ndocs/scripts/ci/free-disk.sh\n' > "$work/one"; expect_rust run=false "near misses of the step scripts" "$work/one"
# what the kb-code lanes read outside their own trees (the script cites each
# reader next to its entry): named, so dropping one fails here. The first five
# have Rust readers, so `--lane rust` must count them too.
for p in crates/kb-buildstamp/build.rs schemas/kbc-findings-2.schema.json tests/fixtures/live-touches-v1.json tests/fixtures/session-card-v1.json docs/configuration.md; do
  printf '%s\n' "$p" > "$work/one"
  expect run=true "outside read $p" "$work/one"
  expect_rust run=true "outside read $p" "$work/one"
done
for p in scripts/check-ts-shadows.sh scripts/ci/ts-shadow-allowlist.txt scripts/check-wire-ratchet.sh scripts/ci/wire-ratchet.toml; do
  printf '%s\n' "$p" > "$work/one"; expect run=true "code-spa gate $p" "$work/one"
done
printf 'docs/configuration.md.orig\ndocs/cli.md\ntests/e2e/fixtures/x.json\nscripts/check-doc-anchors.sh\nscripts/ci/wire-ratchet.toml.bak\n' > "$work/one"; expect run=false "near misses of the outside reads" "$work/one"
expect_rust run=true "200 KB list, relevant path first" "$work/big-first"
expect_rust run=false "200 KB list, nothing relevant" "$work/big-none"
# the flag is accepted on either side of the mode, and only `rust` is a lane
printf 'web/src/App.tsx\n' > "$work/one"
got="$(GITHUB_OUTPUT= "$sut" --names-file "$work/one" --lane rust)"
[ "$got" = run=false ] && echo "ok: --lane after --names-file ($got)" || { echo "SELFTEST FAIL: --lane after --names-file gave $got" >&2; fail=1; }
rc=0; "$sut" --lane node --names-file "$work/one" >/dev/null 2>&1 || rc=$?
[ "$rc" = 2 ] && echo "ok: unknown lane is refused" || { echo "SELFTEST FAIL: unknown lane exited $rc" >&2; fail=1; }

# 3c. the kb-code filter and the docs-only allowlist share no path. ci.yml's
#     build-fast builds the binaries only when docs-only.sh says run, and
#     code-e2e downloads them whenever THIS filter says run: a path on both
#     lists would send code-e2e after an artifact nobody built.
docs="$here/docs-only.sh"
dlist() { sed -n "/^$1=(/,/^)/p" "$docs" | grep -o '"[^"]*"' | tr -d '"'; }
[ -n "$(dlist PREFIXES)" ] && [ -n "$(dlist EXACT)" ] || { echo "SELFTEST FAIL: cannot read docs-only.sh's PREFIXES / EXACT" >&2; fail=1; }
while IFS= read -r p; do
  case "$p" in */) printf '%sx\n' "$p" ;; *) printf '%s\n' "$p" ;; esac > "$work/one"
  expect run=false "docs-only path $p is not a kb-code path" "$work/one"
done < <(dlist PREFIXES; dlist EXACT)
while IFS= read -r p; do
  case "$p" in */) printf '%sx\n' "$p" ;; *) printf '%s\n' "$p" ;; esac > "$work/one"
  got="$(GITHUB_OUTPUT= "$docs" --names-file "$work/one")"
  if [ "$got" = run=true ]; then echo "ok: kb-code path $p is not docs-only"; else echo "SELFTEST FAIL: kb-code path $p is on the docs-only allowlist ($got)" >&2; fail=1; fi
done < <(list PREFIXES; sed -n '/^EXACT=(/,/^)/p' "$sut" | grep -o '"[^"]*"' | tr -d '"')

# 4. no usable base -> run=true (never silently skip).
got="$(cd "$work" && git init -q . && GITHUB_OUTPUT= BASE_SHA=deadbeefdeadbeefdeadbeefdeadbeefdeadbeef HEAD_SHA=HEAD "$sut")"
[ "$got" = run=true ] && echo "ok: unresolvable base runs ($got)" || { echo "SELFTEST FAIL: unresolvable base gave $got" >&2; fail=1; }

# 4b. EMPTY base (workflow_dispatch: github.event.before is empty) -> run=true.
got="$(cd "$work" && GITHUB_OUTPUT= BASE_SHA= HEAD_SHA=HEAD "$sut")"
[ "$got" = run=true ] && echo "ok: empty base runs ($got)" || { echo "SELFTEST FAIL: empty base gave $got" >&2; fail=1; }

# 4c. the diff mode on a real range: a rename counts for the path it moved
#     FROM (git's rename detection would list only the destination), and
#     `--lane rust` reads the same range.
mkdir "$work/r"
(
  cd "$work/r"
  git init -q .
  git config user.email t@t
  git config user.name t
  mkdir -p crates/kb-core/src web/src/terminal/commands docs
  printf 'pub fn a() {}\npub fn b() {}\n' > crates/kb-core/src/lib.rs
  printf '{"commands": ["a", "b", "c"]}\n' > web/src/terminal/commands/defaults.json
  echo a > web/src/App.tsx
  echo d > docs/a.md
  git add -A
  git commit -qm base
  echo e >> docs/a.md
  git commit -qam docs
  echo b >> web/src/App.tsx
  git commit -qam spa
  git mv web/src/terminal/commands/defaults.json web/src/terminal/commands/renamed.json
  git commit -qm "rename a Rust-read file"
  git mv crates/kb-core/src/lib.rs docs/lib.rs
  git commit -qm "move a crate file out of the watched paths"
)
at() { git -C "$work/r" rev-parse "HEAD~$1"; }
diffmode() { ( cd "$work/r" && GITHUB_OUTPUT= BASE_SHA="$(at "$1")" HEAD_SHA="$(at "$2")" "$sut" "${@:3}" ); }
chk() { if [ "$2" = "$1" ]; then echo "ok: $3 ($2)"; else echo "SELFTEST FAIL: $3: want $1, got $2" >&2; fail=1; fi; }
chk run=false "$(diffmode 4 3)" "diff: docs-only range"
chk run=false "$(diffmode 4 3 --lane rust)" "diff --lane rust: docs-only range"
chk run=true  "$(diffmode 3 2)" "diff: SPA-only range"
chk run=false "$(diffmode 3 2 --lane rust)" "diff --lane rust: SPA-only range"
chk run=true  "$(diffmode 2 1 --lane rust)" "diff --lane rust: a Rust-read file renamed within web/"
chk run=true  "$(diffmode 1 0)" "diff: a crate file moved out of the watched paths"
chk run=true  "$(diffmode 1 0 --lane rust)" "diff --lane rust: a crate file moved out of the watched paths"

# 5. the skip message names every prefix and exact path.
msg="$("$sut" --skip-message)"
while IFS= read -r p; do
  case "$msg" in *"$p"*) ;; *) echo "SELFTEST FAIL: skip message omits $p" >&2; fail=1 ;; esac
done < <(sed -n '/^\(PREFIXES\|EXACT\)=(/,/^)/p' "$sut" | grep -o '"[^"]*"' | tr -d '"')
# ...and the Rust lane's does not claim "no changes under web/": it names the
# SPA prefixes only as the place of the Rust-read files.
msg="$("$sut" --skip-message --lane rust)"
case "$msg" in
  *"nor to a file a Rust lane reads under web-code/, web/, ui/"*) echo "ok: --lane rust skip message names the SPA carve-out" ;;
  *) echo "SELFTEST FAIL: --lane rust skip message is: $msg" >&2; fail=1 ;;
esac
listed=", ${msg%%, nor to*}, "
listed="${listed/No changes under or to: /}"
while IFS= read -r p; do
  case "$listed" in
    *", $p, "*) echo "SELFTEST FAIL: --lane rust skip message lists $p as watched: $msg" >&2; fail=1 ;;
    *) echo "ok: --lane rust skip message does not list $p as watched" ;;
  esac
done < <(list SPA_PREFIXES)

exit "$fail"
