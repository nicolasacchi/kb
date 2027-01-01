//! `kb-term doctor` — host-local read-only diagnostics for the terminal
//! substrate. Shape mirrors `kb doctor` (status + id + detail + fix, with
//! pure `decide_*` fns fed by probe structs) but with its own exit rule:
//! default exit 1 iff any FAIL; `--strict` exit 1 iff any WARN or FAIL;
//! SKIP never fails.
//!
//! Std-only for metadata (no libc: the current uid comes from
//! `/proc/self` via `MetadataExt`), subprocess timeouts by spawn +
//! `try_wait` poll loop + process-group kill, piped output drained
//! incrementally (64 KiB cap per stream). Never prints env values,
//! tokens or credential paths: details carry names/versions/paths only.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Check status. Mirrors the kb-cli doctor vocabulary (re-declared here
/// because kb-term has no kb-cli edge).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Pass,
    Warn,
    Skip,
    Fail,
}

impl CheckStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            CheckStatus::Pass => "pass",
            CheckStatus::Warn => "warn",
            CheckStatus::Skip => "skip",
            CheckStatus::Fail => "fail",
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            CheckStatus::Pass => "✓",
            CheckStatus::Warn => "⚠",
            CheckStatus::Skip => "○",
            CheckStatus::Fail => "✗",
        }
    }
}

/// One check result: stable snake-case id, status, one-line detail, and
/// a one-line fix when there is one.
#[derive(Debug, Clone)]
pub struct Check {
    pub id: String,
    pub status: CheckStatus,
    pub detail: String,
    pub fix: Option<String>,
}

impl Check {
    pub fn new(id: impl Into<String>, status: CheckStatus, detail: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            status,
            detail: detail.into(),
            fix: None,
        }
    }
    pub fn pass(id: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(id, CheckStatus::Pass, detail)
    }
    pub fn warn(id: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(id, CheckStatus::Warn, detail)
    }
    pub fn skip(id: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(id, CheckStatus::Skip, detail)
    }
    pub fn fail(id: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(id, CheckStatus::Fail, detail)
    }
    pub fn with_fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }
}

/// The xterm.js packages the TAP is built against: exactly what
/// `kb-tap --pins` reports (tap/package.json `dependencies`; docs/kb-term.md
/// "Pins"). The viewer-side packages (`@xterm/xterm`, the image and WebGL
/// add-ons) are the SPA's pins: the tap does not link them and never
/// reports them, so expecting them here made a healthy tap FAIL.
pub const PINS: &[(&str, &str)] = &[
    ("@xterm/headless", "6.0.0"),
    ("@xterm/addon-serialize", "0.14.0"),
    ("@xterm/addon-unicode-graphemes", "0.4.0"),
    ("@xterm/addon-unicode11", "0.9.0"),
];

/// Known-good harness versions (grok unreconciled: never warned).
pub const KNOWN_GOOD: &[(&str, &str)] = &[
    ("omp", "19.9.0"),
    ("claude", "2.1.300"),
    ("codex", "0.149.0"),
    ("opencode", "1.17.20"),
];

pub const RUN_LAYOUT_ROOT: &str = "/run/kb-term";

/// The exit code for a check set: default 1 iff any FAIL; strict 1 iff
/// any WARN or FAIL; SKIP never fails.
pub fn exit_code(checks: &[Check], strict: bool) -> i32 {
    let mut code = 0;
    for c in checks {
        match c.status {
            CheckStatus::Fail => code = 1,
            CheckStatus::Warn if strict => code = 1,
            _ => {}
        }
    }
    code
}

pub fn render_human(checks: &[Check]) -> String {
    let mut out = String::from("kb-term doctor — host-local diagnostics\n\n");
    for c in checks {
        out.push_str(&format!(
            "  {} {:<22} {}\n",
            c.status.glyph(),
            c.id,
            c.detail
        ));
        if let Some(fix) = &c.fix {
            out.push_str(&format!("    fix: {fix}\n"));
        }
    }
    out
}

pub fn to_json(checks: &[Check]) -> String {
    let items: Vec<serde_json::Value> = checks
        .iter()
        .map(|c| {
            serde_json::json!({
                "id": c.id,
                "status": c.status.as_str(),
                "detail": c.detail,
                "fix": c.fix,
            })
        })
        .collect();
    serde_json::to_string_pretty(&items).expect("check JSON serialises")
}

// ---------------------------------------------------------------- probes

/// How one bounded probe ended. [`run_with_timeout`] collapses every
/// non-`Done` case to `None`; callers that must tell a missing binary from
/// a slow one use [`run_probe`] directly.
#[derive(Debug)]
enum ProbeRun {
    /// The child exited inside the deadline.
    Done {
        ok: bool,
        code: Option<i32>,
        stdout: String,
        stderr: String,
    },
    /// The child could not be started (carries the io error kind).
    SpawnFailed(String),
    /// The deadline passed (the process group was killed).
    TimedOut,
}

/// Run `exe args` with an allowlisted env and a hard deadline:
/// `None` on timeout/spawn failure (the caller maps it to FAIL/WARN).
/// Piped output is drained incrementally (64 KiB cap per stream, so a
/// child writing more than 64 KiB never blocks on a full pipe). The
/// deadline covers the WHOLE call including collecting the output: if
/// the child exits but a grandchild still holds a pipe open (a
/// background job started by a login shell), the call waits only until
/// the deadline, then kills the process group and returns `None` (no
/// partial capture). The kill is `kill -s KILL -- -<pgid>`, falling back
/// to killing the direct child when that command fails.
pub fn run_with_timeout(
    exe: &Path,
    args: &[&str],
    env: &[(String, String)],
    timeout: Duration,
) -> Option<(bool, String, String)> {
    match run_probe(exe, args, env, timeout) {
        ProbeRun::Done {
            ok, stdout, stderr, ..
        } => Some((ok, stdout, stderr)),
        _ => None,
    }
}

fn run_probe(exe: &Path, args: &[&str], env: &[(String, String)], timeout: Duration) -> ProbeRun {
    use std::os::unix::process::CommandExt;
    let mut child = match Command::new(exe)
        .args(args)
        .env_clear()
        .envs(env.iter().cloned())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return ProbeRun::SpawnFailed(e.kind().to_string()),
    };
    let pid = child.id();
    let (Some(stdout_pipe), Some(stderr_pipe)) = (child.stdout.take(), child.stderr.take()) else {
        kill_probe_group(pid, &mut child);
        return ProbeRun::TimedOut;
    };
    const CAP: usize = 64 * 1024;
    let out_rx = drain(stdout_pipe, CAP);
    let err_rx = drain(stderr_pipe, CAP);
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let remaining = |d: Instant| d.saturating_duration_since(Instant::now());
                let out = out_rx.recv_timeout(remaining(deadline));
                let err = err_rx.recv_timeout(remaining(deadline));
                let (Ok(out), Ok(err)) = (out, err) else {
                    // A grandchild still holds a pipe at the deadline.
                    kill_probe_group(pid, &mut child);
                    return ProbeRun::TimedOut;
                };
                return ProbeRun::Done {
                    ok: status.success(),
                    code: status.code(),
                    stdout: String::from_utf8_lossy(&out).into_owned(),
                    stderr: String::from_utf8_lossy(&err).into_owned(),
                };
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_probe_group(pid, &mut child);
                    return ProbeRun::TimedOut;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                kill_probe_group(pid, &mut child);
                return ProbeRun::TimedOut;
            }
        }
    }
}

/// Kill the probe's whole process group (std-only: `/bin/kill`), falling
/// back to the direct child when the command fails, then reap the child.
fn kill_probe_group(pid: u32, child: &mut std::process::Child) {
    let killed = std::process::Command::new("/bin/kill")
        .args(["-s", "KILL", "--", &format!("-{pid}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !killed {
        let _ = child.kill();
    }
    let _ = child.wait();
}

/// Drain `r` on a thread (keeping at most `cap` bytes) and deliver the
/// capture over a channel when the pipe closes.
fn drain<R: std::io::Read + Send + 'static>(
    mut r: R,
    cap: usize,
) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 8192];
        let mut out = Vec::new();
        loop {
            match r.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if out.len() < cap {
                        let room = cap - out.len();
                        out.extend_from_slice(&buf[..n.min(room)]);
                    }
                }
                Err(_) => break,
            }
        }
        let _ = tx.send(out);
    });
    rx
}

/// First non-empty output line, trimmed.
fn first_line(output: &str) -> Option<String> {
    output
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string)
}

pub(crate) fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn current_env() -> Vec<(String, String)> {
    std::env::vars().collect()
}

