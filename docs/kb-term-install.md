# kb-term install (host side)

kb-term has four host pieces that `kb` itself cannot ship inside the kb
container: the runner `kb-termd`, the operator-local client `kb-term`
(`attach|new|ls|kill|doctor`), the compiled tap `kb-tap`, and a pinned private
tmux 3.7c. The kb container image carries no tmux and no host `HOME`, so
this install puts the pieces on the host under `~/.local` and adds one
bind mount so the container can reach the runner socket.

## Requirements

- Linux x86_64. kb-term is published for x86_64 Linux only; there is no
  aarch64 archive.
- glibc >= 2.39 (Debian 13+, Ubuntu 24.04+, Fedora 40+). The prebuilt
  binaries (and the bundled tmux) need it; on an older glibc the installer
  says so instead of placing a binary that cannot run.
- A systemd user manager (`systemctl --user`). The units and tmpfiles file
  below are rendered for it. If the bundled tmux is dynamically linked it
  also needs the usual `libevent`, `libncurses` and `libutf8proc` runtime
  libraries — the archive's `INSTALL` note lists them (`ldd` output) and
  `docs/packaging.md` describes the same floor. On Arch, any of these
  under a different shared-object soname shows up as "the bundled tmux does
  not run" and the installer names the likely causes.

## Install from a published release

```bash
curl -fsSL https://raw.githubusercontent.com/nicolasacchi/kb/main/scripts/install-kb-term.sh | sh
```

The installer downloads `kb-term-<ver>-x86_64-unknown-linux-gnu.tar.gz` from
the latest kb tag, then fails closed: it verifies the `.sha256` checksum
sidecar and, when `gh` is present and signed in, the SLSA build provenance
(`gh attestation verify`): the archive must have been built by this
repository's release workflow, for the tag being installed. A missing sidecar,
a missing sha256 tool, a failed provenance check, or a `gh` too old to check
the workflow and the tag aborts before anything is installed;
`KB_INSECURE_SKIP_VERIFY=1` is the explicit override.

Pin a version instead (v0.52 is the first with a kb-term archive):

```bash
KB_VERSION=0.58 sh install-kb-term.sh
```

`install-kb-term.sh` only ships on tags built after kb-term shipped; for a
tag without the archive the installer says so and points at the main-build
path below. `PREFIX` (default `~/.local`) overrides the install root.
Known limitation: the shipped systemd units, the tmpfiles file and the
`kb-termd` config lookup assume the default `~/.local` layout, so with a
custom `PREFIX` the operator must adjust the installed units (and the
conf the runner reads) to match — the binaries alone landing in a custom
`PREFIX` is not a working install.

## Install from a main-build artifact

A push to `main` builds the same archive via the `term-int` job in
`.github/workflows/ci.yml` (packaging steps at the end of that job) and
uploads it as an artifact. Main artifacts are
**not** attested (only tag pushes are), so they carry a checksum but no
provenance. The documented path uses `KB_INSECURE_SKIP_VERIFY=1` — keep
that variable to the CI path; without it, a present signed-in `gh` that
cannot verify provenance fails closed, while absent or unsigned `gh` is
checksum-only (the same as `install.sh`).
```bash
gh run download <run-id> -n kb-term-main-<sha12> -D /tmp/kb-term-main
KB_BASE_URL=file:///tmp/kb-term-main KB_VERSION=main-<sha12> \
  KB_INSECURE_SKIP_VERIFY=1 sh scripts/install-kb-term.sh
```

## Why tmux is off PATH

A long-lived tmux server must never be paired with a client from an upgraded
package, so the archive carries a pinned tmux 3.7c and the installer puts it
at `~/.local/libexec/kb-term/tmux` — never in `~/.local/bin`, never
symlinked onto the PATH. The holder units and `kb-termd` reference that
exact path, so a distro tmux upgrade cannot kill or mismatch any session.

## The three operator steps, in order

1. tmpfiles (one-time `sudo`), so `/run/kb-term` exists before anything
   else needs it and keeps a stable inode for the bind mount:

   ```bash
   sudo install -m 0644 ~/.local/share/kb-term/tmpfiles.d/kb-term.conf /etc/tmpfiles.d/kb-term.conf
   sudo systemd-tmpfiles --create /etc/tmpfiles.d/kb-term.conf
   ```

