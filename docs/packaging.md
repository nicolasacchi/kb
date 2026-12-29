# Packaging + distribution

How kb is built into shippable artifacts: the Docker images, the
per-target release tarballs, and the `curl | sh` installer. All three
channels are built and wired into CI (`.github/workflows/release.yml`,
triggered on a `v*` tag push) — see
[packaging/README.md](../packaging/README.md) for the full asset list and
the release checklist.

## The two-binary distribution rule

kb ships **two** binaries that must live in the **same directory**:

- `kb` — the CLI + daemon (no ONNX Runtime linked).
- `kb-embedder` — the embedding/rerank sidecar (statically-linked ONNX
  Runtime).

`kb` spawns the sidecar by path: `kb-core`'s `embed_ipc::locate_embedder_bin()`
resolves `$KB_EMBEDDER_BIN`, else `current_exe().parent()/kb-embedder`, else
`kb-embedder` on `$PATH`. **Any installer or archive that ships `kb` without
`kb-embedder` beside it degrades the install to keyword-only search.** Every
distribution channel below ships both, and `install.sh` replaces both together
or neither: it copies the new files beside the old ones, tries the new `kb`,
then renames. A running kb can be upgraded that way; restart it afterwards.

They must also be built in **separate cargo invocations** — a single
`cargo build` over both feature-unifies `kb-core`'s `local-embedder`
feature and pulls ONNX Runtime into `kb` too (architecture invariant §26).

## Docker

The [`Dockerfile`](../Dockerfile) is the canonical build. Its base images,
crates and npm packages are pinned; Debian packages are not, so two builds of
one commit are not identical to the byte:

```bash
KB_GIT_SHA=$(git rev-parse --short=12 HEAD)
KB_BUILD_VERSION=$(git describe --tags --match 'v[0-9]*' --always 2>/dev/null || printf '%s' "$KB_GIT_SHA")
KB_BUILD_VERSION=${KB_BUILD_VERSION#v}
docker build \
  --build-arg KB_GIT_SHA="$KB_GIT_SHA" \
  --build-arg KB_BUILD_VERSION="$KB_BUILD_VERSION" \
  -t kb:latest .
```

It builds both binaries (separate invocations), bakes in the SPA bundle
(`KB_SPA_DIST`) and the default embedding model, runs as a non-root user
(uid 1000), carries OCI image labels, and declares a `HEALTHCHECK` against
[`/healthz`](self-host.md). See [self-host.md](self-host.md) for running it.
Before it loads a model, `kb-embedder` compares the files with the sha256
values in [`crates/kb-core/model-digests.toml`](../crates/kb-core/model-digests.toml)
and refuses on a difference, so a changed download stops the build. A model
without an entry there is used unverified, with a warning.

The same Dockerfile also builds the **kb-code** image — the sibling
read-first code-browsing daemon (`kb-code-server`), its `kb-code` CLI (to copy
out to a host, see [kb-code.md](kb-code.md)) plus its `web-code` SPA
(`KB_CODE_SPA_DIST`), with no embedder, no ONNX Runtime and no baked model —
from its own `kb-code-runtime` target:

```bash
docker build --target kb-code-runtime \
  --build-arg KB_GIT_SHA="$KB_GIT_SHA" \
  --build-arg KB_BUILD_VERSION="$KB_BUILD_VERSION" \
  -t kb-code:latest .
```

kb's `runtime` is deliberately the **last** stage, so a bare `docker build`
keeps producing the kb image and kb-code is only ever reachable by an
explicit `--target`. A `v*` tag publishes both as
`ghcr.io/nicolasacchi/kb:{version,latest}` and
`ghcr.io/nicolasacchi/kb-code:{version,latest}`, alongside per-target
`kb-<ver>-<triple>.tar.gz` and `kb-code-<ver>-<triple>.tar.gz` archives — the
full asset list is in [`packaging/README.md`](../packaging/README.md).

## Prebuilt releases — hand-rolled, not cargo-dist

A `v*` tag push runs [`.github/workflows/release.yml`](../.github/workflows/release.yml),
which builds and publishes **all three halves** from one workflow:

| Half | Release assets (per target) | Image |
|---|---|---|
| **kb** | `kb-<ver>-<triple>.tar.gz` + `.sha256` — `kb`, `kb-embedder`, `INSTALL`, `share/kb` | `ghcr.io/nicolasacchi/kb:<ver>` + `:latest` |
| **kb-code** | `kb-code-<ver>-<triple>.tar.gz` + `.sha256` — `kb-code-server`, `kb-code`, `kb-lip`, `INSTALL`, `share/kb-code` | `ghcr.io/nicolasacchi/kb-code:<ver>` + `:latest` |
| **kb-term** | `kb-term-<ver>-x86_64-unknown-linux-gnu.tar.gz` + `.sha256` — `kb-termd`, `kb-term`, `kb-tap`, tmux 3.7c, `share/kb-term` | — (x86_64 only, no image) |

`<triple>` is `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu` —
the aarch64 leg runs on a **native** `ubuntu-24.04-arm` GitHub-hosted
runner, not a cross-compile, which sidesteps the usual cross-linking risk
for `kb-embedder`'s statically-bundled ONNX Runtime. Both image-backed
tarballs carry their web reader under `share/` (`share/kb/web/dist` +
`share/kb/sample-corpus`, `share/kb-code/web-code/dist`), the layout the
container images use. Both daemons resolve it relative to their own
executable (`<prefix>/bin/kb` beside `<prefix>/share/kb/web/dist`) when
`KB_SPA_DIST`/`KB_CODE_SPA_DIST` is unset and there is no `./web/dist`;
`install.sh` copies `share/` to `$PREFIX/share`. The images bake the SPAs in
and additionally the embedding model.

Versioning stays git-tag-derived
(the workspace pins `version = "0.0.0"`; `VERSION="${GITHUB_REF_NAME#v}"`
in the workflow, matching the `KB_GIT_DESCRIBE` build stamp — see
`routes/identity.rs`), so there is no crate-version bump to keep in sync
per release.