fn allowlisted_env() -> Vec<(String, String)> {
    crate::profiles::env::filter_env(&current_env())
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// The pinned tmux: `$KB_TERM_TMUX`, else `~/.local/libexec/kb-term/tmux`
/// (never a PATH tmux).
pub fn tmux_bin_path() -> PathBuf {
    if let Ok(v) = std::env::var("KB_TERM_TMUX") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    home_dir()
        .unwrap_or_default()
        .join(".local/libexec/kb-term/tmux")
}

/// `tmux -V` output, or `None` when missing/not executable/timeout.
pub fn probe_tmux_version(path: &Path) -> Option<String> {
    if !is_executable(path) {
        return None;
    }
    let (ok, stdout, _stderr) =
        run_with_timeout(path, &["-V"], &allowlisted_env(), Duration::from_secs(3))?;
    if ok {
        first_line(&stdout)
    } else {
        None
    }
}

pub fn decide_tmux_version(output: Option<&str>) -> Check {
    match output {
        None => Check::fail("tmux_version", "tmux binary missing or not executable")
            .with_fix("install the pinned tmux under ~/.local/libexec/kb-term/"),
        Some(v) if v.trim() == "tmux 3.7c" => Check::pass("tmux_version", "tmux 3.7c"),
        Some(v) => Check::warn(
            "tmux_version",
            format!("tmux reports `{v}`, not the pinned 3.7c"),
        ),
    }
}

/// (stream SHA-256 hex digest, sidecar first token) for `path`.
pub fn probe_tmux_sha(path: &Path) -> (Option<String>, Option<String>) {
    let digest = std::fs::File::open(path).ok().map(|mut f| {
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 65536];
        loop {
            match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => hasher.update(&buf[..n]),
                Err(_) => break,
            }
        }
        hex::encode(hasher.finalize())
    });
    let sidecar = std::fs::read_to_string(format!("{}.sha256", path.display()))
        .ok()
        .and_then(|s| s.split_whitespace().next().map(str::to_string));
    (digest, sidecar)
}

pub fn decide_tmux_sha256(digest: Option<&str>, sidecar: Option<&str>) -> Check {
    match (digest, sidecar) {
        (None, _) => Check::fail("tmux_sha256", "cannot hash the tmux binary"),
        (Some(_), None) => Check::warn(
            "tmux_sha256",
            "no <tmux>.sha256 sidecar to verify the binary against",
        ),
        (Some(d), Some(s)) if d.eq_ignore_ascii_case(s) => {
            Check::pass("tmux_sha256", "binary digest matches the sidecar")
        }
        (Some(_), Some(_)) => {
            Check::fail("tmux_sha256", "binary digest does not match the sidecar")
                .with_fix("re-download the pinned tmux; the sidecar is authoritative")
        }
    }
}

/// The tap binary: `$KB_TERM_TAP`, else `kb-tap` next to this exe.
pub fn tap_bin_path() -> PathBuf {
    if let Ok(v) = std::env::var("KB_TERM_TAP") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|p| p.join("kb-tap")))
        .unwrap_or_else(|| PathBuf::from("kb-tap"))
}

pub fn probe_tap_version(path: &Path) -> Option<String> {
    if !is_executable(path) {
        return None;
    }
    let (ok, stdout, _) = run_with_timeout(
        path,
        &["--version"],
        &allowlisted_env(),
        Duration::from_secs(3),
    )?;
    if ok {
        first_line(&stdout)
    } else {
        None
    }
}

pub fn decide_tap_binary(found: bool, version_line: Option<&str>) -> Check {
    if !found {
        return Check::fail("tap_binary", "kb-tap missing or not executable")
            .with_fix("build/install kb-tap next to kb-termd (or set KB_TERM_TAP)");
    }
    match version_line {
        Some(v) => Check::pass("tap_binary", format!("kb-tap at the recorded path ({v})")),
        None => Check::warn(
            "tap_binary",
            "kb-tap executable but `--version` gave no output or failed",
        ),
    }
}

/// A tap whose version differs from this kb-term's is a mixed install (an
/// archive half-upgraded by hand): WARN, naming both. SKIP when the tap's
/// version is unknown (`tap_binary` already says why).
pub fn decide_tap_version(tap_line: Option<&str>, own: &str) -> Check {
    let Some(tap) = tap_line.and_then(crate::version::tap_line_version) else {
        return Check::skip("tap_version", "the tap reported no version to compare");
    };
    if tap == own {
        Check::pass("tap_version", format!("kb-tap and kb-term are both {own}"))
    } else {
        Check::warn(
            "tap_version",
            format!("kb-tap is {tap} but kb-term is {own}: a mixed install"),
        )
        .with_fix("reinstall the kb-term archive so kb-term, kb-termd and kb-tap match")
    }
}

/// `kb-tap --pins` JSON stdout when it exits zero.
pub fn probe_tap_pins(path: &Path) -> Option<String> {
    if !is_executable(path) {
        return None;
    }
    let (ok, stdout, _) = run_with_timeout(
        path,
        &["--pins"],
        &allowlisted_env(),
        Duration::from_secs(3),
    )?;
    if ok {
        Some(stdout)
    } else {
        None
    }
}

/// Parse the `--pins` JSON shapes (object map, or list of
/// `{name,version}` / `[name,version]`) into (name, version) pairs.
pub fn parse_pins(json: &str) -> Option<Vec<(String, String)>> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    match v {
        serde_json::Value::Object(map) => Some(
            map.into_iter()
                .filter_map(|(k, vv)| vv.as_str().map(|s| (k, s.to_string())))
                .collect(),
        ),
        serde_json::Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    serde_json::Value::Object(o) => {
                        let name = o.get("name")?.as_str()?.to_string();
                        let version = o.get("version")?.as_str()?.to_string();
                        out.push((name, version));
                    }
                    serde_json::Value::Array(pair) if pair.len() == 2 => {
                        let name = pair[0].as_str()?.to_string();
                        let version = pair[1].as_str()?.to_string();
                        out.push((name, version));
                    }
                    _ => return None,
                }
            }
            Some(out)
        }
        _ => None,
    }
}

pub fn decide_xterm_pins(pins_output: Option<&str>) -> Check {
    let Some(raw) = pins_output else {
        return Check::skip("xterm_pins", "tap does not report pins");
    };
    let Some(reported) = parse_pins(raw) else {
        return Check::skip("xterm_pins", "tap does not report pins");
    };
    let mut missing: Vec<String> = Vec::new();
    for (name, want) in PINS {
        match reported.iter().find(|(n, _)| n == name) {
            Some((_, got)) if got == want => {}
            Some((_, got)) => missing.push(format!("{name} {got} != {want}")),
            None => missing.push(format!("{name} missing (want {want})")),
        }
    }
    if missing.is_empty() {
        Check::pass("xterm_pins", "tap reports the pinned xterm set")
    } else {
        Check::fail(
            "xterm_pins",
            format!("tap pin drift: {}", missing.join("; ")),
        )
    }
}

/// Resolve a harness binary on the allowlisted PATH plus `~/.local/bin`.
pub fn harness_bin_path(name: &str) -> Option<PathBuf> {
    let raw = current_env();
    if let Some((_, path)) = raw.iter().find(|(k, _)| k == "PATH") {
        for part in path.split(':') {
            if part.is_empty() {
                continue;
            }
            let cand = PathBuf::from(part).join(name);
            if is_executable(&cand) {
                return Some(cand);
            }
        }
    }
    if let Some(home) = home_dir() {
        let cand = home.join(".local/bin").join(name);
        if is_executable(&cand) {
            return Some(cand);
        }
    }
    None
}

/// A cold, very large harness binary (hundreds of MB) can take several
/// seconds to answer its first `--version`; this is generous on purpose
/// and the probe reports a timeout as a timeout, never as "not found".
pub const HARNESS_PROBE_SECS: u64 = 20;

/// What running `<harness> --version` showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HarnessProbe {
    /// No executable on the search path.
    NotFound,
    /// The first non-empty output line.
    Version { path: PathBuf, line: String },
    /// Found, but `--version` exited non-zero (carries the exit code, when
    /// the process had one, and the first stderr line, capped).
    Failed {
        path: PathBuf,
        exit: Option<i32>,
        stderr: String,
    },
    /// Found, but `--version` did not finish inside the deadline.
    TimedOut { path: PathBuf, secs: u64 },
    /// Found and it exited 0, but printed nothing, or could not be spawned.
    NoOutput { path: PathBuf, why: String },
}

/// Run `<path> --version` under the allowlisted env and report the exact
/// outcome ([`HarnessProbe`]).
pub fn probe_harness_at(path: &Path, env: &[(String, String)], timeout: Duration) -> HarnessProbe {
    let path = path.to_path_buf();
    match run_probe(&path, &["--version"], env, timeout) {
        ProbeRun::TimedOut => HarnessProbe::TimedOut {
            path,
            secs: timeout.as_secs(),
        },
        ProbeRun::SpawnFailed(kind) => HarnessProbe::NoOutput {
            path,
            why: format!("could not be started ({kind})"),
        },
        ProbeRun::Done {
            ok: false,
            code,
            stderr,
            stdout,
        } => HarnessProbe::Failed {
            path,
            exit: code,
            stderr: first_line(&stderr)
                .or_else(|| first_line(&stdout))
                .map(|l| l.chars().take(120).collect())
                .unwrap_or_default(),
        },
        ProbeRun::Done { stdout, stderr, .. } => {
            match first_line(&stdout).or_else(|| first_line(&stderr)) {
                Some(line) => HarnessProbe::Version { path, line },
                None => HarnessProbe::NoOutput {
                    path,
                    why: "exited 0 but printed no version".to_string(),
                },
            }
        }
    }
}

/// Which search path chose the binary a `--version` probe ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeSource {
    /// The runner's own PATH: what kb-term panes actually launch.
    Runner,
    /// doctor's own shell (the runner environment was unreadable or does not
    /// resolve the harness).
    Shell,
}

