# List available recipes
default:
    @just --list

# Low-priority prefix for long builds (nice + ionice; Linux/WSL2).
prio := "nice -n 20 ionice -c 3"

# Fast local gate: workspace fmt/clippy/test (no ORT, no kb-code), the
# ORT embedder surface, then the two kb generated-artifact drift guards
# (TS wire bindings + the API route table). Not the GitHub ci.yml matrix —
# the body names the lanes this skips. `just ci-all` runs every lane.
ci: ci-workspace ci-embedder types-check api-docs-check doc-anchors toolchain-pin-check ci-selfcheck
    @echo "did not run: code-lint, code-test (with gen-ts-code-check), code-spa, code-e2e, e2e, web-unit, supply-chain, scripts/check-invariants.sh — just ci-all"

# Every lane .github/workflows/ci.yml runs, as the local recipe that
# already mirrors it (job → recipe):
#   workspace-lint + workspace-test → ci-workspace
#   workspace-lint's invariant step → ci-invariants
#   workspace-test's route-table step → api-docs-check
#   workspace-test's generated-types step → types-check
#   code-test's generated-types step → gen-ts-code-check
#   build-fast + e2e-shard → ci-e2e (ci.yml builds the fast-profile
#     binaries once in build-fast, shards the suite, and ci-gate holds the
#     verdict over the shards; the recipe is the same build + suite, serial)
#   embedder-lint + embedder-test → ci-embedder
#   code-lint + code-test → ci-code
#   code-spa → ci-code-spa
#   code-e2e → ci-code-e2e
#   web-unit → test-spa
#   hook-omp → test-hook-omp
#   term-tap → test-term-tools
#   supply-chain → deny, plus its three compile-free steps
#     (NOTICE drift → licenses-set-check, doc anchors → doc-anchors,
#      toolchain pins → toolchain-pin-check)
# Not mirrored (no recipe, so not run here): web-unit's `npm audit
# --omit=dev`, and e2e-shard's Firefox install + annotator size guard.
ci-all: ci-workspace ci-invariants api-docs-check types-check gen-ts-code-check ci-e2e ci-embedder ci-code ci-code-spa ci-code-e2e test-spa test-hook-omp test-term-tools deny licenses-set-check doc-anchors toolchain-pin-check ci-selfcheck

# kb-omp.ts's bun tests (ci.yml's hook-omp job). Requires bun on PATH - a
# missing bun FAILS here (KB_REQUIRE_BUN=1) instead of skipping.
test-hook-omp:
    KB_REQUIRE_BUN=1 bash plugins/kb-memory/hooks/tests/test-omp-slate.sh
    KB_REQUIRE_BUN=1 bash plugins/kb-memory/hooks/tests/test-omp-search.sh
    KB_REQUIRE_BUN=1 bash plugins/kb-memory/hooks/tests/test-omp-beats.sh
    bash plugins/kb-memory/hooks/tests/test-git-trailer.sh

# The kb-term stand-in checker's unit tests (ci.yml's term-tap job).
test-term-tools:
    python3 -I -m unittest discover -s crates/kb-term/tools -p 'test_*.py' -v

# Invariant-to-test coverage table (GC-C2). A step of ci.yml's
# workspace-lint job, not of `just ci`. Always exits 0 — a signal, not a gate.
ci-invariants:
    scripts/check-invariants.sh

# Doc `file.rs:LINE` anchor gate (O11) — a step of ci.yml's supply-chain job,
# which is the one lane in ci.yml that compiles nothing, so the gate costs a
# file walk and an awk pass (~3 s measured) instead of a lane of its own.
# `scripts/check-doc-anchors.sh` fails when a cited path matches no file, when
# the cited line (or a range's end) is past that file's last line, when a bare
# basename matches 2+ files (AMBIGUOUS — fatal since 2026-09-30; the
# `--no-ambiguous` staging flag no longer exists), and — v0.44 F1 — when a
# SYMBOL-PAIRED anchor, `Symbol` (`path.rs:N`), does not have its symbol within
# 3 lines of N. That last class is "the right file, the WRONG line", which a
# bounds check can never see; `scripts/check-doc-anchors.sh --fix` re-points
# such anchors. Unpaired anchors are WEAK and held under a ceiling that may
# only go down. Scope: docs/*.md + every tracked CLAUDE.md, plus the paired
# citations in source comments; docs/research/** stays a frozen record.
# The sibling scripts/check-pinned-by.sh resolves every "pinned by `name`" /
# `file.rs::test_name` citation to a real definition.
# The sibling scripts/check-kt-amendments.sh asserts the KT (2026-11) carve-outs
# of invariants #4/#11/#13/#23/#24 and their CLAUDE.md pointers + mobile
# phone-DRIVE mirrors are still present — deleting/re-labelling/reverting one
# must fail here, not pass silently (FXT22).
# The sibling scripts/check-claude-md.sh caps the root CLAUDE.md (every agent
# session loads it): total bytes, longest line, and all 35 index entries present.
# The sibling scripts/check-agent-search-text.sh holds the start texts of Claude
# Code and omp: both name `kb search` and `kb show`, neither grows.
doc-anchors:
    scripts/check-doc-anchors.sh
    scripts/check-pinned-by.sh
    scripts/check-kt-amendments.sh
    scripts/check-claude-md.sh
    scripts/check-harness-parity.sh
    scripts/check-agent-search-text.sh

