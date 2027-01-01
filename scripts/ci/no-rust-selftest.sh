#!/usr/bin/env bash
# Self-test for scripts/ci/no-rust.sh. Compile-free; run by `just
# ci-selfcheck` (supply-chain job).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
sut="$here/no-rust.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fail=0

expect() { # expect <run=true|run=false> <label>; the names arrive on stdin
  local want="$1" label="$2" got
  cat > "$work/names"
  got="$(GITHUB_OUTPUT= "$sut" --names-file "$work/names")"
  if [ "$got" != "$want" ]; then echo "SELFTEST FAIL: $label: want $want, got $got" >&2; fail=1
  else echo "ok: $label ($got)"; fi
}
chk() { if [ "$2" = "$1" ]; then echo "ok: $3 ($2)"; else echo "SELFTEST FAIL: $3: want $1, got $2" >&2; fail=1; fi; }
# entries SCRIPT NAME... -> the quoted entries of those bash arrays, comments dropped
entries() {
  local script="$1" name
  shift
  for name in "$@"; do
    sed -n "/^${name}=(/,/^)/p" "$script" | grep -v '^[[:space:]]*#' | grep -o '"[^"]*"' | tr -d '"'
  done
}
allowed="$(entries "$sut" PREFIXES)"
denied="$(entries "$sut" RUST_READ_PREFIXES RUST_READ_EXACT)"
docs="$(entries "$here/docs-only.sh" PREFIXES EXACT)"
read_prose="$(entries "$sut" RUST_READ_PROSE)"
[ -n "$allowed" ] && [ -n "$denied" ] && [ -n "$docs" ] && [ -n "$read_prose" ] || { echo "SELFTEST FAIL: could not read the script's lists" >&2; exit 1; }

# 1. every allowed directory skips on its own. The list is the four
#    directories the audit covered and nothing else: a fifth needs its own
#    audit of what the Rust lanes read under it.
chk "web/ web-code/ ui/ tests/e2e/ " "$(tr '\n' ' ' <<< "$allowed")" "PREFIXES is the four audited directories"
while IFS= read -r p; do
  printf '%sx.ts\n' "$p" | expect run=false "prefix $p"
  printf '%sdeep/er/x.spec.ts\n' "$p" | expect run=false "prefix $p, nested"
done <<< "$allowed"
printf 'web/src/App.tsx\nweb-code/src/main.tsx\nui/src/tokens.css\ntests/e2e/smoke.spec.ts\n' | expect run=false "all four directories together"

# 2. every path a Rust lane reads runs, alone and among allowed paths, and it
#    still exists (an entry whose file is gone is a reader that moved).
while IFS= read -r p; do
  case "$p" in */) f="${p}Wire.ts" ;; *) f="$p" ;; esac
  printf '%s\n' "$f" | expect run=true "Rust-read path $f"
  printf 'web/src/App.tsx\n%s\nui/src/x.ts\ndocs/research/a.html\n' "$f" | expect run=true "Rust-read path $f among allowed paths"
  printf 'web/src/App.tsx\n%s' "$f" | expect run=true "Rust-read path $f as the unterminated last line"
  if [ -e "$root/${p%/}" ]; then echo "ok: $p exists"; else echo "SELFTEST FAIL: deny entry $p names nothing in the tree" >&2; fail=1; fi
done <<< "$denied"
# the audit's readers, named, so dropping one from the script fails here
for p in web/src/api/generated/SearchHit.ts web-code/src/api/generated/TreeNode.ts \
         web/src/terminal/commands/defaults.json web/src/terminal/commands/merge.golden.json \
         web/src/lib/artifactKeys.ts web/index.html web-code/index.html; do
  printf '%s\n' "$p" | expect run=true "audited Rust read $p"
done

# 3. near misses: a look-alike directory is not allowed, a look-alike of a
#    Rust-read file is ordinary SPA source.
for p in webx/a web-codex/a uix/a tests/e2ex/a tests/fixtures/x.json tests/e2e sub/web/a.ts crates/web/a.ts; do
  printf '%s\n' "$p" | expect run=true "near miss $p is not allowed"
done
for p in web/src/api/generated.ts web/src/api/generatedX/a.ts web/src/terminal/commands/defaults.json.bak \
         web/src/lib/artifactKeys.ts.orig web-code/index.html.bak web-code/src/index.html web/index.html.bak; do
  printf '%s\n' "$p" | expect run=false "near miss $p is not a Rust read"
done

# 4. the docs-only allowlist is part of this one, alone and mixed with SPA
#    paths; ONE other path flips it (the conservative direction).
while IFS= read -r p; do
  case "$p" in */) f="${p}x.md" ;; *) f="$p" ;; esac
  printf '%s\n' "$f" | expect run=false "docs-only path $f"
  printf '%s\nweb/src/App.tsx\ntests/e2e/a.spec.ts\n' "$f" | expect run=false "docs-only path $f + SPA paths"