A third archive, `kb-term-<ver>-x86_64-unknown-linux-gnu.tar.gz`, ships the
host-side kb-term release (the `kb-termd` runner, the `kb-term` client, the
compiled `kb-tap` and the pinned tmux 3.7c under `libexec/kb-term/`, plus
`share/kb-term`). It is installed by `scripts/install-kb-term.sh`, verified
the same way as the others (see [Verifying a release](#verifying-a-release)).

The workflow keeps building and publishing apart. The jobs that compile hold a
read-only token and hand over their files with sha256 values; one `publish`
job, which compiles nothing, checks those values, signs and uploads. Nothing in
the workflow restores a cache, the pinned tmux is always built from its
checksum-verified source, and the Bun that is compiled into `kb-tap` is
compared with the sha256 in `scripts/ci/fetch-bun.sh`. The release stays a
draft until every file is attached. `:latest` and the "latest release" move
only when a tag push publishes the highest stable version.

`just ci-selfcheck` holds every workflow that publishes something to these
rules. It also lists, as `SELFCHECK PENDING`, each download that has no
committed sha256 yet.

[cargo-dist](https://opensource.axo.dev/cargo-dist/) was evaluated and
**rejected** in favor of this hand-rolled workflow, for two reasons
(full rationale in `release.yml`'s header comment):

1. **The two-binary split.** `kb-embedder` must be built in a *separate*
   `cargo build` invocation from `kb` (invariant §26) or a single build
   unifies `kb-core`'s `local-embedder` feature and links ONNX Runtime
   into `kb` too. cargo-dist models a workspace and builds its members
   together — steering it away from that is exactly the shape it makes
   awkward.
2. **SHA-pinned actions.** `ci.yml` pins every third-party action to a
   40-char commit SHA; cargo-dist generates and owns its own release
   workflow with tag/floating action refs, which would drift on every
   `dist` upgrade. The hand-rolled file mirrors `ci.yml`'s pins and
   otherwise uses the preinstalled `gh`/`docker` CLIs; every action it uses is
   pinned to a commit SHA.

## Verifying a release

Every release tarball and both container images carry a SLSA build-provenance
attestation produced by the release workflow
(`actions/attest-build-provenance`), signed through GitHub's OIDC identity. A
`.sha256` sidecar proves integrity only; the attestation proves the artifact
was built by this repository's release workflow.

```bash
# a tarball (needs gh, signed in)
gh attestation verify kb-<ver>-x86_64-unknown-linux-gnu.tar.gz -R nicolasacchi/kb \
  --signer-workflow nicolasacchi/kb/.github/workflows/release.yml \
  --source-ref refs/tags/v<ver>

# an image (the same for ghcr.io/nicolasacchi/kb-code)
gh attestation verify oci://ghcr.io/nicolasacchi/kb:<ver> -R nicolasacchi/kb \
  --signer-workflow nicolasacchi/kb/.github/workflows/release.yml \
  --source-ref refs/tags/v<ver>
```

Keep both extra flags. With `-R` alone the check passes for a file that any
workflow on any branch of the repository signed, and for an old release's file
under a new name. If your `gh` does not know a flag, upgrade it.

`scripts/install.sh` runs the tarball check itself, with both flags, when `gh`
is on `PATH` and signed in, and **fails closed**: a missing `.sha256` sidecar, a
missing sha256 tool, a failed attestation, or a `gh` without those flags aborts
the install. `KB_INSECURE_SKIP_VERIFY=1` is the explicit override. Without `gh`,
or with a signed-out one, it checks the checksum only and says so.

Releases published before v0.44 carry no
attestation, so with `gh` signed in `install.sh` **hard-fails** for every
tag before v0.44 (v0.43 included) and for any `KB_BASE_URL` mirror whose
tarballs were not attested by this repository; pin one with `KB_VERSION=`
(or point at a mirror) only together with `KB_INSECURE_SKIP_VERIFY=1`.

### Attestation referrers and ghcr cleanup

Image attestations are stored as OCI referrers, and ghcr can list them as
**untagged** package versions beside the tagged image. The `ghcr-gc` job never
deletes untagged versions (deleting one could orphan an attestation that a
tagged image still references), so they accumulate without bound — safe, but
not free. Clean them by hand when it matters: list the package's versions in
the GitHub UI (Packages -> the image -> Versions -> untagged) or with
`gh api /users/<owner>/packages/container/<name>/versions`, confirm that a
version is not referenced by a live tag (`gh attestation verify
oci://ghcr.io/<owner>/<name>:<ver>` must still pass for every tag you keep
afterwards), and delete only the unreferenced ones.

## Post-release smoke (first-run)

`.github/workflows/first-run.yml` answers one question after every release:
does the PUBLISHED artifact work for a stranger? It installs the tag with the
tag's own `scripts/install.sh` (fetched by a second checkout of the tag into
`release/`) (checksum verified, build provenance verified
with an upstream `gh`), starts `kb daemon` on a spare loopback port against a
copy of the sample corpus, then checks that the SPA is served from
`<bin>/../share/kb/web/dist` with no environment variable, that keyword
(`--mode keyword`, no embedding model) search finds a seeded document, that
the file watcher indexes a file written while the daemon runs, and that
`kb daemon doctor` is healthy. The checks live in one script,
`scripts/ci/first-run-smoke.sh`, which prints `STEP n/8 ... ok|FAIL` lines and a
final `RESULT <leg> PASS|FAIL`.

Legs: tarball on `debian:trixie` (provenance REQUIRED), `ubuntu:24.04`,
`fedora:latest` and `debian:trixie` on an arm64 runner (aarch64 tarball), plus a
`docker` leg that pulls `ghcr.io/nicolasacchi/kb:<version>` anonymously (no
login, which is itself the "a stranger can pull it" check), mounts the tag's
`corpus/canon`, and requires the image HEALTHCHECK to report healthy.

- **Harness from main, release from the tag.** Each leg checks out the
  workflow's own ref (main) for the harness (the workflow, `first-run-smoke.sh`,
  `first-run-hits.sh`) and the tag into `release/` for what a user would get
  (`scripts/install.sh`, `corpus/canon`; the tarball and image are the tag's by
  construction). A harness fix therefore applies to an already-published tag; a
  re-dispatch of `first-run.yml -f tag=<tag>` after merging is enough.
- **Hit predicate.** `scripts/ci/first-run-hits.sh` counts the `"id"` entries of
  the real `kb search --json` shape (`print_hits_json` in
  `crates/kb-cli/src/commands/search.rs`: `hits[]` of `id`, `kb_category`,
  `path`, `title`); there is no `source_relative`. It uses grep only, since not
  every leg's container has `jq`. The selftest's stub emits that exact shape and
  pins the helper against a golden, an empty result and an error output.
- **Trigger.** `workflow_run` of the `release` workflow (tag-push runs that
  succeeded) and `workflow_dispatch`. It is not a release-published trigger:
  the release is published with the default `GITHUB_TOKEN`, which never starts
  other workflows. `workflow_run` only fires from the default
  branch's copy of the file, so the first automatic run is the first release
  after the workflow lands.
- **By hand.** Actions -> first-run -> Run workflow, tag `v0.44` (or
  `gh workflow run first-run.yml -f tag=v0.44`). The run's step summary lists
  each leg's STEP lines, whether provenance was `ok` or `not-checked`, and the
  `report` job's table.
- **It reports, it does not gate.** A red run never unpublishes or blocks a
  release; `release.yml` does not depend on it. A failing provenance check on
  the debian leg is a real finding about the release, not a smoke bug.
- **PR-time coverage.** `scripts/ci/first-run-selftest.sh` (wired into the
  `installer` workflow) drives the same script against a fake file:// mirror and
  a stub daemon, including negative cases (unhealthy daemon, zero hits, missing
  SPA, missing checksum sidecar) and a lint of the workflow's trigger shape.
- **Tarball legs are model-free.** The smoke writes `[defaults]
  disable_embedder_fallback = true` into its throwaway `kb.toml`, so the daemon
  does not try to download the registry-default embedding model on a clean
  runner; it gates on keyword search only. The install step (download and
  verify) is retried once after 30 s for CDN lag; a failure in any later step is
  not retried.
- **`kb add` rewrites the whole config.** It re-serialises every section, so a
  fresh `kb.toml` already holds `[server] addr = "127.0.0.1:4000"` and
  `[defaults] disable_embedder_fallback = false`. The smoke therefore replaces
  those keys in place (`set_toml_key`) instead of appending sections, and the
  selftest's stub `kb add` mirrors that shape (plus a minimal-config variant).
- **Docker leg.** It probes `127.0.0.1:4000` from inside the container (`docker exec`), with no
  host networking and no published port, relying on the image's own default
  address (the same one its CMD and HEALTHCHECK use), and checks that the
  default image does not accept connections on its bridge address.
  The gating run is keyword-only (`disable_embedder_fallback = true`), like the
  tarball legs. A second, non-gating step then runs the image with the minimal
  config `kb add` documents (no `embedding_model`) and reports whether keyword
  search finds the corpus; the image bakes both `bge-small-en-v1.5` (the
  registry default a config without `embedding_model` resolves to) and
  `bge-large-en-v1.5`, so that path needs no model download at boot. On failure both
  steps print the last `kb search` output and `kb status`.
- **Shell pipes.** Workflow and smoke steps run under `set -o pipefail`; a
  reader that exits early (`| head`, `| grep -q`) SIGPIPEs the writer and fails
  the step with 141 (it killed the fedora leg on `ldd --version | head -n1`).
  The selftest lints for it.
- **Not covered.** musl/Alpine and glibc older than 2.39 (unsupported, the
  installer says so), hybrid/semantic search (needs a model download), macOS,
  and kb-code.
- **Health check note.** `kb doctor` alone is not a health check: it requires
  `--hooks` (provenance chain). The daemon check is `kb daemon doctor`.

See [packaging/README.md](../packaging/README.md) for the full asset
list and the release checklist.

## Per-commit images

Every `main` commit whose `ci` push run is green also gets images:
`ghcr.io/nicolasacchi/kb:main-<sha12>` and
`ghcr.io/nicolasacchi/kb-code:main-<sha12>`
([`build-image.yml`](../.github/workflows/build-image.yml)). There is no moving
`main-latest`. These images carry no provenance attestation; only `v*` images
do. A running build is never cancelled; if several commits land while it runs,
only the newest pending one is built next. `ghcr-gc` keeps the newest 10
`main-*` versions per package, so pin a deploy to a `v*` tag or a recent sha.

Here too the job that builds holds a read-only token. It hands the finished
image and its sha256 to a second job, which compares the two and pushes. The
SPA hotfix image is split the same way.

## From source

The canonical from-source path is in the [5-minute quickstart](quickstart.md):
two `cargo build --release` invocations + `install … ~/.local/bin/`, or
`cargo install --path crates/kb-cli` + `cargo install --path crates/kb-embedder`.