# v0.44 F1 (I3) — compile-free proof that CI cannot pass without running, and
# that the gates' own self-tests still pass. A step of ci.yml's supply-chain
# job. See scripts/ci/selfcheck.py for the list; the rest are the self-tests of
# the helpers the workflows lean on.
ci-selfcheck:
    python3 scripts/ci/selfcheck.py
    python3 scripts/ci/selfcheck_selftest.py
    python3 scripts/ci/gate-results.py --self-test
    python3 scripts/ci/nextest-legs.py --self-test
    python3 scripts/ci/nextest-legs.py check
    python3 scripts/ci/e2e-shards.py --self-test
    python3 scripts/ci/e2e-shards.py check
    python3 scripts/ci/e2e-pair.py --self-test
    python3 scripts/ci/e2e-snapshots-merge.py --self-test
    python3 scripts/ci/impact.py --self-test
    python3 scripts/ci/impact.py check
    python3 scripts/ci/fast-bins-key.py --self-test
    python3 scripts/ci/fast-bins-key.py check
    python3 scripts/ci/cache-gc.py --self-test
    python3 scripts/ci/prune-target.py --self-test
    python3 scripts/ci/soak.py --self-test
    python3 -I -m unittest discover -s bench -p 'test_*.py'
    python3 scripts/ci/witness_selftest.py
    python3 scripts/check-posture-swallow.py --self-test
    python3 scripts/check-posture-swallow.py
    scripts/ci/code-changed-selftest.sh
    scripts/ci/docs-only-selftest.sh
    scripts/ci/advisory-mode-selftest.sh
    scripts/deploy-candidates.sh --self-test
    scripts/ci/no-rust-selftest.sh
    scripts/ci/public-gate-selftest.sh
    scripts/ci/desktop-recipes-selftest.sh
    scripts/ci/wire-gates-selftest.sh
    scripts/ci/no-cloud-stack-selftest.sh
    scripts/ci/ort-isolated-selftest.sh
    scripts/ci/release-plan-selftest.sh
    scripts/ci/fetch-bun-selftest.sh
    python3 scripts/ci/model-digests.py --self-test
    scripts/ci/e2e-base-test-selftest.sh
    scripts/ci/e2e-base-test.sh
    scripts/ci/tree-equiv-selftest.sh
    scripts/ci/run-canaries.sh --check-anchors
    scripts/check-doc-anchors.sh --self-test
    scripts/redeploy-units-selftest.sh
    scripts/check-pinned-by.sh --self-test
    scripts/check-kt-amendments.sh --self-test
    scripts/check-claude-md.sh --self-test
    scripts/check-harness-parity.sh --self-test
    scripts/check-agent-search-text.sh --self-test
    plugins/kb-research/skills/kb-claims/claims.sh --self-test
    bash plugins/kb-memory/hooks/tests/test-omp-install.sh

