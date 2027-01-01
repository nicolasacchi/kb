#!/bin/sh
# kb-term installer — fetch the `kb-term-<ver>-x86_64-unknown-linux-gnu` release
# archive and install the host-side kb-term host components: the runner
# (kb-termd), the operator-local client (kb-term), the compiled tap (kb-tap) and
# the pinned tmux 3.7c — the latter OFF the PATH (libexec), so a distro tmux
# upgrade can never mismatch clients and long-lived holder servers.
#
#   curl -fsSL https://raw.githubusercontent.com/nicolasacchi/kb/main/scripts/install-kb-term.sh | sh
#
# or from a checkout:  sh scripts/install-kb-term.sh
#
# Environment overrides:
#   PREFIX       install root (default ~/.local); binaries land in $PREFIX/bin
#                Known limitation: the shipped systemd units, the tmpfiles
#                file and the kb-termd config lookup assume the default
#                ~/.local layout; with a custom PREFIX the operator must
#                adjust the installed units/conf to match (see
#                docs/kb-term-install.md).
#   KB_BASE_URL  fetch the archive from this directory URL instead of GitHub
#                Releases (air-gapped mirror / CI smoke test). Requires
#                KB_VERSION (a bare mirror has no "latest" concept).
#   KB_INSECURE_SKIP_VERIFY=1
#                proceed WITHOUT checksum verification when the .sha256 sidecar
#                or a sha256 tool is missing, and when `gh attestation verify`
#                cannot confirm that this repository's release workflow built
#                the archive for the requested tag. Default: any of those is
#                a hard error (fail closed, like install.sh).
#   XDG_CONFIG_HOME  systemd user dir parent (default ~/.config)
#   KB_TERM_SKIP_SYSTEMD=1
#                CI / tests only: skip the `systemctl --user daemon-reload`
#                and the question what a logout does
#   KB_TERM_DISABLE_LEGACY_REAP=1
#                a drop-in under kb-term@.service.d/ whose ExecStopPost runs
#                `kb-term kill` deletes the exit record the failure handler
#                writes, so the install REFUSES while one exists. With this
#                set, each such file is moved aside to
#                <name>.disabled-by-install (never deleted) and the install
#                continues.
#
# SAFETY: every action runs inside main(), which is called ONLY on the final
# line of this file. A truncated download (curl|sh cut mid-stream) therefore
# defines functions but executes nothing — no half-run install.
#
# POSIX sh — no bashisms, no `local`.
set -eu

REPO="nicolasacchi/kb"
# The one workflow that builds and signs release archives.
SIGNER_WORKFLOW="${REPO}/.github/workflows/release.yml"
TERM_TARGET="x86_64-unknown-linux-gnu"

# ---- output -----------------------------------------------------------------
say()  { printf '%s\n' "$*"; }
step() { printf '\n==> %s\n' "$*"; }
info() { printf '    %s\n' "$*"; }
err()  { printf 'install-kb-term: error: %s\n' "$*" >&2; exit 1; }
warn() { printf 'install-kb-term: warning: %s\n' "$*" >&2; }

have() { command -v "$1" >/dev/null 2>&1; }

