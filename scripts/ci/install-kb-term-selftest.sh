#!/usr/bin/env bash
# Drives scripts/install-kb-term.sh against a local file:// mirror
# (KB_BASE_URL) with a fake archive. No network, no real binaries (stub
# scripts plus copies of the host's own system ELFs in case 11). Proves the
# installer fails closed: a missing checksum sidecar, a mismatching checksum,
# a failing `gh attestation verify`, an attestation of another workflow or
# another ref, a missing sha tool, a wrong tmux version and a missing archive
# member all abort before anything is installed;
# KB_INSECURE_SKIP_VERIFY=1 is the only override; the pinned tmux lands in
# libexec (never bin/), never on PATH; unit/tmpfiles tokens are rendered.
#
# This file owns the expected archive manifest. The `term-int` job
# (ci.yml) and every case here compare the archive listing against the
# list printed by `--print-manifest`: one source of truth.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
install_sh="$here/../install-kb-term.sh"
packager_sh="$here/../package-kb-term.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"; if [ -n "${running_pid:-}" ]; then kill "$running_pid" 2>/dev/null || true; fi' EXIT

# ---- expected manifest (single source of truth) ------------------------------
# Prints the full tar member names for the archive `kb-term-<VERSION>-<TARGET>`
# (defaults: 9.9.9 / x86_64-unknown-linux-gnu), one per line.
print_manifest() {
  ver="${1:-9.9.9}"
  target="${2:-x86_64-unknown-linux-gnu}"
  root="kb-term-${ver}-${target}"
  printf '%s\n' \
    "${root}/bin/kb-termd" \
    "${root}/bin/kb-term" \
    "${root}/bin/kb-tap" \
    "${root}/libexec/kb-term/tmux" \
    "${root}/libexec/kb-term/tmux.sha256" \
    "${root}/share/kb-term/systemd/kb-termd.service" \
    "${root}/share/kb-term/systemd/kb-tap@.service" \
    "${root}/share/kb-term/systemd/kb-term@.service" \
    "${root}/share/kb-term/systemd/kb-term-ended@.service" \
    "${root}/share/kb-term/tmpfiles.d/kb-term.conf" \
    "${root}/share/kb-term/omp/overlay.yml" \
    "${root}/share/kb-term/kb-term.conf" \
    "${root}/share/kb-term/VERSIONS" \
    "${root}/INSTALL"
}

if [ "${1:-}" = "--print-manifest" ]; then
  print_manifest "${2:-9.9.9}" "${3:-x86_64-unknown-linux-gnu}"
  exit 0
fi

# ---- fake archive builder -----------------------------------------------------
# Builds a fake archive shaped exactly like the real one: stub binaries, a
# fake tmux, service/tmpfiles stubs carrying the renderer tokens, an INSTALL
# note and VERSIONS. Args:
#   $1 = tmux version line ("tmux 3.7c" / "tmux 3.4")
#   $2 = include-kb-tap (1 / 0)
#   $3 = kb-termd source ("stub" | "bash-elf")
#   $4 = kb-termd-2 source for archive 2 | none
#   $5 = unit extra line ("" / "second")
#   $6 = sidecar mode ("" = good tmux.sha256, "corrupt" = zero hash)
#   $7 = bad token in a unit file ("" / "1")
ver="9.9.9"
target="x86_64-unknown-linux-gnu"
pkg="kb-term-${ver}-${target}"

build_fake_archive() {
  # $1 dir   $2 tmux line   $3 include-tap   $4 termd src   $5 unit marker   $6 sidecar
  dir="$1"; tmux_line="$2"; include_tap="$3"; termd_src="$4"; unit_marker="$5"; sidecar_mode="${6:-}"
  bad_token="${7:-}"
  rm -rf "$dir"
  mkdir -p "$dir/$pkg/bin" "$dir/$pkg/libexec/kb-term" \
           "$dir/$pkg/share/kb-term/systemd" "$dir/$pkg/share/kb-term/tmpfiles.d" \
           "$dir/$pkg/share/kb-term/omp"
  if [ "$termd_src" = "bash-elf" ]; then
    cp "$(type -P bash)" "$dir/$pkg/bin/kb-termd"
  elif [ "$termd_src" = "true-plus" ]; then
    cp "$(type -P true)" "$dir/$pkg/bin/kb-termd"
    printf 'x' >> "$dir/$pkg/bin/kb-termd"
  else
    printf '#!/bin/sh\nexit 0\n' > "$dir/$pkg/bin/kb-termd"
  fi
  chmod +x "$dir/$pkg/bin/kb-termd"
  printf '#!/bin/sh\nexit 0\n' > "$dir/$pkg/bin/kb-term"
  chmod +x "$dir/$pkg/bin/kb-term"
  if [ "$include_tap" = "1" ]; then
    printf '#!/bin/sh\nexit 0\n' > "$dir/$pkg/bin/kb-tap"
    chmod +x "$dir/$pkg/bin/kb-tap"
  fi
  printf '#!/bin/sh\necho "%s"\n' "$tmux_line" > "$dir/$pkg/libexec/kb-term/tmux"
  chmod +x "$dir/$pkg/libexec/kb-term/tmux"
  if [ "$sidecar_mode" = "corrupt" ]; then
    printf '0000000000000000000000000000000000000000000000000000000000000000  tmux\n' \
      > "$dir/$pkg/libexec/kb-term/tmux.sha256"
  else
    ( cd "$dir/$pkg/libexec/kb-term" && sha256sum tmux > tmux.sha256 )
  fi
  for u in kb-termd.service kb-tap@.service kb-term@.service kb-term-ended@.service; do
    printf "[Unit]\nDescription=kb-term ${u}\nExecStart=@PREFIX@/bin/kb-term --${unit_marker}\n" \
      > "$dir/$pkg/share/kb-term/systemd/$u"
  done
  # The shipped tmpfiles spelling (__USER__ __USER__), plus @GROUP@ so case 4
  # proves the @GROUP@ substitution (id -gn) distinct from __USER__ (id -un).
  printf 'd /run/kb-term 0755 __USER__ @GROUP@ -\nd /run/kb-term/s 0700 __USER__ @GROUP@ -\nd /run/kb-term/runner 0700 __USER__ @GROUP@ -\n' \
    > "$dir/$pkg/share/kb-term/tmpfiles.d/kb-term.conf"
  if [ "$bad_token" = "1" ]; then
    printf 'ExecStart=@SOME_TOKEN@/bin/kb-term\n' \
      >> "$dir/$pkg/share/kb-term/systemd/kb-termd.service"
  fi
  printf 'tui:\n  maxInlineImages: 0\n' > "$dir/$pkg/share/kb-term/omp/overlay.yml"
  printf '# fake tmux conf\n' > "$dir/$pkg/share/kb-term/kb-term.conf"
  printf 'version=%s\ntarget=%s\ntmux=3.7c\n' "$ver" "$target" > "$dir/$pkg/share/kb-term/VERSIONS"
  printf 'kb-term %s — %s\n' "$ver" "$target" > "$dir/$pkg/INSTALL"
  tar -czf "$dir/${pkg}.tar.gz" -C "$dir" "$pkg"
  sha256sum "$dir/${pkg}.tar.gz" | awk '{print $1}' > "$dir/${pkg}.tar.gz.expected"
}