# rust-toolchain.toml is the single source of the toolchain version. Jobs get
# it through the composite action .github/actions/setup-rust, which READS the
# file and hands it to dtolnay/rust-toolchain (pinned by commit SHA) — there is
# no per-job literal left to drift (O8). dtolnay's action resolves the REF or
# its `toolchain` input, never the file, so the structural guarantee only holds
# while nothing bypasses the composite action.
#
# So this recipe asserts the structure instead of equality of 14 literals:
#   1. no workflow or action OTHER than setup-rust uses dtolnay/rust-toolchain
#      directly (a stray `@1.96.0` line would reintroduce a second pin);
#   2. setup-rust exists, reads rust-toolchain.toml and SHA-pins dtolnay;
#   3. the Dockerfile's builder tag `rust:X.Y[.Z]-trixie` agrees with the
#      toml's channel (the image is the one toolchain consumer that cannot
#      call the action).
# Same shape as licenses-set-check: a cheap, compile-free assertion over
# committed text.
toolchain-pin-check:
    #!/usr/bin/env bash
    set -uo pipefail
    cd "{{justfile_directory()}}"
    channel="$(sed -n 's/^[[:space:]]*channel[[:space:]]*=[[:space:]]*"\(.*\)"[[:space:]]*$/\1/p' rust-toolchain.toml | head -1)"
    if [ -z "$channel" ]; then
      echo "FAIL: no channel = \"…\" found in rust-toolchain.toml — cannot assert the CI pins." >&2
      exit 1
    fi
    # Refuse to compare against a moving channel: a floating channel makes the
    # Dockerfile comparison below meaningless.
    if [[ ! "$channel" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
      echo "FAIL: rust-toolchain.toml channel is \"$channel\", not an exact X.Y.Z." >&2
      exit 1
    fi
    bad=0
    action=".github/actions/setup-rust/action.yml"
    # 1. no direct use outside the composite action. Comment lines are ignored;
    #    a `uses:` line (with or without a leading `- `) is not.
    stray="$(grep -rnE '^[[:space:]]*(- )?uses:[[:space:]]*dtolnay/rust-toolchain@' .github/ | grep -v "^$action:" || true)"
    if [ -n "$stray" ]; then
      echo "$stray" >&2
      echo "FAIL: direct dtolnay/rust-toolchain use outside $action — call ./.github/actions/setup-rust instead." >&2
      bad=$((bad + 1))
    fi
    # 2. the composite action itself.
    if [ ! -f "$action" ]; then
      echo "FAIL: $action is missing." >&2
      bad=$((bad + 1))
    else
      grep -q 'rust-toolchain\.toml' "$action" || { echo "FAIL: $action does not read rust-toolchain.toml." >&2; bad=$((bad + 1)); }
      grep -Eq 'uses:[[:space:]]*dtolnay/rust-toolchain@[0-9a-f]{40}' "$action" || { echo "FAIL: $action does not SHA-pin dtolnay/rust-toolchain." >&2; bad=$((bad + 1)); }
    fi
    # Every consumer must go through it: count the uses so a rename of the
    # action path cannot leave the assertion vacuously green.
    users="$(grep -rlE 'uses:[[:space:]]*\./\.github/actions/setup-rust' .github/workflows/ | wc -l | tr -d ' ')"
    if [ "$users" -eq 0 ]; then
      echo "FAIL: no workflow uses ./.github/actions/setup-rust — nothing installs a toolchain, or the path moved." >&2
      bad=$((bad + 1))
    fi
    # 3. Dockerfile builder tag.
    docker_tags="$(grep -oE '^FROM rust:[0-9]+\.[0-9]+(\.[0-9]+)?' Dockerfile | sed 's/^FROM rust://')"
    if [ -z "$docker_tags" ]; then
      echo "FAIL: found no 'FROM rust:X.Y' line in Dockerfile — cannot compare it with the toolchain." >&2
      bad=$((bad + 1))
    fi
    for t in $docker_tags; do
      case "$channel" in
        "$t"|"$t".*) ;;
        *) echo "MISMATCH  Dockerfile builder rust:$t != rust-toolchain.toml channel $channel" >&2; bad=$((bad + 1)) ;;
      esac
    done
    if [ "$bad" -gt 0 ]; then
      echo "FAIL: $bad toolchain-pin problem(s) (channel $channel)." >&2
      exit 1
    fi
    # Printed only on the passing path.
    echo "toolchain-pin gate: $users workflow file(s) use setup-rust, Dockerfile rust:${docker_tags//$'\n'/ } agrees with rust-toolchain.toml channel $channel"

# Supply-chain gate — local mirror of the CI `supply-chain` job. Needs
# cargo-deny on PATH: `cargo install --locked cargo-deny`. Split so a license
# regression and an advisory hit are distinguishable.
deny:
    cargo deny check advisories
    cargo deny check licenses bans sources

# Regenerate THIRD-PARTY-LICENSES.md (the distributed-dependency NOTICE) from
# the dep graph via cargo-about. Needs cargo-about on PATH (the binary is behind
# the `cli` feature): `cargo install --locked cargo-about --features cli`.
# Commit the result; `licenses-check` guards drift in CI-style sweeps.
licenses:
    cargo about generate about.hbs > THIRD-PARTY-LICENSES.md

# Drift guard for the committed NOTICE (same shape as types-check / api-docs-check).
licenses-check: licenses
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -n "$(git status --porcelain -- THIRD-PARTY-LICENSES.md)" ]; then
      git status --short -- THIRD-PARTY-LICENSES.md
      echo "ERROR: THIRD-PARTY-LICENSES.md is out of sync — run 'just licenses' and commit." >&2
      exit 1
    fi

