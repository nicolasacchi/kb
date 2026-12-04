//! `kb doctor --hooks` rows for the terminal Files tier (TERMDOC).
//!
//! Three rows, read-only and honest about what a bearer/loopback CLI can see:
//!
//! - `term-enabled`: whether the daemon reports `[terminal] enabled`
//!   (`GET /api/identity`, `terminal` block; names and flags only).
//! - `term-files-kb`: whether `[terminal.files] kb` names a corpus the daemon
//!   actually loaded (`GET /api/kbs`, already fetched by the caller).
//! - `term-runner`: whether the `kb-termd` on this host's `PATH` answers the
//!   Files tier's `fs_diff` and `fs_recent` ops, asked of the binary itself
//!   (`kb-termd --ops`), never of the runner socket.
//!
//! This module calls NO terminal-tier route and opens NO runner socket:
//! token callers are refused there by design (invariant #4 KBT2), and the CLI
//! gains no verb for the tier. The only process it spawns is `kb-termd`, with
//! a scrubbed environment (`PATH` only), a hard deadline and a capped read.
//! Nothing is written. A SKIP (cannot verify, or not applicable) never trips
//! `--strict`; a WARN does.

use super::HookCheck;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The runner ops the Files tab's Changes and Recent views need. The CLI has
/// no kb-term dependency, so this is a copy; kb-term's wire tests pin it by
/// text against `kb_term::wire::FILES_TIER_OPS`.
const FILES_TIER_OPS: [&str; 2] = ["fs_diff", "fs_recent"];

/// The oldest tagged release whose runner answers `fs_diff`. A runner this old
/// or newer without `--ops` cannot be confirmed to answer `fs_recent`
/// (FILERECENT is in no tag that predates `--ops`).
const FS_DIFF_MIN: (u32, u32) = (0, 54);

const RUNNER_FIX: &str = "install the kb-term release archive (see docs/kb-term.md, Install and operate), then restart kb-termd";

/// The `terminal` block of `GET /api/identity`. Absent on a daemon that
/// predates it.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub(super) struct TerminalLite {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub files: Option<FilesLite>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub(super) struct FilesLite {
    pub kb: String,
    #[serde(default)]
    pub federated: bool,
}

/// What the identity read told us.
#[derive(Debug, Clone)]
pub(super) enum TerminalProbe {
    /// The daemon could not be reached (or answered something unreadable).
    Unreachable,
    /// The daemon answered but its identity has no `terminal` block.
    Predates,
    Reported(TerminalLite),
}

/// What looking at the local runner found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RunnerProbe {
    NotInstalled,
    Found {
        /// `kb-termd --version`, when it answered.
        version: Option<String>,
        /// `kb-termd --ops`, when the flag exists and answered cleanly.
        ops: Option<Vec<String>>,
    },
}

pub(super) fn files_tier_checks(
    identity: &TerminalProbe,
    loaded_kbs: Option<&[String]>,
    runner: &RunnerProbe,
) -> Vec<HookCheck> {
    vec![
        decide_enabled(identity),
        decide_files_kb(identity, loaded_kbs),
        decide_runner(runner),
    ]
}

fn decide_enabled(identity: &TerminalProbe) -> HookCheck {
    match identity {
        TerminalProbe::Unreachable => HookCheck::skip(
            "term-enabled",
            "daemon unreachable: cannot read [terminal] enabled from GET /api/identity",
        ),
        TerminalProbe::Predates => HookCheck::skip(
            "term-enabled",
            "daemon identity has no `terminal` block (daemon predates it): cannot read [terminal] enabled",
        ),
        TerminalProbe::Reported(t) if t.enabled => {
            HookCheck::pass("term-enabled", "terminal enabled ([terminal] enabled = true)")
        }
        TerminalProbe::Reported(_) => HookCheck::skip(
            "term-enabled",
            "terminal disabled ([terminal] enabled = false); nothing below applies",
        ),
    }
}