mkdir -p "$work/mirror" "$work/src" "$work/home"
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

# fake systemctl: logs argv, one line per call.
mkdir -p "$work/sys-bin"
cat > "$work/sys-bin/systemctl" <<'SYS'
#!/bin/sh
printf '%s\n' "$*" >> "$SYSTEMCTL_LOG"
exit 0
SYS
chmod +x "$work/sys-bin/systemctl"

# fake uname (aarch64) for case 10.
mkdir -p "$work/arch-bin"
cat > "$work/arch-bin/uname" <<'UN'
#!/bin/sh
case "$*" in
  "-s") echo "Linux" ;;
  "-m") echo "aarch64" ;;
  *) echo "aarch64" ;;
esac
UN
chmod +x "$work/arch-bin/uname"
# Failing curl (case 15) and Darwin uname (case 17).
mkdir -p "$work/curlfail-bin"
cat > "$work/curlfail-bin/curl" <<'CURL'
#!/bin/sh
exit 1
CURL
chmod +x "$work/curlfail-bin/curl"

mkdir -p "$work/os-bin"
cat > "$work/os-bin/uname" <<'OSUN'
#!/bin/sh
case "$*" in
  "-s") echo "Darwin" ;;
  "-m") echo "x86_64" ;;
  *) echo "x86_64" ;;
esac
OSUN
chmod +x "$work/os-bin/uname"

run() {
  # run <prefix> [env...] ; env -i so only the listed variables survive.
  # Uses HOME under $work so nobody's home is touched; XDG_CONFIG_HOME also
  # points under $work so nothing is written outside the test dir.
  prefix="$1"; shift
  env -i HOME="$work/home" XDG_CONFIG_HOME="$work/home/.config" \
      PATH="$PATH" PREFIX="$prefix" \
      KB_BASE_URL="file://$work/mirror" KB_VERSION="$ver" "$@" \
      sh "$install_sh" >"$work/out" 2>&1
}
fail() { echo "FAIL: $*" >&2; sed 's/^/  | /' "$work/out" >&2; exit 1; }

say_ok() { printf 'ok: %s\n' "$*"; }

# 1. no sidecar -> hard error, nothing installed
build_fake_archive "$work/src" "tmux 3.7c" 1 stub ""
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
# (no .sha256 sidecar in the mirror)
if run "$work/p1"; then fail "missing sidecar must abort"; fi
[ ! -e "$work/p1/bin/kb-termd" ] || fail "kb-termd installed despite missing sidecar"
[ -z "$(find "$work/home/.config/systemd" -type f 2>/dev/null)" ] \
  || fail "unit dir not empty despite abort"
grep -q "sidecar unavailable" "$work/out" || fail "no sidecar message"
say_ok "1 missing sidecar aborts"

# 2. no sidecar + override -> installs
run "$work/p2" KB_INSECURE_SKIP_VERIFY=1 || fail "override should install"
[ -x "$work/p2/bin/kb-termd" ] || fail "kb-termd not installed with override"
say_ok "2 missing sidecar + override proceeds"

# 3. mismatching checksum aborts even with the override
echo "0000000000000000000000000000000000000000000000000000000000000000  ${pkg}.tar.gz" > "$work/mirror/${pkg}.tar.gz.sha256"
if run "$work/p3" KB_INSECURE_SKIP_VERIFY=1; then fail "checksum mismatch must abort"; fi
[ ! -e "$work/p3/bin/kb-termd" ] || fail "installed despite checksum mismatch"
grep -q "checksum mismatch" "$work/out" || fail "no mismatch message"
say_ok "3 mismatch aborts even with override"

# 4. good sidecar -> full install, layout and tokens asserted
build_fake_archive "$work/src" "tmux 3.7c" 1 stub ""
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
cp "$work/src/${pkg}.tar.gz.expected" "$work/mirror/${pkg}.tar.gz.sha256"
# manifest equality against the single source of truth
listed="$(tar -tzf "$work/mirror/${pkg}.tar.gz" | grep -v '/$' | LC_ALL=C sort)"
expected="$(print_manifest "$ver" "$target" | LC_ALL=C sort)"
[ "$listed" = "$expected" ] || fail "archive manifest mismatch"
run "$work/p4" || fail "good sidecar should install"
grep -q "checksum OK" "$work/out" || fail "no checksum OK"
[ "$(stat -c '%a' "$work/p4/bin/kb-termd")" = "755" ] || fail "kb-termd mode is not 0755"
[ "$(stat -c '%a' "$work/p4/bin/kb-term")" = "755" ] || fail "kb-term mode is not 0755"
[ "$(stat -c '%a' "$work/p4/bin/kb-tap")" = "755" ] || fail "kb-tap mode is not 0755"
[ -x "$work/p4/libexec/kb-term/tmux" ] || fail "tmux not in libexec"
[ ! -e "$work/p4/bin/tmux" ] || fail "tmux leaked into bin/"
[ "$(stat -c '%a' "$work/p4/libexec/kb-term/tmux")" = "755" ] || fail "tmux mode is not 0755"
[ "$("$work/p4/libexec/kb-term/tmux" -V)" = "tmux 3.7c" ] || fail "installed tmux does not report 3.7c"
for u in kb-termd.service kb-tap@.service kb-term@.service kb-term-ended@.service; do
  [ -f "$work/home/.config/systemd/user/$u" ] || fail "unit $u not installed"
  # The substituted @PREFIX@ value is the actual install root.
  grep -qF "$work/p4" "$work/home/.config/systemd/user/$u" \
    || fail "unit $u does not carry the rendered prefix $work/p4"
done
for u in kb-termd.service kb-tap@.service kb-term@.service kb-term-ended@.service; do
  [ -f "$work/p4/share/kb-term/systemd/$u" ] \
    || fail "share unit $u not installed under share/kb-term/systemd"
  grep -qF "$work/p4" "$work/p4/share/kb-term/systemd/$u" \
    || fail "share unit $u does not carry the rendered prefix $work/p4"
done
! grep -rE '@[A-Z][A-Z0-9_]*@|__[A-Z][A-Z0-9_]*__' "$work/p4" >/dev/null 2>&1 \
  || fail "installer token survived under \$P"
