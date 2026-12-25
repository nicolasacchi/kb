# Packaging & release

How kb ships: prebuilt binaries per platform, a `curl | sh` installer, and
ghcr container images, all produced from one tag push. This repo is already
public and the pipeline below is live; the "Cutting a release" section
further down is the runbook for pushing the next tag.

## What's already wired up

| Artifact | Path | What it does |
|---|---|---|
| Release workflow | [`.github/workflows/release.yml`](../.github/workflows/release.yml) | On a `v*` tag, ships **all three halves** (see [What a `v*` tag ships](#what-a-v-tag-ships) below). |
| Installer | [`scripts/install.sh`](../scripts/install.sh) | POSIX `curl \| sh`-safe. Detects OS/arch, downloads the latest release tarball, installs both binaries into `~/.local/bin` (honors `$PREFIX`), verifies `kb --version`. |
| Bootstrap command | [`../plugins/kb-memory/commands/kb-setup.md`](../plugins/kb-memory/commands/kb-setup.md) | `/kb-setup` inside Claude Code — guided first-run: install → daemon → `kb.toml` (memory + sessions) → start → verify. |

## What a `v*` tag ships

One tag, three shipping surfaces (kb, kb-code and the host-side kb-term), one workflow. `release.yml` publishes:

| Half | Release assets (per target) | Image |
|---|---|---|
| **kb** | `kb-<ver>-<triple>.tar.gz` + `.sha256` — `kb`, `kb-embedder`, `INSTALL`, `share/kb` | `ghcr.io/nicolasacchi/kb:<ver>` + `:latest` |
| **kb-code** | `kb-code-<ver>-<triple>.tar.gz` + `.sha256` — `kb-code-server`, `kb-code`, `kb-lip`, `INSTALL`, `share/kb-code` | `ghcr.io/nicolasacchi/kb-code:<ver>` + `:latest` |
| **kb-term** | `kb-term-<ver>-x86_64-unknown-linux-gnu.tar.gz` + `.sha256` — `kb-termd`, `kb-term`, `kb-tap`, tmux 3.7c, `share/kb-term` | — (x86_64 only, no image) |

`<triple>` is `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu` —
five tarballs per release, each with a checksum sidecar. **kb-code** is the
sibling read-first code-browsing daemon (`crates/kb-code-server` +
`crates/kb-code-cli`) and `kb-lip` its standalone opt-in LSP→HTTP adapter
(`crates/kb-lip`): a separate daemon on its own port (4747), shipped from the
same repo and the same tag, never a `kb` subcommand.

Both images come from the one repo-root `Dockerfile`; kb-code's is its
`kb-code-runtime` target, kb's is the (deliberately last) `runtime` stage.

The kb and kb-code tarballs bundle their SPA (since v0.44) under `share/`:
`share/kb/web/dist` + `share/kb/sample-corpus`, and
`share/kb-code/web-code/dist`. Each daemon resolves it at
`<exe dir>/../share/<pkg>/…` when `KB_SPA_DIST` / `KB_CODE_SPA_DIST` is unset
and no `./web/dist` exists; `install.sh` copies `share/` to `$PREFIX/share`.
The SPAs are built in the same job and with the same stamp as the binaries. The
container images bake both SPAs in, plus the embedding model.

The kb-code assets are **additive**: they never alter a kb asset, and
[`scripts/install.sh`](../scripts/install.sh) — which resolves
`kb-<version>-<triple>.tar.gz` by name — installs kb only.

## Why hand-rolled, not cargo-dist

kb ships **two** binaries. `kb-embedder` is a workspace member but must be
built/tested in a **separate** `cargo build` invocation from workspace
sweeps (`--exclude kb-embedder`): otherwise kb-core's `local-embedder`
feature unifies and links ONNX Runtime into `kb` (architecture invariant
#26 / `docs/self-host.md`). cargo-dist models a workspace and builds
members together, and it generates+owns its own release workflow with
un-pinned action refs — fighting both that split and ci.yml's 40-char-SHA
action-pinning discipline. The hand-rolled `release.yml` keeps the two
builds explicit and mirrors ci.yml's pins: every action it uses is pinned to a
commit SHA. Full rationale is in
the header comment of `release.yml`.

kb-code's three binaries were added to the **same** per-target `binaries`
job rather than a parallel one, on measured evidence: the last three green
release runs took 48–58 min (x86_64) and 42–44 min (aarch64) for kb +
kb-embedder, and `kb-code-server` links `kb-core`, so the dominant cost — the
lance/datafusion/arrow release graph — is already compiled in that job's
target dir. A separate job would recompile it from scratch. Projected worst
case is ~110 min against a 180-minute timeout and GitHub's hard 360-minute
cap. They are still separate `cargo build` invocations, but for a different
reason than the ORT split above: none of the three enables `local-embedder`,
so what matters is only that they stay OUT of the `kb-embedder` invocation.

## Release cadence

Tag a `v*` release **at least monthly**, and **within 72 hours of any security
fix** landing on `main`. kb-code milestone tags (`kb-code-vN.M`) do not trigger
`release.yml` (its trigger is `on: tags: [v*]`); they ride the next `v*` tag.
Before tagging: confirm the `ci.yml` push run on `main` is green for the exact
commit (the release's `verify-ci` job refuses otherwise), and dry-run the gate
with `gh workflow run release.yml -f dry_run=true -f sha=<sha>`. That run
builds and publishes nothing. Never push a throwaway plain `vX.Y` tag: it is a
real release and takes over `:latest`. A curated
release note placed at `packaging/release-notes/<tag>.md` becomes the release
body (`--generate-notes` is thin on direct-to-main commits). After the run, the
`channels exist` job must be green: it anonymously resolves `:latest` and
`:<ver>` for both ghcr packages and the latest-release lookup `install.sh`
uses. `ghcr-gc` never deletes a version carrying a semver or `latest` tag
(`scripts/ghcr-gc.sh`, selection pinned by `scripts/ci/ghcr-gc-selftest.sh`).

## Cutting a release

Run top-to-bottom for any new `vX.Y.Z` tag.

1. **Pre-flight.**
   - `just ci` green locally (or the PR's CI green); `bash -n scripts/install.sh` clean.
   - `just ci-selfcheck` prints no `SELFCHECK PENDING` line. Each such line
     names a download that has no committed sha256 yet and the command that
     fills it in. A release stops while the one for Bun is missing.
   - Dry run: `gh workflow run release.yml -f dry_run=true -f sha=<sha>`. It
     runs the `verify-ci` gate and the plan, and builds nothing.
   - Optional rehearsal: push a throwaway tag **with a `-` suffix** (e.g.
     `v0.0.0-rc1`) to run `release.yml` end-to-end **before** the real tag. It
     is public, but nobody gets it by default: a suffixed tag makes a GitHub
     prerelease and pushes only the `:0.0.0-rc1` image tag. `:latest` and the
     "latest release" that `install.sh` reads do not move. Delete the tag, the
     prerelease and the two image versions by hand afterwards; `ghcr-gc` never
     removes them. A plain `v0.0.1` tag is a real release, not a rehearsal.

2. **Tag the release.** Push to `main`, wait for that commit's `ci` push run
   to finish green (`verify-ci` requires it and does not wait), then tag the
   same commit and push the tag.
   ```bash
   git push origin main
   # wait for the ci push run on main for this commit to be green
   git tag -a vX.Y.Z -m "kb vX.Y.Z"
   git push origin vX.Y.Z
   ```

3. **Watch `release.yml`.** Actions tab → the `release` run. Verify:
   - `plan` printed `publish=true` and the version you expect.
   - both `binaries` legs and `images` are green. These jobs only build; they
     hold a read-only token. If `aarch64-unknown-linux-gnu` fails on the
     embedder link, it's the ORT aarch64 prebuilt: wire `ORT_LIB_PATH=<dir>`
     pointing at a system libonnxruntime. `publish` needs both legs, so a
     failed leg means no release yet; re-run the failed job.
   - `publish` attached five tarballs + five `.sha256` files:
     `kb-<ver>-<triple>` and `kb-code-<ver>-<triple>` for both triples and
     `kb-term-<ver>-x86_64-unknown-linux-gnu`. Spot-check one: `tar tzf` on a
     kb-code tarball should list `kb-code-server`, `kb-code`, `kb-lip`,
     `INSTALL` and `share/kb-code/web-code/dist/index.html`.
   - `publish` pushed `ghcr.io/nicolasacchi/kb:<ver>` and
     `ghcr.io/nicolasacchi/kb-code:<ver>`, and `:latest` for both when this is
     the highest stable version.

   The release is a draft until the last step of `publish`. If that job dies
   half way, use **Re-run failed jobs** (within 7 days, while the built files
   are kept): it picks up the draft. Once the release is published a full
   re-run refuses, because users may have verified its files. To replace them
   on purpose, dispatch on the tag:

   ```bash
   gh workflow run release.yml --ref vX.Y.Z -f dry_run=false -f overwrite_published=true
   ```

   A dispatch never moves `:latest` or the "latest release".

4. **Test `install.sh` on a clean machine** (a fresh container / VM, no cargo):
   ```bash
   curl -fsSL https://raw.githubusercontent.com/nicolasacchi/kb/main/scripts/install.sh | sh
   kb --version
   ```

   `install.sh` has been verified end-to-end in clean containers (Debian
   trixie, Ubuntu 24.04, Fedora 41, Debian 12, Alpine) against a
   faithfully-built release tarball. Its detect/download/checksum/extract/
   place logic works on every distro; the **prebuilt bundle requires glibc
   ≥ 2.39** (kb-embedder's static ORT forces it — it needs GCC 12+/
   GLIBCXX_3.4.30 to build and glibc 2.39 to run, so it will neither build on
   ubuntu-22.04 nor run on Debian 12 / Ubuntu 22.04 / RHEL 9 / Alpine);
   `install.sh` detects that before it replaces anything and points at the
   Docker image instead. To
   reproduce this kind of smoke test without a real release:
   `KB_BASE_URL=http://host:PORT KB_VERSION=X.Y.Z sh install.sh` against a
   locally-served tarball.

5. **Announce (optional, for a notable release).** e.g.
   [selfh.st](https://selfh.st/) (self-hosted software directory),
   [awesome-selfhosted](https://github.com/awesome-selfhosted/awesome-selfhosted).
