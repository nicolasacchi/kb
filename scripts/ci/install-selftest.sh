#!/usr/bin/env bash
# Drives scripts/install.sh against a local file:// mirror (KB_BASE_URL) with a
# fake archive. No network, no real binaries. Proves the installer fails
# closed: a missing checksum sidecar, a mismatching checksum, a failing
# `gh attestation verify`, an attestation of another workflow or another ref
# and a missing sha tool all abort before anything is installed,
# KB_INSECURE_SKIP_VERIFY=1 is the only override, and the share/ tree (web
# reader + sample corpus) is installed next to bin/. Also that an upgrade
# replaces a running kb, changes kb and kb-embedder together or not at all, and
# does not write through a link.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
install_sh="$here/../install.sh"
work="$(mktemp -d)"
stub="" # pid of the running kb of case 9
trap '[ -z "$stub" ] || kill "$stub" 2>/dev/null || :; rm -rf "$work"' EXIT

case "$(uname -m)" in
  x86_64|amd64) arch=x86_64 ;; aarch64|arm64) arch=aarch64 ;;
  *) echo "unsupported test host" >&2; exit 1 ;;
esac
target="${arch}-unknown-linux-gnu"
ver="9.9.9"
pkg="kb-${ver}-${target}"

mkdir -p "$work/mirror" "$work/src/$pkg/share/kb/web/dist" "$work/src/$pkg/share/kb/sample-corpus"
printf '#!/bin/sh\necho "kb 9.9.9-selftest"\n' > "$work/src/$pkg/kb"
printf '#!/bin/sh\nexit 0\n' > "$work/src/$pkg/kb-embedder"
chmod +x "$work/src/$pkg/kb" "$work/src/$pkg/kb-embedder"
echo '<html></html>' > "$work/src/$pkg/share/kb/web/dist/index.html"
echo '<html></html>' > "$work/src/$pkg/share/kb/sample-corpus/a.html"
tar -czf "$work/mirror/$pkg.tar.gz" -C "$work/src" "$pkg"
good="$(sha256sum "$work/mirror/$pkg.tar.gz" | awk '{print $1}')"

# fake gh. Like the real one, `attestation verify` checks the signing workflow
# and the source ref ONLY when it is given the flag for it.
#   FAKE_GH_AUTH / FAKE_GH_VERIFY   exit codes of `auth status` / of the verify
#   FAKE_GH_OLD=1                   a gh without --source-ref
#   ATT_WORKFLOW / ATT_REF          who attested the archive, and for which ref
mkdir -p "$work/gh-bin"
cat > "$work/gh-bin/gh" <<'GH'
#!/bin/sh
case "$1 $2" in
  "auth status") exit "${FAKE_GH_AUTH:-0}" ;;
  "attestation verify") shift 2 ;;
  *) exit 0 ;;
esac
if [ "$1" = "--help" ]; then
  echo "      --signer-workflow string   Enforce the signing workflow"
  [ "${FAKE_GH_OLD:-}" = 1 ] || echo "      --source-ref string        Enforce the git ref"
  exit 0
fi
[ "${FAKE_GH_VERIFY:-0}" = 0 ] || { echo "fake gh: verify failed"; exit "$FAKE_GH_VERIFY"; }
att_repo="nicolasacchi/kb"
att_workflow="${ATT_WORKFLOW:-nicolasacchi/kb/.github/workflows/release.yml}"
att_ref="${ATT_REF:-refs/tags/v9.9.9}"
repo=""
while [ $# -gt 0 ]; do
  case "$1" in
    -R) repo="$2"; shift ;;
    --signer-workflow) [ "$2" = "$att_workflow" ] || { echo "fake gh: signed by $att_workflow"; exit 1; }; shift ;;
    --source-ref) [ "$2" = "$att_ref" ] || { echo "fake gh: built from $att_ref"; exit 1; }; shift ;;
  esac
  shift
done
[ "$repo" = "$att_repo" ] || { echo "fake gh: no attestation in '$repo'"; exit 1; }
GH
chmod +x "$work/gh-bin/gh"

run() { # run <prefix> [env...] ; returns installer's exit code, output in $work/out
  prefix="$1"; shift
  env -i HOME="$work/home" PATH="$PATH" PREFIX="$prefix" \
      KB_BASE_URL="file://$work/mirror" KB_VERSION="$ver" "$@" \
      sh "$install_sh" >"$work/out" 2>&1
}
fail() { echo "FAIL: $*" >&2; sed 's/^/  | /' "$work/out" >&2; exit 1; }

# 1. no sidecar -> hard error, nothing installed
rm -f "$work/mirror/$pkg.tar.gz.sha256"
if run "$work/p1"; then fail "missing sidecar must abort"; fi
[ ! -e "$work/p1/bin/kb" ] || fail "binary installed despite missing sidecar"
grep -q "sidecar unavailable" "$work/out" || fail "no sidecar message"