done <<< "$docs"
printf 'docs/research/a.html\nweb/src/App.tsx\nui/src/x.ts\ncrates/x.rs\n' | expect run=true "docs + SPA + crates/x.rs"
printf 'web/src/App.tsx\nLICENSE' | expect run=true "unknown path as the unterminated last line"

# 4b. prose: neutral beside an SPA change, unless a Rust lane reads it; never
#     the reason to skip.
for p in docs/web-ui.md docs/http-api.md docs/kb-term.md docs/invariant-test-map.md docs/architecture-invariants.md \
         README.md CLAUDE.md AGENTS.md THIRD-PARTY-LICENSES.md providers/README.md; do
  printf 'web/src/App.tsx\n%s\n' "$p" | expect run=false "SPA + neutral prose $p"
  printf '%s\nweb/src/App.tsx' "$p" | expect run=false "neutral prose $p first"
  printf '%s\n' "$p" | expect run=true "prose alone: $p"
  printf 'docs/research/a.html\n%s\n' "$p" | expect run=true "docs-only path + prose $p, no SPA source"
  printf 'web-code/CLAUDE.md\nui/README.md\n%s\n' "$p" | expect run=true "SPA documentation + prose $p, no SPA source"
  printf 'crates/kb-term/src/lib.rs\n%s\n' "$p" | expect run=true "crate source + prose $p"
done
while IFS= read -r p; do
  case "$p" in */) f="${p}kb-memory/README.md" ;; *) f="$p" ;; esac
  printf '%s\n' "$f" | expect run=true "Rust-read prose $f"
  printf 'web/src/App.tsx\n%s\n' "$f" | expect run=true "SPA + Rust-read prose $f"
  printf 'web/src/App.tsx\n%s\ndocs/web-ui.md' "$f" | expect run=true "Rust-read prose $f among neutral prose"
done <<< "$read_prose"
# the audit's readers, named, so dropping one from the script fails here
for p in docs/api-routes.md docs/cli.md docs/configuration.md docs/public-mirror.md docs/self-host.md \
         plugins/kb-memory/skills/kb-verify/SKILL.md plugins/kb-memory/commands/kb-setup.md plugins/kb-memory/hooks/README.md; do
  printf 'web/src/App.tsx\n%s\n' "$p" | expect run=true "SPA + audited Rust-read prose $p"
done
for p in docs/public-mirror/allowlist.txt docs/web-ui.md.bak docs/sub/web-ui.md crates/kb-core/CLAUDE.md corpus/README.md \
         schemas/fixtures/kb-list-1/valid/header.md tests/fixtures/README.md; do
  printf 'web/src/App.tsx\n%s\n' "$p" | expect run=true "SPA + $p, which is not in the prose class"
done

# 5. paths a Rust lane or its machinery CONSUMES must never skip.
for p in Cargo.lock Cargo.toml justfile rust-toolchain.toml .github/workflows/ci.yml schemas/index.json \
         plugins/kb-memory/hooks/kb-omp.ts plugins/kb-code/hooks/kb-code-annotations.sh docs/cli.md \
         docs/configuration.md corpus/canon/a.html scripts/review-store/review_snapshot.py \
         scripts/ci/no-rust.sh scripts/ci/docs-only.sh scripts/ci/code-changed.sh ci/nextest-legs.toml \
         crates/kb-core/src/lib.rs crates/kb-embedder/src/main.rs; do
  printf '%s\n' "$p" | expect run=true "consumed path $p"
  printf 'web/src/App.tsx\n%s\n' "$p" | expect run=true "consumed path $p + an SPA path"
done

# 6. empty list -> run (never silently skip).
: | expect run=true "empty list"

# 7. 200 KB lists, matched from a file (no writer to SIGPIPE): the one path
#    that decides sits first or last.
pad() { local i; for i in $(seq 1 4000); do printf 'web/src/padding-%06d-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.tsx\n' "$i"; done; }
pad > "$work/pad"
size="$(wc -c < "$work/pad")"
[ "$size" -gt 200000 ] || { echo "fixture too small ($size)" >&2; exit 1; }
expect run=false "200 KB list, all SPA" < "$work/pad"
{ echo "crates/kb-core/src/lib.rs"; cat "$work/pad"; } | expect run=true "200 KB list, code path first"
{ cat "$work/pad"; echo "crates/kb-core/src/lib.rs"; } | expect run=true "200 KB list, code path last"
{ echo "web/src/terminal/commands/defaults.json"; cat "$work/pad"; } | expect run=true "200 KB list, Rust-read path first"
{ cat "$work/pad"; echo "web-code/index.html"; } | expect run=true "200 KB list, Rust-read path last"