! grep -rE '@[A-Z][A-Z0-9_]*@|__[A-Z][A-Z0-9_]*__' "$work/home/.config/systemd" >/dev/null 2>&1 \
  || fail "installer token survived in the unit dir"
grep -qF "$(id -un)" "$work/p4/share/kb-term/tmpfiles.d/kb-term.conf" \
  || fail "rendered tmpfiles does not contain the user"
grep -qF "$(id -gn)" "$work/p4/share/kb-term/tmpfiles.d/kb-term.conf" \
  || fail "rendered tmpfiles does not contain the group"
for sh in kb-term.conf omp/overlay.yml VERSIONS INSTALL; do
  [ -f "$work/p4/share/kb-term/$sh" ] || fail "share file $sh not installed"
done
grep -qF "version=${ver}" "$work/p4/share/kb-term/VERSIONS" \
  || fail "VERSIONS does not carry version="
grep -qF "target=${target}" "$work/p4/share/kb-term/VERSIONS" \
  || fail "VERSIONS does not carry target="
grep -qF "tui:" "$work/p4/share/kb-term/omp/overlay.yml" \
  || fail "overlay.yml content not installed"
grep -qF "fake tmux conf" "$work/p4/share/kb-term/kb-term.conf" \
  || fail "kb-term.conf content not installed"
grep -qF "sudo install -m 0644 $work/p4/share/kb-term/tmpfiles.d/kb-term.conf" "$work/out" \
  || fail "sudo install tmpfiles line missing from output"
grep -q "when you log out.*loginctl" "$work/out" || fail "line about a logout missing"
grep -q "NOT put on PATH" "$work/out" || fail "tmux OFF PATH line missing"
grep -q "do not restart kb-term" "$work/out" || fail "do-not-restart warning missing"
grep -qF "systemctl --user enable --now kb-termd.service" "$work/out" \
  || fail "enable --now next-step line missing from output"
grep -qF "kb-term doctor" "$work/out" \
  || fail "doctor next-step line missing from output"
grep -qF -- "- /run/kb-term/runner:/run/kb-term/runner" "$work/out" \
  || fail "compose bind-mount next-step line missing from output"
grep -qF "[terminal] enabled = true" "$work/out" \
  || fail "terminal-enabled next-step line missing from output"
grep -qF "export PATH=\"$work/p4/bin:\$PATH\"" "$work/out" \
  || fail "PATH hint line missing from output"
say_ok "4 good sidecar installs with correct layout"

# 4b. the runner-environment drop-in step is PRINTED (pre-filled from the
# current shell), never written
grep -qF "kb-termd.service.d/env.conf" "$work/out" \
  || fail "env drop-in step missing from output"
grep -qF "KB_SESSIONS_DIR is not set in this shell" "$work/out" \
  || fail "unset KB_SESSIONS_DIR placeholder note missing"
mkdir -p "$work/hbin"
printf '#!/bin/sh\n' > "$work/hbin/omp"
chmod 755 "$work/hbin/omp"
run "$work/p4b" PATH="$work/hbin:$PATH" KB_SESSIONS_DIR=/tmp/sessions-fixture \
  || fail "install with a harness on PATH should succeed"
grep -qF 'Environment="KB_SESSIONS_DIR=/tmp/sessions-fixture"' "$work/out" \
  || fail "drop-in is not pre-filled with KB_SESSIONS_DIR"
grep 'Environment="PATH=' "$work/out" | grep -qF "$work/hbin:" \
  || fail "drop-in PATH does not carry the harness dir"
[ ! -e "$work/home/.config/systemd/user/kb-termd.service.d" ] \
  || fail "the installer must not write the drop-in"
say_ok "4b env drop-in step is printed pre-filled and not written"

# 4b2. what a logout does to the terminals is said as logind has it
for word in yes no; do
  printf '#!/bin/sh\necho %s\n' "$word" > "$work/hbin/loginctl"
  chmod 755 "$work/hbin/loginctl"
  run "$work/p4b" PATH="$work/hbin:$PATH" || fail "install with linger=$word should succeed"
  case "$word" in
    yes) grep -q "terminals keep running when you log out" "$work/out" || fail "linger on is not said" ;;
    no)  grep -q "terminals end when you log out" "$work/out" || fail "linger off is not said" ;;
  esac
done
rm "$work/hbin/loginctl"
say_ok "4b2 what a logout does is said"

# 4c. the printed drop-in PATH holds the dir `kb` resolves from AND every
# harness dir, and the values survive systemd's own unquoting even with a
# space, a `%`, a backslash and a double quote in the paths. The block is
# parsed back the way systemd reads Environment=: the whole assignment is a
# double-quoted word, `\x` yields x, and `%%` yields `%`.
kbdir="$work/kb dir%1"
hdir="$work/harness \\dir%2"
mkdir -p "$kbdir" "$hdir"
printf '#!/bin/sh\n' > "$kbdir/kb"; chmod 755 "$kbdir/kb"
printf '#!/bin/sh\n' > "$hdir/omp"; chmod 755 "$hdir/omp"
sess='/tmp/sess "q" 100%\x'
run "$work/p4c" PATH="$kbdir:$hdir:$PATH" KB_SESSIONS_DIR="$sess" \
  || fail "install with kb and a harness in odd dirs should succeed"
python3 -I - "$work/out" "$kbdir" "$hdir" "$sess" <<'PYEOF' || fail "drop-in does not parse back to the intended values"
import re, sys
out, kbdir, hdir, want_sess = sys.argv[1:5]
found = {}
for line in open(out, encoding="utf-8"):
    line = line.strip()
    if not line.startswith('Environment="'):
        continue
    body = line[len('Environment='):]
    assert body.startswith('"') and body.endswith('"') and len(body) >= 2, line
    body = body[1:-1]
    value, i = "", 0
    while i < len(body):
        c = body[i]
        if c == "\\":
            value += body[i + 1]
            i += 2
        elif c == "%":
            assert body[i + 1] == "%", "unescaped % specifier in " + line
            value += "%"
            i += 2
        else:
            assert c != '"', "unescaped quote in " + line
            value += c
            i += 1
    name, _, val = value.partition("=")
    found[name] = val
# Harness dirs already on the host PATH may precede the fixture's omp dir, so
# assert membership and the fixed ends rather than the whole string.
parts = found.get("PATH", "").split(":")
assert parts[0] == kbdir, parts
assert hdir in parts, parts
assert parts[-2:] == ["/usr/local/bin", "/usr/bin"], parts
assert found.get("KB_SESSIONS_DIR") == want_sess, found.get("KB_SESSIONS_DIR")
PYEOF
say_ok "4c drop-in carries kb's dir and quotes values for systemd"