# 2. no sidecar + escape hatch -> installs, shares installed
run "$work/p2" KB_INSECURE_SKIP_VERIFY=1 || fail "KB_INSECURE_SKIP_VERIFY=1 should proceed"
[ -x "$work/p2/bin/kb" ] || fail "kb not installed with override"
[ -f "$work/p2/share/kb/web/dist/index.html" ] || fail "share/kb/web/dist not installed"
[ -f "$work/p2/share/kb/sample-corpus/a.html" ] || fail "sample corpus not installed"

# 3. mismatching checksum aborts even with the escape hatch
echo "0000000000000000000000000000000000000000000000000000000000000000  $pkg.tar.gz" > "$work/mirror/$pkg.tar.gz.sha256"
if run "$work/p3" KB_INSECURE_SKIP_VERIFY=1; then fail "checksum mismatch must abort"; fi
grep -q "checksum mismatch" "$work/out" || fail "no mismatch message"

# 4. good sidecar installs
echo "$good  $pkg.tar.gz" > "$work/mirror/$pkg.tar.gz.sha256"
run "$work/p4" || fail "good checksum should install"
grep -q "checksum OK" "$work/out" || fail "no checksum OK"

# 5. gh present + attestation verify fails -> abort; override proceeds
if run "$work/p5" PATH="$work/gh-bin:$PATH" FAKE_GH_VERIFY=1; then fail "failed attestation must abort"; fi
[ ! -e "$work/p5/bin/kb" ] || fail "binary installed despite failed attestation"
run "$work/p6" PATH="$work/gh-bin:$PATH" FAKE_GH_VERIFY=1 KB_INSECURE_SKIP_VERIFY=1 || fail "override should proceed"
# 6. gh present + attestation verify passes -> installs and says so
run "$work/p7" PATH="$work/gh-bin:$PATH" FAKE_GH_VERIFY=0 || fail "good attestation should install"
grep -q "provenance OK" "$work/out" || fail "no provenance OK"
# 6b. attested in this repository, but by another workflow -> abort
if run "$work/p6b" PATH="$work/gh-bin:$PATH" ATT_WORKFLOW=nicolasacchi/kb/.github/workflows/other.yml; then
  fail "an attestation of another workflow must abort"
fi
[ ! -e "$work/p6b/bin/kb" ] || fail "binary installed despite a foreign signing workflow"
grep -qF "signed by nicolasacchi/kb/.github/workflows/other.yml" "$work/out" || fail "the gh verdict is not shown"
# 6c. attested by the release workflow, but for another tag or for a branch
for ref in refs/tags/v9.9.8 refs/heads/main; do
  if run "$work/p6c" PATH="$work/gh-bin:$PATH" ATT_REF="$ref"; then fail "an attestation for $ref must abort"; fi
  [ ! -e "$work/p6c/bin/kb" ] || fail "binary installed despite an attestation for $ref"
  grep -qF "built from $ref" "$work/out" || fail "the gh verdict for $ref is not shown"
done
# 6d. a gh that cannot check the tag is not a pass; the override still works
if run "$work/p6d" PATH="$work/gh-bin:$PATH" FAKE_GH_OLD=1; then fail "a gh without --source-ref must abort"; fi
[ ! -e "$work/p6d/bin/kb" ] || fail "binary installed with a gh that cannot check the tag"
grep -q "upgrade gh" "$work/out" || fail "no upgrade-gh message"
run "$work/p6d" PATH="$work/gh-bin:$PATH" FAKE_GH_OLD=1 KB_INSECURE_SKIP_VERIFY=1 || fail "override should proceed with an old gh"
# 6e. gh not signed in, or not installed at all -> checksum only, and it says so
run "$work/p6e" PATH="$work/gh-bin:$PATH" FAKE_GH_AUTH=1 || fail "a signed-out gh should install on the checksum"
grep -q "gh is not signed in" "$work/out" || fail "no signed-out message"

# 7. no sha256 tool at all -> hard error. A PATH of symlinks to exactly the
# tools install.sh needs, minus sha256sum/shasum.
mkdir -p "$work/min-bin"
for t in sh curl uname mktemp tar find head awk sed grep cp mkdir mv rm chmod basename cat dirname tr; do
  p="$(command -v "$t" || true)"; [ -z "$p" ] || ln -sf "$p" "$work/min-bin/$t"
done
if run "$work/p8" PATH="$work/min-bin"; then fail "missing sha tool must abort"; fi
grep -q "no sha256 tool" "$work/out" || fail "no sha-tool message"
# the same PATH plus sha256sum (and the gzip that tar runs) is a system without gh
for t in sha256sum gzip; do ln -s "$(command -v "$t")" "$work/min-bin/$t"; done
run "$work/p9" PATH="$work/min-bin" || fail "a system without gh should install on the checksum"
grep -q "gh not found" "$work/out" || fail "no gh-not-found message"
grep -q "checksum OK" "$work/out" || fail "no checksum OK without gh"