# 8. the flags.
case "$("$sut" --deny-regex)" in
  *docs/*|*plugins/*) echo "SELFTEST FAIL: --deny-regex names prose (code-changed.sh --lane rust would count it)" >&2; fail=1 ;;
  *) echo "ok: --deny-regex holds SPA paths only" ;;
esac
chk "$("$here/docs-only.sh" --regex)" "$("$sut" --regex | sed -e 's/^[^)]*)|//')" "--regex ends with docs-only.sh's own regex"
case "$("$sut" --deny-regex)" in
  '^('?*')') echo "ok: --deny-regex is one anchored group" ;;
  *) echo "SELFTEST FAIL: --deny-regex is $("$sut" --deny-regex)" >&2; fail=1 ;;
esac
msg="$("$sut" --skip-message)"
while IFS= read -r p; do
  case "$msg" in *"$p"*) ;; *) echo "SELFTEST FAIL: skip message omits $p" >&2; fail=1 ;; esac
done <<< "$allowed"
rc=0; "$sut" --bogus >/dev/null 2>&1 || rc=$?
chk 2 "$rc" "unknown argument is refused"

# 9. events and bases: only a pull_request with a resolvable base can skip,
#    and a rename lists the path it moved FROM.
mkdir "$work/r"
cd "$work/r"
git init -q .
git config user.email t@t
git config user.name t
mkdir -p web/src/lib docs/research crates tests/e2e
echo a > web/src/App.tsx
printf 'export const ARTIFACT_KEYS = ["a", "b", "c"] as const;\n' > web/src/lib/artifactKeys.ts
echo s > tests/e2e/a.spec.ts
echo d > docs/research/a.html
printf 'pub fn x() {}\npub fn y() {}\n' > crates/x.rs
git add -A
git commit -qm base
base="$(git rev-parse HEAD)"
echo b >> web/src/App.tsx
echo t >> tests/e2e/a.spec.ts
echo e >> docs/research/a.html
git commit -qam spa
spa_head="$(git rev-parse HEAD)"
git mv web/src/lib/artifactKeys.ts web/src/lib/k.ts
git commit -qm "move a Rust-read file inside web/"
moved_head="$(git rev-parse HEAD)"
git mv crates/x.rs web/src/x.rs
git commit -qm "move a crate file into web/"
crate_moved_head="$(git rev-parse HEAD)"
echo c >> web/src/App.tsx
mkdir -p crates
echo z > crates/z.rs
git add -A
git commit -qm code
code_head="$(git rev-parse HEAD)"
run() { GITHUB_OUTPUT= EVENT_NAME="$1" BASE_SHA="$2" HEAD_SHA="$3" "$sut"; }
chk run=false "$(run pull_request "$base" "$spa_head")" "PR, SPA + docs range"
chk run=true  "$(run pull_request "$spa_head" "$moved_head")" "PR, a Rust-read file renamed within web/"
chk run=true  "$(run pull_request "$moved_head" "$crate_moved_head")" "PR, a crate file moved into web/"
chk run=true  "$(run pull_request "$crate_moved_head" "$code_head")" "PR, mixed range"
git mv crates/z.rs docs/z.md
echo d >> web/src/App.tsx
git commit -qam "move a crate file into docs/, beside an SPA change"
into_docs_head="$(git rev-parse HEAD)"
chk run=true  "$(run pull_request "$code_head" "$into_docs_head")" "PR, a crate file moved into docs/ beside an SPA change"
echo e >> docs/z.md
echo e >> web/src/App.tsx
git commit -qam "SPA and its document"
chk run=false "$(run pull_request "$into_docs_head" HEAD)" "PR, SPA + neutral prose range"
chk run=true  "$(run push "$base" "$spa_head")" "push never skips"
chk run=true  "$(run workflow_dispatch "$base" "$spa_head")" "dispatch never skips"
chk run=true  "$(run "" "$base" "$spa_head")" "unknown event never skips"
chk run=true  "$(run pull_request "" "$spa_head")" "empty base"
chk run=true  "$(run pull_request deadbeefdeadbeefdeadbeefdeadbeefdeadbeef "$spa_head")" "unresolvable base"
chk run=true  "$(run pull_request "$base" "$base")" "empty diff"
out="$work/github-output"
: > "$out"
GITHUB_OUTPUT="$out" EVENT_NAME=pull_request BASE_SHA="$base" HEAD_SHA="$spa_head" "$sut"
chk run=false "$(cat "$out")" "the verdict lands in \$GITHUB_OUTPUT"

exit "$fail"
