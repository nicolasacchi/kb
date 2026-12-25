# REFERENCE image for kb-lip + gopls (design-lip.md's "can also live in a
# different docker image; the end user must not have to look elsewhere").
# Mirrors Dockerfile.ruby's shape — see that file's own top-of-file comment
# for the full rationale. As with Dockerfile.ruby: NOTHING in CI builds this
# file (see justfile — no `ci-*` recipe references it).
#
# Pinned: the rust and debian images by the digests the root Dockerfile uses,
# and gopls by the version providers/README.md's live smoke ran (the Go module
# proxy's checksum database vouches for its content). NOT pinned: the digest of
# the golang image. An operator adopting this for real should add it
# (`docker buildx imagetools inspect golang:1.27-trixie`) before running it
# unattended.
#
# THREE build stages, not two — the smallest-honest path for Go: rather
# than basing runtime on a full `golang:...` image (which drags in the
# entire Go toolchain just to run ONE already-compiled LSP binary, the same
# tradeoff Dockerfile.rust's own comment explains for rust-analyzer), gopls
# is built in its OWN builder stage and only the resulting binary is copied
# into the slim runtime.
#
# Build (from the repo root, so the kb-lip builder stage can see the whole
# workspace — kb-lip is a Cargo workspace member, so `cargo build -p kb-lip`
# needs the root Cargo.toml/Cargo.lock and every crate's Cargo.toml to
# resolve, even though only kb-lip's own source ends up in the final image):
#
#   docker build -f Dockerfile.go -t kb-lip-go .
#
# Run (mount the target Go repo/module read-only, point workspace_root at
# the in-container mount path, publish the lip/1 port to the host's loopback
# only; Dockerfile.ruby says what `--listen` opens and when to add `--user`):
#
#   docker run --rm \
#     -v /path/to/my-go-app:/workspace:ro \
#     -p 127.0.0.1:4851:4851 \
#     kb-lip-go --listen 0.0.0.0
#
# The container's own providers/gopls.toml (baked in below, workspace_root
# rewritten to /workspace) is the config ENTRYPOINT runs with — override by
# bind-mounting a different config over /app/config.toml.

# --- Builder 1: compile kb-lip ------------------------------------------
FROM rust:1.96-trixie@sha256:1f0dbad1df66647807e6952d1db85d0b2bda7606cb2139d82517e4f009967376 AS builder

WORKDIR /build
COPY . .
RUN cargo build --release -p kb-lip

# --- Builder 2: compile gopls --------------------------------------------
FROM golang:1.27-trixie AS gopls-builder

ARG GOPLS_VERSION=v0.23.0
RUN go install "golang.org/x/tools/gopls@${GOPLS_VERSION}"

# --- Runtime: the compiled kb-lip + the compiled gopls -------------------
FROM debian:trixie-slim@sha256:3a39a0592364683e6bab97937b72cad5a8fa6dcbbee90edb3bb48c7f8e94f258 AS runtime

RUN useradd --create-home --uid 1000 lsp

COPY --from=builder /build/target/release/kb-lip /usr/local/bin/kb-lip
COPY --from=gopls-builder /go/bin/gopls /usr/local/bin/gopls

WORKDIR /app
COPY providers/gopls.toml /app/config.toml
# The baked-in config's workspace_root placeholder is meaningless outside
# this image (it names a path on the HOST that built the image) — rewrite it
# to the container's expected mount point, /workspace, so the shipped
# default just works against `docker run -v <repo>:/workspace:ro`.
RUN sed -i 's|^workspace_root = .*|workspace_root = "/workspace"|' /app/config.toml

# The language server runs code from the mounted repo: never as root.
USER 1000

EXPOSE 4851

ENTRYPOINT ["kb-lip", "--config", "/app/config.toml"]
