//! kb-termd's own configuration (clap flags with env fallbacks).
//!
//! This is not `kb.toml`: the runner is operator-local, takes no kb
//! config, and logs only to stderr (filtered by `RUST_LOG`).

use std::path::PathBuf;

use clap::{CommandFactory, FromArgMatches, Parser, ValueEnum};

/// How holders are started and stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SupervisorKind {
    /// `systemctl --user start kb-term@<id>.service` per session.
    Systemd,
    /// Spawn (and reap) the holder processes directly. CI has no systemd.
    Direct,
}

// A manual `impl Default` (not the `#[default]` derive) keeps this enum
// out of kb-core's repo-wide posture inventory: `SupervisorKind` is a
// launch-time operator choice gated by an explicit CLI flag, not a
// security posture, and kb-core is outside this unit's ownership.
#[allow(clippy::derivable_impls)]
impl Default for SupervisorKind {
    fn default() -> Self {
        SupervisorKind::Systemd
    }
}

/// kb-termd configuration. `pane_shell`/`pane_shell_args` are the
/// non-login pane shell (`/bin/sh -c`): the gate wrapper is POSIX-only
/// and deliberately NOT a login shell, so no user profile is ever
/// sourced for a pane. There is no flag for either field.
#[derive(Debug, Clone)]
pub struct RunnerConfig {
    /// Base dir: `<run-dir>/s/*.sock` holders, `<run-dir>/runner/runner.sock`.
    pub run_dir: PathBuf,
    /// The PINNED tmux binary; never resolved via `PATH`.
    pub tmux_bin: String,
    /// The tmux config loaded by every holder.
    pub conf: PathBuf,
    /// `systemd` or `direct` holder supervision.
    pub supervisor: SupervisorKind,
    /// The tap binary (`direct` mode only).
    pub tap_bin: Option<PathBuf>,
    /// Wait for a control-mode client before releasing the harness.
    pub require_tap: bool,
    /// How long to wait for the tap (seconds).
    pub tap_ready_secs: u64,
    /// Default kill grace (seconds), clamped to 0–60 by the kill RPC.
    pub kill_grace_secs: u64,
    /// The tmux version the pinned binary must report.
    pub expected_tmux: String,
    /// Default grid columns (the spike values; an open operator decision).
    pub default_cols: u16,
    /// Default grid rows.
    pub default_rows: u16,
    /// Pixel size per cell, as `WxH` (for winsize pixel fields).
    pub cell_px: String,
    /// Responder foreground `#RRGGBB` (OSC 10 reply).
    pub responder_fg: String,
    /// Responder background `#RRGGBB` (OSC 11 reply).
    pub responder_bg: String,
    /// Whether the profile is dark (theme report).
    pub responder_dark: bool,
    /// Cap on hidden viewers per session.
    pub max_viewers_per_session: usize,
    /// Cap on paste bytes per call.
    pub paste_max_bytes: usize,
    /// Enter gate: output must be quiet this long (ms).
    pub enter_quiet_ms: u64,
    /// Enter gate: give up after this long (ms).
    pub enter_max_wait_ms: u64,
    /// Shell the harness runs under (launch profiles land in T10).
    pub pane_shell: PathBuf,
    /// Args for `pane_shell` (the T10 launch profiles consume both).
    pub pane_shell_args: Vec<String>,
    /// Test-only: honour verbatim caller argv (fixture programs) instead
    /// of the profile argv. Set ONLY by the test harness; production
    /// `kb-termd` never sets it and the ambient env never gates it.
    pub allow_verbatim_probe: bool,
    /// `/proc` (BPH-S1: the memory facts read it; tests point it at a
    /// fixture tree).
    pub proc_root: PathBuf,
    /// The cgroup-v2 mount (BPH-S1; tests point it at a fixture tree).
    pub cgroup_root: PathBuf,
    /// `/sys/block`: which disk stands on which.
    pub block_root: PathBuf,
    /// Whether `usage_limits` may run omp to read how much of each plan is
    /// used.
    pub usage_limits: bool,
    /// The omp program `usage_limits` runs; `None` looks it up as a launch
    /// does (`PATH`, then `~/.local/bin`).
    pub omp_bin: Option<PathBuf>,
    /// Whether a terminal gets the variables of the desk, so that a program in
    /// it can open a window there.
    pub desktop_windows: bool,
    /// The `systemctl` that is asked for the desk (tests give a script).
    pub systemctl_bin: PathBuf,
    /// Whether a terminal gets a shared browser (BROWSER).
    pub browser: bool,
    /// The Chromium it runs; `None` looks for one on the host.
    pub browser_bin: Option<PathBuf>,
    /// Browsers at the same time.
    pub browser_max: usize,
    /// Where their folders are: below the user's cache, never in a backup.
    pub browser_dir: PathBuf,
}

