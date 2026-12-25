#!/bin/sh
# kb installer — fetch the latest `kb` + `kb-embedder` release binaries.
#
#   curl -fsSL https://raw.githubusercontent.com/nicolasacchi/kb/main/scripts/install.sh | sh
#
# or from a checkout:  sh scripts/install.sh
#
# Environment overrides:
#   PREFIX       install root; binaries land in $PREFIX/bin.  Default: ~/.local
#   KB_VERSION   pin a release, e.g. "0.24" or "v0.24".        Default: latest
#   KB_BASE_URL  fetch the release archive from this directory URL instead of
#                GitHub Releases (air-gapped mirror / internal artifact store /
#                CI smoke test). Requires KB_VERSION (a bare mirror has no
#                "latest" concept). The archive + its .sha256 must live directly
#                under this URL, named exactly as the GitHub assets are.
#   KB_INSECURE_SKIP_VERIFY=1
#                proceed WITHOUT checksum verification when the .sha256 sidecar
#                or a sha256 tool is missing, and when `gh attestation verify`
#                cannot confirm that this repository's release workflow built
#                the archive for the requested tag. Default: any of those is
#                a hard error (the daemon fails closed; so does its installer).
#
# SAFETY: every action runs inside main(), which is called ONLY on the final
# line of this file. A truncated download (curl|sh cut mid-stream) therefore
# defines functions but executes nothing — no half-run install.
#
# UPGRADE: the new files are copied beside the old ones and renamed into place
# at the end, so a running kb can be upgraded and a full disk or a failed copy
# leaves the old install as it was. kb and kb-embedder change together or not
# at all. A running daemon keeps the old version until it is restarted.
#
# POSIX sh — no bashisms, no `local`. Verified with `sh -n` + shellcheck -s sh.
set -eu

REPO="nicolasacchi/kb"
# The one workflow that builds and signs release archives.
SIGNER_WORKFLOW="${REPO}/.github/workflows/release.yml"

# ---- output -----------------------------------------------------------------
say()  { printf '%s\n' "$*"; }
step() { printf '\n==> %s\n' "$*"; }
info() { printf '    %s\n' "$*"; }
err()  { printf 'kb-install: error: %s\n' "$*" >&2; exit 1; }

have() { command -v "$1" >/dev/null 2>&1; }

# ---- network (curl or wget) -------------------------------------------------
# Fetch a URL to stdout.
fetch() {
  if have curl; then
    curl -fsSL "$1"
  elif have wget; then
    wget -qO- "$1"
  else
    err "need curl or wget on PATH"
  fi
}

# Download a URL to a file.
download() {
  # $1 url   $2 dest
  if have curl; then
    curl -fSL --retry 3 -o "$2" "$1"
  elif have wget; then
    wget -q -O "$2" "$1"
  else
    err "need curl or wget on PATH"
  fi
}

# ---- platform detection -----------------------------------------------------
# Sets TARGET to a rust target triple matching a published release asset.
detect_target() {
  os=$(uname -s 2>/dev/null || echo unknown)
  arch=$(uname -m 2>/dev/null || echo unknown)

  case "$os" in
    Linux)  os_part="unknown-linux-gnu" ;;
    *) err "unsupported OS '$os' — build from source: https://github.com/$REPO" ;;
  esac
  case "$arch" in
    x86_64|amd64)  arch_part="x86_64" ;;
    aarch64|arm64) arch_part="aarch64" ;;
    *) err "unsupported architecture '$arch' — build from source: https://github.com/$REPO" ;;
  esac

  # Only the triples release.yml actually publishes.
  case "${arch_part}-${os_part}" in
    x86_64-unknown-linux-gnu|aarch64-unknown-linux-gnu)
      TARGET="${arch_part}-${os_part}" ;;
    *)
      err "no prebuilt binary for ${arch_part}-${os_part} — build from source: https://github.com/$REPO" ;;
  esac
}