impl ProbeSource {
    pub fn label(self) -> &'static str {
        match self {
            ProbeSource::Runner => "runner PATH",
            ProbeSource::Shell => "your shell",
        }
    }
}

/// Pick the binary to probe: the one the RUNNER resolves when its PATH is
/// known and holds the harness (that is what a pane launches), else the one
/// doctor's own shell finds. Pure: no process is spawned.
pub fn select_probe_target(
    bin: &str,
    runner_path: Option<&str>,
    shell: Option<PathBuf>,
) -> Option<(PathBuf, ProbeSource)> {
    if let Some(p) = runner_path.and_then(|rp| resolve_on_path(bin, rp)) {
        return Some((p, ProbeSource::Runner));
    }
    shell.map(|p| (p, ProbeSource::Shell))
}

/// Say, in a harness check's detail, which search path the probed binary came
/// from. A SKIP (nothing probed) is returned unchanged.
pub fn with_probe_source(mut check: Check, source: ProbeSource) -> Check {
    if check.status != CheckStatus::Skip {
        check.detail = format!("{} [probed via {}]", check.detail, source.label());
    }
    check
}

/// [`probe_harness_at`] for a harness name on the doctor's own search path.
pub fn probe_harness(name: &str) -> HarnessProbe {
    probe_harness_via(name, None).0
}

/// [`probe_harness`], preferring the binary the runner resolves from
/// `runner_path` (see [`select_probe_target`]). Returns where it probed.
pub fn probe_harness_via(name: &str, runner_path: Option<&str>) -> (HarnessProbe, ProbeSource) {
    match select_probe_target(name, runner_path, harness_bin_path(name)) {
        None => (HarnessProbe::NotFound, ProbeSource::Shell),
        Some((p, src)) => (
            probe_harness_at(
                &p,
                &allowlisted_env(),
                Duration::from_secs(HARNESS_PROBE_SECS),
            ),
            src,
        ),
    }
}

