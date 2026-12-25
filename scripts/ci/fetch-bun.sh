#!/usr/bin/env bash
# Fetch the pinned Bun release and put it on PATH, checksum first.
#
# `bun build --compile` copies the running Bun executable into kb-tap, so this
# download ships to users inside the kb-term archive. setup-bun pins only the
# version. The sha256 below is the trust anchor: it cannot be overridden by the
# environment and is compared BEFORE the archive is unpacked or run.
#
# Usage: fetch-bun.sh [--check-pin | --or-installed]
#   (nothing)       download, verify, unpack, append the directory to
#                   $GITHUB_PATH. Without a committed sha256 it refuses.
#   --check-pin     only say whether a sha256 is committed for this version;
#                   exit 1 when not. Downloads nothing.
#   --or-installed  for test jobs: with no committed sha256, keep a Bun of the
#                   right version that is already on PATH and warn. A download
#                   that does not match a committed sha256 is an error all the
#                   same. A release never uses this (selfcheck.py).
#
# Output: "$OUT/bun", OUT="${KB_BUN_OUT:-${RUNNER_TEMP:-/tmp}/bun-<version>}".
#   KB_BUN_URL   download URL (mirror and self-test hook; the sha256 still
#                refuses a foreign archive).
# The last line of this file is `main "$@"`, so a truncated copy defines
# functions but executes nothing.
set -euo pipefail

# The two values belong together. To move to another Bun, change both here and
# .bun-version of the tap in the same commit.
BUN_VERSION="1.4.4"
# sha256 of bun-linux-x64.zip of that release.
# EMPTY = NOT PINNED YET: nothing in this repository vouches for the archive,
# and a release refuses to start. `fetch-bun.sh --check-pin` prints the command
# that shows the value.
BUN_SHA256="bf8ccbfb2b0b80159e0f9a6d15c55317add8077534dbc6130a3edb52fccb395c"

BUN_ASSET="bun-linux-x64.zip"
RELEASE_URL="https://github.com/oven-sh/bun/releases/download/bun-v${BUN_VERSION}"
BUN_URL="${KB_BUN_URL:-${RELEASE_URL}/${BUN_ASSET}}"
OUT="${KB_BUN_OUT:-${RUNNER_TEMP:-/tmp}/bun-${BUN_VERSION}}"
VERSION_FILE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/crates/kb-term/tap/.bun-version"

say() { printf '%s\n' "$*"; }
err() { printf 'fetch-bun: error: %s\n' "$*" >&2; exit 1; }

how_to_pin() {
  cat >&2 <<EOF
No sha256 is committed for Bun ${BUN_VERSION} (${BUN_ASSET}).
Get it from two places and compare them:
  curl -fsSL ${RELEASE_URL}/SHASUMS256.txt | grep ' ${BUN_ASSET}\$'
  curl -fsSL ${RELEASE_URL}/${BUN_ASSET} | sha256sum
Then write it into BUN_SHA256 of scripts/ci/fetch-bun.sh.
EOF
}

check_versions() {
  local want
  want="$(tr -d '[:space:]' < "${VERSION_FILE}")"
  [ "${want}" = "${BUN_VERSION}" ] \
    || err "this script pins Bun ${BUN_VERSION}, but .bun-version of the tap says '${want}': change both, and BUN_SHA256, together"
}

check_pin_shape() {
  case "${BUN_SHA256}" in
    *[!0-9a-f]*) err "BUN_SHA256 is not lowercase hex (refusing to download)" ;;
  esac
  [ "${#BUN_SHA256}" -eq 64 ] || err "BUN_SHA256 is not 64 hex characters (refusing to download)"
}

main() {
  local mode="${1:-}" work zip actual got
  case "${mode}" in
    ''|--check-pin|--or-installed) ;;
    *) err "usage: fetch-bun.sh [--check-pin | --or-installed]" ;;
  esac
  check_versions

  if [ -z "${BUN_SHA256}" ]; then
    how_to_pin
    if [ "${mode}" = --or-installed ] && [ "$(bun --version 2>/dev/null || true)" = "${BUN_VERSION}" ]; then
      say "::warning::Bun ${BUN_VERSION} is NOT checksum-verified: no sha256 is committed in scripts/ci/fetch-bun.sh. Keeping the one on PATH."
      return 0
    fi
    err "refusing an unverified Bun"
  fi
  check_pin_shape
  if [ "${mode}" = --check-pin ]; then
    say "Bun ${BUN_VERSION} is pinned to sha256 ${BUN_SHA256}"
    return 0
  fi

  [ "$(uname -s)-$(uname -m)" = Linux-x86_64 ] \
    || err "only ${BUN_ASSET} is pinned, and this is $(uname -s)-$(uname -m)"

  work="$(mktemp -d)"
  # shellcheck disable=SC2064  # expand now: `work` is local to this function
  trap "rm -rf '${work}'" EXIT
  zip="${work}/${BUN_ASSET}"
  case "${BUN_URL}" in
    file://*) curl -fsSL -o "${zip}" "${BUN_URL}" ;;
    *) curl --proto '=https' --tlsv1.2 -fsSL --retry 3 --connect-timeout 15 --max-time 300 -o "${zip}" "${BUN_URL}" ;;
  esac

  actual="$(sha256sum "${zip}" | awk '{print $1}')"
  [ "${actual}" = "${BUN_SHA256}" ] \
    || err "sha256 mismatch for ${BUN_ASSET} of Bun ${BUN_VERSION} (got ${actual}, pinned ${BUN_SHA256}): refusing to unpack"

  unzip -q "${zip}" -d "${work}/unpacked"
  [ -f "${work}/unpacked/bun-linux-x64/bun" ] || err "the archive holds no bun-linux-x64/bun"
  # Never on top of what an earlier step or run left there.
  rm -rf "${OUT}"
  mkdir -p "${OUT}"
  install -m 0755 "${work}/unpacked/bun-linux-x64/bun" "${OUT}/bun"

  got="$("${OUT}/bun" --version)"
  [ "${got}" = "${BUN_VERSION}" ] || err "the verified Bun reports '${got}', expected '${BUN_VERSION}'"
  if [ -n "${GITHUB_PATH:-}" ]; then
    printf '%s\n' "${OUT}" >> "${GITHUB_PATH}"
  fi
  say "Bun ${BUN_VERSION} (sha256 verified) at ${OUT}/bun"
}

main "$@"