# ---- legacy reap drop-in guard ----------------------------------------------
# Files under kb-term@.service.d/ whose ExecStopPost= runs `kb-term kill`
# (the old reap-on-abnormal-exit drop-in). They delete the exit record the
# OnFailure handler writes, so the shipped lifecycle cannot work beside them.
# Prints one path per line. $1 = the systemd user dir.
legacy_reap_dropins() {
  d="$1/kb-term@.service.d"
  [ -d "$d" ] || return 0
  for f in "$d"/*; do
    [ -f "$f" ] || continue
    case "$f" in *.disabled-by-install) continue ;; esac
    if grep -Eq '^[[:space:]]*ExecStopPost=.*kb-term[^[:space:]]*[[:space:]]+kill' "$f" 2>/dev/null; then
      printf '%s\n' "$f"
    fi
  done
}

# Refuse (or, with KB_TERM_DISABLE_LEGACY_REAP=1, move aside) every legacy
# reap drop-in. Runs before anything is downloaded or written.
guard_legacy_reap() {
  found=$(legacy_reap_dropins "$1")
  [ -n "$found" ] || return 0
  if [ "${KB_TERM_DISABLE_LEGACY_REAP:-}" = "1" ]; then
    # No pipe: err must exit the installer, not a subshell.
    nl='
'
    old_ifs="$IFS"; IFS="$nl"
    for f in $found; do
      IFS="$old_ifs"
      mv -f "$f" "${f}.disabled-by-install" || err "could not move ${f} aside"
      info "moved ${f} -> ${f}.disabled-by-install"
      IFS="$nl"
    done
    IFS="$old_ifs"
    return 0
  fi
  printf '%s\n' "$found" | while IFS= read -r f; do
    warn "legacy reap drop-in: ${f}"
  done
  err "a kb-term@.service.d drop-in runs 'kb-term kill' in ExecStopPost= and would delete the exit record of every abnormal end (OOM kill, signal) — remove it, or re-run with KB_TERM_DISABLE_LEGACY_REAP=1 to move it aside to <name>.disabled-by-install"
}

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

# ---- platform ---------------------------------------------------------------
detect_target() {
  os=$(uname -s 2>/dev/null || echo unknown)
  arch=$(uname -m 2>/dev/null || echo unknown)

  [ "$os" = "Linux" ] || err "no kb-term release for OS '$os' — kb-term is published for x86_64 Linux only"
  case "$arch" in
    x86_64|amd64) : ;;
    *) err "no kb-term release for architecture '$arch' — kb-term is published for x86_64 Linux only" ;;
  esac
}

# ---- version resolution -----------------------------------------------------
# Strip a leading `v` only when it matches v[0-9]; `main-<sha12>` passes
# through unchanged. Sets VERSION; TAG is derived when talking to GitHub.
resolve_version() {
  if [ -n "${KB_VERSION:-}" ]; then
    case "${KB_VERSION}" in
      v[0-9]*) VERSION="${KB_VERSION#v}" ;;
      *)       VERSION="${KB_VERSION}" ;;
    esac
    return 0
  fi
  [ -z "${KB_BASE_URL:-}" ] || err "KB_BASE_URL requires KB_VERSION (e.g. KB_VERSION=main-<sha12>)"
  # Latest release tag via the GitHub API, parsed without jq. `sed` exits 0 on
  # empty input, so the pipeline never trips `set -e`; the emptiness check does.
  tag=$(fetch "https://api.github.com/repos/${REPO}/releases/latest" 2>/dev/null \
        | grep -m1 '"tag_name"' \
        | sed -e 's/.*"tag_name"[^"]*"//' -e 's/".*//') || tag=""
  [ -n "$tag" ] || err "could not resolve the latest release (is one published yet? try KB_VERSION=…)"
  case "$tag" in
    v[0-9]*) TAG="$tag"; VERSION="${tag#v}" ;;
    *)       TAG="v${tag}"; VERSION="${tag}" ;;
  esac
}

# ---- integrity (fail closed) ------------------------------------------------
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
  err "$1 — refusing to install an unverified archive (set KB_INSECURE_SKIP_VERIFY=1 to override at your own risk)"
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
  [ "$want" = "$got" ] || err "checksum mismatch (want ${want}, got ${got})"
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
             --source-ref "refs/tags/v${VERSION}" 2>&1); then
    info "provenance OK (built by ${SIGNER_WORKFLOW} for v${VERSION})"
  else
    info "$out"
    cannot_verify "gh attestation verify could not confirm the build provenance of $(basename "$1")"
  fi
}

# ---- atomic install ---------------------------------------------------------
# $1 src   $2 dest   $3 mode
# Replace each file by copy-to-temp-in-the-same-dir then `mv -f` (atomic
# rename; copying over a running ELF fails with "text file busy").
install_one() {
  src="$1"; dest="$2"; mode="$3"
  [ ! -d "$dest" ] || err "install destination ${dest} is a directory — refusing to install"
  dest_dir=$(dirname "$dest")
  mkdir -p "$dest_dir"
  tmpfile="${dest}.tmp.$$"
  rm -f "$tmpfile"
  cp "$src" "$tmpfile" || err "copy to ${dest} failed"
  chmod "$mode" "$tmpfile" || err "chmod ${dest} failed"
  mv -f "$tmpfile" "$dest" || err "move ${dest} failed"
}