2. The runner user unit:

   ```bash
   systemctl --user enable --now kb-termd.service
   ```

   The unit carries an `[Install]` section, so `enable` makes it start on
   boot; `kb-term doctor` WARNs (`termd_enabled`) when it is not enabled.

   **Give the runner its environment.** Every pane gets an allowlisted copy
   of the environment of `kb-termd`, and under systemd that is the user
   manager's: a minimal `PATH` (usually `/usr/local/bin:/usr/bin`) and no
   `KB_SESSIONS_DIR`. Without this step a harness installed in a per-user
   directory (for example under `~/.bun/bin`) exits 127 in the pane, and
   the capture and beat hooks exit immediately because `KB_SESSIONS_DIR`
   is unset, so SPA-launched sessions get no beats, no terminal-to-session
   binding and no capture. The installer prints this block pre-filled from
   your current shell; it never writes it for you:

   ```bash
   mkdir -p ~/.config/systemd/user/kb-termd.service.d
   cat > ~/.config/systemd/user/kb-termd.service.d/env.conf <<'EOF'
   [Service]
   Environment="PATH=/path/to/kb/bin:/path/to/harness/bin:/usr/local/bin:/usr/bin"
   Environment="KB_SESSIONS_DIR=/path/to/the/sessions/corpus"
   EOF
   systemctl --user daemon-reload
   systemctl --user restart kb-termd.service
   ```

   The `PATH` always includes the directory `kb` resolves from and the
   directory of every harness found, in the order your shell's own `PATH`
   lists them, then `/usr/local/bin:/usr/bin`. That order matters: an earlier
   directory shadows a later one, so a stale copy of a harness in an earlier
   directory is what every pane launches. After moving or reinstalling a
   harness, re-run the installer (it only prints the step) or reorder the
   `PATH` by hand so it matches your shell. Each
   assignment is one double-quoted word, as systemd requires for a value with
   a space; inside the quotes a backslash and a double quote are
   backslash-escaped and `%` is written `%%` (systemd expands `%x` in unit
   files). The installer does this for you; if you edit the file by hand,
   keep the quotes.

   `kb-term doctor` reads the running runner's environment (the process the
   unit's `MainPID` names) and FAILs `runner_env_sessions_dir` when
   `KB_SESSIONS_DIR` is missing there, and WARNs `runner_env_kb` or
   `runner_env_harness_*` when `kb` or a harness your shell finds is not on
   the runner's `PATH`. It also WARNs `runner_env_harness_*` when the
   runner's `PATH` and your shell resolve a harness to two different files
   (a symlink to the same file is fine), and the `harness_*` version probe
   runs the binary the runner resolves when its environment is readable,
   saying which one in the check detail.

   The package now ships a seventh template, `kb-term-ended@.service` (the
   per-instance failure handler that leaves an exit record behind when a
   holder is killed or fails), and `kb-term@.service` gains `OnFailure=` and
   `MemoryAccounting=yes`. The installer copies and renders all four units
   and reloads the manager; **already-running holders keep their old unit
   until they end**, so a terminal started before the upgrade simply leaves no
   exit record when it dies, and its row reads "ended, reason unknown". The
   `kb-term doctor` rows `memory_psi`, `holder_cgroup`, `exit_records` and
   `oomd_prekill_hook` report what the host offers; none of them can fail a run.
   The unit also ships the per-terminal memory budget (`MemoryHigh=16%`,
   `MemoryMax=24%`, `OOMPolicy=continue`; the swap cap is a commented line), and
   the installer refuses to finish while a `kb-term@.service.d` drop-in runs
   `kb-term kill` in `ExecStopPost=` (it deletes the exit record); set
   `KB_TERM_DISABLE_LEGACY_REAP=1` to move such a file aside to
   `<name>.disabled-by-install`.

   Anything that did not change the machine (a tmpfiles re-run, a schema
   note) needs no restart. Do **not** restart `kb-term@*` holder units to
   pick up an upgrade — that ends every live session. Restart `kb-termd`
   only and let new sessions pick up the new tmux.

   The kb daemon and the runner can be upgraded in either order. A daemon
   that names a phone's profile to an older runner is refused and asks again
   without it, so a phone that loads all the history gets the long one until
   `kb-termd` is restarted. Terminals that are already running give the
   shorter one as soon as both are new. The idle close of hidden clients
   needs only the `kb-termd` restart.