fn decide_files_kb(identity: &TerminalProbe, loaded_kbs: Option<&[String]>) -> HookCheck {
    let TerminalProbe::Reported(t) = identity else {
        return HookCheck::skip(
            "term-files-kb",
            "terminal config not readable from the daemon: cannot check [terminal.files]",
        );
    };
    if !t.enabled {
        return HookCheck::skip(
            "term-files-kb",
            "terminal disabled; no files corpus applies",
        );
    }
    let Some(files) = &t.files else {
        return HookCheck::skip(
            "term-files-kb",
            "[terminal.files] kb not set: uploads stay session-local, Keep is refused",
        );
    };
    let Some(loaded) = loaded_kbs else {
        return HookCheck::skip(
            "term-files-kb",
            format!(
                "[terminal.files] kb = `{}` but GET /api/kbs was not readable: cannot confirm it is loaded",
                files.kb
            ),
        );
    };
    if loaded.iter().any(|k| k == &files.kb) {
        HookCheck::pass(
            "term-files-kb",
            format!(
                "files corpus `{}` loaded (federated={})",
                files.kb, files.federated
            ),
        )
    } else {
        HookCheck::warn(
            "term-files-kb",
            format!(
                "[terminal.files] kb = `{}` is not a loaded kb on this daemon",
                files.kb
            ),
        )
        .with_fix(
            "add a [kb.<name>] source to kb.toml (writable mount) or correct [terminal.files] kb, then restart the daemon",
        )
    }
}

fn decide_runner(runner: &RunnerProbe) -> HookCheck {
    let (version, ops) = match runner {
        RunnerProbe::NotInstalled => {
            return HookCheck::skip(
                "term-runner",
                "no kb-term runner installed on this host (kb-termd not on PATH)",
            );
        }
        RunnerProbe::Found { version, ops } => (version.as_deref(), ops.as_deref()),
    };
    let ver = version.unwrap_or("unknown version");
    if let Some(ops) = ops {
        let missing: Vec<&str> = FILES_TIER_OPS
            .iter()
            .copied()
            .filter(|op| !ops.iter().any(|o| o == op))
            .collect();
        return if missing.is_empty() {
            HookCheck::pass(
                "term-runner",
                format!("runner {ver} answers fs_diff and fs_recent"),
            )
        } else if missing.contains(&"fs_diff") {
            HookCheck::warn(
                "term-runner",
                format!(
                    "runner {ver} too old for Recent/Changes — install the release archive (lacks {})",
                    missing.join(", ")
                ),
            )
            .with_fix(RUNNER_FIX)
        } else {
            HookCheck::warn(
                "term-runner",
                format!(
                    "runner {ver} too old for Recent: install the release archive (lacks {})",
                    missing.join(", ")
                ),
            )
            .with_fix(RUNNER_FIX)
        };
    }
    // A runner without `--ops`: judge by version where it is orderable.
    match version.and_then(parse_major_minor) {
        Some(mm) if mm < FS_DIFF_MIN => HookCheck::warn(
            "term-runner",
            format!("runner {ver} too old for Recent/Changes — install the release archive"),
        )
        .with_fix(RUNNER_FIX),
        Some(_) => HookCheck::warn(
            "term-runner",
            format!(
                "runner {ver} too old for Recent: install the release archive (it cannot list its ops, so fs_recent is not confirmed)"
            ),
        )
        .with_fix(RUNNER_FIX),
        None => HookCheck::warn(
            "term-runner",
            format!(
                "runner {ver} cannot list its ops and its version is not a release number: cannot confirm fs_recent"
            ),
        )
        .with_fix(RUNNER_FIX),
    }
}

/// `0.54`, `0.54.1` -> `(0, 54)`. `main-<sha>`, `0.0.0-dev`-style stamps that
/// are not `<int>.<int>[.…]` are `None` (a dev stamp is not orderable); a
/// `0.0.0-dev` parses as `(0, 0)` and is treated as unorderable too.
fn parse_major_minor(v: &str) -> Option<(u32, u32)> {
    let v = v.trim().trim_start_matches('v');
    if v.ends_with("-dev") {
        return None;
    }
    let mut it = v.split('.');
    let major = it.next()?.parse().ok()?;
    let minor = it.next()?.split(['-', '+']).next()?.parse().ok()?;
    Some((major, minor))
}