# sed-substitute the installer tokens. The shipped templates carry `__USER__`
# in the tmpfiles file; `@PREFIX@`/`@USER@`/`@GROUP@` are supported too so a
# future template using those spellings renders without a code change.
sed_escape() {
  # Escape a replacement for sed s||| in the pattern of render.
  printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e 's/|/\\|/g' -e 's/&/\\&/g'
}

render() {
  # $1 src   $2 dest
  src="$1"; dest="$2"
  [ ! -d "$dest" ] || err "install destination ${dest} is a directory — refusing to install"
  prefix_abs=$(CDPATH= cd "${PREFIX}" 2>/dev/null && pwd) \
    || err "PREFIX ${PREFIX} is not a directory"
  p_esc=$(sed_escape "$prefix_abs")
  u_esc=$(sed_escape "$(id -un)")
  g_esc=$(sed_escape "$(id -gn)")
  tmpfile="${dest}.tmp.$$"
  dest_dir=$(dirname "$dest")
  mkdir -p "$dest_dir"
  sed -e "s|@PREFIX@|${p_esc}|g" \
      -e "s|@USER@|${u_esc}|g" \
      -e "s|@GROUP@|${g_esc}|g" \
      -e "s|__USER__|${u_esc}|g" \
      "$src" > "$tmpfile" || err "render ${dest} failed"
  chmod 0644 "$tmpfile"
  # Fail BEFORE the rendered file reaches its destination: a surviving
  # token aborts the install without leaving a half-rendered file behind.
  # Scoped to this one rendered file, so an unrelated pre-existing file in
  # a shared directory can never abort an install.
  check_no_tokens "$tmpfile"
  mv -f "$tmpfile" "$dest" || err "move ${dest} failed"
}

# Fail if any installer token survives rendering in an installed file.
check_no_tokens() {
  if grep -rE '@[A-Z][A-Z0-9_]*@|__[A-Z][A-Z0-9_]*__' "$1" >/dev/null 2>&1; then
    err "installer token survived rendering in $1 — refusing to install"
  fi
}

# ---- main -------------------------------------------------------------------
# One systemd `Environment=` line for NAME=VALUE. The whole assignment is
# double-quoted (so a space survives), and inside the quotes a backslash and a
# double quote are backslash-escaped and `%` is doubled (`%%`), because
# systemd expands `%x` specifiers in unit files. The heredoc that carries the
# result is quoted ('EOF'), so the shell never touches these characters.
systemd_env_line() {
  esc="$(printf '%s' "$2" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e 's/%/%%/g')"
  printf 'Environment="%s=%s"' "$1" "$esc"
}

# Whether logind keeps this user's systemd, and the terminals in it, after the
# last logout. "No" also when it cannot be asked: the step is then shown.
keeps_running_after_logout() {
  [ "${KB_TERM_SKIP_SYSTEMD:-}" = "1" ] && return 1
  have loginctl || return 1
  [ "$(loginctl show-user "$(id -u)" -p Linger --value 2>/dev/null)" = "yes" ]
}