/// The version token of a `--version` line: its first token that
/// starts with a digit (so `omp 18.17.0` yields `18.17.0`), or the
/// trimmed line when there is none.
fn version_token(line: &str) -> &str {
    line.split_whitespace()
        .find(|t| t.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .unwrap_or_else(|| line.trim())
}

pub fn decide_harness(
    name: &str,
    version_line: Option<&str>,
    known_good: Option<&str>,
    experimental: bool,
) -> Check {
    let id = format!("harness_{name}");
    let Some(v) = version_line else {
        return Check::skip(id, "not found on PATH or ~/.local/bin");
    };
    let mut detail = format!("{name} at {v}");
    if experimental {
        detail.push_str(" (experimental profile)");
    }
    match known_good {
        None => Check::pass(
            id,
            format!("{detail} (version unreconciled, recorded not gated)"),
        ),
        // Exact version-token equality, not substring: `18.17.0.1` or
        // `18.17.0-extra` warn, while `omp 18.17.0` passes.
        Some(want) if version_token(v) == want => Check::pass(id, detail),
        Some(want) => Check::warn(id, format!("{detail} (known good {want})")),
    }
}

/// [`decide_harness`] over a full [`HarnessProbe`]: "not found" is a SKIP
/// (the harness is simply not installed); a harness that IS installed but
/// whose `--version` failed or timed out is a WARN that says which, with the
/// path, so a slow cold start is never reported as a missing binary.
pub fn decide_harness_probe(
    name: &str,
    probe: &HarnessProbe,
    known_good: Option<&str>,
    experimental: bool,
) -> Check {
    let id = format!("harness_{name}");
    match probe {
        HarnessProbe::NotFound => decide_harness(name, None, known_good, experimental),
        HarnessProbe::Version { line, .. } => {
            decide_harness(name, Some(line.as_str()), known_good, experimental)
        }
        HarnessProbe::Failed { path, exit, stderr } => {
            let code = exit.map_or("killed by a signal".to_string(), |c| format!("exit {c}"));
            let mut detail = format!(
                "found at {}, but `--version` failed ({code})",
                path.display()
            );
            if !stderr.is_empty() {
                detail.push_str(&format!(": {stderr}"));
            }
            Check::warn(id, detail)
        }
        HarnessProbe::TimedOut { path, secs } => Check::warn(
            id,
            format!(
                "found at {}, but `--version` timed out after {secs}s (a cold start of a large binary?)",
                path.display()
            ),
        ),
        HarnessProbe::NoOutput { path, why } => Check::warn(
            id,
            format!("found at {}, but `--version` {why}", path.display()),
        ),
    }
}

/// The shipped omp overlay: `$KB_TERM_SHARE/omp/overlay.yml`, else
/// `<exe>/../share/kb-term/omp/overlay.yml`.
pub fn overlay_path() -> PathBuf {
    if let Ok(v) = std::env::var("KB_TERM_SHARE") {
        if !v.is_empty() {
            return PathBuf::from(v).join("omp").join("overlay.yml");
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|e| {
            e.parent()
                .map(|p| p.join("../share/kb-term/omp/overlay.yml"))
        })
        .unwrap_or_else(|| PathBuf::from("share/kb-term/omp/overlay.yml"))
}

/// Parse the on-disk overlay by indentation: `maxInlineImages: 0` and
/// `resizeScrollback: rebuild` under `tui:`, `collapseCompacted: false`
/// under `display:`. Returns the missing/different keys.
pub fn overlay_missing_keys(content: &str) -> Vec<&'static str> {
    // Section-aware by indentation: keys count only under their
    // approved top-level section (`tui:` for the image/scrollback
    // pins, `display:` for collapse-compacted), so a key under the
    // wrong section does not satisfy the pin.
    let mut in_tui = false;
    let mut in_display = false;
    let mut seen_tui: std::collections::HashMap<&str, String> = std::collections::HashMap::new();
    let mut seen_display: std::collections::HashMap<&str, String> =
        std::collections::HashMap::new();
    for line in content.lines() {
        let trimmed = line.trim();
        let indented = line.starts_with([' ', '\t']);
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !indented {
            in_tui = trimmed == "tui:";
            in_display = trimmed == "display:";
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let v = v.split('#').next().unwrap_or(v).trim();
            let key = k.trim();
            if in_tui {
                seen_tui.insert(key, v.to_string());
            } else if in_display {
                seen_display.insert(key, v.to_string());
            }
        }
    }
    let mut missing = Vec::new();
    if seen_tui.get("maxInlineImages").map(String::as_str) != Some("0") {
        missing.push("tui.maxInlineImages != 0");
    }
    if seen_tui.get("resizeScrollback").map(String::as_str) != Some("rebuild") {
        missing.push("tui.resizeScrollback != rebuild");
    }
    if seen_display.get("collapseCompacted").map(String::as_str) != Some("false") {
        missing.push("display.collapseCompacted != false");
    }
    missing
}

pub fn decide_omp_overlay(content: Option<&str>) -> Check {
    let Some(raw) = content else {
        return Check::skip(
            "omp_overlay",
            "no on-disk overlay (only the embedded copy exists)",
        );
    };
    let missing = overlay_missing_keys(raw);
    if missing.is_empty() {
        Check::pass("omp_overlay", "on-disk overlay carries the approved pins")
    } else {
        Check::fail(
            "omp_overlay",
            format!("on-disk overlay wrong: {}", missing.join("; ")),
        )
    }
}

/// (mode, uid) for a path, if it exists.
#[derive(Debug, Clone, Copy)]
pub struct DirState {
    pub mode: u32,
    pub uid: u32,
}

#[derive(Debug, Clone)]
pub struct RunLayoutProbe {
    pub root: Option<DirState>,
    pub sessions: Option<DirState>,
    pub runner: Option<DirState>,
    pub sock: Option<DirState>,
    pub cur_uid: u32,
}

fn dir_state(path: &Path) -> Option<DirState> {
    std::fs::metadata(path).ok().map(|m| DirState {
        mode: m.permissions().mode() & 0o777,
        uid: m.uid(),
    })
}

/// The runner socket path under a run root: the production bind site
/// (`kb-termd`, `ensure_layout`) is `<run-dir>/runner/runner.sock` —
/// the socket-permission check must probe exactly this file.
pub fn runner_socket_path(root: &Path) -> PathBuf {
    root.join("runner").join("runner.sock")
}

pub fn decide_run_layout(probe: &RunLayoutProbe) -> Check {
    let id = "run_layout";
    let tmpfiles_hint = "sudo systemd-tmpfiles --create";
    let Some(root) = probe.root else {
        return Check::fail(id, "run layout missing").with_fix(tmpfiles_hint);
    };
    let Some(sessions) = probe.sessions else {
        return Check::fail(id, "run layout missing s/").with_fix(tmpfiles_hint);
    };
    let Some(runner) = probe.runner else {
        return Check::fail(id, "run layout missing runner/").with_fix(tmpfiles_hint);
    };
    let mut problems: Vec<String> = Vec::new();
    if root.mode != 0o755 {
        problems.push(format!("/run/kb-term mode {:04o} want 0755", root.mode));
    }
    if sessions.mode != 0o700 {
        problems.push(format!(
            "/run/kb-term/s mode {:04o} want 0700",
            sessions.mode
        ));
    }
    if !(runner.mode == 0o750 || runner.mode == 0o700) {
        problems.push(format!(
            "/run/kb-term/runner mode {:04o} want 0750 or 0700",
            runner.mode
        ));
    }
    if let Some(sock) = probe.sock {
        if sock.mode != 0o600 {
            problems.push(format!("runner.sock mode {:04o} want 0600", sock.mode));
        }
    }
    for (what, st) in [("run", &root), ("s/", &sessions), ("runner/", &runner)] {
        if st.uid != probe.cur_uid {
            problems.push(format!("{what} owned by wrong uid"));
        }
    }
    if let Some(sock) = probe.sock {
        if sock.uid != probe.cur_uid {
            problems.push("runner.sock owned by wrong uid".to_string());
        }
    }
    if problems.is_empty() {
        Check::pass(id, "run layout modes and ownership are right")
    } else {
        Check::fail(id, problems.join("; ")).with_fix(tmpfiles_hint)
    }
}

/// Probe the run layout under `root` (the socket is the real
/// production path `runner/runner.sock`).
pub fn probe_run_layout_at(root: &Path) -> RunLayoutProbe {
    let cur_uid = std::fs::metadata("/proc/self")
        .map(|m| m.uid())
        .unwrap_or(0);
    RunLayoutProbe {
        root: dir_state(root),
        sessions: dir_state(&root.join("s")),
        runner: dir_state(&root.join("runner")),
        sock: dir_state(&runner_socket_path(root)),
        cur_uid,
    }
}

fn probe_run_layout() -> RunLayoutProbe {
    probe_run_layout_at(Path::new(RUN_LAYOUT_ROOT))
}

/// `$SHELL -lc env` names: `None` when `$SHELL` is unset or the shell
/// cannot run. Advisory only: production panes run under the non-login
/// `/bin/sh -c` (no profile is sourced). This probe reports what the
/// operator's own login shell would expose, so a WARN here means "your
/// login shell sets outer-terminal vars", not "a pane would inherit
/// them" — the wrapper's server-env defence handles the pane path.
pub fn probe_login_env(shell: &str) -> Option<Vec<String>> {
    let (ok, stdout, _) = run_with_timeout(
        Path::new(shell),
        &["-lc", "env"],
        &allowlisted_env(),
        Duration::from_secs(5),
    )?;
    if !ok {
        return None;
    }
    Some(
        stdout
            .lines()
            .filter_map(|l| l.split('=').next())
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .collect(),
    )
}

pub const POSIX_SHELLS: &[&str] = &["bash", "zsh", "sh", "dash", "ksh"];

pub fn decide_login_env(shell: Option<&str>, forbidden: &[String], shell_ok: bool) -> Check {
    let id = "login_env";
    let Some(shell) = shell else {
        return Check::skip(id, "$SHELL unset");
    };
    let mut notes: Vec<String> = Vec::new();
    if !forbidden.is_empty() {
        notes.push(format!(
            "login shell sets outer-terminal vars (advisory; panes use non-login /bin/sh -c): {}",
            forbidden.join(", ")
        ));
    }
    if !shell_ok {
        notes.push(format!(
            "shell {shell} is not POSIX (wrapper is POSIX-only)"
        ));
    }
    if notes.is_empty() {
        Check::pass(id, "login env is clean")
    } else {
        Check::warn(id, notes.join("; "))
    }
}

/// The login-env check from a probe result: a probe failure (`None`)
/// is SKIP, never a false PASS — the machine may have a broken login
/// env exactly when the shell cannot run.
pub fn login_env_check(shell: &str, names: Option<&[String]>) -> Check {
    let Some(names) = names else {
        return Check::skip("login_env", "$SHELL could not be run as a login shell");
    };
    let forbidden: Vec<String> = names
        .iter()
        .filter(|n| crate::profiles::env::is_forbidden_name(n.as_str()))
        .cloned()
        .collect();
    let base = Path::new(shell)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let shell_ok = POSIX_SHELLS.contains(&base.as_str());
    decide_login_env(Some(shell), &forbidden, shell_ok)
}

// ------------------------------------------------- boot enablement + runner env

/// The host facts the boot-enablement and runner-env probes read, behind a
/// seam so tests inject systemd and `/proc` instead of touching the real host.
pub trait HostProbe {
    /// `systemctl --user <args>`: `(exit ok, stdout, stderr)`, or `None`
    /// when systemd cannot be asked at all (no binary, timeout).
    fn systemctl_user(&self, args: &[&str]) -> Option<(bool, String, String)>;
    /// Every process visible as `(pid, comm, owner uid)`.
    fn processes(&self) -> Vec<(u32, String, Option<u32>)>;
    /// The doctor's own uid.
    fn my_uid(&self) -> Option<u32>;
    /// `/proc/<pid>/environ` bytes, when readable.
    fn read_environ(&self, pid: u32) -> Option<Vec<u8>>;
    /// Whether the user manager outlives the last login (`loginctl
    /// enable-linger`); `None` when logind cannot be asked.
    fn lingers(&self) -> Option<bool> {
        None
    }
}

/// The real host.
pub struct RealHost;

impl HostProbe for RealHost {
    fn systemctl_user(&self, args: &[&str]) -> Option<(bool, String, String)> {
        let exe = ["/usr/bin/systemctl", "/bin/systemctl"]
            .iter()
            .map(Path::new)
            .find(|p| is_executable(p))?;
        let env: Vec<(String, String)> = current_env()
            .into_iter()
            .filter(|(k, _)| {
                matches!(
                    k.as_str(),
                    "PATH" | "HOME" | "XDG_RUNTIME_DIR" | "DBUS_SESSION_BUS_ADDRESS"
                )
            })
            .collect();
        let mut full = vec!["--user"];
        full.extend_from_slice(args);
        run_with_timeout(exe, &full, &env, Duration::from_secs(5))
    }

    fn processes(&self) -> Vec<(u32, String, Option<u32>)> {
        let Ok(rd) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        rd.flatten()
            .filter_map(|entry| {
                let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
                let comm = std::fs::read_to_string(entry.path().join("comm")).ok()?;
                let uid = std::fs::metadata(entry.path()).map(|m| m.uid()).ok();
                Some((pid, comm.trim().to_string(), uid))
            })
            .collect()
    }

    fn my_uid(&self) -> Option<u32> {
        std::fs::metadata("/proc/self").map(|m| m.uid()).ok()
    }

    fn read_environ(&self, pid: u32) -> Option<Vec<u8>> {
        std::fs::read(format!("/proc/{pid}/environ")).ok()
    }

    fn lingers(&self) -> Option<bool> {
        let exe = ["/usr/bin/loginctl", "/bin/loginctl"]
            .iter()
            .map(Path::new)
            .find(|p| is_executable(p))?;
        let uid = self.my_uid()?.to_string();
        let args = ["show-user", &uid, "-p", "Linger", "--value"];
        let (ok, stdout, _) =
            run_with_timeout(exe, &args, &allowlisted_env(), Duration::from_secs(5))?;
        parse_linger(&stdout).filter(|_| ok)
    }
}

/// logind's `Linger` property.
pub fn parse_linger(stdout: &str) -> Option<bool> {
    match stdout.trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

/// What a logout does to the terminals, with the command that changes it. Both
/// are fine: a laptop may want the one, a server needs the other.
pub fn logout_check(host: &dyn HostProbe) -> Check {
    let id = "logout";
    match host.lingers() {
        Some(true) => Check::pass(
            id,
            "Terminals keep running when you log out. To change it: loginctl disable-linger",
        ),
        Some(false) => Check::pass(
            id,
            "Terminals end when you log out. To keep them running: loginctl enable-linger",
        ),
        None => Check::skip(
            id,
            "cannot ask whether terminals end when you log out (loginctl)",
        ),
    }
}

/// `systemctl --user is-enabled kb-termd.service` state word
/// (`enabled`, `static`, `disabled`, ...); `None` when systemd cannot be
/// asked. The state is read from stdout even on a non-zero exit.
pub fn probe_termd_enabled_with(host: &dyn HostProbe) -> Option<String> {
    let (_, stdout, _) = host.systemctl_user(&["is-enabled", "kb-termd.service"])?;
    first_line(&stdout)
}

/// [`probe_termd_enabled_with`] on the real host.
pub fn probe_termd_enabled() -> Option<String> {
    probe_termd_enabled_with(&RealHost)
}

/// kb-termd must be enabled so it starts after a reboot. A `static`
/// unit (no `[Install]` section) or a `disabled` one does not.
pub fn decide_termd_enabled(state: Option<&str>) -> Check {
    let id = "termd_enabled";
    let fix = "systemctl --user enable --now kb-termd.service";
    match state.map(str::trim) {
        None => Check::skip(id, "cannot ask the systemd user manager (systemctl --user)"),
        Some("enabled")
        | Some("enabled-runtime")
        | Some("alias")
        | Some("linked")
        | Some("linked-runtime") => Check::pass(id, "kb-termd.service is enabled (starts on boot)"),
        Some(other) => Check::warn(
            id,
            format!("kb-termd.service is `{other}`: it will not start after a reboot"),
        )
        .with_fix(fix),
    }
}

/// The runner's pid. The unit's `MainPID` is authoritative: when systemd
/// answers, `MainPID=0` means the unit is not running and NO process is
/// guessed (a stray same-uid `kb-termd` is not the unit's runner). Only when
/// systemd cannot be asked (no `systemctl`, a failed or garbled answer) does
/// the `/proc` scan run, over this uid's processes named `kb-termd`; it
/// refuses to pick one when several match.
pub fn probe_runner_pid_with(host: &dyn HostProbe) -> Option<u32> {
    if let Some((true, out, _)) =
        host.systemctl_user(&["show", "-p", "MainPID", "--value", "kb-termd.service"])
    {
        if let Some(pid) = first_line(&out).and_then(|l| l.parse::<u32>().ok()) {
            return (pid > 0).then_some(pid);
        }
    }
    let me = host.my_uid()?;
    let mut found = host
        .processes()
        .into_iter()
        .filter(|(_, comm, uid)| comm == "kb-termd" && *uid == Some(me))
        .map(|(pid, _, _)| pid);
    let first = found.next()?;
    // Two candidates: ambiguous, so say nothing rather than read the wrong env.
    found.next().is_none().then_some(first)
}

/// [`probe_runner_pid_with`] on the real host.
pub fn probe_runner_pid() -> Option<u32> {
    probe_runner_pid_with(&RealHost)
}

/// Parse a `/proc/<pid>/environ` blob (NUL-separated `K=V`).
pub fn parse_environ(raw: &[u8]) -> Vec<(String, String)> {
    raw.split(|b| *b == 0)
        .filter_map(|kv| {
            let kv = String::from_utf8_lossy(kv);
            let (k, v) = kv.split_once('=')?;
            (!k.is_empty()).then(|| (k.to_string(), v.to_string()))
        })
        .collect()
}

/// The runner's own environment (what its panes inherit), or `None`
/// when it is not running or `/proc/<pid>/environ` is unreadable.
pub fn probe_runner_env_with(host: &dyn HostProbe) -> Option<Vec<(String, String)>> {
    let pid = probe_runner_pid_with(host)?;
    Some(parse_environ(&host.read_environ(pid)?))
}

/// [`probe_runner_env_with`] on the real host.
pub fn probe_runner_env() -> Option<Vec<(String, String)>> {
    probe_runner_env_with(&RealHost)
}

/// Resolve `name` on a `PATH` string only (no `~/.local/bin` fallback:
/// a pane's shell gets exactly the runner's PATH).
pub fn resolve_on_path(name: &str, path: &str) -> Option<PathBuf> {
    path.split(':')
        .filter(|p| !p.is_empty())
        .map(|p| PathBuf::from(p).join(name))
        .find(|c| c.is_file() && is_executable(c))
}

/// True when both paths name the same file (symlinks followed). When either
/// cannot be canonicalised the paths are compared as written.
fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

const ENV_DROPIN_FIX: &str = "write ~/.config/systemd/user/kb-termd.service.d/env.conf with Environment=PATH=... and Environment=KB_SESSIONS_DIR=..., then systemctl --user daemon-reload && systemctl --user restart kb-termd.service (see docs/kb-term-install.md)";

/// Checks against the RUNNER's environment (what every pane inherits),
/// not the shell doctor runs in. `harnesses` pairs each harness binary
/// name with where doctor's own shell finds it (`None` = not installed).
/// `env == None` is a single SKIP (runner not running / unreadable).
pub fn decide_runner_env(
    env: Option<&[(String, String)]>,
    harnesses: &[(String, Option<PathBuf>)],
) -> Vec<Check> {
    let Some(env) = env else {
        return vec![Check::skip(
            "runner_env",
            "kb-termd is not running or its environment is unreadable",
        )];
    };
    let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let mut out = Vec::new();
    match get("KB_SESSIONS_DIR") {
        Some(v) if !v.is_empty() => out.push(Check::pass(
            "runner_env_sessions_dir",
            "KB_SESSIONS_DIR is set in the runner environment",
        )),
        _ => out.push(
            Check::fail(
                "runner_env_sessions_dir",
                "KB_SESSIONS_DIR is unset in the runner environment: capture and beat hooks silently no-op in SPA-launched sessions",
            )
            .with_fix(ENV_DROPIN_FIX),
        ),
    }
    let path = get("PATH").unwrap_or("");
    match resolve_on_path("kb", path) {
        Some(p) => out.push(Check::pass(
            "runner_env_kb",
            format!("kb resolves on the runner PATH ({})", p.display()),
        )),
        None => out.push(
            Check::warn("runner_env_kb", "kb is not on the runner PATH").with_fix(ENV_DROPIN_FIX),
        ),
    }
    for (name, local) in harnesses {
        let id = format!("runner_env_harness_{name}");
        match (resolve_on_path(name, path), local) {
            // Both resolve, to different files: a pane launches the runner's
            // copy, not the one the operator's shell (and `--version`) sees.
            // Canonicalised, so a symlink to the same file is the same binary.
            // WARN, not FAIL: a deliberate pin can look the same.
            (Some(p), Some(l)) if !same_file(&p, l) => out.push(
                Check::warn(
                    id,
                    format!(
                        "{name} resolves to {} for kb-term panes but to {} in your shell: panes run a different binary",
                        p.display(),
                        l.display()
                    ),
                )
                .with_fix(format!(
                    "put the directory your shell resolves {name} from first in the PATH of the kb-termd drop-in (re-run the installer to print it in your shell's order). {ENV_DROPIN_FIX}"
                )),
            ),
            (Some(p), _) => out.push(Check::pass(
                id,
                format!("{name} resolves on the runner PATH ({})", p.display()),
            )),
            // WARN, not FAIL: the runner itself works, and only a launch of
            // THIS harness would exit 127. Doctor cannot know which
            // harnesses the operator launches, and a FAIL for every
            // installed-but-unused one made a healthy host exit 1.
            (None, Some(l)) => out.push(
                Check::warn(
                    id,
                    format!(
                        "{name} is at {} for your shell but not on the runner PATH: launching it from the terminal would exit 127",
                        l.display()
                    ),
                )
                .with_fix(ENV_DROPIN_FIX),
            ),
            (None, None) => {}
        }
    }
    out
}

// ---------------------------------------------------------------- driver

/// Each harness binary name paired with where doctor's own shell finds it.
fn local_harness_bins() -> Vec<(String, Option<PathBuf>)> {
    crate::profiles::HARNESSES
        .iter()
        .map(|n| {
            let bin = crate::profiles::table::row(n).map(|r| r.bin).unwrap_or(*n);
            (bin.to_string(), harness_bin_path(bin))
        })
        .collect()
}

/// The checks that read host state through a [`HostProbe`]: boot enablement
/// then the runner's own environment. `run_checks` calls this with the real
/// host; tests call it with a fake.
pub fn host_state_checks(
    host: &dyn HostProbe,
    harnesses: &[(String, Option<PathBuf>)],
) -> Vec<Check> {
    let mut checks = vec![decide_termd_enabled(
        probe_termd_enabled_with(host).as_deref(),
    )];
    checks.extend(decide_runner_env(
        probe_runner_env_with(host).as_deref(),
        harnesses,
    ));
    checks
}

/// Whether a new terminal's programs can open a window on the desk of this
/// machine. Names and the source only: no value is ever printed.
pub fn desktop_check(host: &dyn HostProbe) -> Check {
    use crate::runner::desktop;
    let id = "desktop";
    // Without a running `kb-termd` only the user manager and the sockets speak.
    let env = probe_runner_env_with(host).unwrap_or_else(|| {
        let mut own = current_env();
        own.retain(|(k, _)| k == "XDG_RUNTIME_DIR");
        own
    });
    let off = env
        .iter()
        .any(|(k, v)| k == desktop::SWITCH_ENV && desktop::switched_off(v));
    if off {
        return Check::skip(
            id,
            format!(
                "windows on the desk are switched off ({})",
                desktop::SWITCH_ENV
            ),
        );
    }
    let block = host
        .systemctl_user(&["show-environment"])
        .filter(|(ok, _, _)| *ok)
        .map(|(_, stdout, _)| stdout);
    match desktop::for_doctor(block.as_deref(), &env) {
        Some(desk) => Check::pass(
            id,
            format!(
                "a desk was found in {}; a terminal started now gets {}",
                desk.source.as_str(),
                desk.names()
            ),
        ),
        None => Check::skip(
            id,
            "no desk was found, so a program in a terminal opens no window (as it should be on a server; else see \"Windows on the desk\" in the kb-term docs)",
        ),
    }
}

/// Whether the agent of a new terminal can have a browser: which one was found,
/// or what is missing. `proc` is `/proc`.
pub fn browser_check(host: &dyn HostProbe, proc: &Path) -> Check {
    use crate::runner::browser::find;
    let id = "browser";
    let env = probe_runner_env_with(host).unwrap_or_else(current_env);
    let var = |name: &str| {
        env.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
            .filter(|v| !v.is_empty())
    };
    let on = var("KB_TERM_BROWSER").is_some_and(|v| !crate::runner::desktop::switched_off(v));
    let named = var("KB_TERM_BROWSER_BIN").map(Path::new);
    let path = var("PATH").unwrap_or_default();
    let say = |good: bool, words: String| match (on, good) {
        (true, true) => Check::pass(id, words),
        (true, false) => Check::warn(id, words),
        (false, _) => Check::skip(id, format!("switched off (KB_TERM_BROWSER); {words}")),
    };
    match find::look(named, path, proc, &[]) {
        None => say(
            false,
            match named {
                Some(named) => format!(
                    "no browser: {} (KB_TERM_BROWSER_BIN) does not start or is no Chromium",
                    named.display()
                ),
                None => format!(
                    "no browser: none of {} is on the PATH of the runner; install Chromium or name one with KB_TERM_BROWSER_BIN",
                    find::NAMES.join(", ")
                ),
            },
        ),
        Some(found) if found.sandbox == find::Sandbox::No => say(
            false,
            format!(
                "{} at {}, but it cannot use its sandbox on this machine (user namespaces are off, or this is root), and kb never starts it without",
                found.program,
                found.path.display()
            ),
        ),
        Some(found) if found.sandbox == find::Sandbox::Unsure => say(
            false,
            format!(
                "{} at {}, but AppArmor on this machine lets only the programs it knows use a sandbox: if no browser starts, take the package of the system or of Google",
                found.program,
                found.path.display()
            ),
        ),
        Some(found) => say(
            true,
            format!("{} at {}", found.program, found.path.display()),
        ),
    }
}

/// Where the OOM daemon looks for prekill hooks (systemd-oomd, varlink hook
/// directory). Reported only; installing a hook is a separate, optional step.
pub const OOMD_PREKILL_HOOK_DIR: &str = "/run/systemd/oomd.prekill.hook";

/// What the memory checks read (BPH-S1). Everything is a file read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemorySubstrateProbe {
    /// `user.slice/memory.pressure` is readable.
    pub user_slice_psi: bool,
    /// Live holders found (sockets under `<run>/s`).
    pub holders: usize,
    /// How many of those had a readable `memory.current`.
    pub holders_readable: usize,
    /// Directories under `<run>/s` holding an `exit.json`.
    pub exit_records: usize,
    /// Entries in the prekill hook directory; `None` when it is absent.
    pub prekill_hooks: Option<usize>,
}

/// Read the memory substrate. `runner_pid` locates the runner's cgroup, and the
/// holder units are looked for from there as the runner does it.
pub fn probe_memory_substrate(
    roots: &crate::runner::memory::Roots,
    run_root: &Path,
    runner_pid: Option<u32>,
    hook_dir: &Path,
) -> MemorySubstrateProbe {
    let mut probe = MemorySubstrateProbe {
        user_slice_psi: std::fs::read_to_string(roots.cgroup.join("user.slice/memory.pressure"))
            .is_ok(),
        ..Default::default()
    };
    let parent = runner_pid.and_then(|pid| {
        let text = std::fs::read_to_string(roots.proc.join(pid.to_string()).join("cgroup")).ok()?;
        let rel = crate::runner::memory::parse_cgroup_path(&text)?;
        Path::new(&rel).parent().map(|p| roots.cgroup.join(p))
    });
    if let Ok(rd) = std::fs::read_dir(run_root.join("s")) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(id) = name.strip_suffix(".sock") {
                probe.holders += 1;
                let readable = parent
                    .as_ref()
                    .and_then(|p| crate::runner::memory::holder_dir_in(p, id))
                    .is_some_and(|dir| std::fs::read_to_string(dir.join("memory.current")).is_ok());
                if readable {
                    probe.holders_readable += 1;
                }
            } else if entry
                .path()
                .join(crate::runner::records::EXIT_FILE)
                .is_file()
            {
                probe.exit_records += 1;
            }
        }
    }
    probe.prekill_hooks = std::fs::read_dir(hook_dir).ok().map(|rd| rd.count());
    probe
}