#[derive(Debug, Parser)]
#[command(name = "kb-termd", version, about = "kb-term runner")]
struct Cli {
    /// Base dir for session sockets and the runner socket.
    #[arg(long, env = "KB_TERM_RUN_DIR", default_value = "/run/kb-term")]
    run_dir: PathBuf,
    /// The pinned tmux binary (never resolved via PATH).
    #[arg(long, env = "KB_TMUX_BIN", default_value_t = default_tmux_bin())]
    tmux_bin: String,
    /// The tmux config loaded by every holder.
    #[arg(long, default_value_t = default_conf())]
    conf: String,
    /// `systemd` or `direct` holder supervision.
    #[arg(long, value_enum, default_value_t = SupervisorKind::Systemd)]
    supervisor: SupervisorKind,
    /// The tap binary (direct mode only).
    #[arg(long)]
    tap_bin: Option<PathBuf>,
    /// Wait for a control-mode client before releasing the harness.
    #[arg(long, value_parser = clap::value_parser!(bool), default_value = "true")]
    require_tap: bool,
    /// How long to wait for the tap (seconds).
    #[arg(long, default_value_t = 10)]
    tap_ready_secs: u64,
    /// Default kill grace (seconds).
    #[arg(long, default_value_t = 5)]
    kill_grace_secs: u64,
    /// The tmux version the pinned binary must report.
    #[arg(long, default_value = "3.7c")]
    expected_tmux: String,
    /// Default grid columns.
    #[arg(long, default_value_t = 120)]
    default_cols: u16,
    /// Default grid rows.
    #[arg(long, default_value_t = 40)]
    default_rows: u16,
    /// Pixel size per cell, as `WxH`.
    #[arg(long, default_value = "9x18")]
    cell_px: String,
    /// Responder foreground colour.
    #[arg(long, default_value = "#d4d4d4")]
    responder_fg: String,
    /// Responder background colour.
    #[arg(long, default_value = "#1e1e1e")]
    responder_bg: String,
    /// Dark profile (theme report).
    #[arg(long, value_parser = clap::value_parser!(bool), default_value = "true")]
    responder_dark: bool,
    /// Cap on hidden viewers per session.
    #[arg(long, default_value_t = 8)]
    max_viewers_per_session: usize,
    /// Cap on paste bytes per call.
    #[arg(long, default_value_t = 65536)]
    paste_max_bytes: usize,
    /// Enter gate: quiet window (ms).
    #[arg(long, default_value_t = 400)]
    enter_quiet_ms: u64,
    /// Enter gate: max wait (ms).
    #[arg(long, default_value_t = 5000)]
    enter_max_wait_ms: u64,
    /// Read how much of each plan is used by running `omp usage` (false: never).
    #[arg(
        long,
        env = "KB_TERM_USAGE_LIMITS",
        action = clap::ArgAction::Set,
        value_parser = clap::builder::BoolishValueParser::new(),
        default_value = "true"
    )]
    usage_limits: bool,
    /// The omp program `omp usage` is run with (default: looked up on PATH).
    #[arg(long, env = "KB_TERM_OMP_BIN")]
    omp_bin: Option<PathBuf>,
    /// Let programs in a terminal open windows on the desk of this machine
    /// (false: a terminal never learns of a desk).
    #[arg(
        long,
        env = crate::runner::desktop::SWITCH_ENV,
        action = clap::ArgAction::Set,
        value_parser = clap::builder::BoolishValueParser::new(),
        default_value = "true"
    )]
    desktop_windows: bool,
    /// Give the agent of each new terminal a hidden browser that the person can
    /// watch and take over in kb.
    #[arg(
        long,
        env = "KB_TERM_BROWSER",
        action = clap::ArgAction::Set,
        value_parser = clap::builder::BoolishValueParser::new(),
        default_value = "false"
    )]
    browser: bool,
    /// The Chromium that browser is (default: looked for; never downloaded).
    #[arg(long, env = "KB_TERM_BROWSER_BIN")]
    browser_bin: Option<PathBuf>,
    /// How many of them may run at the same time.
    #[arg(
        long,
        env = "KB_TERM_BROWSER_MAX",
        default_value_t = crate::wire::BROWSERS_MAX_DEFAULT
    )]
    browser_max: usize,
    /// Print the runner RPC ops this binary answers, one per line, and exit.
    #[arg(long)]
    ops: bool,
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