# Print (never write) the kb-termd.service drop-in step, pre-filled from the
# current shell: KB_SESSIONS_DIR, and a PATH that always holds the dir `kb`
# resolves from plus the dir of every harness found, in the shell's own
# precedence (panes inherit the runner's PATH, so a missing dir means exit 127
# or a silent hook no-op, and a wrongly ordered one launches a stale copy).
print_env_dropin() {
  dirs=""
  for bin in kb claude codex opencode grok omp; do
    p="$(command -v "$bin" 2>/dev/null || true)"
    case "$p" in /*) ;; *) continue ;; esac
    d="$(dirname "$p")"
    case "$d" in /usr/bin|/usr/local/bin) continue ;; esac
    # A PATH entry cannot carry a colon or a newline; skip rather than
    # print a drop-in that silently splits the directory, and SAY so: a
    # harness or `kb` in that dir will not be found by the panes.
    case "$d" in *:*|*"
"*)
      warn "not adding the directory of ${bin} to the printed PATH (a PATH entry cannot contain ':' or a newline): $d"
      continue
      ;;
    esac
    case ":${dirs}:" in *":${d}:"*) continue ;; esac
    dirs="${dirs:+${dirs}:}${d}"
  done
  # Emit the needed dirs in the order the installer's own $PATH lists them
  # (the operator's shell precedence), not in the order of the binary list:
  # an earlier dir shadows a later one, so every binary must resolve under the
  # printed PATH to the file `command -v` resolved here. A needed dir that is
  # not a $PATH entry (only after normalisation: `dirname` strips trailing and
  # doubled slashes, a $PATH entry may carry them, so each entry is normalised
  # the same way before the membership test) is appended last.
  ordered=""
  old_ifs="$IFS"
  IFS=":"
  set -f
  for d in $PATH; do
    case "$d" in /*) ;; *) continue ;; esac
    while :; do
      case "$d" in
        *//*) d="${d%%//*}/${d#*//}" ;;
        ?*/) d="${d%/}" ;;
        *) break ;;
      esac
    done
    case ":${dirs}:" in *":${d}:"*) ;; *) continue ;; esac
    case ":${ordered}:" in *":${d}:"*) continue ;; esac
    ordered="${ordered:+${ordered}:}${d}"
  done
  set +f
  IFS="$old_ifs"
  rest="$dirs"
  while [ -n "$rest" ]; do
    d="${rest%%:*}"
    case "$rest" in *:*) rest="${rest#*:}" ;; *) rest="" ;; esac
    case ":${ordered}:" in *":${d}:"*) continue ;; esac
    ordered="${ordered:+${ordered}:}${d}"
  done
  env_path="${ordered:+${ordered}:}/usr/local/bin:/usr/bin"
  sessions_dir="${KB_SESSIONS_DIR:-/path/to/the/sessions/corpus}"
  say "       mkdir -p ~/.config/systemd/user/kb-termd.service.d"
  say "       cat > ~/.config/systemd/user/kb-termd.service.d/env.conf <<'EOF'"
  say "       [Service]"
  say "       $(systemd_env_line PATH "$env_path")"
  say "       $(systemd_env_line KB_SESSIONS_DIR "$sessions_dir")"
  say "EOF"
  say "       systemctl --user daemon-reload && systemctl --user restart kb-termd.service"
  if [ -z "${KB_SESSIONS_DIR:-}" ]; then
    say "     (KB_SESSIONS_DIR is not set in this shell: replace the placeholder with the [kb.sessions] source path)"
  fi
}

