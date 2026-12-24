# Contributing to kb

kb is a self-hosted daemon that indexes, searches, and serves a personal
collection of LLM-generated HTML/Markdown artifacts — see
[README.md](README.md) for the overview, [docs/cli.md](docs/cli.md) /
[docs/http-api.md](docs/http-api.md) for the user-facing surface, and
[docs/research/index.html](docs/research/index.html) for the design
rationale behind it. This is a small, opinionated project; the bar for a
patch is green CI and a clear commit message.

## Developer Certificate of Origin (DCO) — sign off your commits

kb uses the [Developer Certificate of Origin](https://developercertificate.org/)
(the same lightweight mechanism the Linux kernel, GitLab, and many CNCF
projects use) instead of a heavyweight CLA. Every commit must carry a
`Signed-off-by` line certifying you wrote the patch (or have the right to
submit it under the project's MIT license):

```
Signed-off-by: Jane Doe <jane@example.com>
```

Add it automatically with `-s`:

```bash
git commit -s -m "fix(kb-core): handle empty corpus on first index"
```

The full text you certify is in [CLA.md](CLA.md). A CI check
(`.github/workflows/repo-hygiene.yml`) verifies every commit in a PR is signed off —
**this is enforced**, not a formality; a PR with an unsigned commit is red.

## Building + testing

`justfile` is the canonical command list. Essentials:

```bash
just ci          # workspace + embedder fmt/clippy/tests, generated-file drift, doc gates
just ci-spa      # web/ npm ci + npm run build → web/dist/
just ci-code     # the kb-code sibling daemon's own fmt + clippy + tests
just ci-all      # mirrors nearly every ci.yml lane
```

For the inner loop, `cargo build --profile fast -p kb-cli` (no LTO,
`codegen-units=16`, ~3x faster than `--release`) is enough to try a change;
reserve `--release` for the binary you'll actually run. Prefix any build
likely to run past 30s with `nice -n 20 ionice -c 3` (a full release link +
the lance/datafusion compile runs 20+ minutes cold) so it doesn't starve
everything else on the box.

**Always `--exclude kb-embedder`** on a workspace sweep — `cargo test
--workspace --exclude kb-embedder --no-fail-fast` /
`cargo clippy --workspace --exclude kb-embedder --all-targets -- -D warnings`.
kb-embedder is the only crate that links ONNX Runtime (via kb-core's
`local-embedder` feature); a bare `cargo test --workspace` unifies that
feature ON across the shared kb-core rlib and pulls a statically-linked ONNX
Runtime into every downstream crate — slow to link and not the real shipping
shape. The embedder has its own recipe: `just ci-embedder`.

New to the codebase? Start with [README.md](README.md) and the docs index
([docs/README.md](docs/README.md)), then
[docs/architecture-invariants.md](docs/architecture-invariants.md) — read the
matching entry before changing a load-bearing subsystem.

## CI

`.github/workflows/ci.yml` runs on every push/PR to `main`, all on
GitHub-hosted runners: `workspace-lint` (fmt + clippy) and `workspace-test`
(nextest + doctests + the API route table + the generated TS wire types),
`e2e-shard` (Playwright iframe/SPA smoke), `embedder-lint` + `embedder-test`
(the ORT-linking surface), `code-lint` + `code-test` + `code-spa` + `code-e2e`
(the kb-code sibling daemon, its CLI and generated TS wire types, kb-lip and
the web-code SPA), `web-unit` (SPA
typecheck + vitest), the kb-term lanes (`term-tap`, `term-int`, `term-e2e`),
`hook-omp` and `supply-chain` (`cargo-deny` and the compile-free gates). The
slow lanes are split across runners: `workspace-test` runs as two legs, `lib`
and `cli`, and `code-test` as one (`ci/nextest-legs.toml`; a new test file
lands in the catch-all leg; a leg compiles the `tests/` files of kb-server
and kb-code-server that can be modules as one generated binary, so CI
reports `kb-server::ci_bundle dispatch_rebind::NAME` for the test a local
run calls `kb-server::dispatch_rebind NAME`);
`build-fast` compiles the fast-profile binaries once for `e2e-shard` (six
Playwright shards, two side by side on each of three runners), `term-e2e` and
`code-e2e` (two shards on one runner), or takes them from an earlier run on
`main` or on the same branch when nothing the build reads has changed
(`scripts/ci/fast-bins-key.py`; `main` always builds). The shards are
cut to equal measured time from `ci/e2e-durations.json` (`scripts/ci/e2e-shards.py`; a
new spec needs no entry). The legs and the shards are
summed against the floors in `ci/test-floors.toml` by `ci-gate`, which holds
the verdict of each split lane. What a pull request does not touch is skipped
step by step, so the job still reports, except in the three lanes that wait for
`build-fast` (`e2e-shard`, `term-e2e`, `code-e2e`): those are skipped as whole
jobs, which `ci-gate` accepts only on `build-fast`'s verdict. A docs-only change
skips the compile and test steps of every lane that does not read the document
(`scripts/ci/docs-only.sh`), a change confined to the SPAs and their e2e
suites skips the Rust lanes (`scripts/ci/no-rust.sh`, which lists the few
files under `web/` and `web-code/` that Rust reads), and the kb-code lanes run
only when their inputs change (`scripts/ci/code-changed.sh`). Lanes are also
module-scoped: a pull request confined to modules a lane neither links,
bundles nor reads skips that lane (`ci/impact.toml` lists, per lane, the
modules it is unaffected by). Documentation edited
next to such a change (`docs/*.md`, `CLAUDE.md`, the plugin READMEs: `[prose]`
in `ci/impact.toml`) does not bring a skipped lane back unless the lane reads
that file. A new test or script that reads a document fails `just ci-selfcheck`
until the document is listed for its lane (`reads` in `ci/impact.toml`,
`RUST_READ_PROSE` in `scripts/ci/no-rust.sh`). Pushes to `main`
run everything. `ci-gate` needs every job. A separate workflow
(`repo-hygiene.yml`, one job) gates the DCO sign-off described above and runs a
leak gate over the whole tree on every PR. `installer.yml` self-tests
`scripts/install.sh`, the kb-term installer and the first-run smoke script
(`scripts/ci/first-run-selftest.sh`); `canaries` and
`bench-nightly` run nightly and are not required; `perf-compare` measures two refs
side by side (`bench/perf-compare/`) and `perf-fts` the upkeep of the full-text
indexes or the cost of storing a document again, both only when started by hand;
`mutants` runs when a PR
carries its label. After a release,
`first-run.yml` installs the published tarballs and image on clean distros (see
[docs/packaging.md](docs/packaging.md)). All of it must be green before merge.

## Working without a local toolchain

You can develop with only git and `gh`.

- **Test:** open a draft PR, or run `gh workflow run ci.yml --ref <branch>` in
  a repository you can write to (your fork works). A change limited to
  `docs/research`, `docs/bench`, `docs/guide`, the release notes,
  `SECURITY.md`, `CLA.md` or `CONTRIBUTING.md` skips the compile steps on a PR.
- **Screenshots:** `gh workflow run ci.yml --ref <branch> -f update_snapshots=true`,
  then `gh run download <run-id> -n e2e-snapshots` (kb) or
  `-n code-e2e-snapshots` (kb-code), and commit the files.
- **Lockfiles and the licence notice:** edit the manifest, then add the
  `regen-lockfiles` label (same-repository PRs only) or run
  `gh workflow run lockfile-regen.yml --ref <branch>`. The bot's commit does
  not start CI: push another commit afterwards.
- **kb-code binaries:** `gh workflow run gates-binary.yml --ref <branch>`, then
  download the `kb-code-gates-<sha>` artifact.
- **Not available from CI:** a `kb` binary or image for a branch (images exist
  only for `main` commits and `v*` tags), and regenerated
  `web/src/api/generated`, `web-code/src/api/generated` or
  `docs/api-routes.md`. The drift checks only name the stale files. Produce
  those with `just types`, `just gen-ts-code` and `just api-docs` on a machine
  with Rust.

## Commit + PR conventions

- **Conventional-commit subject:** `feat(crate): summary`, else `fix:` /
  `docs:` / `chore:` / `feat(spa):`. If your change is one phase of a larger,
  multi-commit piece of work, name the phase: `feat(crate): summary (PhaseID)`.
- **Sign off every commit** (`git commit -s`) — the DCO check gates it.
- **Co-Authored-By trailer when AI drove the change.** If an AI coding agent
  wrote some or all of a commit, add a trailer naming the model that drove it
  (e.g. `Co-Authored-By: Claude <noreply@anthropic.com>`) — don't attribute a
  different model than the one that actually did the work.
- Keep PRs focused, phased, each green on its own; kb ships as a sequence of
  small green-CI commits on `main`, not long-lived feature branches.
- If you change the HTTP API, run `just api-docs` so
  [docs/api-routes.md](docs/api-routes.md) stays current
  (`just api-docs-check` gates it).
- **All workflows, including image builds and nightly benches, run on
  GitHub-hosted runners** (standard `ubuntu-latest` minutes, free on a public
  repo).

## Where to start

kb has no generic plugin SDK, but it does have named extension surfaces —
full picture in [docs/extending.md](docs/extending.md). Three of them need
**no coordination with core maintainers** at all, because they never touch
the storage actor, the atlas, or the security stack:

- **Agent-layer plugins** (`plugins/<name>/`) — Claude Code hooks/skills/commands
  that just drive the `kb` CLI against a running daemon. See the existing
  `kb-memory`/`kb-research`/`kb-comments`/`kb-reflect`/`kb-code` plugins for
  the shape.
- **Subprocess sidecars** — an out-of-process plugin speaking newline-delimited
  JSON over stdio, the same pattern the embedder itself uses. Any heavy,
  optional, or foreign-language extension (an alternate embedder, a new file
  extractor) fits here.
- **Sibling daemons** (`kb-sibling/1`) — a separate deployed binary with its
  own storage that calls kb over HTTP, the pattern kb-code follows. See
  [docs/extending.md § 5](docs/extending.md) for the identity-handshake
  contract two independently-deployed binaries must honor.

A change to core kb itself — a new route, a storage schema change, anything
touching the indexer or the security middleware — is a normal PR against
`crates/`, but read [docs/architecture-invariants.md](docs/architecture-invariants.md)
first: it documents the load-bearing constraints (single-writer-per-kb
storage, deterministic atlas, fail-closed security) that break silently at
runtime rather than at compile time.

Note: the `CLAUDE.md` files throughout this repo (root, `crates/kb-core/`, `crates/kb-code-server/`, `web-code/`)
are instructions for AI coding agents working in this codebase, not
contributor documentation — useful background reading, but not written for a
human contributor's first PR.

## License

kb is MIT-licensed ([LICENSE](LICENSE)). Contributions are accepted under
the same license, as certified by your DCO sign-off.