# CI-reproducible NOTICE gate — the replacement for `licenses-check` as a
# workflow step, NOT its replacement in general (both stay: see below).
# `licenses-check` byte-compares the committed NOTICE against a fresh render,
# and that can never pass on a hosted runner. Measured on this commit: the same
# `cargo about generate about.hbs` rendered with a warm ~/.cargo and with an
# empty CARGO_HOME differs by ~90 lines — the per-crate `used_by` entries
# reorder (e.g. `jsonb 0.5.6` moves) and `subtle 2.6.1`'s body shifts, because
# cargo-about gathers license text per crate and emits sections in a
# cache-dependent order. CI is always a cold cache, so the byte gate is
# permanently RED there and must not be a CI step. The `## Overview` per-license
# counts are byte-identical across cache states, so THIS recipe compares that
# set: it is the part of the NOTICE carrying the supply-chain signal (a new,
# dropped, or re-counted license). It never writes THIRD-PARTY-LICENSES.md —
# the fresh render goes to a mktemp cleaned by a trap. Like `licenses`, the
# render is a `cargo metadata` resolve + handlebars render and compiles nothing.
licenses-set-check:
    scripts/check-license-set.sh

# Re-derive the distinct SPDX id set after a big dependency bump, so
# deny.toml [licenses].allow + about.toml accepted can be updated BEFORE the
# gate fails on a newly-pulled license. Prints one SPDX id per line.
licenses-graph:
    #!/usr/bin/env python3
    import json, subprocess, re
    meta = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--all-features"]))
    ids = sorted({
        t.strip()
        for p in meta["packages"]
        for t in re.split(r"\bOR\b|\bAND\b|/",
                          (p.get("license") or "").replace("(", " ").replace(")", " "))
        if t.strip()
    })
    print("\n".join(ids))

# fmt + clippy + test for the workspace (crates/*), EXCLUDING kb-embedder AND
# the kb-code-* crates. kb-embedder is the only crate that links ONNX Runtime
# (via the kb-core `local-embedder` feature) — excluding it keeps that
# feature from being unified ON across the shared kb-core rlib, so the
# workspace build/test/clippy link zero onnxruntime (fast, portable, the real
# shipping shape for kb/kb-server). kb-code-server/kb-code-cli are a separate
# sibling daemon (kb-code Wave 1+) with their own dependency surface (gix,
# tree-sitter, grep-*, nucleo) and no ORT involvement at all — the exclusion
# here is pure build-time isolation (keep the main sweep's compile surface
# stable), not a feature-unification workaround. kb-lip (design-lip.md,
# Track L1) joins that SAME carve-out for the SAME reason, even though it
# links no ONNX/gix/tree-sitter of its own: it's a kb-code-adjacent sibling
# (an opt-in LSP intelligence provider kb-code-server talks to over HTTP,
# never links) whose own CI lane is `ci-code` below — excluding it here is
# pure isolation, not a dependency-surface concern, and avoids clippy/test
# running it twice (once implicitly here, once explicitly in `ci-code`).
ci-workspace:
    cargo fmt --all -- --check
    cargo clippy --workspace --exclude kb-embedder --exclude kb-code-server --exclude kb-code-cli --exclude kb-lip --all-targets -- -D warnings
    cargo test --workspace --exclude kb-embedder --exclude kb-code-server --exclude kb-code-cli --exclude kb-lip --no-fail-fast

# clippy + test for the ORT-linking surface: kb-embedder itself, plus kb-core
# WITH `local-embedder` (the in-process backend + the name→fastembed-enum maps).
# This is the slow path (static ONNX Runtime link), kept separate so the rest of
# CI stays fast. Needs network on a cold build (ORT binaries fetched from CDN;
# for offline/air-gapped builds set ORT_LIB_PATH=<dir with libonnxruntime>; ort-sys has no ORT_STRATEGY).
ci-embedder:
    cargo clippy -p kb-embedder --all-targets -- -D warnings
    cargo clippy -p kb-core --features local-embedder --all-targets -- -D warnings
    cargo test -p kb-embedder --no-fail-fast
    cargo test -p kb-core --features local-embedder --no-fail-fast

# Build every release binary (kb, kb-code, kb-code-server, kb-term/kb-termd,
# kb-embedder) from one tree. kb-embedder gets its own cargo invocation so
# ORT feature unification cannot leak into the other binaries (invariant #26(b)).
build-all:
    cargo build --release -p kb-cli -p kb-code-server -p kb-code-cli -p kb-term
    cargo build --release -p kb-embedder

# Build the kb-embedder release binary (lands in the shared target/release/
# next to `kb`, satisfying locate_embedder_bin's sibling contract).
build-embedder:
    cargo build --release -p kb-embedder