main() {
  say "kb-term installer"

  detect_target
  resolve_version

  # Export PREFIX so render() (which reads the global) always sees the
  # resolved install root; both default to ${HOME}/.local.
  PREFIX="${PREFIX:-${HOME}/.local}"
  prefix="$PREFIX"
  bindir="${prefix}/bin"
  xdg_config="${XDG_CONFIG_HOME:-${HOME}/.config}"
  unit_dir="${xdg_config}/systemd/user"

  guard_legacy_reap "$unit_dir"

  if [ -n "${KB_BASE_URL:-}" ]; then
    # KB_BASE_URL (a mirror / CI smoke server) overrides the GitHub Releases dir.
    base="${KB_BASE_URL%/}"
  else
    # GitHub release URL: the asset ships on the kb tag (tag `v${VERSION}`).
    base="https://github.com/${REPO}/releases/download/v${VERSION}"
  fi
  archive="kb-term-${VERSION}-${TERM_TARGET}.tar.gz"
  url="${base}/${archive}"

  info "repo    : ${REPO}"
  info "version : ${VERSION}"
  info "target  : ${TERM_TARGET}"
  info "into    : ${prefix}"

  tmp=$(mktemp -d 2>/dev/null || mktemp -d -t kb-term-install) \
    || err "could not create a temp dir"
  # Staged extraction + pre-install validation happens entirely in $tmp, so a
  # rejected archive installs nothing.
  trap 'rm -rf "$tmp"' EXIT INT TERM

  step "downloading ${archive}"
  if ! download "$url" "$tmp/$archive" 2>/dev/null; then
    if [ -n "${KB_BASE_URL:-}" ]; then
      err "download failed — the archive ${archive} is not under ${base}/"
    else
      err "no kb-term archive in release v${VERSION}; pin KB_VERSION to a tag built after kb-term shipped, or install a main build (docs/kb-term-install.md)"
    fi
  fi

  verify_checksum "$tmp/$archive" "${url}.sha256"
  verify_attestation "$tmp/$archive"

  step "extracting and validating"
  tar -xzf "$tmp/$archive" -C "$tmp" || err "extract failed"
  root="${tmp}/kb-term-${VERSION}-${TERM_TARGET}"
  [ -d "$root" ] || err "archive did not contain the expected top-level directory"

  # Require every manifest path before touching the destination: a missing
  # member aborts with nothing installed.
  for member in \
      bin/kb-termd bin/kb-term bin/kb-tap \
      libexec/kb-term/tmux libexec/kb-term/tmux.sha256 \
      share/kb-term/VERSIONS INSTALL \
      share/kb-term/kb-term.conf share/kb-term/omp/overlay.yml \
      share/kb-term/systemd/kb-termd.service \
      share/kb-term/systemd/kb-tap@.service \
      share/kb-term/systemd/kb-term@.service \
      share/kb-term/systemd/kb-term-ended@.service \
      share/kb-term/tmpfiles.d/kb-term.conf; do
    [ -f "${root}/${member}" ] || err "archive is missing required member ${member} — refusing to install"
  done

  # Validate the pinned tmux before touching the destination.
  staged_tmux="${root}/libexec/kb-term/tmux"
  staged_version="$("$staged_tmux" -V 2>/dev/null || echo "")"
  if [ -z "$staged_version" ]; then
    say ""
    say "The bundled tmux binary will not run on this system. Likely causes:"
    say "  - missing shared libraries (libevent, libncurses, libutf8proc)"
    say "  - the system glibc is below 2.39 (the prebuilt bundle requires"
    say "    glibc >= 2.39 — Debian 13+, Ubuntu 24.04+, Fedora 40+)"
    err "the bundled tmux does not run — refusing to install"
  fi
  [ "$staged_version" = "tmux 3.7c" ] \
    || err "bundled tmux reports '${staged_version}', expected 'tmux 3.7c' — refusing to install"
  info "bundled tmux is tmux 3.7c"

  # The in-archive sidecar binds the bundled tmux binary (always verified).
  sidecar_want=$(awk '{print $1}' "${root}/libexec/kb-term/tmux.sha256")
  sidecar_got=$(sha256_of "$staged_tmux")
  [ -n "$sidecar_got" ] || err "no sha256 tool found (need sha256sum or shasum)"
  [ "$sidecar_want" = "$sidecar_got" ] \
    || err "bundled tmux does not match its sidecar (want ${sidecar_want}, got ${sidecar_got})"
  info "bundled tmux matches its sidecar"

  step "installing into ${prefix}"
  mkdir -p "${prefix}"

  # Render the tmpfiles file and the units into the extraction staging dir
  # first (render() fails on a surviving token before the file moves), then
  # install the staged files. A token failure therefore aborts before any
  # file is written to the destination instead of leaving a partial install.
  # The `%h` systemd specifiers stay literal (they resolve to $HOME when
  # the unit runs, not at install time).
  rendered="${tmp}/rendered"
  mkdir -p "${rendered}/tmpfiles.d" "${rendered}/systemd"
  render "${root}/share/kb-term/tmpfiles.d/kb-term.conf" \
         "${rendered}/tmpfiles.d/kb-term.conf"
  for u in kb-termd.service kb-tap@.service kb-term@.service kb-term-ended@.service; do
    render "${root}/share/kb-term/systemd/${u}" \
           "${rendered}/systemd/${u}"
  done

  for b in kb-termd kb-term kb-tap; do
    install_one "${root}/bin/${b}" "${bindir}/${b}" 0755
    info "${bindir}/${b}"
  done

  # The pinned tmux goes OFF the PATH, next to no other binary.
  install_one "${staged_tmux}" "${prefix}/libexec/kb-term/tmux" 0755
  install_one "${root}/libexec/kb-term/tmux.sha256" \
              "${prefix}/libexec/kb-term/tmux.sha256" 0644
  info "${prefix}/libexec/kb-term/tmux (tmux 3.7c — intentionally NOT put on PATH)"

  # Share tree: overlay, tmux conf, VERSIONS, INSTALL and the rendered
  # tmpfiles template + units (rendered in staging, so no token survives in
  # any installed copy).
  install_one "${root}/share/kb-term/kb-term.conf" \
              "${prefix}/share/kb-term/kb-term.conf" 0644
  install_one "${root}/share/kb-term/omp/overlay.yml" \
              "${prefix}/share/kb-term/omp/overlay.yml" 0644
  install_one "${root}/share/kb-term/VERSIONS" \
              "${prefix}/share/kb-term/VERSIONS" 0644
  install_one "${root}/INSTALL" \
              "${prefix}/share/kb-term/INSTALL" 0644
  install_one "${rendered}/tmpfiles.d/kb-term.conf" \
              "${prefix}/share/kb-term/tmpfiles.d/kb-term.conf" 0644

  # Units go to both the share tree and the live systemd user dir.
  for u in kb-termd.service kb-tap@.service kb-term@.service kb-term-ended@.service; do
    install_one "${rendered}/systemd/${u}" \
                "${prefix}/share/kb-term/systemd/${u}" 0644
    install_one "${rendered}/systemd/${u}" "${unit_dir}/${u}" 0644
    info "${unit_dir}/${u}"
  done
  info "${prefix}/share/kb-term (units, tmpfiles.d, omp overlay, kb-term.conf)"

  step "reloading systemd"
  if [ "${KB_TERM_SKIP_SYSTEMD:-}" = "1" ]; then
    info "KB_TERM_SKIP_SYSTEMD=1 — skipping systemctl --user daemon-reload"
  elif have systemctl; then
    if systemctl --user daemon-reload >/dev/null 2>&1; then
      info "systemctl --user daemon-reload ok"
    else
      info "systemctl --user daemon-reload failed — run it manually to pick up the units"
    fi
  else
    info "systemctl not found — units are in place for the next daemon-reload"
  fi

  say ""
  say "do not restart kb-term@* units to pick up an upgrade; that ends live sessions. Restart kb-termd only and let new sessions use the new tmux."
  say ""
  say "Done. The operator (you) runs these host steps, in order:"
  say "  1. sudo install -m 0644 ${prefix}/share/kb-term/tmpfiles.d/kb-term.conf /etc/tmpfiles.d/kb-term.conf && sudo systemd-tmpfiles --create /etc/tmpfiles.d/kb-term.conf"
  say "  2. systemctl --user enable --now kb-termd.service"
  say "  3. give the runner its environment (panes inherit kb-termd's, which under systemd has a minimal PATH and no KB_SESSIONS_DIR;"
  say "     without it harnesses in per-user dirs exit 127 and the capture/beat hooks do nothing). Review, then run:"
  print_env_dropin
  if keeps_running_after_logout; then
    say "  4. nothing to do: terminals keep running when you log out (to change it: loginctl disable-linger)"
  else
    say "  4. terminals end when you log out, unless you run: loginctl enable-linger"
  fi
  say "  5. kb-term doctor"
  say "  6. add a runner dir bind mount to the kb container:"
  say "       - /run/kb-term/runner:/run/kb-term/runner"
  say "     then set [terminal] enabled = true in the host copy of kb.toml"
  say ""

  # PATH hint if the bin dir isn't reachable.
  case ":${PATH}:" in
    *":${bindir}:"*) : ;;
    *)
      say "note: ${bindir} is not on your PATH. Add it, e.g.:"
      say "  export PATH=\"${bindir}:\$PATH\""
      say ""
      ;;
  esac

  say "Docs: https://github.com/${REPO}/blob/main/docs/kb-term-install.md"
}

main "$@"