# 8. a kb that cannot run here -> the fallback it prints keeps the daemon on
# loopback and names the way to remote access
printf '#!/bin/sh\nexit 1\n' > "$work/src/$pkg/kb"
tar -czf "$work/mirror/$pkg.tar.gz" -C "$work/src" "$pkg"
sha256sum "$work/mirror/$pkg.tar.gz" > "$work/mirror/$pkg.tar.gz.sha256"
mkdir -p "$work/p10/bin" "$work/p10/share/kb/web/dist"
for f in bin/kb bin/kb-embedder share/kb/web/dist/index.html; do echo old > "$work/p10/$f"; done
if run "$work/p10"; then fail "a kb that cannot run must fail the install"; fi
for f in bin/kb bin/kb-embedder share/kb/web/dist/index.html; do
  [ "$(cat "$work/p10/$f")" = old ] || fail "a kb that cannot run replaced $f"
done
grep -qF "docker run --network host ghcr.io/nicolasacchi/kb:$ver" "$work/out" || fail "no container command"
if grep -qE -- '-p [0-9]+:' "$work/out"; then fail "the container command publishes a port on every interface"; fi
grep -q "reverse proxy" "$work/out" || fail "no hint for remote access"

# ---- upgrades: the archive's kb runs again --------------------------------------
printf '#!/bin/sh\necho "kb 9.9.9-selftest"\n' > "$work/src/$pkg/kb"
tar -czf "$work/mirror/$pkg.tar.gz" -C "$work/src" "$pkg"
sha256sum "$work/mirror/$pkg.tar.gz" > "$work/mirror/$pkg.tar.gz.sha256"
is_new() { cmp -s "$1/bin/kb" "$work/src/$pkg/kb" && cmp -s "$1/bin/kb-embedder" "$work/src/$pkg/kb-embedder"; }
only_the_pair() { # no staged or saved file is left behind
  [ "$(ls -A "$1/bin")" = "$(printf 'kb\nkb-embedder')" ] || { ls -A "$1/bin" >&2; fail "$2: leftovers in bin/"; }
  [ -z "$(find "$1/share" -name '.new.*' 2>/dev/null)" ] || fail "$2: leftovers in share/"
}

# 9. a running kb is upgraded. The kernel refuses to WRITE to a running
# executable, so the stub is a real one: a copy of bash that waits on a fifo.
p="$work/p11"
mkdir -p "$p/bin" "$p/share/kb/web/dist"
cp "$(command -v bash)" "$p/bin/kb"
echo old > "$p/bin/kb-embedder"
echo old > "$p/share/kb/web/dist/gone.js"
mkfifo "$work/up" "$work/stop"
"$p/bin/kb" -c 'echo up > "$1"; read -r _ < "$2"' stub "$work/up" "$work/stop" &
stub=$!
read -r _ < "$work/up" # it runs now
run "$p" || fail "a running kb could not be upgraded"
is_new "$p" || fail "the upgrade did not replace both binaries"
only_the_pair "$p" "upgrade"
[ ! -e "$p/share/kb/web/dist/gone.js" ] || fail "a file of the old web reader survived"
grep -q "restart it" "$work/out" || fail "the upgrade does not say that the daemon needs a restart"
kill -0 "$stub" 2>/dev/null || fail "the running kb did not survive the upgrade"
echo stop > "$work/stop"
wait "$stub" || fail "the running kb was disturbed by the upgrade"
stub=""

# 10. the second rename fails -> the first one is taken back. This mv refuses to
# put a NEW file at bin/kb; everything else, the way back included, works.
mkdir -p "$work/mv-bin"
cat > "$work/mv-bin/mv" <<MV
#!/bin/sh
case "\$*" in *".kb.new."*) echo "fake mv: no" >&2; exit 1 ;; esac
exec "$(command -v mv)" "\$@"
MV
chmod +x "$work/mv-bin/mv"
p="$work/p12"
mkdir -p "$p/bin"
echo "old kb" > "$p/bin/kb"
echo "old embedder" > "$p/bin/kb-embedder"
if run "$p" PATH="$work/mv-bin:$PATH"; then fail "a failed rename must fail the install"; fi
[ "$(cat "$p/bin/kb")" = "old kb" ] || fail "kb changed although the switch failed"
[ "$(cat "$p/bin/kb-embedder")" = "old embedder" ] || fail "kb-embedder is new beside an old kb"
only_the_pair "$p" "failed switch"
grep -q "the old ones are kept" "$work/out" || fail "the failure does not say what is installed now"
# the same on a first install: nothing is left, not one of the two
if run "$work/p13" PATH="$work/mv-bin:$PATH"; then fail "a failed rename must fail the install"; fi
[ -z "$(ls -A "$work/p13/bin")" ] || fail "a failed first install left something in bin/"

# 11. bin/kb is a link -> the link is replaced, the file it names is not
# written, and the installer says so
p="$work/p14"
mkdir -p "$p/bin" "$work/elsewhere"
echo "not yours" > "$work/elsewhere/kb"
ln -s "$work/elsewhere/kb" "$p/bin/kb"
run "$p" || fail "a link at bin/kb must not stop the install"
[ "$(cat "$work/elsewhere/kb")" = "not yours" ] || fail "the installer wrote through the link"
[ ! -L "$p/bin/kb" ] || fail "bin/kb is still a link"
is_new "$p" || fail "the link was not replaced by the new kb"
grep -qF "is a link to $work/elsewhere/kb" "$work/out" || fail "the replaced link is not mentioned"
echo "install selftest OK"