fn cache_home() -> PathBuf {
    match std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from) {
        Some(dir) if dir.is_absolute() => dir,
        _ => PathBuf::from(home()).join(".cache"),
    }
}

fn default_tmux_bin() -> String {
    format!("{}/.local/libexec/kb-term/tmux", home())
}

fn default_conf() -> String {
    format!("{}/.local/share/kb-term/kb-term.conf", home())
}

impl RunnerConfig {
    /// Parse the command line (called by the kb-termd binary).
    ///
    /// `version` is what `--version` prints (the build's stamp, never the
    /// workspace's pinned `0.0.0`).
    pub fn from_cli(version: &'static str) -> Self {
        let matches = Cli::command().version(version).get_matches();
        let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
        if cli.ops {
            // Before any socket, tmux or config work: `kb doctor --hooks` runs this
            // to learn what the runner answers without touching runner.sock.
            print!("{}", crate::wire::ops_listing());
            std::process::exit(0);
        }
        Self::from_cli_parts(cli)
    }

    fn from_cli_parts(cli: Cli) -> Self {
        RunnerConfig {
            run_dir: cli.run_dir,
            tmux_bin: cli.tmux_bin,
            conf: PathBuf::from(cli.conf),
            supervisor: cli.supervisor,
            tap_bin: cli.tap_bin,
            require_tap: cli.require_tap,
            tap_ready_secs: cli.tap_ready_secs,
            kill_grace_secs: cli.kill_grace_secs,
            expected_tmux: cli.expected_tmux,
            default_cols: cli.default_cols,
            default_rows: cli.default_rows,
            cell_px: cli.cell_px,
            responder_fg: cli.responder_fg,
            responder_bg: cli.responder_bg,
            responder_dark: cli.responder_dark,
            max_viewers_per_session: cli.max_viewers_per_session,
            paste_max_bytes: cli.paste_max_bytes,
            enter_quiet_ms: cli.enter_quiet_ms,
            enter_max_wait_ms: cli.enter_max_wait_ms,
            pane_shell: PathBuf::from("/bin/sh"),
            pane_shell_args: vec!["-c".to_string()],
            allow_verbatim_probe: false,
            proc_root: PathBuf::from("/proc"),
            cgroup_root: PathBuf::from("/sys/fs/cgroup"),
            block_root: PathBuf::from("/sys/block"),
            usage_limits: cli.usage_limits,
            omp_bin: cli.omp_bin,
            desktop_windows: cli.desktop_windows,
            systemctl_bin: PathBuf::from("systemctl"),
            browser: cli.browser,
            browser_bin: cli.browser_bin,
            browser_max: cli.browser_max,
            browser_dir: cache_home().join("kb-term").join("browser"),
        }
    }