# ---- version resolution -----------------------------------------------------
# Sets TAG (e.g. v0.24) and VERSION (e.g. 0.24).
resolve_version() {
  if [ -n "${KB_VERSION:-}" ]; then
    VERSION="${KB_VERSION#v}"
    TAG="v${VERSION}"
    return 0
  fi
  # A bare mirror has no "latest" endpoint — a pinned KB_VERSION is required.
  [ -z "${KB_BASE_URL:-}" ] || err "KB_BASE_URL requires KB_VERSION (e.g. KB_VERSION=0.24)"
  # Latest release tag via the GitHub API, parsed without jq. `sed` exits 0 on
  # empty input, so the pipeline never trips `set -e`; the emptiness check does.
  tag=$(fetch "https://api.github.com/repos/${REPO}/releases/latest" 2>/dev/null \
        | grep -m1 '"tag_name"' \
        | sed -e 's/.*"tag_name"[^"]*"//' -e 's/".*//') || tag=""
  [ -n "$tag" ] || err "could not resolve the latest release (is one published yet? try KB_VERSION=…)"
  TAG="$tag"
  VERSION="${TAG#v}"
}

# ---- integrity (fail closed) -------------------------------------------------
sha256_of() {
  if have sha256sum; then sha256sum "$1" | awk '{print $1}'
  elif have shasum;    then shasum -a 256 "$1" | awk '{print $1}'
  else echo ""; fi
}

# A verification we cannot perform is a failure, not a pass — unless the
# operator says so explicitly. $1 = what could not be verified.
cannot_verify() {
  if [ "${KB_INSECURE_SKIP_VERIFY:-}" = "1" ]; then
    info "WARNING: $1 — continuing because KB_INSECURE_SKIP_VERIFY=1"
    return 0
  fi
  err "$1 — refusing to install an unverified binary (set KB_INSECURE_SKIP_VERIFY=1 to override at your own risk)"
}

verify_checksum() {
  # $1 file   $2 url of the .sha256 sidecar
  want=$(fetch "$2" 2>/dev/null | awk '{print $1}') || want=""
  if [ -z "$want" ]; then
    cannot_verify "checksum sidecar unavailable ($2)"
    return 0
  fi
  got=$(sha256_of "$1")
  if [ -z "$got" ]; then
    cannot_verify "no sha256 tool found (need sha256sum or shasum)"
    return 0
  fi
  [ "$want" = "$got" ] || err "checksum mismatch (want $want, got $got)"
  info "checksum OK"
}

# The checksum sits beside the artifact on the same release, so it proves
# integrity, not authenticity. When `gh` is present and signed in, also verify
# the SLSA build provenance the release workflow attests for every tarball.
# The repository alone is not enough: any workflow on any branch can attest a
# file, and an old release's archive can be uploaded under a new name. So the
# signing workflow and the tag must match too.
verify_attestation() {
  # $1 file
  if ! have gh; then
    info "gh not found — provenance not checked (checksum only); install gh to verify"
    return 0
  fi
  if ! gh auth status >/dev/null 2>&1; then
    info "gh is not signed in — provenance not checked (checksum only)"
    return 0
  fi
  help=$(gh attestation verify --help 2>&1) || help=""
  for flag in --signer-workflow --source-ref; do
    case "$help" in
      *"$flag"*) : ;;
      *)
        cannot_verify "this gh cannot check which workflow and tag built the archive (no ${flag} flag); upgrade gh"
        return 0 ;;
    esac
  done
  if out=$(gh attestation verify "$1" -R "$REPO" \
             --signer-workflow "$SIGNER_WORKFLOW" \
             --source-ref "refs/tags/${TAG}" 2>&1); then
    info "provenance OK (built by ${SIGNER_WORKFLOW} for ${TAG})"
  else
    info "$out"
    cannot_verify "gh attestation verify could not confirm the build provenance of $(basename "$1")"
  fi
}

# ---- replacing an install ---------------------------------------------------
# What is not finished yet, so that cleanup() can take it back. Empty = nothing.
tmp=""
staged=""
switching=""

# Runs on every exit. Between the two renames of switch_binaries() it restores
# the old pair, whatever ended the script there.
cleanup() {
  if [ -n "$switching" ]; then
    restore "$bindir/kb-embedder" "$emb_old"
    restore "$bindir/kb" "$kb_old"
    switching=""
  fi
  [ -z "$staged" ] || rm -rf "$kb_new" "$emb_new" "$kb_old" "$emb_old" "$share_new"
  [ -z "$tmp" ] || rm -rf "$tmp"
}