# 4d. a harness dir the printed PATH cannot carry is skipped WITH a warning on
# stderr naming the dir (not silently), and the install still succeeds. `command
# -v` resolves through PATH, which splits at ':', so a colon dir is unreachable
# from here; the newline arm of the same `case` is driven instead and the
# warning text covers both characters.
nldir="$work/nl
dir"
mkdir -p "$nldir"
printf '#!/bin/sh\n' > "$nldir/omp"; chmod 755 "$nldir/omp"
env -i HOME="$work/home" XDG_CONFIG_HOME="$work/home/.config" \
    PATH="$nldir:$PATH" PREFIX="$work/p4d" \
    KB_BASE_URL="file://$work/mirror" KB_VERSION="$ver" \
    sh "$install_sh" >"$work/out" 2>"$work/err" \
  || { cat "$work/err" >&2; fail "install with an unprintable harness dir should succeed"; }
grep -q 'install-kb-term: warning: not adding the directory of omp' "$work/err" \
  || { cat "$work/err" >&2; fail "no stderr warning for the skipped PATH dir"; }
grep -qF "$work/nl" "$work/err" && grep -qx 'dir' "$work/err" \
  || { cat "$work/err" >&2; fail "the warning does not name the dir"; }
if grep -q 'warning: not adding' "$work/out"; then fail "the warning must go to stderr, not stdout"; fi
if grep 'Environment="PATH=' "$work/out" | grep -qF "$work/nl"; then
  fail "the skipped dir leaked into the printed PATH"
fi
say_ok "4d an unprintable PATH dir is skipped with a stderr warning"

# 4e. the printed drop-in PATH keeps the shell's precedence: with the shell
# PATH `$hdir2:$kbdir2:...`, `$hdir2` holds `omp` and `$kbdir2` holds `kb`
# AND a different (stale) `omp`, every listed binary must resolve under the
# printed PATH to the same file the installer's shell resolves. Resolution is
# done by walking the parsed PATH parts in Python, never by `command -v`.
hdir2="$work/e-harness"
kbdir2="$work/e-kb"
mkdir -p "$hdir2" "$kbdir2"
printf '#!/bin/sh\n' > "$hdir2/omp"; chmod 755 "$hdir2/omp"
printf '#!/bin/sh\n' > "$kbdir2/kb"; chmod 755 "$kbdir2/kb"
printf '#!/bin/sh\necho stale\n' > "$kbdir2/omp"; chmod 755 "$kbdir2/omp"
run "$work/p4e" PATH="$hdir2:$kbdir2:$PATH" KB_SESSIONS_DIR=/tmp/sessions-fixture \
  || fail "install with a shadowing kb dir should succeed"
python3 -I - "$work/out" "$hdir2" "$kbdir2" <<'PYEOF' || fail "printed PATH shadows a harness the shell resolves elsewhere"
import os, sys
out, hdir, kbdir = sys.argv[1:4]
path = None
for line in open(out, encoding="utf-8"):
    line = line.strip()
    if line.startswith('Environment="PATH='):
        path = line[len('Environment="PATH='):-1]
assert path is not None, "no PATH line"
parts = path.split(":")
def resolve(name):
    for d in parts:
        f = os.path.join(d, name)
        if os.path.isfile(f) and os.access(f, os.X_OK):
            return f
    return None
assert resolve("omp") == os.path.join(hdir, "omp"), (resolve("omp"), parts)
assert resolve("kb") == os.path.join(kbdir, "kb"), (resolve("kb"), parts)
assert parts[-2:] == ["/usr/local/bin", "/usr/bin"], parts
PYEOF
say_ok "4e drop-in PATH keeps the shell's precedence"

# 4e2. a trailing-slash / doubled-slash $PATH entry (dirname strips both) must
# not defeat the ordering match: the harness dir still comes first.
run "$work/p4e2" PATH="$hdir2/:$kbdir2//:$PATH" KB_SESSIONS_DIR=/tmp/sessions-fixture \
  || fail "install with slash-variant PATH entries should succeed"
python3 -I - "$work/out" "$hdir2" "$kbdir2" <<'PYEOF' || fail "slash-variant PATH entry fell back to binary-list order"
import os, sys
out, hdir, kbdir = sys.argv[1:4]
path = None
for line in open(out, encoding="utf-8"):
    line = line.strip()
    if line.startswith('Environment="PATH='):
        path = line[len('Environment="PATH='):-1]
assert path is not None, "no PATH line"
parts = path.split(":")
def resolve(name):
    for d in parts:
        f = os.path.join(d, name)
        if os.path.isfile(f) and os.access(f, os.X_OK):
            return f
    return None
assert resolve("omp") == os.path.join(hdir, "omp"), (resolve("omp"), parts)
assert resolve("kb") == os.path.join(kbdir, "kb"), (resolve("kb"), parts)
PYEOF
say_ok "4e2 slash-variant PATH entries keep the shell's precedence"

# 5. gh attestation fails -> abort with nothing installed; override proceeds
if run "$work/p5" PATH="$work/gh-bin:$PATH" FAKE_GH_VERIFY=1; then fail "failed attestation must abort"; fi
[ ! -e "$work/p5/bin/kb-termd" ] || fail "installed despite failed attestation"
grep -q "provenance" "$work/out" || fail "no provenance message"
run "$work/p6" PATH="$work/gh-bin:$PATH" FAKE_GH_VERIFY=1 KB_INSECURE_SKIP_VERIFY=1 \
  || fail "override should proceed past failed attestation"
[ -x "$work/p6/bin/kb-termd" ] || fail "kb-termd not installed with override"
say_ok "5 failed attestation aborts, override proceeds"

# 6. gh attestation passes -> "provenance OK"
run "$work/p7" PATH="$work/gh-bin:$PATH" FAKE_GH_VERIFY=0 || fail "good attestation should install"
grep -q "provenance OK" "$work/out" || fail "no provenance OK"
say_ok "6 passing attestation says provenance OK"

# 6b. attested in this repository, but by another workflow -> abort
if run "$work/p6b" PATH="$work/gh-bin:$PATH" ATT_WORKFLOW=nicolasacchi/kb/.github/workflows/other.yml; then
  fail "an attestation of another workflow must abort"
fi
[ ! -e "$work/p6b/bin/kb-termd" ] || fail "installed despite a foreign signing workflow"
grep -qF "signed by nicolasacchi/kb/.github/workflows/other.yml" "$work/out" || fail "the gh verdict is not shown"
say_ok "6b attestation of another workflow aborts"

# 6c. attested by the release workflow, but for another tag or for a branch
for ref in refs/tags/v9.9.8 refs/heads/main; do
  if run "$work/p6c" PATH="$work/gh-bin:$PATH" ATT_REF="$ref"; then fail "an attestation for $ref must abort"; fi
  [ ! -e "$work/p6c/bin/kb-termd" ] || fail "installed despite an attestation for $ref"
  grep -qF "built from $ref" "$work/out" || fail "the gh verdict for $ref is not shown"