# clippy + test for the kb-code sibling daemon (kb-code Wave 1, W1.1
# scaffold: crates/kb-code-server + crates/kb-code-cli) PLUS kb-lip
# (design-lip.md Track L1 — the opt-in LSP intelligence adapter kb-code
# talks to over lip/1 HTTP; L2 wires the client side into kb-code-server
# itself). Deliberately OUT of the `ci` aggregate (two-command discipline —
# `just ci` proves kb proper is untouched; `just ci-code` proves the
# kb-code scaffold + its adjacent providers compile + their own tests
# pass). No ORT surface here (none of these three link ONNX Runtime) — the
# split from `ci-workspace` is pure build-time isolation, mirroring the
# kb-embedder split's shape without its feature-unification reason.
#
# V70-A5 — this recipe is ALSO the kbc-cmd/1 registry gate: `kb-code commands
# doctor` runs as a `#[test]` inside kb-code-cli (`command_registry_passes_
# doctor`), so `cargo test -p kb-code-cli` below fails the build on registry
# drift — a stale CLI twin, a claimed browser chord, a global key redeclared
# narrower, an Esc row with no dismiss order, or an unratified conflict. No
# separate step to remember to add, and the twin check runs against the clap
# tree of the binary actually being tested.
#
# v0.44 X7 — the test half is the same two commands as the CI `code` job:
# `cargo nextest run --profile ci-code` (process-per-test isolation, the same
# .config/nextest.toml profile) followed by `cargo test --doc`, because
# nextest does not run doctests. It needs `cargo install cargo-nextest`.
ci-code:
    cargo clippy -p kb-code-server -p kb-code-cli -p kb-lip --all-targets -- -D warnings
    cargo nextest run --locked --profile ci-code --no-fail-fast -p kb-code-server -p kb-code-cli -p kb-lip
    cargo test --locked --doc -p kb-code-server -p kb-code-cli -p kb-lip

# W4.1 — the kb-code reader SPA (web-code/): npm ci (a committed lockfile,
# same discipline as tests/e2e's — see the /dist .gitignore comment above)
# + tsc -b (typecheck) + vite build (→ web-code/dist/, served by
# kb-code-server's own spa::serve fallback) + the vitest unit suite. Mirrors
# `ci-spa` (web/'s own recipe) in shape; deliberately its OWN recipe, OUT of
# the `ci` aggregate — same two-command discipline as `ci-code` above (`just
# ci` proves kb proper untouched; `just ci-code`/`ci-code-spa` prove the
# kb-code SPA scaffold builds + its own tests pass).
ci-code-spa:
    # V70-A7 — `lint:themes` is the kbc-theme/1 contrast oracle (WCAG AA +
    # APCA + Oklab state separation incl. CVD simulation). It runs BEFORE the
    # unit suite so a palette regression fails on its own named step with a
    # table of offending pairs, rather than inside a vitest assertion.
    # OL F2 — the generator and the lint now live in ui/scripts/ (`npm run
    # lint:themes` runs `node ../ui/scripts/theme-lint.mjs`); the registry
    # stays in kb-code-server and the generated copy in ui/src/themes/ feeds
    # both SPAs (its drift test runs in each app's vitest).
    # V80-C1 — `lint:css-vars` is the undefined-CSS-custom-property gate (R0/
    # R4/R5 each independently found a `var(--name)` referencing a `--name`
    # nothing declares — an invalid var() silently falls back to inherited/
    # initial rather than erroring). A pure static scan of src/**/*.css (+
    # .ts/.tsx), no build needed, so it runs first.
    # v0.44 I3 — compile-free wire-type gates, before anything installs.
    scripts/check-ts-shadows.sh && scripts/check-wire-ratchet.sh
    # OL F10 — `lint:ratchet` is the two-way literal ratchet (web-code/ratchet.json;
    # see docs/web-internals.md "Frontend gates"). Pure node, runs with the lints.
    cd web-code && npm ci && npm run lint:css-vars && npm run lint:ratchet && npm run build && npm run lint:themes && npm test

# web-code/dist alone: the install + build half of `ci-code-spa`, without the
# lints and the vitest suite. ci.yml's code-e2e job runs this instead of
# `ci-code-spa` — its Playwright suite only needs the bundle kb-code-server's
# spa::serve fallback serves, the `code-spa` job already witnesses the lints
# and the unit suite on the same commit, and repeating them cost code-e2e
# ~30 s before the first browser test.
ci-code-spa-build:
    cd web-code && npm ci && npm run build

