#!/usr/bin/env bash
# Self-test for scripts/ci/fetch-bun.sh. No network: the archive is a made-up
# zip behind a file:// URL, and the pin is rewritten in a copy of the script.
# Proves that nothing is unpacked before its sha256 matched a committed one,
# that a missing pin stops a release and only warns in a test job, and that the
# environment cannot move the pin.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
fail() {
  echo "FETCH-BUN-SELFTEST FAIL: $*" >&2
  sed 's/^/  | /' "${work}/out" >&2 || true
  exit 1
}

# The script finds .bun-version from its own place in the tree.
tree="${work}/tree"
mkdir -p "${tree}/scripts/ci" "${tree}/crates/kb-term/tap" "${work}/zip/bun-linux-x64" "${work}/bin" "${work}/other-bun"
version="$(sed -n 's/^BUN_VERSION="\(.*\)"$/\1/p' "${here}/fetch-bun.sh")"
[ -n "${version}" ] || { echo "FETCH-BUN-SELFTEST FAIL: no BUN_VERSION line" >&2; exit 1; }
printf '%s\n' "${version}" > "${tree}/crates/kb-term/tap/.bun-version"

printf '#!/bin/sh\necho "%s"\n' "${version}" > "${work}/zip/bun-linux-x64/bun"
chmod +x "${work}/zip/bun-linux-x64/bun"
( cd "${work}/zip" && python3 -m zipfile -c "${work}/bun.zip" bun-linux-x64/ )
good="$(sha256sum "${work}/bun.zip" | awk '{print $1}')"
bad="$(printf 'x' | sha256sum | awk '{print $1}')"

# Any test host counts as x86_64 Linux: the made-up bun is a shell script.
printf '#!/bin/sh\n[ "$1" = -m ] && echo x86_64 || echo Linux\n' > "${work}/bin/uname"
# A Bun already on PATH: the right version in bin/, a wrong one in other-bun/.
cp "${work}/zip/bun-linux-x64/bun" "${work}/bin/bun"
printf '#!/bin/sh\necho 0.0.1\n' > "${work}/other-bun/bun"
chmod +x "${work}/bin/uname" "${work}/other-bun/bun"

pin() { # pin <sha256 or empty>
  sed "s/^BUN_SHA256=.*/BUN_SHA256=\"$1\"/" "${here}/fetch-bun.sh" > "${tree}/scripts/ci/fetch-bun.sh"
  grep -qxF "BUN_SHA256=\"$1\"" "${tree}/scripts/ci/fetch-bun.sh" || { echo "FETCH-BUN-SELFTEST FAIL: the pin line is gone" >&2; exit 1; }
}
run() { # run [VAR=value ...] -- [args]
  local vars=()
  while [ "$1" != -- ]; do vars+=("$1"); shift; done
  shift
  rm -rf "${work}/dest"
  mkdir -p "${work}/dest"
  echo stale > "${work}/dest/stale"
  : > "${work}/github-path"
  env PATH="${work}/bin:${PATH}" KB_BUN_URL="file://${work}/bun.zip" KB_BUN_OUT="${work}/dest" \
    GITHUB_PATH="${work}/github-path" "${vars[@]}" \
    bash "${tree}/scripts/ci/fetch-bun.sh" "$@" > "${work}/out" 2>&1
}
says() { grep -qF -- "$1" "${work}/out" || fail "$2: the output lacks '$1'"; }
installed_nothing() {
  [ ! -e "${work}/dest/bun" ] || fail "$1: a bun was installed"
  [ ! -s "${work}/github-path" ] || fail "$1: GITHUB_PATH was written"
}

# ---- no committed sha256 -----------------------------------------------------
pin ""
if run -- --check-pin; then fail "--check-pin passed without a pin"; fi
says "sha256sum" "missing pin"
if run --; then fail "an unpinned Bun was accepted"; fi
says "refusing an unverified Bun" "missing pin"
installed_nothing "missing pin"
run -- --or-installed || fail "--or-installed must keep an installed Bun of the right version"
says "::warning::" "--or-installed without a pin"
says "NOT checksum-verified" "--or-installed without a pin"
installed_nothing "--or-installed without a pin"
if run PATH="${work}/other-bun:${work}/bin:${PATH}" -- --or-installed; then
  fail "--or-installed kept a Bun of another version"
fi

# ---- a sha256 that does not match ----------------------------------------------
pin "${bad}"
for mode in "" --or-installed; do
  if run BUN_SHA256="${good}" -- ${mode:+"${mode}"}; then fail "a wrong archive was accepted (${mode:-no option})"; fi
  says "refusing to unpack" "wrong archive (${mode:-no option})"
  installed_nothing "wrong archive (${mode:-no option})"
done
for shape in "${good:0:63}" "$(printf '%s' "${good}" | tr '0-9a-f' 'z')"; do
  pin "${shape}"
  if run -- --check-pin; then fail "a malformed pin passed"; fi
done

# ---- the pinned archive --------------------------------------------------------
pin "${good}"
run -- --check-pin || fail "--check-pin refused a good pin"
installed_nothing "--check-pin"
for mode in "" --or-installed; do
  run -- ${mode:+"${mode}"} || fail "the pinned archive was refused (${mode:-no option})"
  [ -x "${work}/dest/bun" ] || fail "no bun installed"
  [ ! -e "${work}/dest/stale" ] || fail "an old file survived in the output directory"
  grep -qxF "${work}/dest" "${work}/github-path" || fail "the directory is not on GITHUB_PATH"
done
echo 9.9.9 > "${tree}/crates/kb-term/tap/.bun-version"
if run --; then fail "a version that .bun-version does not name was accepted"; fi
says ".bun-version" "version drift"
if run -- --other; then fail "an unknown option was accepted"; fi

echo "fetch-bun-selftest: all cases pass"