/// The memory rows of `doctor`. None of them can FAIL: each describes an
/// optional capability, and an absent one only turns a feature off.
pub fn decide_memory_substrate(probe: &MemorySubstrateProbe) -> Vec<Check> {
    let psi = if probe.user_slice_psi {
        Check::pass("memory_psi", "user.slice memory pressure is readable")
    } else {
        Check::skip(
            "memory_psi",
            "user.slice memory.pressure is not readable (no cgroup v2 or no PSI)",
        )
    };
    let holder = if probe.holders == 0 {
        Check::skip("holder_cgroup", "no live terminals to read")
    } else if probe.holders_readable == probe.holders {
        Check::pass(
            "holder_cgroup",
            format!("{} holder cgroup(s) readable", probe.holders),
        )
    } else {
        Check::warn(
            "holder_cgroup",
            format!(
                "{} of {} holder cgroup(s) readable: memory columns will read n/a",
                probe.holders_readable, probe.holders
            ),
        )
        .with_fix("run kb-termd as a systemd user unit with cgroup v2 delegation")
    };
    let records = Check::pass(
        "exit_records",
        format!(
            "{} exit record(s) under the runtime directory",
            probe.exit_records
        ),
    );
    let hook = match probe.prekill_hooks {
        Some(n) => Check::pass(
            "oomd_prekill_hook",
            format!("prekill hook directory present ({n} entr{})", if n == 1 { "y" } else { "ies" }),
        ),
        None => Check::skip(
            "oomd_prekill_hook",
            "no oomd prekill hook installed (optional; an OOM kill is then recorded after the fact)",
        ),
    };
    vec![psi, holder, records, hook]
}