# W4.3 — the Search-Everywhere box's Playwright smoke: a real
# kb-code-server fast-profile binary against a fresh git fixture repo
# (web-code/e2e/fixture-repo.ts), driving the omnibox overlay + the
# /search page. Self-contained under web-code/e2e/ (its own package.json +
# playwright.config.ts), mirroring `ci-e2e` (root tests/e2e's own recipe)
# in shape; deliberately its OWN recipe, OUT of the `ci` aggregate — same
# two-command discipline as `ci-code`/`ci-code-spa` above. `ci-code-spa`
# runs first so the daemon's SPA fallback has a dist/ to serve.
# `--profile fast` (not `--release`): e2e is a functional smoke; shipping
# stays `just redeploy` / `build-embedder` / the image.
# This recipe is the from-scratch local sequence: it produces every input
# of the suite (web-code/dist, web/dist, the two fast binaries) and then
# runs it — `ci-code-e2e-run`, a SUBSEQUENT dependency (`&&`), so it starts
# only after the cargo line below.
ci-code-e2e: ci-code-spa ci-spa && ci-code-e2e-run
    # HK1: roundtrip.spec.ts boots a REAL kb-server beside the real
    # kb-code-server (kb -> kb-code -> Cited by -> kb), so this lane also
    # needs kb-server's fast binary and web/dist (`ci-spa`). One cargo
    # invocation: both share kb-core, and a single feature resolution
    # compiles it once.
    cargo build --profile fast -p kb-code-server -p kb-server

# The Playwright half of `ci-code-e2e`: install, then run the suite. It takes
# target/fast/{kb-code-server,kb-server}, web-code/dist and web/dist as it
# finds them.
ci-code-e2e-run:
    cd web-code/e2e && npm ci
    # --with-deps shells out to the distro package manager (apt); a host
    # without apt-get (a local Arch dev box) falls back to the browser-only
    # install, trusting system deps are already present. CI does not come
    # here: its jobs install the packages with .github/actions/browser-deps.
    # Parenthesized so `cd` scopes over both branches of the fallback (bare
    # `a && b || c` would run `c` from the original directory on failure).
    cd web-code/e2e && (npx playwright install chromium --with-deps || npx playwright install chromium)
    cd web-code/e2e && npm test

# Regenerate web/src/api/generated/ from the Rust wire types (ts-rs,
# feature ts-export). TS_RS_LARGE_INT=number — this API serialises
# i64/u64 as JSON numbers. web/src/api/drift.ts typechecks the
# hand-written client.ts types against the output.
#
# ONE cargo invocation, lib targets only:
#   - `--lib`: every `#[ts(export)]` type lives in a lib module of kb-core or
#     kb-server, and ts-rs emits each `export_bindings_*` test next to its
#     type, so the lib test binaries write every file. Without `--lib` cargo
#     also builds both crates' integration-test binaries (~45) with the
#     feature on, only for the `export_bindings` filter to match nothing in
#     any of them.
#   - `ci-workspace`'s package selection, not `-p kb-core` then
#     `-p kb-server`: cargo resolves features over the SELECTED packages.
#     Under this selection ts-export changes no third-party crate's features
#     (`cargo tree -e features`: it only adds ts-rs, ts-rs-macros and
#     termcolor), so every dependency artifact is the one `just ci` / CI's
#     workspace-test lane already built, and kb-core compiles once instead of
#     once per invocation. `-p kb-core` alone resolves different third-party
#     features and rebuilds the dependency tree under them.
# `kb-server/ts-export` already implies `kb-core/ts-export`; both are named
# so the line says which crates export.
types:
    rm -rf web/src/api/generated
    TS_RS_EXPORT_DIR={{justfile_directory()}}/web/src/api/generated TS_RS_LARGE_INT=number cargo test --workspace --exclude kb-embedder --exclude kb-code-server --exclude kb-code-cli --exclude kb-lip --features kb-core/ts-export,kb-server/ts-export --lib -- export_bindings

# Regenerate docs/api-routes.md — the complete METHOD/PATH/handler
# table extracted from crates/kb-server/src/router.rs.
# `ci-workspace`'s package selection, although only kb-server has an
# `api_docs` test target: cargo resolves features over the SELECTED packages.
# Under `-p kb-server` kb-core's dev-dependency proptest is not selected,
# getrandom loses its `sys_rng` feature, and kb-core + kb-server recompile
# (3m26s measured in CI). With this selection the build is the one `just ci`
# / CI's nextest sweep already produced.
#
# KB_WORKSPACE_FEATURES: the `--features ...` CI's sweep was built with, for the
# same reason. Empty locally.
api-docs:
    cargo test --workspace --exclude kb-embedder --exclude kb-code-server --exclude kb-code-cli --exclude kb-lip {{env('KB_WORKSPACE_FEATURES', '')}} --test api_docs -- --ignored

# Drift guard for the route table (same shape as types-check).
api-docs-check: api-docs
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -n "$(git status --porcelain -- docs/api-routes.md)" ]; then
      git status --short -- docs/api-routes.md
      echo "ERROR: docs/api-routes.md is out of sync — run 'just api-docs' and commit." >&2
      exit 1
    fi