done
say_ok "6c attestation of another tag or a branch aborts"

# 6d. a gh that cannot check the tag is not a pass; the override still works
if run "$work/p6d" PATH="$work/gh-bin:$PATH" FAKE_GH_OLD=1; then fail "a gh without --source-ref must abort"; fi
[ ! -e "$work/p6d/bin/kb-termd" ] || fail "installed with a gh that cannot check the tag"
grep -q "upgrade gh" "$work/out" || fail "no upgrade-gh message"
run "$work/p6d" PATH="$work/gh-bin:$PATH" FAKE_GH_OLD=1 KB_INSECURE_SKIP_VERIFY=1 \
  || fail "override should proceed with an old gh"
say_ok "6d a gh without --source-ref aborts, override proceeds"

# 6e. gh present but signed out -> checksum only, and it says so
run "$work/p6e" PATH="$work/gh-bin:$PATH" FAKE_GH_AUTH=1 || fail "a signed-out gh should install on the checksum"
grep -q "gh is not signed in" "$work/out" || fail "no signed-out message"
say_ok "6e signed-out gh is checksum-only"

# 7. no sha256 tool at all -> hard error
mkdir -p "$work/min-bin"
for t in sh curl uname mktemp tar find head awk sed grep cp mkdir rm chmod basename cat dirname tr stat dirname mv id pwd; do
  p="$(command -v "$t" 2>/dev/null || true)"; [ -z "$p" ] || ln -sf "$p" "$work/min-bin/$t"
done
# (the tool list deliberately excludes sha256sum and shasum)
if run "$work/p8" PATH="$work/min-bin"; then fail "missing sha tool must abort"; fi
grep -q "no sha256 tool" "$work/out" || fail "no sha-tool message"
say_ok "7 missing sha tool aborts"
# the same PATH plus sha256sum (and the gzip that tar runs) is a system without
# gh -> checksum only
for t in sha256sum gzip; do ln -s "$(command -v "$t")" "$work/min-bin/$t"; done
run "$work/p8b" PATH="$work/min-bin" || fail "a system without gh should install on the checksum"
grep -q "gh not found" "$work/out" || fail "no gh-not-found message"
grep -q "checksum OK" "$work/out" || fail "no checksum OK without gh"
say_ok "7b a system without gh is checksum-only"

# 8. fake tmux prints tmux 3.4 -> abort BEFORE anything is installed
build_fake_archive "$work/src" "tmux 3.4" 1 stub ""
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
cp "$work/src/${pkg}.tar.gz.expected" "$work/mirror/${pkg}.tar.gz.sha256"
if run "$work/p9"; then fail "wrong tmux version must abort"; fi
[ ! -e "$work/p9/bin/kb-termd" ] || fail "installed despite wrong tmux version"
grep -q "3.7c" "$work/out" || fail "version error does not name 3.7c"
say_ok "8 wrong tmux version aborts before installing"

# 9. archive missing bin/kb-tap -> abort, nothing installed
build_fake_archive "$work/src" "tmux 3.7c" 0 stub ""
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
cp "$work/src/${pkg}.tar.gz.expected" "$work/mirror/${pkg}.tar.gz.sha256"
if run "$work/p10"; then fail "missing member must abort"; fi
[ ! -e "$work/p10/bin/kb-termd" ] || fail "installed despite missing member"
grep -q "missing required member" "$work/out" || fail "no missing-member message"
say_ok "9 missing member aborts"

# 10. uname shim printing aarch64 -> x86_64-only abort
build_fake_archive "$work/src" "tmux 3.7c" 1 stub ""
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
cp "$work/src/${pkg}.tar.gz.expected" "$work/mirror/${pkg}.tar.gz.sha256"
if run "$work/p11" PATH="$work/arch-bin:$PATH"; then fail "aarch64 must abort"; fi
grep -q "x86_64 Linux only" "$work/out" || fail "no x86_64-only message"
say_ok "10 aarch64 aborts"

# 11. idempotent re-run over a RUNNING ELF (ETXTBSY). The kb-termd stub is a
# byte copy of the host `bash`, started in the background between installs;
# archive 2 changes kb-termd and the unit. The installer replaces both via
# same-dir temp + mv -f, so it never fails with "text file busy".
# (The brief suggests a copied `sleep`; current GitHub runner images ship
# GNU coreutils as multicalls that name-check the on-disk executable —
# "unknown program" as kb-termd, "Security violation" via a sleep symlink
# or exec -a — so no sleep copy can run there. A copied bash has no name
# check and IS a running ELF: the only property ETXTBSY needs.)
build_fake_archive "$work/src" "tmux 3.7c" 1 bash-elf ""
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
cp "$work/src/${pkg}.tar.gz.expected" "$work/mirror/${pkg}.tar.gz.sha256"
run "$work/p12" || fail "ELF install 1 should succeed"
"$work/p12/bin/kb-termd" -c 'while :; do sleep 1; done' &
running_pid=$!
# Give the background process a moment to be running (bounded poll: a slow
# runner must not false-fail the start check).
alive=0
for _ in $(seq 1 50); do
  if kill -0 "$running_pid" 2>/dev/null; then alive=1; break; fi
  sleep 0.1
done
[ "$alive" = "1" ] || fail "kb-termd fake did not start"
# archive 2: different kb-termd ELF and a changed unit stub
build_fake_archive "$work/src" "tmux 3.7c" 1 true-plus "second"
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
cp "$work/src/${pkg}.tar.gz.expected" "$work/mirror/${pkg}.tar.gz.sha256"
run "$work/p12" || fail "reinstall over a running ELF must not fail"
cmp "$work/p12/bin/kb-termd" "$work/src/$pkg/bin/kb-termd" \
  || fail "new kb-termd bytes are not in place after reinstall"
grep -q -- "--second" "$work/home/.config/systemd/user/kb-termd.service" \
  || fail "stale unit was not replaced"
kill "$running_pid" 2>/dev/null || true
wait "$running_pid" 2>/dev/null || true
say_ok "11 reinstall over a running ELF succeeds with new bytes"

# 12. the installer never enables/starts/stops/restarts a unit
build_fake_archive "$work/src" "tmux 3.7c" 1 stub ""
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
cp "$work/src/${pkg}.tar.gz.expected" "$work/mirror/${pkg}.tar.gz.sha256"
: > "$work/systemctl.log"
run "$work/p13" PATH="$work/sys-bin:$PATH" SYSTEMCTL_LOG="$work/systemctl.log" \
  || fail "install with systemctl shim should succeed"
[ "$(cat "$work/systemctl.log")" = "--user daemon-reload" ] \
  || fail "systemctl argv log is not only --user daemon-reload: $(cat "$work/systemctl.log")"
say_ok "12 installer only runs systemctl --user daemon-reload"

