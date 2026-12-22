#!/usr/bin/env bash
# Install a pinned protoc 21.12 for the lance/lancedb build scripts.
#
# lance-encoding's build script needs BOTH the protoc binary and the
# well-known-type includes (google/protobuf/empty.proto, ...); without the
# includes it fails with "google/protobuf/empty.proto: File not found".
# Hosted runners preinstall neither, and `apt-get update && apt-get install`
# sat in front of the compile of every Rust job. The upstream release zip
# holds exactly those two things (bin/protoc + include/google/protobuf/*.proto)
# and protoc resolves the well-known types from `../include` next to its own
# binary, so unpacking the zip and putting its bin/ on PATH is enough.
#
# Release 21.12 reports `libprotoc 3.21.12`: the same version apt ships
# (which release.yml and the prod Dockerfile install), so generated code
# does not change. The zip sha256 is HARD-CODED below: it is the only trust
# anchor, it cannot be overridden by the environment, and it is verified
# BEFORE anything is extracted or executed. A mismatch is fatal.
#
# Destination: "${RUNNER_TEMP:-/tmp}/protoc-21.12" - never inside the git
# checkout, because a dirty tree turns the `kb` version stamp into `-dirty`.
# The bin dir is appended to $GITHUB_PATH when that is set and is the only
# line printed on stdout (progress goes to stderr), so a local caller can
# capture it and prepend it to PATH.
# PROTOC / PROTOC_INCLUDE are deliberately NOT exported: an environment
# change can re-run the cached dependency build scripts that read them.
#
# Fallback: when the download fails or the host is not x86_64 Linux, warn
# and install apt's protobuf-compiler + libprotobuf-dev instead (the pair
# every job used before; stdout then stays empty, protoc is in /usr/bin).
#
# Usage: install-protoc.sh [--print-dest]
#   --print-dest  print the destination bin dir and exit (installs nothing).
# The last line of this file is `main "$@"`, so a truncated copy defines
# functions but executes nothing.
set -euo pipefail

PROTOC_RELEASE="21.12"
PROTOC_VERSION_LINE="libprotoc 3.21.12"
PROTOC_URL="https://github.com/protocolbuffers/protobuf/releases/download/v21.12/protoc-21.12-linux-x86_64.zip"
PROTOC_SHA256="3a4c1e5f2516c639d3079b1586e703fc7bcfa2136d58bda24d1d54f949c315e8"

DEST="${RUNNER_TEMP:-/tmp}/protoc-${PROTOC_RELEASE}"

note() { printf 'install-protoc: %s\n' "$*" >&2; }
err()  { printf 'install-protoc: error: %s\n' "$*" >&2; exit 1; }

usage() {
  printf 'usage: install-protoc.sh [--print-dest]\n'
}

installed() {
  # The binary reports the pinned version AND the well-known types sit next
  # to it: a half-extracted directory must not pass for an installation.
  [ -x "${DEST}/bin/protoc" ] || return 1
  [ -f "${DEST}/include/google/protobuf/empty.proto" ] || return 1
  [ "$("${DEST}/bin/protoc" --version 2>/dev/null || true)" = "${PROTOC_VERSION_LINE}" ]
}

export_result() {
  if [ -n "${GITHUB_PATH:-}" ]; then
    printf '%s\n' "${DEST}/bin" >> "${GITHUB_PATH}"
  fi
  printf '%s\n' "${DEST}/bin"
}

fallback_apt() {
  # $1 = why the pinned download is not usable. Never called for a sha256
  # mismatch: a tampered or truncated artifact must fail the job.
  printf '::warning::install-protoc: %s; falling back to apt (protobuf-compiler + libprotobuf-dev)\n' "$1" >&2
  command -v apt-get >/dev/null 2>&1 \
    || err "$1, and there is no apt-get to fall back to: install protoc 3.21.12 by hand"
  # BOTH packages: libprotobuf-dev ships the well-known-type includes,
  # protobuf-compiler only the binary.
  {
    sudo apt-get update
    sudo apt-get install -y protobuf-compiler libprotobuf-dev
  } >&2
  command -v protoc >/dev/null 2>&1 || err "apt installed no protoc on PATH"
  note "apt fallback installed $(protoc --version)"
}

main() {
  for arg in "$@"; do
    case "${arg}" in
      --print-dest) printf '%s\n' "${DEST}/bin"; exit 0 ;;
      -h|--help) usage; exit 0 ;;
      *)
        printf 'install-protoc: unknown argument: %s\n' "${arg}" >&2
        usage >&2
        exit 2 ;;
    esac
  done

  if installed; then
    note "${PROTOC_VERSION_LINE} already at ${DEST}/bin/protoc"
    export_result
    exit 0
  fi

  if [ "$(uname -s)" != "Linux" ] || [ "$(uname -m)" != "x86_64" ]; then
    fallback_apt "no pinned protoc for $(uname -s)/$(uname -m)"
    exit 0
  fi

  for tool in sha256sum unzip; do
    command -v "${tool}" >/dev/null 2>&1 || err "${tool} is required to verify and unpack the pinned zip"
  done

  # Next to DEST rather than in $TMPDIR: the download must not be able to
  # land inside the checkout either.
  mkdir -p "$(dirname "${DEST}")"
  work_dir="$(mktemp -d "$(dirname "${DEST}")/protoc-dl.XXXXXX")"
  trap 'rm -rf "${work_dir}"' EXIT
  zip="${work_dir}/protoc-${PROTOC_RELEASE}.zip"

  # curl has no overall time limit by default: bound it so a stalled
  # connection cannot eat the job's timeout before the fallback gets its turn.
  if ! curl --proto '=https' --tlsv1.2 -fsSL --retry 3 --connect-timeout 15 --max-time 120 \
        -o "${zip}" "${PROTOC_URL}"; then
    fallback_apt "download of ${PROTOC_URL} failed"
    exit 0
  fi

  if ! printf '%s  %s\n' "${PROTOC_SHA256}" "${zip}" | sha256sum -c --quiet - >&2; then
    actual="$(sha256sum "${zip}" | awk '{print $1}')"
    err "sha256 mismatch for protoc ${PROTOC_RELEASE} zip (got ${actual}, pinned ${PROTOC_SHA256}): refusing to extract"
  fi

  mkdir -p "${DEST}"
  unzip -q -o "${zip}" -d "${DEST}"

  if ! installed; then
    got="$("${DEST}/bin/protoc" --version 2>&1 || true)"
    err "${DEST}/bin/protoc reports '${got}', expected '${PROTOC_VERSION_LINE}' with include/google/protobuf next to it"
  fi

  note "${PROTOC_VERSION_LINE} installed at ${DEST}/bin/protoc"
  export_result
}

main "$@"