// ------------------------------------------------------------------ probes

const SPAWN_DEADLINE: Duration = Duration::from_secs(3);
const STDOUT_CAP: u64 = 8 * 1024;

/// Locate `kb-termd` on `path_env` (executable regular file).
fn find_runner(path_env: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path_env)
        .map(|d| d.join("kb-termd"))
        .find(|p| is_executable_file(p))
}

fn is_executable_file(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// Run `bin arg` with a scrubbed environment (`PATH` only), a hard deadline
/// and a capped stdout read. `Some((success, stdout))` when it exited in time.
fn run_capped(
    bin: &Path,
    arg: &str,
    path_env: &OsStr,
    deadline: Duration,
) -> Option<(bool, String)> {
    let mut child = Command::new(bin)
        .arg(arg)
        .env_clear()
        .env("PATH", path_env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.by_ref().take(STDOUT_CAP).read_to_end(&mut buf);
        buf
    });
    let end = Instant::now() + deadline;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                // Do not join the reader: a grandchild may still hold the pipe.
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let buf = reader.join().ok()?;
    Some((status.success(), String::from_utf8_lossy(&buf).into_owned()))
}

/// The ops a `--ops` answer lists, or `None` when it is not a clean op list
/// (an old runner's usage error, an empty answer, anything but snake_case words).
fn parse_ops(stdout: &str) -> Option<Vec<String>> {
    let ops: Vec<String> = stdout.lines().map(|l| l.trim().to_string()).collect();
    let clean = !ops.is_empty()
        && ops
            .iter()
            .all(|o| !o.is_empty() && o.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
    clean.then_some(ops)
}

/// The last whitespace token of the first `--version` line (`kb-termd 0.54`).
fn parse_version(stdout: &str) -> Option<String> {
    let tok = stdout.lines().next()?.split_whitespace().last()?;
    Some(tok.trim_start_matches('v').to_string())
}

pub(super) fn probe_runner(path_env: Option<OsString>) -> RunnerProbe {
    probe_runner_with(path_env.as_deref(), SPAWN_DEADLINE)
}

fn probe_runner_with(path_env: Option<&OsStr>, deadline: Duration) -> RunnerProbe {
    let Some(path_env) = path_env else {
        return RunnerProbe::NotInstalled;
    };
    let Some(bin) = find_runner(path_env) else {
        return RunnerProbe::NotInstalled;
    };
    let version = run_capped(&bin, "--version", path_env, deadline)
        .filter(|(ok, _)| *ok)
        .and_then(|(_, out)| parse_version(&out));
    let ops = run_capped(&bin, "--ops", path_env, deadline)
        .filter(|(ok, _)| *ok)
        .and_then(|(_, out)| parse_ops(&out));
    RunnerProbe::Found { version, ops }
}

#[cfg(test)]
mod tests {
    use super::super::{strict_exit_code, CheckStatus};
    use super::*;

    fn rep(enabled: bool, files: Option<(&str, bool)>) -> TerminalProbe {
        TerminalProbe::Reported(TerminalLite {
            enabled,
            files: files.map(|(kb, federated)| FilesLite {
                kb: kb.to_string(),
                federated,
            }),
        })
    }

    fn st(c: &HookCheck) -> CheckStatus {
        c.status
    }

    #[test]
    fn term_enabled_four_cases() {
        let c = decide_enabled(&rep(true, None));
        assert_eq!((c.id.as_str(), st(&c)), ("term-enabled", CheckStatus::Pass));
        let c = decide_enabled(&rep(false, None));
        assert_eq!(st(&c), CheckStatus::Skip);
        assert!(c.detail.contains("terminal disabled"), "{}", c.detail);
        let c = decide_enabled(&TerminalProbe::Unreachable);
        assert_eq!(st(&c), CheckStatus::Skip);
        assert!(c.detail.contains("unreachable"), "{}", c.detail);
        let c = decide_enabled(&TerminalProbe::Predates);
        assert_eq!(st(&c), CheckStatus::Skip);
        assert!(c.detail.contains("predates"), "{}", c.detail);
    }

    #[test]
    fn term_files_kb_cases() {
        let loaded = vec!["notes".to_string(), "files".to_string()];
        let c = decide_files_kb(&rep(true, None), Some(&loaded));
        assert_eq!(st(&c), CheckStatus::Skip);
        assert!(c.detail.contains("not set"), "{}", c.detail);

        let c = decide_files_kb(&rep(true, Some(("files", true))), Some(&loaded));
        assert_eq!(st(&c), CheckStatus::Pass);
        assert!(
            c.detail.contains("`files` loaded (federated=true)"),
            "{}",
            c.detail
        );

        let c = decide_files_kb(&rep(true, Some(("nope", false))), Some(&loaded));
        assert_eq!(st(&c), CheckStatus::Warn);
        assert!(c.fix.as_deref().unwrap().contains("[kb.<name>]"));

        let c = decide_files_kb(&rep(true, Some(("files", false))), None);
        assert_eq!(st(&c), CheckStatus::Skip);

        let c = decide_files_kb(&rep(false, Some(("nope", false))), Some(&loaded));
        assert_eq!(st(&c), CheckStatus::Skip);

        let c = decide_files_kb(&TerminalProbe::Unreachable, Some(&loaded));
        assert_eq!(st(&c), CheckStatus::Skip);
    }

    fn found(version: Option<&str>, ops: Option<&[&str]>) -> RunnerProbe {
        RunnerProbe::Found {
            version: version.map(str::to_string),
            ops: ops.map(|o| o.iter().map(|s| s.to_string()).collect()),
        }
    }

    #[test]
    fn term_runner_cases() {
        let c = decide_runner(&RunnerProbe::NotInstalled);
        assert_eq!(st(&c), CheckStatus::Skip);
        assert!(c.detail.contains("no kb-term runner installed"));

        let c = decide_runner(&found(
            Some("0.55"),
            Some(&["list", "fs_diff", "fs_recent"]),
        ));
        assert_eq!(st(&c), CheckStatus::Pass);
        assert!(c.detail.contains("answers fs_diff and fs_recent"));

        let c = decide_runner(&found(Some("main-abc"), Some(&["list", "fs_diff"])));
        assert_eq!(st(&c), CheckStatus::Warn);
        assert!(c.detail.contains("too old for Recent"), "{}", c.detail);
        assert!(!c.detail.contains("Recent/Changes"), "{}", c.detail);

        let c = decide_runner(&found(Some("0.54"), Some(&["list"])));
        assert_eq!(st(&c), CheckStatus::Warn);
        assert!(c.detail.contains("Recent/Changes"), "{}", c.detail);

        // `--ops` unsupported.
        let c = decide_runner(&found(Some("0.54"), None));
        assert_eq!(st(&c), CheckStatus::Warn);
        assert!(c.detail.contains("too old for Recent"), "{}", c.detail);
        assert!(!c.detail.contains("Recent/Changes"), "{}", c.detail);

        let c = decide_runner(&found(Some("0.53"), None));
        assert_eq!(st(&c), CheckStatus::Warn);
        assert!(c.detail.contains("Recent/Changes"), "{}", c.detail);

        let c = decide_runner(&found(Some("main-abc"), None));
        assert_eq!(st(&c), CheckStatus::Warn);
        assert!(
            c.detail.contains("cannot confirm fs_recent"),
            "{}",
            c.detail
        );

        let c = decide_runner(&found(None, None));
        assert_eq!(st(&c), CheckStatus::Warn);
    }

    #[test]
    fn every_warn_carries_a_fix_and_no_other_row_does() {
        let cases = [
            found(Some("0.54"), None),
            found(Some("0.53"), None),
            found(Some("main-abc"), None),
            found(None, None),
            found(Some("1.0"), Some(&["list"])),
            found(Some("1.0"), Some(&["fs_diff"])),
        ];
        for p in &cases {
            let c = decide_runner(p);
            assert_eq!(c.status, CheckStatus::Warn, "{p:?}");
            assert!(c.fix.is_some(), "{p:?}");
        }
        let c = decide_files_kb(&rep(true, Some(("x", false))), Some(&[]));
        assert!(c.fix.is_some());
        let ok = decide_runner(&found(Some("1"), Some(&["fs_diff", "fs_recent"])));
        assert!(ok.fix.is_none());
    }

    #[test]
    fn strict_exit_code_follows_warn_not_skip() {
        let warn = files_tier_checks(
            &rep(true, Some(("nope", false))),
            Some(&[]),
            &RunnerProbe::NotInstalled,
        );
        assert_eq!(strict_exit_code(&warn, true), 1);
        assert_eq!(strict_exit_code(&warn, false), 0);
        let loaded = vec!["files".to_string()];
        let quiet = files_tier_checks(
            &rep(true, Some(("files", false))),
            Some(&loaded),
            &found(Some("1"), Some(&["fs_diff", "fs_recent"])),
        );
        assert!(quiet.iter().all(|c| c.status == CheckStatus::Pass));
        assert_eq!(strict_exit_code(&quiet, true), 0);
        let skips = files_tier_checks(
            &TerminalProbe::Unreachable,
            None,
            &RunnerProbe::NotInstalled,
        );
        assert!(skips.iter().all(|c| c.status == CheckStatus::Skip));
        assert_eq!(strict_exit_code(&skips, true), 0);
    }

    #[test]
    fn version_and_ops_parsing() {
        assert_eq!(parse_major_minor("0.54"), Some((0, 54)));
        assert_eq!(parse_major_minor("v0.54.1"), Some((0, 54)));
        assert_eq!(parse_major_minor("0.53.0-rc1"), Some((0, 53)));
        assert_eq!(parse_major_minor("main-abc123"), None);
        assert_eq!(parse_major_minor("0.0.0-dev"), None);
        assert_eq!(parse_version("kb-termd 0.54\n").as_deref(), Some("0.54"));
        assert_eq!(parse_version(""), None);
        assert_eq!(
            parse_ops("list\nfs_diff\n"),
            Some(vec!["list".to_string(), "fs_diff".to_string()])
        );
        assert_eq!(parse_ops(""), None);
        assert_eq!(
            parse_ops("error: unexpected argument '--ops' found\n"),
            None
        );
    }

    #[test]
    fn probe_without_a_runner_on_path_is_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            probe_runner_with(Some(dir.path().as_os_str()), Duration::from_secs(1)),
            RunnerProbe::NotInstalled
        );
        assert_eq!(
            probe_runner_with(None, Duration::from_secs(1)),
            RunnerProbe::NotInstalled
        );
    }

    #[test]
    fn probe_runs_the_script_with_a_scrubbed_env_and_a_deadline() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("kb-termd");
        std::fs::write(
            &bin,
            "#!/bin/sh\ncase \"$1\" in --ops) echo list; echo fs_diff; echo fs_recent;; --version) echo \"kb-termd 9.9\";; esac\n",
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let want = found(Some("9.9"), Some(&["list", "fs_diff", "fs_recent"]));
        // A freshly written script can race a concurrent fork (ETXTBSY): retry.
        let mut got = RunnerProbe::NotInstalled;
        for _ in 0..5 {
            got = probe_runner_with(Some(dir.path().as_os_str()), Duration::from_secs(5));
            if got == want {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(got, want);

        // A runner that hangs is killed at the deadline and reads as "no answer".
        std::fs::write(&bin, "#!/bin/sh\nwhile :; do :; done\n").unwrap();
        let t = Instant::now();
        let got = probe_runner_with(Some(dir.path().as_os_str()), Duration::from_millis(300));
        assert!(t.elapsed() < Duration::from_secs(10));
        assert_eq!(got, found(None, None));

        // A non-executable file is not a runner.
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            probe_runner_with(Some(dir.path().as_os_str()), Duration::from_secs(1)),
            RunnerProbe::NotInstalled
        );
    }
}