# 13. a leading `v` is stripped (KB_VERSION=v9.9.9 installs 9.9.9)
build_fake_archive "$work/src" "tmux 3.7c" 1 stub ""
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
cp "$work/src/${pkg}.tar.gz.expected" "$work/mirror/${pkg}.tar.gz.sha256"
run "$work/p14" KB_VERSION="v${ver}" || fail "v-prefixed version should install"
[ -x "$work/p14/bin/kb-termd" ] || fail "v-prefixed install did not place kb-termd"
grep -q "version : ${ver}$" "$work/out" || fail "stripped version not reported"
say_ok "13 leading v is stripped from KB_VERSION"

# 14. KB_BASE_URL without KB_VERSION aborts with the requires-KB_VERSION error
if env -i HOME="$work/home" XDG_CONFIG_HOME="$work/home/.config" PATH="$PATH" \
    PREFIX="$work/p15" KB_BASE_URL="file://$work/mirror" \
    sh "$install_sh" >"$work/out" 2>&1; then
  fail "KB_BASE_URL without KB_VERSION must abort"
fi
grep -q "KB_BASE_URL requires KB_VERSION" "$work/out" \
  || fail "no requires-KB_VERSION message"
[ ! -e "$work/p15/bin/kb-termd" ] || fail "installed despite missing KB_VERSION"
say_ok "14 KB_BASE_URL without KB_VERSION aborts"

# 15. a failed non-file download aborts with the exact no-archive message
if env -i HOME="$work/home" XDG_CONFIG_HOME="$work/home/.config" \
    PATH="$work/curlfail-bin:$PATH" PREFIX="$work/p16" KB_VERSION="$ver" \
    sh "$install_sh" >"$work/out" 2>&1; then
  fail "failed download must abort"
fi
grep -qF "no kb-term archive in release v${ver}; pin KB_VERSION to a tag built after kb-term shipped, or install a main build (docs/kb-term-install.md)" "$work/out" \
  || fail "no exact no-archive message"
[ ! -e "$work/p16/bin/kb-termd" ] || fail "installed despite failed download"
say_ok "15 failed download names the no-archive error"

# 16. a corrupted tmux sidecar aborts before anything is installed
# (the override must not bypass it: it is a hard error, always)
build_fake_archive "$work/src" "tmux 3.7c" 1 stub "" corrupt
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
cp "$work/src/${pkg}.tar.gz.expected" "$work/mirror/${pkg}.tar.gz.sha256"
if run "$work/p17"; then fail "corrupted tmux sidecar must abort"; fi
[ ! -e "$work/p17/bin/kb-termd" ] || fail "installed despite corrupted sidecar"
grep -q "does not match its sidecar" "$work/out" || fail "no sidecar-mismatch message"
if run "$work/p17b" KB_INSECURE_SKIP_VERIFY=1; then
  fail "corrupted sidecar must abort even with the override"
fi
[ ! -e "$work/p17b/bin/kb-termd" ] \
  || fail "installed despite corrupted sidecar (override)"
say_ok "16 corrupted tmux sidecar aborts (override included)"

# 17. a non-Linux OS (Darwin uname) -> x86_64-Linux-only abort
build_fake_archive "$work/src" "tmux 3.7c" 1 stub ""
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
cp "$work/src/${pkg}.tar.gz.expected" "$work/mirror/${pkg}.tar.gz.sha256"
if run "$work/p18" PATH="$work/os-bin:$PATH"; then fail "Darwin must abort"; fi
grep -q "x86_64 Linux only" "$work/out" || fail "no x86_64-only message for Darwin"
[ ! -e "$work/p18/bin/kb-termd" ] || fail "installed despite non-Linux OS"
say_ok "17 Darwin aborts"

# 18. a corrupt (non-tar) archive -> extract failed, nothing installed
printf 'not a gzip stream' > "$work/mirror/${pkg}.tar.gz"
sha256sum "$work/mirror/${pkg}.tar.gz" | awk '{print $1}' \
  > "$work/mirror/${pkg}.tar.gz.sha256"
if run "$work/p19"; then fail "corrupt archive must abort"; fi
grep -q "extract failed" "$work/out" || fail "no extract-failed message"
[ ! -e "$work/p19/bin/kb-termd" ] || fail "installed despite corrupt archive"
say_ok "18 corrupt archive fails at extract"

# 19-21. packager gates: the real package-kb-term.sh must refuse bad inputs
# (the CI lane only ever feeds it good inputs, so these are the false
# witnesses for its gates: unset var, non-file input, tmux 3.4).
mkdir -p "$work/pkgin" "$work/pkgout"
# Stubs answer `--version` like the stamped real binaries (FXVER): the
# packager refuses a binary whose version differs from KB_TERM_VERSION.
printf '#!/bin/sh\necho "kb-termd 9.9.9"\n' > "$work/pkgin/termd"
printf '#!/bin/sh\necho "kb-term 9.9.9"\n' > "$work/pkgin/term"
printf '#!/bin/sh\necho "kb-tap 9.9.9"\n' > "$work/pkgin/tap"
printf '#!/bin/sh\necho "tmux 3.7c"\n' > "$work/pkgin/tmux"
printf '#!/bin/sh\necho "tmux 3.4"\n' > "$work/pkgin/tmux34"
chmod +x "$work/pkgin/termd" "$work/pkgin/term" "$work/pkgin/tap" \
  "$work/pkgin/tmux" "$work/pkgin/tmux34"
pkg_run() {
  # pkg_run [env assignments...]
  env -i HOME="$work/home" PATH="$PATH" \
    KB_TERMD_BIN="$work/pkgin/termd" KB_TERM_BIN="$work/pkgin/term" \
    KB_TAP_BIN="$work/pkgin/tap" KB_TMUX_BIN="$work/pkgin/tmux" \
    KB_TERM_VERSION=9.9.9 KB_TERM_TARGET=x86_64-unknown-linux-gnu \
    OUT_DIR="$work/pkgout" "$@" bash "$packager_sh" >"$work/out" 2>&1
}
# 19. each unset input var fails, naming it (empty string takes the unset path)
for v in KB_TERMD_BIN KB_TERM_BIN KB_TAP_BIN KB_TMUX_BIN; do
  if pkg_run "${v}="; then fail "unset ${v} must fail"; fi
  grep -q "${v} is unset" "$work/out" \
    || fail "no unset-var message naming ${v}"
done
say_ok "19 packager rejects each unset input var"
# 20. a directory is not an executable file (it must not reach `cp`)
if pkg_run KB_TERMD_BIN="$work/pkgin"; then
  fail "directory KB_TERMD_BIN must fail"
fi
grep -q "KB_TERMD_BIN ($work/pkgin) is not an executable file" "$work/out" \
  || fail "no not-an-executable-file message for a directory"