/// What the unit drop-ins say (BPH-S1): file names, never contents.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitDropinProbe {
    /// Drop-ins whose `ExecStopPost` runs `kb-term kill`/`kb-term reap`.
    pub reap_guards: Vec<String>,
    /// Drop-ins that set `ManagedOOMPreference=avoid`.
    pub avoid_oom: Vec<String>,
}

/// The per-user drop-in directory of the terminal unit template.
pub fn unit_dropin_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home_dir().map(|h| h.join(".config")))?;
    Some(base.join("systemd/user/kb-term@.service.d"))
}

/// Scan `*.conf` files of a drop-in directory. Comment lines are ignored.
/// A missing directory is an empty probe.
pub fn probe_unit_dropins(dir: &Path) -> UnitDropinProbe {
    let mut probe = UnitDropinProbe::default();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return probe;
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "conf"))
        .collect();
    files.sort();
    for path in files {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let file = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (mut reap, mut avoid) = (false, false);
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some((key, value)) = line.split_once('=') {
                let key = key.trim();
                let value = value.trim();
                if key == "ExecStopPost"
                    && (value.contains("kb-term kill") || value.contains("kb-term reap"))
                {
                    reap = true;
                }
                if key == "ManagedOOMPreference" && value == "avoid" {
                    avoid = true;
                }
            }
        }
        if reap {
            probe.reap_guards.push(file.clone());
        }
        if avoid {
            probe.avoid_oom.push(file);
        }
    }
    probe
}

/// The drop-in rows of `doctor`. The shipped unit has `OnFailure=` writing
/// the exit record; a drop-in that reaps the terminal in `ExecStopPost` runs
/// first and deletes the very session directory the record is written into,
/// so a paused or killed terminal would lose its cause and its resume
/// identity. That is a WARN. `ManagedOOMPreference=avoid` is only an INFO row
/// (reported, never failing; it sits on the neutral SKIP status).
pub fn decide_unit_dropins(probe: &UnitDropinProbe) -> Vec<Check> {
    let mut out = Vec::new();
    if probe.reap_guards.is_empty() {
        out.push(Check::pass(
            "host_reap_guard",
            "no unit drop-in reaps an abnormal exit before its record is written",
        ));
    } else {
        out.push(
            Check::warn(
                "host_reap_guard",
                format!(
                    "kb-term@.service.d/{} runs `kb-term kill` in ExecStopPost: it deletes the \
                    session directory before the exit record is written, so a killed or \
                    paused terminal loses its cause and cannot be resumed",
                    probe.reap_guards.join(", ")
                ),
            )
            .with_fix(
                "delete that drop-in under ~/.config/systemd/user/kb-term@.service.d/, then \
                 `systemctl --user daemon-reload`",
            ),
        );
    }
    if !probe.avoid_oom.is_empty() {
        out.push(Check::skip(
            "managed_oom_preference",
            format!(
                "INFO: kb-term@.service.d/{} sets ManagedOOMPreference=avoid; systemd-oomd \
                 then prefers other processes over terminals under pressure",
                probe.avoid_oom.join(", ")
            ),
        ));
    }
    out
}

// ---------------------------------------------------------- leftovers (BPH-S1)

/// What the leftover rows read: unit and socket names only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LeftoverProbe {
    /// `false` when systemd could not be asked (every unit row is SKIP).
    pub systemd_ok: bool,
    /// Ids of `kb-term@<id>.service` units in the failed state.
    pub failed_holders: Vec<String>,
    /// Ids of active `kb-term@<id>.service` units.
    pub active_holders: Vec<String>,
    /// Ids of active `kb-tap@<id>.service` units.
    pub active_taps: Vec<String>,
    /// Ids of `<run>/s/<id>.sock` files.
    pub sockets: Vec<String>,
    /// Active holders whose tmux pane is dead (the unit lingers).
    pub dead_pane_holders: Vec<String>,
}