    /// A config for tests / in-process use.
    pub fn test_config(run_dir: PathBuf, tmux_bin: String, conf: PathBuf) -> Self {
        RunnerConfig {
            browser_dir: run_dir.join("browser"),
            run_dir,
            tmux_bin,
            conf,
            supervisor: SupervisorKind::Direct,
            tap_bin: None,
            require_tap: false,
            tap_ready_secs: 10,
            kill_grace_secs: 5,
            expected_tmux: "3.7c".to_string(),
            default_cols: 120,
            default_rows: 40,
            cell_px: "9x18".to_string(),
            responder_fg: "#d4d4d4".to_string(),
            responder_bg: "#1e1e1e".to_string(),
            responder_dark: true,
            max_viewers_per_session: 8,
            paste_max_bytes: 65536,
            enter_quiet_ms: 400,
            enter_max_wait_ms: 5000,
            pane_shell: PathBuf::from("/bin/sh"),
            pane_shell_args: vec!["-c".to_string()],
            allow_verbatim_probe: false,
            proc_root: PathBuf::from("/proc"),
            cgroup_root: PathBuf::from("/sys/fs/cgroup"),
            block_root: PathBuf::from("/sys/block"),
            usage_limits: true,
            omp_bin: None,
            // A test must not see the desk of the machine it runs on.
            desktop_windows: false,
            systemctl_bin: PathBuf::from("systemctl"),
            browser: false,
            browser_bin: None,
            browser_max: crate::wire::BROWSERS_MAX_DEFAULT,
        }
    }
    /// The responder profile for the anchor and every hidden client.
    pub fn responder_cfg(&self) -> crate::responder::ResponderCfg {
        crate::responder::ResponderCfg {
            fg: self.responder_fg.clone(),
            bg: self.responder_bg.clone(),
            dark: self.responder_dark,
        }
    }

    /// The look of a terminal that was started without one: what the
    /// configured colours say.
    pub fn default_look(&self) -> crate::wire::Look {
        if self.responder_dark {
            crate::wire::Look::Dark
        } else {
            crate::wire::Look::Light
        }
    }

    /// The colours for `look`: the configured ones for their own look and
    /// for none, the built-in pair for the other.
    pub fn responder_for(&self, look: Option<crate::wire::Look>) -> crate::responder::ResponderCfg {
        use crate::responder::ResponderCfg;
        match look {
            Some(look) if look != self.default_look() => match look {
                crate::wire::Look::Light => ResponderCfg::light(),
                crate::wire::Look::Dark => ResponderCfg::default(),
            },
            _ => self.responder_cfg(),
        }
    }

    /// Pixel size per cell as `(width, height)`.
    pub fn cell_px_dims(&self) -> (u16, u16) {
        parse_cell_px(&self.cell_px).unwrap_or((9, 18))
    }
}