say_ok "20 packager rejects a directory as a binary"
# 21. a tmux that is not 3.7c fails closed, naming the pin
if pkg_run KB_TMUX_BIN="$work/pkgin/tmux34"; then
  fail "tmux 3.4 must fail the packager"
fi
grep -q "tmux 3.7c" "$work/out" || fail "packager error does not name 3.7c"
grep -q "refusing to package" "$work/out" \
  || fail "packager error is not fail-closed"
say_ok "21 packager rejects tmux 3.4"
# 22. an unknown surviving token in a unit aborts BEFORE anything is
# installed (staging + per-file check are fail-closed); a pre-existing
# unrelated @FOO@ file in the prefix does NOT abort a good install.
build_fake_archive "$work/src" "tmux 3.7c" 1 stub "" "" 1
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
cp "$work/src/${pkg}.tar.gz.expected" "$work/mirror/${pkg}.tar.gz.sha256"
if run "$work/p20"; then fail "unknown surviving token must abort"; fi
[ ! -e "$work/p20/bin/kb-termd" ] || fail "installed despite surviving token"
grep -q "token survived rendering" "$work/out" || fail "no surviving-token message"
build_fake_archive "$work/src" "tmux 3.7c" 1 stub ""
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
cp "$work/src/${pkg}.tar.gz.expected" "$work/mirror/${pkg}.tar.gz.sha256"
mkdir -p "$work/p21/share/kb-term"
printf '@FOO@ left-over marker\n' > "$work/p21/share/kb-term/junk.txt"
run "$work/p21" || fail "pre-existing unrelated token file must not abort a good install"
[ -x "$work/p21/bin/kb-termd" ] || fail "kb-termd not installed with pre-existing token file"
say_ok "22 surviving token aborts; unrelated pre-existing token file does not"
# 23. an install destination that is a directory aborts (mv would otherwise
# move the new file INSIDE it and report success without a usable binary).
build_fake_archive "$work/src" "tmux 3.7c" 1 stub ""
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
cp "$work/src/${pkg}.tar.gz.expected" "$work/mirror/${pkg}.tar.gz.sha256"
mkdir -p "$work/p22/bin/kb-termd"
if run "$work/p22"; then fail "directory destination must abort"; fi
grep -q "is a directory" "$work/out" || fail "no is-a-directory message"
[ -d "$work/p22/bin/kb-termd" ] || fail "pre-planted directory was removed"
[ -z "$(find "$work/p22/bin/kb-termd" -type f 2>/dev/null)" ] \
  || fail "new binary was moved inside the pre-planted directory"
say_ok "23 directory destination aborts"
# 24. version handling: `vx` must NOT strip the leading v (only v[0-9]
# strips), and latest lookup (no KB_VERSION, no KB_BASE_URL) resolves the
# GitHub API tag_name to an installable archive.
build_fake_archive "$work/src" "tmux 3.7c" 1 stub ""
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
cp "$work/src/${pkg}.tar.gz.expected" "$work/mirror/${pkg}.tar.gz.sha256"
if run "$work/p23" KB_VERSION="vx" 2>/dev/null; then fail "vx download must fail (no such archive)"; fi
grep -qF "version : vx" "$work/out" || fail "vx was stripped (expected version : vx)"
grep -q "download failed" "$work/out" || fail "vx download failure not reported"
[ ! -e "$work/p23/bin/kb-termd" ] || fail "installed despite vx download failure"
say_ok "24a vx is not stripped"
mkdir -p "$work/latest-bin"
{ printf '#!/bin/sh\nmirror=%s\npkg=%s\n' "'$work/mirror'" "'$pkg'";
  cat <<'STUB'
dest=""; url=""; prev=""
for a in "$@"; do
  if [ "$prev" = "-o" ]; then dest="$a"; fi
  prev="$a"
  case "$a" in https://*) url="$a" ;; esac
done
case "$url" in
  *api.github.com*) printf '{"tag_name": "v9.9.9"}\n' ;;
  *.tar.gz.sha256) cat "$mirror/${pkg}.tar.gz.sha256" ;;
  *.tar.gz) cp "$mirror/${pkg}.tar.gz" "$dest" ;;
  *) exit 1 ;;
esac
STUB
} > "$work/latest-bin/curl"
chmod +x "$work/latest-bin/curl"
build_fake_archive "$work/src" "tmux 3.7c" 1 stub ""
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
cp "$work/src/${pkg}.tar.gz.expected" "$work/mirror/${pkg}.tar.gz.sha256"
if env -i HOME="$work/home" XDG_CONFIG_HOME="$work/home/.config" \
    PATH="$work/latest-bin:$PATH" PREFIX="$work/p24" \
    KB_TERM_SKIP_SYSTEMD=1 sh "$install_sh" >"$work/out" 2>&1; then
  : # latest install must succeed below; fallthrough to assertions
else
  fail "latest-lookup install should succeed"
fi
grep -qF "version : ${ver}" "$work/out" || fail "latest tag_name not resolved to version"
[ -x "$work/p24/bin/kb-termd" ] || fail "kb-termd not installed via latest lookup"
say_ok "24b latest lookup resolves GitHub API tag_name"
# 25. the packager refuses to package when a required repo template is
# absent. Loops over all seven templates: deleting any one (not just the
# overlay) must fail with 'source template missing:' naming it.
repo_root="$(cd "$here/../.." && pwd)"
mkdir -p "$work/repo-copy/scripts" "$work/repo-copy/crates/kb-term"
cp "$packager_sh" "$work/repo-copy/scripts/package-kb-term.sh"
for tpl in share/systemd/kb-termd.service share/systemd/kb-tap@.service share/systemd/kb-term@.service share/systemd/kb-term-ended@.service share/tmpfiles.d/kb-term.conf share/omp/overlay.yml share/kb-term.conf; do
  rm -rf "$work/repo-copy/crates/kb-term/share"
  cp -r "$repo_root/crates/kb-term/share" "$work/repo-copy/crates/kb-term/share"
  tmpl_name="$(basename "$tpl")"
  rm "$work/repo-copy/crates/kb-term/$tpl"
  if env -i HOME="$work/home" PATH="$PATH" \
      KB_TERMD_BIN="$work/pkgin/termd" KB_TERM_BIN="$work/pkgin/term" \
      KB_TAP_BIN="$work/pkgin/tap" KB_TMUX_BIN="$work/pkgin/tmux" \
      KB_TERM_VERSION=9.9.9 KB_TERM_TARGET=x86_64-unknown-linux-gnu \
      OUT_DIR="$work/pkgout" bash "$work/repo-copy/scripts/package-kb-term.sh" >"$work/out" 2>&1; then
    fail "missing template $tpl must fail the packager"
  fi
  grep -q "source template missing:" "$work/out" \
    || fail "no missing-template message for $tpl"
  grep -qF "$tmpl_name" "$work/out" \
    || fail "missing-template error does not name $tmpl_name"