# Drift guard: regenerating must be a no-op against the committed
# bindings. status --porcelain (not bare diff) so newly-exported types
# that haven't been committed yet also fail the check.
types-check: types
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -n "$(git status --porcelain -- web/src/api/generated)" ]; then
      git status --short -- web/src/api/generated
      echo "ERROR: web/src/api/generated is out of sync — run 'just types' and commit." >&2
      exit 1
    fi

# V76-R4a — regenerate web-code/src/api/generated/ from kb-code-server
# wire types (ts-rs, feature ts-export). Mirrors `types` (the kb SPA
# generator; there is no `gen-ts` recipe). TS_RS_LARGE_INT=number — this
# API serialises i64/u64 as JSON numbers. Committed, so CI can diff it.
# `--lib` and the package selection follow `types`' reasoning: every
# `#[ts(export)]` type is in kb-code-server's lib, and `ci-code`'s selection
# (not `-p kb-code-server` alone) keeps third-party features identical to
# what `just ci-code` / CI's code-test lane built — ts-export only adds
# ts-rs, ts-rs-macros and termcolor.
gen-ts-code:
    rm -rf web-code/src/api/generated
    TS_RS_EXPORT_DIR={{justfile_directory()}}/web-code/src/api/generated TS_RS_LARGE_INT=number cargo test -p kb-code-server -p kb-code-cli -p kb-lip --features kb-code-server/ts-export --lib -- export_bindings

# Drift guard: regenerating kb-code bindings must be a no-op against the
# committed files. Own recipe — never folded into `types-check`: each
# generator runs under its own test lane's package selection (`ci-workspace`
# vs `ci-code`) so that it reuses that lane's build, and one cargo
# invocation cannot carry both.
gen-ts-code-check: gen-ts-code
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -n "$(git status --porcelain -- web-code/src/api/generated)" ]; then
      git status --short -- web-code/src/api/generated
      echo "ERROR: web-code/src/api/generated is out of sync — run 'just gen-ts-code' and commit." >&2
      exit 1
    fi

# Build the SPA bundle (web/dist) — required before ci-e2e
ci-spa:
    cd web && npm ci && npm run build

# SPA unit tests + typecheck (vitest, node-only — no Rust, no daemon).
# Covers the pure logic: config deep-merge, lib/ derivations, sort/group.
test-spa:
    scripts/check-ts-shadows.sh
    # OL F10 — the css-vars lint and the literal ratchet (web/ratchet.json) for
    # kb; node-only, so they run before the install (docs/web-internals.md).
    node --test ui/scripts/css-undefined-vars.test.mjs ui/scripts/precompress.test.mjs
    node ui/scripts/css-undefined-vars.mjs web
    node ui/scripts/ratchet.mjs web
    cd web && npm ci && npm run typecheck && npm test

# Run the Playwright iframe + SPA smoke against a fast-profile build of
# kb-server. e2e is a functional smoke (keyword + SPA/iframe), not a
# shipping-perf test — `--release` stays for `redeploy` / the image.
# `ci-spa` runs first so the daemon's ServeDir has something to serve.
ci-e2e: ci-spa
    cargo build --profile fast -p kb-server
    # spa-lists-import-cli.spec.ts shells out to the fast-profile `kb`
    # binary (the reading-list import/export round-trip).
    cargo build --profile fast -p kb-cli
    cd tests/e2e && npm ci
    # Same apt-less-host fallback as `ci-code-e2e-run` above (see its comment).
    cd tests/e2e && (npx playwright install chromium --with-deps || npx playwright install chromium)
    cd tests/e2e && npm test

# Rebuild the release binary + SPA bundle from the CURRENT tree and restart
# the daemon for CONFIG, so the binary and bundle can never drift apart. A
# stale daemon serving a freshly-rebuilt SPA white-screens when the HTTP
# contract changed under it (the SPA reads a field the old daemon doesn't
# emit) — this rebuilds both halves together and swaps the process.
#   just redeploy /path/to/kb.toml
redeploy CONFIG:
    #!/usr/bin/env bash
    set -euo pipefail
    echo ">>> building release binaries (kb-cli + kb-embedder)"
    # kb-embedder is a sibling binary the daemon spawns (locate_embedder_bin);
    # building only kb-cli left it stuck at an old fastembed/ORT build.
    {{prio}} cargo build --release -p kb-cli
    # Separate invocation: invariant #26(b) keeps ORT out of the other binaries.
    {{prio}} cargo build --release -p kb-embedder
    echo ">>> building SPA bundle (web/dist)"
    # Always `npm ci` (see `redeploy-code`'s sibling comment) — the old
    # `[ -d node_modules ] || npm ci` shortcut silently builds against
    # stale deps when a pull only bumps package-lock.json without
    # touching node_modules' mtime.
    ( cd web && npm ci && npm run build )
    # Restart-or-start, clean env, stop-by-port and verification live in
    # scripts/redeploy-units.sh (self-tested with stubs): a systemd user unit
    # running this config is restarted; otherwise a fresh daemon starts under
    # `env -i` + an allow-list. See docs/self-host.md "Redeploying".
    scripts/redeploy-units.sh kb "{{CONFIG}}" "$(pwd)/target/release/kb"