3. Point the kb container at the runner socket (only `/run/kb-term/runner`
   is bind-mounted — never the per-session holder sockets), then enable
   the surface in the host copy of `kb.toml`:

   ```yaml
   # compose (kb service volumes the runner dir only; <user> is the runtime account)
   - /run/kb-term/runner:/run/kb-term/runner
   ```

   ```toml
   [terminal]
   enabled = true
   ```

   The source directory must exist **before** `docker compose up` or Docker
   creates it as root. Order is tmpfiles → `kb-termd` → the kb container.

   It also helps to keep the user manager alive across logout:

   ```bash
   loginctl enable-linger "$(id -un)"
   ```

To end a session from the host, use `kb-term kill <id>`; it goes through the
runner, so the holder, tap and session files are cleaned up. If you stopped
the `kb-term@<id>` and `kb-tap@<id>` units by hand and `kb-term ls` shows the
id as `stale`, `kb-term kill <id>` removes that session's leftover socket and
directory.

Verify with `kb-term doctor`, which checks the host: tmux version and sha,
the tap binary, the omp overlay, and the `/run/kb-term` layout.

## Host steps for the web terminal 2 features

The Terminals hub, rail, phone input and command catalogue need nothing beyond
the three steps above. Three optional features need an operator action on the
kb side or on the machine that runs the harness. Every one is opt-in and none
changes a default.

1. **Files corpus (upload, download, Keep in kb).** Add a corpus whose source
   directory is a read-write mount, then name it:

   ```toml
   [kb.files]
   path = "/srv/files"        # a writable directory the daemon user owns

   [terminal]
   enabled = true

   [terminal.files]
   kb = "files"
   ```

   With the compose layout, add a read-write volume for that directory. Without
   `[terminal.files]` an upload still reaches the terminal's own working area
   and Keep in kb answers `409 terminal-files-not-configured`. See
   [configuration.md](configuration.md#terminalfiles).
2. **Live capture and the blocked-question capture.** The plugin never captures
   mid-session unless asked. On the harness machine set `KB_CAPTURE_LIVE=1`
   (and, if the default is too slow or too eager, `KB_CAPTURE_MIN_INTERVAL_SECS`)
   in the harness's environment. A blocked session then triggers one debounced
   capture so the pending question appears in the Conversation tab and the
   needs-you banner. Each capture costs a re-embed and reindex of that session;
   on a slow disk keep the interval long. Variables are listed in
   [configuration.md](configuration.md#plugin-environment-for-the-terminal-not-kbtoml-keys).
3. **Status chips (model, context %, cost, mode, branch).** For Claude Code,
   wrap the user settings' `statusLine.command` with the plugin's tee, using the
   plugin directory's absolute path:

   ```json
   { "statusLine": { "type": "command",
     "command": "<plugin-dir>/hooks/kb-status-tee.sh -- <your current statusLine command>" } }
   ```

   Your status line keeps its output and exit code; the beat is sent by a
   detached job, only on change, at most every `KB_STATUS_MIN_INTERVAL_SECS`.
   For omp, fast-forward the plugin checkout and restart omp sessions: the
   installed extension already sends the same beat. `KB_BEAT_STATUS=0` turns
   status beats off. The daemon must be a build that includes the status beat
   (redeploy kb); an older daemon leaves the chips empty. `kb doctor --hooks`
   reports the host half in four rows (`status-tee-claude`, `status-ext-omp`,
   `status-samples-claude`, `status-samples-omp`); see [cli.md](cli.md). A
   harness you never wired reads as SKIP, not WARN.

## Rollback

Re-run the installer with the previous archive (pin `KB_VERSION`, or the
`file://` main artifact) and restart `kb-termd` only; no session or data
state lives under `~/.local/share/kb-term`, so nothing else needs cleaning.

## Compose snippet and service notes

kb keeps running under Docker (the one-machine default); kb as its own
systemd service is a later option and changes nothing about the host steps
above. The compose line is generic — `- /run/kb-term/runner:/run/kb-term/runner` —
exposing the runner directory (and only that) to the container; the
per-session holder sockets under `/run/kb-term/s` never reach it.