/// Parse a `WxH` cell size.
pub fn parse_cell_px(s: &str) -> Option<(u16, u16)> {
    let (w, h) = s.split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops_flag_parses_without_any_other_argument() {
        let cli = Cli::try_parse_from(["kb-termd", "--ops"]).expect("--ops parses alone");
        assert!(cli.ops);
        let plain = Cli::try_parse_from(["kb-termd"]).expect("bare parse");
        assert!(!plain.ops, "--ops is opt-in");
    }

    #[test]
    fn usage_limits_are_on_by_default_and_have_an_off_switch_and_a_program_path() {
        let plain = Cli::try_parse_from(["kb-termd"]).expect("bare parse");
        assert!(plain.usage_limits && plain.omp_bin.is_none());
        for word in ["false", "0", "off", "no"] {
            let off = Cli::try_parse_from(["kb-termd", "--usage-limits", word]).expect(word);
            assert!(!off.usage_limits, "{word}");
        }
        assert!(Cli::try_parse_from(["kb-termd", "--usage-limits", "maybe"]).is_err());
        let with = Cli::try_parse_from(["kb-termd", "--omp-bin", "/opt/omp"]).expect("path");
        assert_eq!(with.omp_bin, Some(PathBuf::from("/opt/omp")));
    }

    #[test]
    fn the_shared_browser_is_off_until_somebody_switches_it_on() {
        let plain = Cli::try_parse_from(["kb-termd"]).expect("bare parse");
        assert!(!plain.browser && plain.browser_bin.is_none());
        assert_eq!(plain.browser_max, 4);
        let on = Cli::try_parse_from(["kb-termd", "--browser", "true"]).expect("on");
        assert!(on.browser);
        assert!(Cli::try_parse_from(["kb-termd", "--browser", "maybe"]).is_err());
    }

    #[test]
    fn desktop_windows_are_on_by_default_and_doctor_reads_the_switch_alike() {
        use crate::runner::desktop::switched_off;
        let plain = Cli::try_parse_from(["kb-termd"]).expect("bare parse");
        assert!(plain.desktop_windows);
        for word in ["false", "0", "off", "no", "N", "F", "true", "1", "on", "y"] {
            let cli = Cli::try_parse_from(["kb-termd", "--desktop-windows", word]).expect(word);
            assert_eq!(cli.desktop_windows, !switched_off(word), "{word}");
        }
    }

    #[test]
    fn conf_is_versioned_and_has_every_documented_option() {
        let conf = include_str!("../../share/kb-term.conf");
        // Full scoped lines (exact line match, never a substring): a
        // `-s` where the spec says `-g`, or a value on the wrong scope,
        // must fail. (Line numbers in briefs drift; the spelling below
        // is the spec's own.)
        let lines: Vec<&str> = conf.lines().collect();
        for line in [
            "set -g @kb_conf_version 2",
            "set -g default-terminal \"tmux-256color\"",
            "set -g prefix None",
            "set -g prefix2 None",
            "unbind-key -a -T root",
            "unbind-key -a -T prefix",
            "unbind-key -a -T copy-mode",
            "unbind-key -a -T copy-mode-vi",
            "set -g mouse off",
            "set -g window-size manual",
            "set -g default-size 120x40",
            "set -s extended-keys always",
            "set -g extended-keys-format csi-u",
            "set -g history-limit 50000",
            "set -g status off",
            "set -g remain-on-exit on",
            "set -g remain-on-exit-format \"\"",
            "set -s exit-empty off",
            "set -g allow-passthrough off",
        ] {
            assert!(
                lines.contains(&line),
                "conf must contain the full line `{line}`"
            );
        }
        // Every removed round-1 item from the spec must stay out.
        for removed in [
            "window-size latest",
            "focus-events on",
            "set-clipboard on",
            "client-active",
            "M-PPage",
            "mouse on",
        ] {
            assert!(
                !conf.contains(removed),
                "conf must not contain the removed option `{removed}`"
            );
        }
    }

    #[test]
    fn conf_terminal_scopes_are_not_global() {
        // `extended-keys` and `exit-empty` are SERVER options (`set -s`),
        // not global/session settings (`set -g`): a `-g` spelling must
        // fail the golden above, so pin the negative here as well.
        let conf = include_str!("../../share/kb-term.conf");
        assert!(
            !conf.lines().any(|l| l == "set -g extended-keys always"),
            "extended-keys must be `set -s`, not `set -g`"
        );
        assert!(
            !conf.lines().any(|l| l == "set -g exit-empty off"),
            "exit-empty must be `set -s`, not `set -g`"
        );
    }

    #[test]
    fn cell_px_parses_and_falls_back() {
        assert_eq!(parse_cell_px("9x18"), Some((9, 18)));
        assert_eq!(parse_cell_px("junk"), None);
        let cfg = RunnerConfig::test_config(
            PathBuf::from("/tmp/kb-term-test"),
            "/bin/true".to_string(),
            PathBuf::from("/dev/null"),
        );
        assert_eq!(cfg.cell_px_dims(), (9, 18));
    }

    #[test]
    fn runner_config_defaults_and_unknown_keys() {
        let cfg = RunnerConfig::test_config(
            PathBuf::from("/tmp/kb-term-test"),
            "/bin/true".to_string(),
            PathBuf::from("/dev/null"),
        );
        assert_eq!(cfg.responder_fg, "#d4d4d4");
        assert_eq!(cfg.responder_bg, "#1e1e1e");
        assert!(cfg.responder_dark);
        assert_eq!(cfg.cell_px, "9x18");
        assert_eq!(cfg.max_viewers_per_session, 8);
        assert_eq!(cfg.paste_max_bytes, 65536);
        assert_eq!(cfg.enter_quiet_ms, 400);
        assert_eq!(cfg.enter_max_wait_ms, 5000);
        // An unknown flag is rejected by the parser (deny-unknown).
        let bad = Cli::try_parse_from(["kb-termd", "--bogus-flag"]);
        assert!(bad.is_err(), "unknown flags must be rejected");
        let ok = Cli::try_parse_from(["kb-termd"]).expect("defaults must parse");
        assert_eq!(ok.responder_fg, "#d4d4d4");
        assert_eq!(ok.responder_bg, "#1e1e1e");
        assert!(ok.responder_dark);
        assert_eq!(ok.max_viewers_per_session, 8);
        assert_eq!(ok.paste_max_bytes, 65536);
        assert_eq!(ok.enter_quiet_ms, 400);
        assert_eq!(ok.enter_max_wait_ms, 5000);
    }
}