/// The instance ids in `systemctl --user list-units --plain --no-legend`
/// output for `<prefix><id>.service` units. Anything else is ignored.
pub fn parse_unit_ids(text: &str, prefix: &str) -> Vec<String> {
    let mut ids: Vec<String> = text
        .lines()
        .filter_map(|l| {
            let name = l.split_whitespace().next()?.trim_start_matches('\u{25cf}');
            let name = if name.is_empty() {
                l.split_whitespace().nth(1)?
            } else {
                name
            };
            let id = name.strip_prefix(prefix)?.strip_suffix(".service")?;
            let ok = !id.is_empty()
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            ok.then(|| id.to_string())
        })
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// Read the leftovers. `pane_dead(id)` answers whether that holder's pane is
/// dead (`None` = could not ask); it is a seam so tests never run tmux.
pub fn probe_leftovers(
    host: &dyn HostProbe,
    run_root: &Path,
    pane_dead: &dyn Fn(&str) -> Option<bool>,
) -> LeftoverProbe {
    let units = |state: &str, pattern: &str| {
        host.systemctl_user(&[
            "list-units",
            "--plain",
            "--no-legend",
            "--no-pager",
            "--all",
            &format!("--state={state}"),
            pattern,
        ])
        .filter(|(ok, _, _)| *ok)
        .map(|(_, out, _)| out)
    };
    let mut probe = LeftoverProbe::default();
    let failed = units("failed", "kb-term@*.service");
    let holders = units("active", "kb-term@*.service");
    let taps = units("active", "kb-tap@*.service");
    if let (Some(f), Some(h), Some(t)) = (failed, holders, taps) {
        probe.systemd_ok = true;
        probe.failed_holders = parse_unit_ids(&f, "kb-term@");
        probe.active_holders = parse_unit_ids(&h, "kb-term@");
        probe.active_taps = parse_unit_ids(&t, "kb-tap@");
    }
    if let Ok(rd) = std::fs::read_dir(run_root.join("s")) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(id) = name.strip_suffix(".sock") {
                probe.sockets.push(id.to_string());
            }
        }
        probe.sockets.sort();
    }
    probe.dead_pane_holders = probe
        .active_holders
        .iter()
        .filter(|id| pane_dead(id) == Some(true))
        .cloned()
        .collect();
    probe
}

fn id_list(ids: &[String]) -> String {
    ids.join(", ")
}

/// The leftover rows of `doctor`: failed holders, orphan taps, sockets with
/// no live holder, and holders whose pane died while the unit lingers. Each
/// is a WARN naming the exact command, a PASS when there is none, and a SKIP
/// when systemd cannot be asked (never a guess).
pub fn decide_leftovers(probe: &LeftoverProbe) -> Vec<Check> {
    if !probe.systemd_ok {
        return [
            "failed_holders",
            "orphan_taps",
            "stale_sockets",
            "dead_pane_holders",
        ]
        .iter()
        .map(|id| {
            Check::skip(
                *id,
                "cannot ask the systemd user manager (systemctl --user)",
            )
        })
        .collect();
    }
    let mut out = Vec::new();
    if probe.failed_holders.is_empty() {
        out.push(Check::pass("failed_holders", "no failed kb-term@ unit"));
    } else {
        out.push(
            Check::warn(
                "failed_holders",
                format!("failed holder unit(s): {}", id_list(&probe.failed_holders)),
            )
            .with_fix("systemctl --user reset-failed 'kb-term@*.service'"),
        );
    }
    let orphans: Vec<String> = probe
        .active_taps
        .iter()
        .filter(|t| !probe.active_holders.contains(t))
        .cloned()
        .collect();
    if orphans.is_empty() {
        out.push(Check::pass(
            "orphan_taps",
            "every running tap has its holder",
        ));
    } else {
        out.push(
            Check::warn(
                "orphan_taps",
                format!("tap(s) running with no holder: {}", id_list(&orphans)),
            )
            .with_fix(format!(
                "systemctl --user stop {}",
                orphans
                    .iter()
                    .map(|i| format!("kb-tap@{i}.service"))
                    .collect::<Vec<_>>()
                    .join(" ")
            )),
        );
    }
    let stale: Vec<String> = probe
        .sockets
        .iter()
        .filter(|s| !probe.active_holders.contains(s))
        .cloned()
        .collect();
    if stale.is_empty() {
        out.push(Check::pass(
            "stale_sockets",
            "every holder socket has a live holder",
        ));
    } else {
        out.push(
            Check::warn(
                "stale_sockets",
                format!("socket(s) with no live holder: {}", id_list(&stale)),
            )
            .with_fix(format!(
                "rm {}",
                stale
                    .iter()
                    .map(|i| format!("/run/kb-term/s/{i}.sock"))
                    .collect::<Vec<_>>()
                    .join(" ")
            )),
        );
    }
    if probe.dead_pane_holders.is_empty() {
        out.push(Check::pass(
            "dead_pane_holders",
            "no holder with a dead pane",
        ));
    } else {
        out.push(
            Check::warn(
                "dead_pane_holders",
                format!(
                    "holder(s) whose pane is dead but whose unit lingers: {}",
                    id_list(&probe.dead_pane_holders)
                ),
            )
            .with_fix(format!(
                "kb-term kill {}",
                probe.dead_pane_holders.join(" ")
            )),
        );
    }
    out
}

/// Whether the pane of holder `id` is dead, asked of its own tmux server.
fn real_pane_dead(id: &str) -> Option<bool> {
    let tmux = tmux_bin_path();
    if !is_executable(&tmux) {
        return None;
    }
    let sock = format!("{RUN_LAYOUT_ROOT}/s/{id}.sock");
    let (ok, out, _) = run_with_timeout(
        &tmux,
        &["-S", &sock, "list-panes", "-a", "-F", "#{pane_dead}"],
        &allowlisted_env(),
        Duration::from_secs(3),
    )?;
    ok.then(|| out.lines().any(|l| l.trim() == "1"))
}

/// Run every check against the real host state.
pub fn run_checks() -> Vec<Check> {
    let mut checks = Vec::new();
    // tmux
    let tmux = tmux_bin_path();
    let version = probe_tmux_version(&tmux);
    checks.push(decide_tmux_version(version.as_deref()));
    let (digest, sidecar) = probe_tmux_sha(&tmux);
    checks.push(decide_tmux_sha256(digest.as_deref(), sidecar.as_deref()));
    // tap
    let tap = tap_bin_path();
    let tap_found = is_executable(&tap);
    let tver = if tap_found {
        probe_tap_version(&tap)
    } else {
        None
    };
    checks.push(decide_tap_binary(tap_found, tver.as_deref()));
    checks.push(decide_tap_version(
        tver.as_deref(),
        crate::version::own_version(),
    ));
    let pins = if tap_found {
        probe_tap_pins(&tap)
    } else {
        None
    };
    checks.push(decide_xterm_pins(pins.as_deref()));
    // harnesses: probe what the runner launches when its PATH is readable
    let runner_path =
        probe_runner_env().and_then(|e| e.into_iter().find(|(k, _)| k == "PATH").map(|(_, v)| v));
    for name in crate::profiles::HARNESSES {
        let known_good = KNOWN_GOOD.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
        let experimental = crate::profiles::table::row(name)
            .map(|r| r.experimental)
            .unwrap_or(false);
        let (probe, source) = probe_harness_via(name, runner_path.as_deref());
        checks.push(with_probe_source(
            decide_harness_probe(name, &probe, known_good, experimental),
            source,
        ));
    }
    // omp overlay
    let overlay = overlay_path();
    let content = std::fs::read_to_string(&overlay).ok();
    checks.push(decide_omp_overlay(content.as_deref()));
    // run layout
    checks.push(decide_run_layout(&probe_run_layout()));
    // login env
    match std::env::var("SHELL").ok() {
        None => checks.push(decide_login_env(None, &[], false)),
        Some(shell) => {
            // A failed probe is SKIP (the machine may have a broken
            // login env exactly when the shell cannot run); it must
            // never be masked as a clean PASS by an empty name list.
            let names = probe_login_env(&shell);
            checks.push(login_env_check(&shell, names.as_deref()));
        }
    }
    // boot enablement + the runner's own environment
    checks.extend(host_state_checks(&RealHost, &local_harness_bins()));
    checks.push(logout_check(&RealHost));
    checks.push(desktop_check(&RealHost));
    checks.push(browser_check(&RealHost, Path::new("/proc")));
    // memory substrate (BPH-S1)
    checks.extend(decide_memory_substrate(&probe_memory_substrate(
        &crate::runner::memory::Roots::system(),
        Path::new(RUN_LAYOUT_ROOT),
        probe_runner_pid(),
        Path::new(OOMD_PREKILL_HOOK_DIR),
    )));
    // unit drop-ins (BPH-S1)
    let dropins = unit_dropin_dir()
        .map(|d| probe_unit_dropins(&d))
        .unwrap_or_default();
    checks.extend(decide_unit_dropins(&dropins));
    // leftovers (BPH-S1)
    checks.extend(decide_leftovers(&probe_leftovers(
        &RealHost,
        Path::new(RUN_LAYOUT_ROOT),
        &real_pane_dead,
    )));
    checks
}

/// Run doctor and print the report; returns the process exit code.
pub fn run(json: bool, strict: bool) -> i32 {
    let checks = run_checks();
    if json {
        println!("{}", to_json(&checks));
    } else {
        print!("{}", render_human(&checks));
    }
    exit_code(&checks, strict)
}

#[cfg(test)]
mod memory_substrate_tests {
    use super::*;