done
say_ok "25 packager rejects a missing source template (all seven)"

# 26. a non-x86_64 KB_TERM_TARGET is refused, naming the x86_64-only rule.
if pkg_run KB_TERM_TARGET=aarch64-unknown-linux-gnu; then
  fail "aarch64 target must fail the packager"
fi
grep -q "x86_64 Linux only" "$work/out" || fail "bad-target error does not name the x86_64-only rule"
grep -qF "aarch64-unknown-linux-gnu" "$work/out" || fail "bad-target error does not name the target"
say_ok "26 packager rejects a non-x86_64 target"
# 27. VERSIONS carries every build fact; the tmux sidecar uses the bare
# name; GITHUB_OUTPUT receives archive=<name>.
rm -rf "$work/pkgout" "$work/extract"
mkdir -p "$work/pkgout" "$work/extract"
: > "$work/github-output"
pkg_run KB_BUN_VERSION=1.4.4 KB_GIT_SHA=abc1234 KB_TMUX_SRC_SHA256=deadbeef \
  GITHUB_OUTPUT="$work/github-output" || fail "good packager run must succeed"
[ -f "$work/pkgout/${pkg}.tar.gz" ] || fail "archive not produced"
tar -xzf "$work/pkgout/${pkg}.tar.gz" -C "$work/extract"
for fact in version=${ver} target=${target} tmux=3.7c bun=1.4.4 git_sha=abc1234 tmux_src_sha256=deadbeef; do
  grep -qF "$fact" "$work/extract/$pkg/share/kb-term/VERSIONS" \
    || fail "VERSIONS missing $fact"
done
grep -qE '^[0-9a-f]{64}  tmux$' "$work/extract/$pkg/libexec/kb-term/tmux.sha256" \
  || fail "tmux.sha256 is not the bare-name sha256sum format"
grep -qF "archive=${pkg}.tar.gz" "$work/github-output" \
  || fail "GITHUB_OUTPUT did not record archive="
[ -f "$work/pkgout/${pkg}.tar.gz.sha256" ] || fail "archive sidecar not produced"
say_ok "27 VERSIONS facts, bare-name sidecar and GITHUB_OUTPUT archive"
# 28. INSTALL carries the ldd block for a dynamic tmux, and omits it for a
# static one (the fake tmux script here is non-dynamic).
if ldd "$work/pkgin/tmux" >/dev/null 2>&1 && ldd "$work/pkgin/tmux" 2>/dev/null | grep -q '=>'; then
  grep -q "Runtime libraries this tmux needs" "$work/extract/$pkg/INSTALL" \
    || fail "INSTALL missing the ldd block for a dynamic tmux"
else
  grep -q "Runtime libraries this tmux needs" "$work/extract/$pkg/INSTALL" \
    && fail "INSTALL must omit the ldd block for a static tmux"
fi
say_ok "28 INSTALL ldd block follows tmux dynamism"

# 29. FXVER: the packager refuses a binary whose --version is not the archive
# version: unstamped (0.0.0-dev), the old bare 0.0.0, another release, no
# output at all, and a v-prefixed stamp; each of the three, naming it.
for pair in "KB_TERMD_BIN:termd:kb-termd" "KB_TERM_BIN:term:kb-term" "KB_TAP_BIN:tap:kb-tap"; do
  var="${pair%%:*}"; rest="${pair#*:}"; file="${rest%%:*}"; bname="${rest#*:}"
  for bad in "0.0.0-dev" "0.0.0" "9.9.8" "v9.9.9" ""; do
    printf '#!/bin/sh\necho "%s %s"\n' "$bname" "$bad" > "$work/pkgin/${file}-bad"
    chmod +x "$work/pkgin/${file}-bad"
    if pkg_run "${var}=$work/pkgin/${file}-bad"; then
      fail "${var} reporting '${bname} ${bad}' must fail the packager"
    fi
    grep -qF "${var} (" "$work/out" || fail "version error does not name ${var} (bad='${bad}')"
    grep -qF "archive version is '9.9.9'" "$work/out" \
      || fail "version error does not name the archive version (${var}, bad='${bad}')"
  done
done
printf '#!/bin/sh\nexit 0\n' > "$work/pkgin/silent"; chmod +x "$work/pkgin/silent"
if pkg_run KB_TAP_BIN="$work/pkgin/silent"; then fail "a binary with no --version output must fail"; fi
say_ok "29 packager refuses a binary that does not report the archive version"

# 30. a legacy reap drop-in (ExecStopPost runs `kb-term kill`) makes the
# install REFUSE, naming the file, with nothing installed and the file intact;
# KB_TERM_DISABLE_LEGACY_REAP=1 moves it aside (never deletes) and continues;
# an unrelated drop-in is left alone.
build_fake_archive "$work/src" "tmux 3.7c" 1 stub ""
cp "$work/src/${pkg}.tar.gz" "$work/mirror/"
cp "$work/src/${pkg}.tar.gz.expected" "$work/mirror/${pkg}.tar.gz.sha256"
dd_dir="$work/home/.config/systemd/user/kb-term@.service.d"
mkdir -p "$dd_dir"
printf '[Service]\nExecStopPost=-/bin/sh -c "x %%h/.local/bin/kb-term kill %%i"\n' \
  > "$dd_dir/reap-on-abnormal-exit.conf"
printf '[Service]\nMemoryHigh=16%%%%\n' > "$dd_dir/memory.conf"
if run "$work/p30"; then fail "a legacy reap drop-in must abort the install"; fi
grep -qF "reap-on-abnormal-exit.conf" "$work/out" || fail "refusal does not name the drop-in"
grep -qF "KB_TERM_DISABLE_LEGACY_REAP=1" "$work/out" || fail "refusal does not name the flag"
[ -f "$dd_dir/reap-on-abnormal-exit.conf" ] || fail "the drop-in must stay in place on refusal"
[ ! -e "$work/p30/bin/kb-termd" ] || fail "installed despite the legacy reap drop-in"
run "$work/p31" KB_TERM_DISABLE_LEGACY_REAP=1 || fail "the flag should move the drop-in aside and install"
[ ! -e "$dd_dir/reap-on-abnormal-exit.conf" ] || fail "the drop-in was not moved aside"
[ -f "$dd_dir/reap-on-abnormal-exit.conf.disabled-by-install" ] || fail "the moved-aside copy is missing (never delete)"
[ -f "$dd_dir/memory.conf" ] || fail "an unrelated drop-in must be left alone"
[ -x "$work/p31/bin/kb-termd" ] || fail "kb-termd not installed after moving the drop-in aside"
say_ok "30 legacy reap drop-in refuses; the flag moves it aside, never deletes"

echo "install-kb-term selftest OK"