# Same idea as `redeploy`, for the sibling kb-code-server daemon: rebuild
# the release binary + web-code SPA bundle from the CURRENT tree, then
# swap the running process, so the two can't drift apart. Unlike `redeploy`
# this takes no CONFIG arg — kb-code-server runs as a single instance off
# its default config (<config-dir>/kb-code.toml; `--config` exists but
# nothing here uses a second instance), so there's exactly one process to
# find and replace. kb-code-cli has no `daemon stop`-equivalent verb (no
# process-lifecycle commands at all — see `kb-code --help`), so the running
# instance is found and killed by matching its exact binary path instead of
# a pidfile.
#   just redeploy-code
redeploy-code:
    #!/usr/bin/env bash
    set -euo pipefail
    echo ">>> building release binaries (kb-code-server + kb-code-cli)"
    # Build the CLI too: building only the server left ~/.local/bin/kb-code
    # stuck at an old build (2026-09-25) while the daemon gained verbs the
    # CLI could not call (review sync/find/retrack/verify). One cargo
    # invocation so the two binaries always come from the same tree.
    # The server bin reads its version stamp from the environment at compile
    # time (it does not link kb-buildstamp, PF-B1); unset, `--version` and
    # /api/identity report 0.0.0-dev. The same values as crates/kb-buildstamp/
    # build.rs; empty without git, which falls back to the dev stamp.
    sha="$(git rev-parse --short=12 HEAD 2>/dev/null || true)"
    [ -z "$sha" ] || [ -z "$(git status --porcelain)" ] || sha="$sha-dirty"
    version="$(git describe --tags --match 'v[0-9]*' --always --dirty 2>/dev/null || true)"
    KB_BUILD_VERSION="$version" KB_BUILD_SHA="$sha" {{prio}} cargo build --release -p kb-code-server -p kb-code-cli
    echo ">>> building web-code SPA bundle"
    # Always `npm ci` here (not `redeploy`'s `[ -d node_modules ] || npm ci`
    # shortcut) — a pull that only bumps package-lock.json without touching
    # node_modules' mtime builds against stale deps under that shortcut and
    # fails silently-until-runtime. `npm ci` is cheap/fast when the lockfile
    # is already satisfied (still a full node_modules teardown+reinstall,
    # just a quick one on a warm cache — not literally free).
    ( cd web-code && npm ci && npm run build )
    # Unit detection, stop-by-port (read from kb-code.toml), clean-env start
    # and verification: scripts/redeploy-units.sh (self-tested with stubs).
    scripts/redeploy-units.sh code "$(pwd)/target/release/kb-code-server" "$(pwd)/web-code/dist"

# Sync the canon corpus from ~/project/research/kb-research (idempotent)
corpus-canon-sync:
    cp -r ~/project/research/kb-research/sample-artifacts/* corpus/canon/

# Verify *.localhost wildcard DNS resolves (artifact-subdomain prereq).
# Prefer getent; if getent is missing (minimal images) fall back to python3.
check-localhost-dns:
    #!/usr/bin/env bash
    set -euo pipefail
    if command -v getent >/dev/null 2>&1; then
      getent hosts s01.artifacts.localhost && exit 0
    elif python3 -c 'import socket; socket.getaddrinfo("s01.artifacts.localhost", 80)' 2>/dev/null; then
      echo "s01.artifacts.localhost resolves"; exit 0
    fi
    echo "FAIL: *.localhost does not resolve — Linux: dnsmasq address=/.localhost/127.0.0.1 or /etc/hosts" >&2
    exit 1

# Verify onnxruntime is loadable (prereq for spike-fastembed)
check-onnxruntime:
    @echo "ORT_DYLIB_PATH=${ORT_DYLIB_PATH:-(unset, fastembed will try system loader)}"
    @if [ -n "${ORT_DYLIB_PATH:-}" ] && [ ! -f "$ORT_DYLIB_PATH" ]; then echo "FAIL: ORT_DYLIB_PATH points to missing file"; exit 1; fi
    @ldconfig -p 2>/dev/null | grep -i onnxruntime || echo "(no system onnxruntime — fallback to ORT_DYLIB_PATH or download upstream)"