# Put the saved copy back, or remove the new file when there was none before.
restore() {
  # $1 installed path   $2 its saved copy
  if [ -e "$2" ] || [ -L "$2" ]; then
    mv -f "$2" "$1" || {
      staged="" # the saved copy must survive this script
      printf 'kb-install: could not put the old %s back; it is saved as %s\n' "$1" "$2" >&2
    }
  else
    rm -f "$1" || :
  fi
}

link_target() { readlink "$1" 2>/dev/null || echo "another place"; }

# A rename replaces a link, it does not follow it. Say so: the file the link
# names stays as it is, and may be what the user expected to change.
note_link() {
  # $1 installed path
  [ -L "$1" ] || return 0
  info "note: $1 is a link to $(link_target "$1")."
  info "      The link is replaced by the new file; the file it names is not changed."
}

# Copy beside the destination: the later rename then stays inside one
# filesystem, and running out of space happens here, before anything changed.
stage() {
  # $1 source   $2 staged path
  cp "$1" "$2" || err "could not copy to $2; nothing was changed"
  chmod 0755 "$2" || err "could not make $2 executable; nothing was changed"
}

save_old() {
  # $1 installed path   $2 saved copy. -P: a link is saved as a link.
  if [ -e "$1" ] || [ -L "$1" ]; then
    cp -pP "$1" "$2" || err "could not save the old $1; nothing was changed"
  fi
}

switch_binaries() {
  save_old "$bindir/kb" "$kb_old"
  save_old "$bindir/kb-embedder" "$emb_old"
  switching=1
  if mv -f "$emb_new" "$bindir/kb-embedder" && mv -f "$kb_new" "$bindir/kb"; then
    switching=""
    return 0
  fi
  # cleanup() restores the pair on the way out.
  err "could not replace the binaries in ${bindir}; the old ones are kept"
}