    #[test]
    fn the_probe_reads_files_only_and_counts_records() {
        let root = tempfile::tempdir().unwrap();
        let cg = root.path().join("cg");
        let proc = root.path().join("proc");
        let run = root.path().join("run");
        std::fs::create_dir_all(cg.join("user.slice/app/kb-term@aaaa1111.service")).unwrap();
        std::fs::write(cg.join("user.slice/memory.pressure"), "some avg10=0.00\n").unwrap();
        std::fs::write(
            cg.join("user.slice/app/kb-term@aaaa1111.service/memory.current"),
            "1\n",
        )
        .unwrap();
        let own = cg.join(r"user.slice/app/app-kb\x2dterm.slice/kb-term@dddd4444.service");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("memory.current"), "1\n").unwrap();
        std::fs::create_dir_all(proc.join("77")).unwrap();
        std::fs::write(
            proc.join("77/cgroup"),
            "0::/user.slice/app/kb-termd.service\n",
        )
        .unwrap();
        std::fs::create_dir_all(run.join("s/bbbb2222")).unwrap();
        std::fs::write(run.join("s/bbbb2222/exit.json"), "{}").unwrap();
        std::fs::write(run.join("s/aaaa1111.sock"), "").unwrap();
        std::fs::write(run.join("s/cccc3333.sock"), "").unwrap();
        std::fs::write(run.join("s/dddd4444.sock"), "").unwrap();
        let roots = crate::runner::memory::Roots {
            proc,
            cgroup: cg,
            block: root.path().join("block"),
        };
        let probe = probe_memory_substrate(&roots, &run, Some(77), &root.path().join("nohooks"));
        assert!(probe.user_slice_psi);
        assert_eq!(probe.holders, 3);
        assert_eq!(probe.holders_readable, 2);
        assert_eq!(probe.exit_records, 1);
        assert_eq!(probe.prekill_hooks, None);
        let checks = decide_memory_substrate(&probe);
        let status = |id: &str| checks.iter().find(|c| c.id == id).unwrap().status;
        assert_eq!(status("memory_psi"), CheckStatus::Pass);
        assert_eq!(status("holder_cgroup"), CheckStatus::Warn);
        assert_eq!(status("exit_records"), CheckStatus::Pass);
        assert_eq!(status("oomd_prekill_hook"), CheckStatus::Skip);
        // None of the rows can fail a doctor run.
        assert!(checks.iter().all(|c| c.status != CheckStatus::Fail));
    }

    #[test]
    fn nothing_readable_is_skip_not_fail() {
        let checks = decide_memory_substrate(&MemorySubstrateProbe::default());
        assert!(checks.iter().all(|c| c.status != CheckStatus::Fail));
        assert_eq!(checks.len(), 4);
    }
}

#[cfg(test)]
mod unit_dropin_tests {
    use super::*;

    fn write(dir: &Path, name: &str, body: &str) {
        std::fs::write(dir.join(name), body).unwrap();
    }

    #[test]
    fn a_reaping_exec_stop_post_warns_and_names_the_file() {
        let d = tempfile::tempdir().unwrap();
        write(
            d.path(),
            "reap-on-abnormal-exit.conf",
            "[Service]\nExecStopPost=/bin/sh -c 'sleep 1; %h/.local/bin/kb-term kill %i'\n",
        );
        write(d.path(), "budget.conf", "[Service]\nMemoryHigh=16%\n");
        let probe = probe_unit_dropins(d.path());
        assert_eq!(probe.reap_guards, vec!["reap-on-abnormal-exit.conf"]);
        assert!(probe.avoid_oom.is_empty());
        let checks = decide_unit_dropins(&probe);
        let c = checks.iter().find(|c| c.id == "host_reap_guard").unwrap();
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("reap-on-abnormal-exit.conf"));
        assert!(c.fix.as_deref().unwrap().contains("delete"));
    }

    #[test]
    fn comments_and_unrelated_drop_ins_do_not_warn() {
        let d = tempfile::tempdir().unwrap();
        write(
            d.path(),
            "old.conf",
            "# ExecStopPost=kb-term kill %i\n[Service]\nExecStopPost=/bin/true\n",
        );
        let checks = decide_unit_dropins(&probe_unit_dropins(d.path()));
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].status, CheckStatus::Pass);
        // A missing directory is the same as an empty one.
        let none = probe_unit_dropins(&d.path().join("absent"));
        assert_eq!(none, UnitDropinProbe::default());
    }

    #[test]
    fn managed_oom_preference_avoid_is_an_info_row_that_never_fails() {
        let d = tempfile::tempdir().unwrap();
        write(
            d.path(),
            "budget.conf",
            "[Service]\nManagedOOMPreference=avoid\nOOMPolicy=continue\n",
        );
        let probe = probe_unit_dropins(d.path());
        assert_eq!(probe.avoid_oom, vec!["budget.conf"]);
        let checks = decide_unit_dropins(&probe);
        let c = checks
            .iter()
            .find(|c| c.id == "managed_oom_preference")
            .unwrap();
        assert_eq!(c.status, CheckStatus::Skip);
        assert!(c.detail.starts_with("INFO"));
        assert_eq!(exit_code(&checks, true), 0);
    }

    #[test]
    fn unit_ids_parse_from_list_units_output_and_ignore_the_rest() {
        let text = "kb-term@ab12cd34.service loaded failed failed kb-term holder ab12cd34\n\
                    \u{25cf} kb-term@ef56.service loaded failed failed kb-term holder ef56\n\
                    kb-term@.service loaded inactive dead template\n\
                    kb-termd.service loaded active running runner\n\
                    kb-term@a/b.service loaded failed failed bad\n";
        assert_eq!(parse_unit_ids(text, "kb-term@"), vec!["ab12cd34", "ef56"]);
        assert!(parse_unit_ids("", "kb-term@").is_empty());
        assert_eq!(
            parse_unit_ids("kb-tap@ab12cd34.service loaded active running t", "kb-tap@"),
            vec!["ab12cd34"]
        );
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn no_leftovers_is_four_passes() {
        let probe = LeftoverProbe {
            systemd_ok: true,
            active_holders: ids(&["a1"]),
            active_taps: ids(&["a1"]),
            sockets: ids(&["a1"]),
            ..LeftoverProbe::default()
        };
        let checks = decide_leftovers(&probe);
        assert_eq!(checks.len(), 4);
        assert!(
            checks.iter().all(|c| c.status == CheckStatus::Pass),
            "{checks:?}"
        );
    }

    #[test]
    fn each_leftover_warns_with_the_exact_fix() {
        let probe = LeftoverProbe {
            systemd_ok: true,
            failed_holders: ids(&["f1"]),
            active_holders: ids(&["a1", "d1"]),
            active_taps: ids(&["a1", "o1"]),
            sockets: ids(&["a1", "d1", "s1"]),
            dead_pane_holders: ids(&["d1"]),
        };
        let checks = decide_leftovers(&probe);
        let get = |id: &str| checks.iter().find(|c| c.id == id).unwrap();
        for id in [
            "failed_holders",
            "orphan_taps",
            "stale_sockets",
            "dead_pane_holders",
        ] {
            assert_eq!(get(id).status, CheckStatus::Warn, "{id}");
        }
        assert!(get("failed_holders").detail.contains("f1"));
        assert_eq!(
            get("failed_holders").fix.as_deref(),
            Some("systemctl --user reset-failed 'kb-term@*.service'")
        );
        assert_eq!(
            get("orphan_taps").fix.as_deref(),
            Some("systemctl --user stop kb-tap@o1.service")
        );
        assert!(!get("orphan_taps").detail.contains("a1"));
        assert_eq!(
            get("stale_sockets").fix.as_deref(),
            Some("rm /run/kb-term/s/s1.sock")
        );
        assert_eq!(
            get("dead_pane_holders").fix.as_deref(),
            Some("kb-term kill d1")
        );
    }

    #[test]
    fn leftovers_skip_when_systemd_cannot_be_asked() {
        let checks = decide_leftovers(&LeftoverProbe::default());
        assert_eq!(checks.len(), 4);
        assert!(checks.iter().all(|c| c.status == CheckStatus::Skip));
    }

    #[test]
    fn the_leftover_probe_reads_units_sockets_and_asks_the_pane_seam() {
        struct H;
        impl HostProbe for H {
            fn systemctl_user(&self, args: &[&str]) -> Option<(bool, String, String)> {
                let a = args.join(" ");
                let out = if a.contains("--state=failed") {
                    "kb-term@f1.service loaded failed failed x\n"
                } else if a.contains("kb-term@*") {
                    "kb-term@a1.service loaded active running x\nkb-term@d1.service loaded active running x\n"
                } else {
                    "kb-tap@a1.service loaded active running x\nkb-tap@o1.service loaded active running x\n"
                };
                Some((true, out.to_string(), String::new()))
            }
            fn processes(&self) -> Vec<(u32, String, Option<u32>)> {
                Vec::new()
            }
            fn my_uid(&self) -> Option<u32> {
                None
            }
            fn read_environ(&self, _: u32) -> Option<Vec<u8>> {
                None
            }
        }
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("s")).unwrap();
        for n in ["a1.sock", "s1.sock", "a1"] {
            std::fs::write(d.path().join("s").join(n), "").unwrap();
        }
        let probe = probe_leftovers(&H, d.path(), &|id| Some(id == "d1"));
        assert!(probe.systemd_ok);
        assert_eq!(probe.failed_holders, ids(&["f1"]));
        assert_eq!(probe.active_taps, ids(&["a1", "o1"]));
        assert_eq!(probe.sockets, ids(&["a1", "s1"]));
        assert_eq!(probe.dead_pane_holders, ids(&["d1"]));
    }
}