# ---- main -------------------------------------------------------------------
main() {
  say "kb installer"

  detect_target
  resolve_version

  bindir="${PREFIX:-$HOME/.local}/bin"
  # KB_BASE_URL (a mirror / CI smoke server) overrides the GitHub Releases dir;
  # trailing slash is trimmed so "${base}/${archive}" is well-formed either way.
  base="${KB_BASE_URL:-https://github.com/${REPO}/releases/download/${TAG}}"
  base="${base%/}"
  archive="kb-${VERSION}-${TARGET}.tar.gz"
  url="${base}/${archive}"

  info "repo    : ${REPO}"
  info "version : ${TAG}"
  info "target  : ${TARGET}"
  info "into    : ${bindir}"
  [ ! -L "$bindir" ] || info "          (a link to $(link_target "$bindir"); the files go there)"

  trap cleanup EXIT
  # A signal must END the script (and run cleanup), not only delete the files
  # the next lines are about to use.
  trap 'exit 129' HUP
  trap 'exit 130' INT
  trap 'exit 143' TERM
  tmp=$(mktemp -d 2>/dev/null || mktemp -d -t kb-install) \
    || err "could not create a temp dir"

  step "downloading ${archive}"
  download "$url" "$tmp/$archive" \
    || err "download failed — does the release asset ${archive} exist for ${TAG}?"

  verify_checksum "$tmp/$archive" "${url}.sha256"
  verify_attestation "$tmp/$archive"

  step "extracting"
  tar -xzf "$tmp/$archive" -C "$tmp" || err "extract failed"

  # Layout-agnostic: find the two binaries wherever they landed in the archive.
  kb_bin=$(find "$tmp" -type f -name kb 2>/dev/null | head -n1)
  emb_bin=$(find "$tmp" -type f -name kb-embedder 2>/dev/null | head -n1)
  [ -n "$kb_bin" ]  || err "archive did not contain a 'kb' binary"
  [ -n "$emb_bin" ] || err "archive did not contain a 'kb-embedder' binary"

  step "preparing the new files in ${bindir}"
  mkdir -p "$bindir" || err "could not create ${bindir}"
  prefix="${PREFIX:-$HOME/.local}"
  for file in kb kb-embedder; do
    [ ! -d "$bindir/$file" ] || err "${bindir}/${file} is a directory; nothing was changed"
  done
  had_kb=""
  [ ! -e "$bindir/kb" ] || had_kb=1
  kb_new="$bindir/.kb.new.$$"
  emb_new="$bindir/.kb-embedder.new.$$"
  kb_old="$bindir/.kb.old.$$"
  emb_old="$bindir/.kb-embedder.old.$$"
  share_new="$prefix/share/kb/.new.$$"
  staged=1
  stage "$kb_bin" "$kb_new"
  stage "$emb_bin" "$emb_new"

  # The web reader + a sample corpus ride in the archive's share/ tree; the
  # daemon finds them at <bin>/../share/kb/web/dist with no configuration.
  share_src=$(find "$tmp" -type d -path '*/share/kb' 2>/dev/null | head -n1)
  if [ -n "$share_src" ]; then
    mkdir -p "$share_new" || err "could not create ${prefix}/share/kb; nothing was changed"
    cp -R "$share_src/." "$share_new/" || err "could not copy share/kb; nothing was changed"
  fi

  # Tried before the switch: a kb that cannot run here must not replace one
  # that can.
  step "verifying"
  if "$kb_new" --version >/dev/null 2>&1; then
    info "$("$kb_new" --version 2>/dev/null)"
  else
    # Almost always a libc mismatch: the prebuilt bundle needs glibc >= 2.39
    # (the statically-bundled ONNX Runtime in kb-embedder forces it). Point the
    # user at the two escape hatches instead of a bare "it failed".
    say ""
    say "This kb will not run on this system. Nothing was installed or changed."
    say "The prebuilt binaries require glibc >= 2.39 (Debian 13+, Ubuntu 24.04+,"
    say "Fedora 40+) and do not run on older glibc (Debian 12, Ubuntu 22.04,"
    say "RHEL 9) or musl (Alpine). Use the self-contained container:"
    say "  docker run --network host ghcr.io/${REPO}:${VERSION}"
    say "It listens on 127.0.0.1:4000 only. For access from other machines, put a"
    say "reverse proxy in front of it and set a token (docs/self-host.md)."
    say "Or build from source: https://github.com/${REPO}#install"
    err "the prebuilt binaries are incompatible with this system's libc"
  fi

  step "installing into ${bindir}"
  note_link "$bindir/kb"
  note_link "$bindir/kb-embedder"
  # kb finds kb-embedder as a SIBLING (invariant #26) — both change together.
  switch_binaries
  info "${bindir}/kb"
  info "${bindir}/kb-embedder"
  if [ -n "$share_src" ]; then
    for entry in "$share_new"/*; do
      [ -e "$entry" ] || continue
      name=$(basename "$entry")
      rm -rf "$prefix/share/kb/$name"
      mv "$entry" "$prefix/share/kb/$name" || err "install share/kb/${name} failed; run the installer again"
    done
    info "${prefix}/share/kb (web reader + sample corpus)"
  fi

  # PATH hint if the bin dir isn't reachable.
  case ":${PATH}:" in
    *":${bindir}:"*) : ;;
    *)
      say ""
      say "note: ${bindir} is not on your PATH. Add it, e.g.:"
      say "  export PATH=\"${bindir}:\$PATH\""
      ;;
  esac

  say ""
  if [ -n "$had_kb" ]; then
    say "A kb daemon that is already running keeps the old version: restart it."
    say ""
  fi
  say "Done. Next:"
  say "  1. Start a daemon:  kb daemon      (→ http://127.0.0.1:4000/)"
  say "  2. Or, inside Claude Code, bootstrap memory + sessions corpora:  /kb-setup"
  say ""
  if [ -d "$prefix/share/kb/web/dist" ]; then
    say "The web reader was installed to ${prefix}/share/kb/web/dist and is served"
    say "automatically. A sample corpus is in ${prefix}/share/kb/sample-corpus:"
    say "  kb add ${prefix}/share/kb/sample-corpus --kb canon"
  else
    say "This archive carries no web reader — build it once with 'just ci-spa',"
    say "or run the all-in-one image: ghcr.io/${REPO}:${VERSION}"
  fi
  say "Docs: https://github.com/${REPO}#readme"
}

main "$@"
