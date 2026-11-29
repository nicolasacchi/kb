//! `kb doctor --hooks` status-lane rows: are the two HOST-side pieces the
//! terminal status chips depend on installed, current, and feeding the
//! daemon? Pure diagnosis. Nothing here writes a file, spawns a process or
//! executes an artifact; the fix is printed text for the operator.
//!
//! * claude: the `statusLine` wrapper `kb-status-tee.sh` (settings are edited
//!   by hand; only `statusLine.command` is ever read from settings.json, and
//!   only the tee path is ever printed, never the wrapped command).
//! * omp: `kb-omp.ts`, symlinked by `install-omp-hooks.sh` to
//!   `<agent dir>/extensions/kb-memory.ts`.
//!
//! The reference copy is read from DISK (`<checkout>/plugins/kb-memory/hooks`),
//! never embedded: `plugins/` is in `.dockerignore`.
//!
//! The absent-harness case is a SKIP, not a WARN: this check set has no INFO
//! level and `--strict` never trips on SKIP.

use super::{CheckStatus, HookCheck};
use std::io::Read;
use std::path::{Path, PathBuf};

const TEE_NAME: &str = "kb-status-tee.sh";
const EXT_SRC_NAME: &str = "kb-omp.ts";
const EXT_INSTALLED_NAME: &str = "kb-memory.ts";
const INSTALL_OMP_NAME: &str = "install-omp-hooks.sh";
/// Cap on any artifact read for the content hash.
const READ_CAP: u64 = 4 * 1024 * 1024;

/// Where everything is looked up. Tests pass temp dirs.
#[derive(Debug, Clone, Default)]
pub(super) struct StatusLaneEnv {
    pub home: Option<PathBuf>,
    pub omp_agent_dir: Option<PathBuf>,
    /// `<checkout>/plugins/kb-memory/hooks`, when a checkout was found.
    pub reference_hooks_dir: Option<PathBuf>,
}

impl StatusLaneEnv {
    pub(super) fn from_env(repo: &Path) -> Self {
        fn var(name: &str) -> Option<PathBuf> {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        }
        let home = var("HOME");
        let omp_agent_dir = var("PI_CODING_AGENT_DIR")
            .or_else(|| var("OMP_AGENT_DIR"))
            .or_else(|| home.as_ref().map(|h| h.join(".omp").join("agent")));
        Self {
            home,
            omp_agent_dir,
            reference_hooks_dir: find_reference_hooks(repo),
        }
    }
}

/// The checkout's hooks dir: the git toplevel of `--repo` first, then
/// `--repo` itself (a plain directory holding `plugins/`).
fn find_reference_hooks(repo: &Path) -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(top) = super::git_toplevel(repo) {
        roots.push(top);
    }
    roots.push(repo.to_path_buf());
    roots
        .into_iter()
        .map(|r| r.join("plugins").join("kb-memory").join("hooks"))
        .find(|d| d.is_dir())
}

/// What `GET /api/sessions/live-status?harness=<h>` said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LiveProbe {
    Unreachable,
    Rows { total: usize, with_status: usize },
}

#[derive(Debug, Clone, Copy)]
pub(super) struct LiveProbes {
    pub claude: LiveProbe,
    pub omp: LiveProbe,
}

#[derive(serde::Deserialize)]
struct LiveRowLite {
    #[serde(default)]
    status: Option<serde_json::Value>,
    #[serde(default)]
    source: Option<String>,
}

#[derive(serde::Deserialize)]
struct LiveStatusLite {
    #[serde(default)]
    sessions: Vec<LiveRowLite>,
}

/// Counts only registry-fed rows: a Tier-0 row rebuilt from a landed capture
/// (`source: "capture"`) is not a live session.
fn parse_live_rows(body: &[u8]) -> LiveProbe {
    match serde_json::from_slice::<LiveStatusLite>(body) {
        Ok(l) => {
            let live: Vec<&LiveRowLite> = l
                .sessions
                .iter()
                .filter(|r| r.source.as_deref() != Some("capture"))
                .collect();
            LiveProbe::Rows {
                total: live.len(),
                with_status: live
                    .iter()
                    .filter(|r| r.status.as_ref().is_some_and(|s| !s.is_null()))
                    .count(),
            }
        }
        Err(_) => LiveProbe::Unreachable,
    }
}

pub(super) async fn probe_harness(
    client: &reqwest::Client,
    base: &str,
    harness: &str,
) -> LiveProbe {
    let url = format!("{base}/api/sessions/live-status?harness={harness}");
    let Ok(resp) = client.get(&url).send().await else {
        return LiveProbe::Unreachable;
    };
    let Ok(resp) = resp.error_for_status() else {
        return LiveProbe::Unreachable;
    };
    match resp.bytes().await {
        Ok(b) => parse_live_rows(&b),
        Err(_) => LiveProbe::Unreachable,
    }
}

// ------------------------------------------------------------ file helpers

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p)
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

fn sha256_capped(p: &Path) -> Result<[u8; 32], String> {
    use sha2::{Digest, Sha256};
    let f = std::fs::File::open(p).map_err(|e| e.kind().to_string())?;
    let mut buf = Vec::new();
    f.take(READ_CAP + 1)
        .read_to_end(&mut buf)
        .map_err(|e| e.kind().to_string())?;
    if buf.len() as u64 > READ_CAP {
        return Err("larger than the 4 MiB read cap".into());
    }
    Ok(Sha256::digest(&buf).into())
}

/// Never executes anything: realpath equality, else a content hash.
fn currency(
    id: &str,
    label: &str,
    installed: &Path,
    reference: Option<&Path>,
    fix: &str,
) -> HookCheck {
    let Some(reference) = reference else {
        return HookCheck::skip(
            id,
            format!(
                "no kb plugin checkout found (run from the kb checkout or pass --repo); \
                 {label} is present, currency not checked"
            ),
        );
    };
    if !reference.is_file() {
        return HookCheck::skip(
            id,
            format!(
                "checkout has no {}; {label} is present, currency not checked",
                reference
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("reference")
            ),
        );
    }
    if let (Ok(a), Ok(b)) = (installed.canonicalize(), reference.canonicalize()) {
        if a == b {
            return HookCheck::pass(
                id,
                format!("{label} is current (same file as the checkout)"),
            );
        }
    }
    match (sha256_capped(installed), sha256_capped(reference)) {
        (Ok(a), Ok(b)) if a == b => HookCheck::pass(
            id,
            format!("{label} is current (content matches the checkout copy)"),
        ),
        (Ok(_), Ok(_)) => HookCheck::warn(
            id,
            format!("{label} is stale: differs from the checkout copy"),
        )
        .with_fix(fix),
        (Err(e), _) | (_, Err(e)) => {
            HookCheck::warn(id, format!("{label} could not be compared: {e}")).with_fix(fix)
        }
    }
}

// ---------------------------------------------------------------- claude

fn claude_fix(reference_hooks: Option<&Path>) -> String {
    let tee = match reference_hooks {
        Some(d) => d.join(TEE_NAME).display().to_string(),
        None => format!("<plugin-dir>/hooks/{TEE_NAME}"),
    };
    let section = if reference_hooks.is_some() {
        ""
    } else {
        " (see plugins/kb-memory/hooks/README.md, \"Status line tee (claude)\")"
    };
    format!(
        "edit ~/.claude/settings.json by hand (kb never writes it) so statusLine is \
         {{\"statusLine\": {{\"type\": \"command\", \"command\": \"{tee} -- <your current statusLine command>\"}}}}{section}"
    )
}

/// Extracts ONLY `statusLine.command` (a string). Anything else is "none".
fn status_line_command(settings: &serde_json::Value) -> Option<&str> {
    settings.get("statusLine")?.get("command")?.as_str()
}

/// The token naming the tee. Surrounding quotes are stripped; nothing else
/// from the command is ever surfaced.
fn tee_token(cmd: &str) -> Option<&str> {
    cmd.split_whitespace()
        .find(|t| t.contains(TEE_NAME))
        .map(|t| t.trim_matches(|c| c == '"' || c == '\''))
}

pub(super) fn claude_row(env: &StatusLaneEnv) -> (HookCheck, bool) {
    const ID: &str = "status-tee-claude";
    let Some(home) = &env.home else {
        return (HookCheck::skip(ID, "cannot resolve home"), false);
    };
    let claude_dir = home.join(".claude");
    if !claude_dir.is_dir() {
        return (
            HookCheck::skip(ID, "claude not installed on this host"),
            false,
        );
    }
    let fix = claude_fix(env.reference_hooks_dir.as_deref());
    let settings_path = claude_dir.join("settings.json");
    let parsed = std::fs::read(&settings_path)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let Some(settings) = parsed else {
        return (
            HookCheck::warn(
                ID,
                "~/.claude/settings.json is missing or unparseable; statusLine is not wrapped by the tee",
            )
            .with_fix(fix),
            true,
        );
    };
    let Some(tee) = status_line_command(&settings).and_then(tee_token) else {
        return (
            HookCheck::warn(ID, "statusLine is not wrapped by the tee").with_fix(fix),
            true,
        );
    };
    let tee = PathBuf::from(tee);
    if !is_executable(&tee) {
        return (
            HookCheck::warn(
                ID,
                format!(
                    "wrapped tee path {} is missing or not executable",
                    tee.display()
                ),
            )
            .with_fix(fix),
            true,
        );
    }
    let reference = env.reference_hooks_dir.as_ref().map(|d| d.join(TEE_NAME));
    (
        currency(
            ID,
            "claude statusLine tee",
            &tee,
            reference.as_deref(),
            &fix,
        ),
        true,
    )
}

// ------------------------------------------------------------------- omp

fn omp_fix(reference_hooks: Option<&Path>) -> String {
    match reference_hooks {
        Some(d) => d.join(INSTALL_OMP_NAME).display().to_string(),
        None => "run plugins/kb-memory/hooks/install-omp-hooks.sh from the kb checkout".into(),
    }
}

pub(super) fn omp_row(env: &StatusLaneEnv) -> (HookCheck, bool) {
    const ID: &str = "status-ext-omp";
    let Some(dir) = &env.omp_agent_dir else {
        return (HookCheck::skip(ID, "cannot resolve home"), false);
    };
    if !dir.is_dir() {
        return (HookCheck::skip(ID, "omp not installed on this host"), false);
    }
    let fix = omp_fix(env.reference_hooks_dir.as_deref());
    let ext = dir.join("extensions").join(EXT_INSTALLED_NAME);
    let is_link = std::fs::symlink_metadata(&ext)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if !ext.exists() {
        let what = if is_link {
            "omp extension is a dangling symlink"
        } else {
            "omp extension is not installed"
        };
        return (HookCheck::warn(ID, what).with_fix(fix), true);
    }
    let reference = env
        .reference_hooks_dir
        .as_ref()
        .map(|d| d.join(EXT_SRC_NAME));
    (
        currency(ID, "omp extension", &ext, reference.as_deref(), &fix),
        true,
    )
}

// --------------------------------------------------------------- samples

pub(super) fn decide_samples(
    harness: &str,
    present: bool,
    artifact_pass: bool,
    probe: LiveProbe,
) -> HookCheck {
    let id = format!("status-samples-{harness}");
    if !present {
        return HookCheck::skip(id, format!("{harness} not installed on this host"));
    }
    match probe {
        LiveProbe::Unreachable => HookCheck::skip(
            id,
            "kb daemon unreachable - not checkable (GET /api/sessions/live-status)",
        ),
        LiveProbe::Rows { total: 0, .. } => {
            HookCheck::skip(id, format!("no live {harness} session to sample"))
        }
        LiveProbe::Rows { total, with_status } if with_status > 0 => HookCheck::pass(
            id,
            format!(
                "{with_status} of {total} live {harness} sessions carry a status \
                 (the route has no sample timestamp: this means a live row carries a status now, not how recent)"
            ),
        ),
        LiveProbe::Rows { total, .. } if artifact_pass => HookCheck::warn(
            id,
            format!(
                "{total} live {harness} session(s) but no status received \
                 (the route has no sample timestamp: this reads live rows only); \
                 sessions started before the artifact was wired send none until restarted"
            ),
        )
        .with_fix(format!(
            "restart the {harness} session, then re-run `kb doctor --hooks`"
        )),
        LiveProbe::Rows { .. } => HookCheck::skip(
            id,
            format!("{harness} artifact is not verified current; not judging samples"),
        ),
    }
}

/// Entry: the four status-lane rows, in a fixed order.
pub(super) fn status_lane_checks(env: &StatusLaneEnv, live: &LiveProbes) -> Vec<HookCheck> {
    let (claude, claude_present) = claude_row(env);
    let (omp, omp_present) = omp_row(env);
    let claude_pass = claude.status == CheckStatus::Pass;
    let omp_pass = omp.status == CheckStatus::Pass;
    vec![
        claude,
        omp,
        decide_samples("claude", claude_present, claude_pass, live.claude),
        decide_samples("omp", omp_present, omp_pass, live.omp),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const REF_TEE: &str = "#!/bin/sh\necho tee-v2\n";
    const REF_EXT: &str = "// ext v2\n";
    const CANARY: &str = "CANARY-SECRET-9f3a";

    struct Fx {
        _t: tempfile::TempDir,
        env: StatusLaneEnv,
        hooks: PathBuf,
    }

    fn fx(with_ref: bool) -> Fx {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        let hooks = t.path().join("checkout/plugins/kb-memory/hooks");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&hooks).unwrap();
        write_exec(&hooks.join(TEE_NAME), REF_TEE);
        fs::write(hooks.join(EXT_SRC_NAME), REF_EXT).unwrap();
        let env = StatusLaneEnv {
            omp_agent_dir: Some(home.join(".omp/agent")),
            home: Some(home),
            reference_hooks_dir: with_ref.then(|| hooks.clone()),
        };
        Fx { _t: t, env, hooks }
    }

    fn write_exec(p: &Path, body: &str) {
        fs::write(p, body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn settings(f: &Fx, json: &str) {
        let d = f.env.home.as_ref().unwrap().join(".claude");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("settings.json"), json).unwrap();
    }

    fn wrap(tee: &Path) -> String {
        format!(
            "{{\"statusLine\":{{\"type\":\"command\",\"command\":\"{} -- echo hi\"}}}}",
            tee.display()
        )
    }

    fn ext_dir(f: &Fx) -> PathBuf {
        let d = f.env.omp_agent_dir.as_ref().unwrap().join("extensions");
        fs::create_dir_all(&d).unwrap();
        d
    }

    struct CCase(
        &'static str,
        fn(&Fx),
        CheckStatus,
        Option<&'static str>,
        &'static str,
    );
    struct OCase(&'static str, fn(&Fx), CheckStatus, &'static str);

    fn status_of(c: &HookCheck) -> CheckStatus {
        c.status
    }

    #[test]
    fn claude_table() {
        let cases: Vec<CCase> = vec![
            CCase("absent", |_| {}, CheckStatus::Skip, None, "not installed"),
            CCase(
                "settings missing",
                |f| fs::create_dir_all(f.env.home.as_ref().unwrap().join(".claude")).unwrap(),
                CheckStatus::Warn,
                Some(TEE_NAME),
                "missing or unparseable",
            ),
            CCase(
                "unwrapped",
                |f| {
                    settings(
                        f,
                        r#"{"statusLine":{"type":"command","command":"echo hi"}}"#,
                    )
                },
                CheckStatus::Warn,
                Some(TEE_NAME),
                "not wrapped",
            ),
            CCase(
                "command is not a string",
                |f| settings(f, r#"{"statusLine":{"command":["a","b"]}}"#),
                CheckStatus::Warn,
                Some(TEE_NAME),
                "not wrapped",
            ),
            CCase(
                "tee path missing",
                |f| {
                    let p = f._t.path().join("gone").join(TEE_NAME);
                    settings(f, &wrap(&p));
                },
                CheckStatus::Warn,
                Some(TEE_NAME),
                "missing or not executable",
            ),
            CCase(
                "same file as checkout",
                |f| settings(f, &wrap(&f.hooks.join(TEE_NAME))),
                CheckStatus::Pass,
                None,
                "same file",
            ),
            CCase(
                "current copy",
                |f| {
                    let p = f._t.path().join("cache").join(TEE_NAME);
                    fs::create_dir_all(p.parent().unwrap()).unwrap();
                    write_exec(&p, REF_TEE);
                    settings(f, &wrap(&p));
                },
                CheckStatus::Pass,
                None,
                "content matches",
            ),
            CCase(
                "stale copy",
                |f| {
                    let p = f._t.path().join("cache").join(TEE_NAME);
                    fs::create_dir_all(p.parent().unwrap()).unwrap();
                    write_exec(&p, "#!/bin/sh\necho tee-v1\n");
                    settings(f, &wrap(&p));
                },
                CheckStatus::Warn,
                Some(TEE_NAME),
                "stale",
            ),
        ];
        for CCase(name, setup, want, fix, detail) in cases {
            let f = fx(true);
            setup(&f);
            let (row, _) = claude_row(&f.env);
            assert_eq!(row.id, "status-tee-claude", "{name}");
            assert_eq!(status_of(&row), want, "{name}: {}", row.detail);
            assert!(row.detail.contains(detail), "{name}: {}", row.detail);
            match fix {
                Some(s) => {
                    let fixtxt = row.fix.as_deref().unwrap_or("");
                    assert!(fixtxt.contains(s), "{name}: {fixtxt}");
                    assert!(
                        fixtxt.contains(&f.hooks.join(TEE_NAME).display().to_string()),
                        "{name}: absolute reference path in the fix"
                    );
                }
                None => assert!(row.fix.is_none(), "{name}"),
            }
        }
    }

    #[test]
    fn claude_no_reference_dir_is_skip_not_pass_and_fix_names_readme() {
        let f = fx(false);
        settings(&f, &wrap(&f.hooks.join(TEE_NAME)));
        let (row, _) = claude_row(&f.env);
        assert_eq!(row.status, CheckStatus::Skip);
        assert!(row.detail.contains("no kb plugin checkout found"));
        settings(&f, r#"{"statusLine":{"command":"echo hi"}}"#);
        let (row, _) = claude_row(&f.env);
        assert_eq!(row.status, CheckStatus::Warn);
        assert!(row.fix.unwrap().contains("README.md"));
    }

    #[test]
    fn omp_table() {
        let cases: Vec<OCase> = vec![
            OCase("absent", |_| {}, CheckStatus::Skip, "not installed"),
            OCase(
                "extension missing",
                |f| {
                    ext_dir(f);
                },
                CheckStatus::Warn,
                "not installed",
            ),
            OCase(
                "dangling symlink",
                |f| {
                    #[cfg(unix)]
                    std::os::unix::fs::symlink(
                        f._t.path().join("nowhere"),
                        ext_dir(f).join(EXT_INSTALLED_NAME),
                    )
                    .unwrap();
                },
                CheckStatus::Warn,
                "dangling",
            ),
            OCase(
                "symlink to checkout",
                |f| {
                    #[cfg(unix)]
                    std::os::unix::fs::symlink(
                        f.hooks.join(EXT_SRC_NAME),
                        ext_dir(f).join(EXT_INSTALLED_NAME),
                    )
                    .unwrap();
                },
                CheckStatus::Pass,
                "same file",
            ),
            OCase(
                "regular copy current",
                |f| fs::write(ext_dir(f).join(EXT_INSTALLED_NAME), REF_EXT).unwrap(),
                CheckStatus::Pass,
                "content matches",
            ),
            OCase(
                "regular copy stale",
                |f| fs::write(ext_dir(f).join(EXT_INSTALLED_NAME), "// ext v1\n").unwrap(),
                CheckStatus::Warn,
                "stale",
            ),
        ];
        for OCase(name, setup, want, detail) in cases {
            let f = fx(true);
            setup(&f);
            let (row, _) = omp_row(&f.env);
            assert_eq!(row.id, "status-ext-omp", "{name}");
            assert_eq!(row.status, want, "{name}: {}", row.detail);
            assert!(row.detail.contains(detail), "{name}: {}", row.detail);
            if want == CheckStatus::Warn {
                let fix = row.fix.unwrap();
                assert!(
                    fix.contains(&f.hooks.join(INSTALL_OMP_NAME).display().to_string()),
                    "{name}: {fix}"
                );
            }
        }
    }

    #[test]
    fn omp_no_reference_dir_is_skip() {
        let f = fx(false);
        fs::write(ext_dir(&f).join(EXT_INSTALLED_NAME), REF_EXT).unwrap();
        let (row, present) = omp_row(&f.env);
        assert!(present);
        assert_eq!(row.status, CheckStatus::Skip);
        assert!(row.detail.contains("no kb plugin checkout found"));
    }

    #[test]
    fn missing_home_skips_both() {
        let env = StatusLaneEnv::default();
        assert_eq!(claude_row(&env).0.status, CheckStatus::Skip);
        assert_eq!(omp_row(&env).0.status, CheckStatus::Skip);
        assert!(claude_row(&env).0.detail.contains("cannot resolve home"));
    }

    #[test]
    fn settings_secrets_never_surface() {
        let f = fx(true);
        let tee = f._t.path().join("cache").join(TEE_NAME);
        fs::create_dir_all(tee.parent().unwrap()).unwrap();
        write_exec(&tee, "#!/bin/sh\necho stale\n");
        settings(
            &f,
            &format!(
                "{{\"env\":{{\"API_KEY\":\"{CANARY}\"}},\"statusLine\":{{\"type\":\"command\",\
                 \"command\":\"{} -- sh -c 'curl -H {CANARY}'\"}}}}",
                tee.display()
            ),
        );
        let env = f.env.clone();
        let live = LiveProbes {
            claude: LiveProbe::Unreachable,
            omp: LiveProbe::Unreachable,
        };
        let rows = status_lane_checks(&env, &live);
        assert_eq!(rows[0].status, CheckStatus::Warn);
        for r in &rows {
            assert!(!r.detail.contains(CANARY), "{}", r.detail);
            assert!(!r.fix.clone().unwrap_or_default().contains(CANARY));
        }
        // Non-tee command with a secret in it.
        settings(
            &f,
            &format!("{{\"statusLine\":{{\"command\":\"run --token {CANARY}\"}}}}"),
        );
        let rows = status_lane_checks(&env, &live);
        assert_eq!(rows[0].status, CheckStatus::Warn);
        for r in &rows {
            assert!(!r.detail.contains(CANARY));
            assert!(!r.fix.clone().unwrap_or_default().contains(CANARY));
        }
    }

    #[test]
    fn strict_exit_code_over_the_rows() {
        let live = LiveProbes {
            claude: LiveProbe::Unreachable,
            omp: LiveProbe::Unreachable,
        };
        // stale -> 1 strict, 0 non-strict
        let f = fx(true);
        fs::write(ext_dir(&f).join(EXT_INSTALLED_NAME), "// old\n").unwrap();
        let rows = status_lane_checks(&f.env, &live);
        assert_eq!(super::super::strict_exit_code(&rows, true), 1);
        assert_eq!(super::super::strict_exit_code(&rows, false), 0);
        // current
        fs::write(ext_dir(&f).join(EXT_INSTALLED_NAME), REF_EXT).unwrap();
        let rows = status_lane_checks(&f.env, &live);
        assert_eq!(super::super::strict_exit_code(&rows, true), 0);
        // absent harnesses
        let g = fx(true);
        let rows = status_lane_checks(&g.env, &live);
        assert!(rows.iter().all(|r| r.status == CheckStatus::Skip));
        assert_eq!(super::super::strict_exit_code(&rows, true), 0);
        // not checkable (no reference)
        let h = fx(false);
        fs::write(ext_dir(&h).join(EXT_INSTALLED_NAME), "// anything\n").unwrap();
        let rows = status_lane_checks(&h.env, &live);
        assert_eq!(super::super::strict_exit_code(&rows, true), 0);
    }

    #[test]
    fn sample_decisions() {
        use LiveProbe::*;
        let rows = |t, w| Rows {
            total: t,
            with_status: w,
        };
        let s = |present, pass, p| decide_samples("claude", present, pass, p);
        assert_eq!(s(false, false, rows(3, 3)).status, CheckStatus::Skip);
        assert_eq!(s(true, true, Unreachable).status, CheckStatus::Skip);
        assert_eq!(s(true, true, rows(0, 0)).status, CheckStatus::Skip);
        let ok = s(true, true, rows(3, 1));
        assert_eq!(ok.status, CheckStatus::Pass);
        assert!(ok.detail.contains("1 of 3"));
        assert!(ok.detail.contains("no sample timestamp"));
        let warn = s(true, true, rows(2, 0));
        assert_eq!(warn.status, CheckStatus::Warn);
        assert!(warn.fix.is_some());
        // artifact not PASS and no status: never a WARN.
        assert_eq!(s(true, false, rows(2, 0)).status, CheckStatus::Skip);
        assert_eq!(s(true, false, rows(2, 1)).status, CheckStatus::Pass);
        assert_eq!(s(true, true, rows(2, 0)).id, "status-samples-claude");
    }

    #[test]
    fn live_rows_parse_ignores_capture_rows_and_null_status() {
        let body = br#"{"sessions":[
            {"source":"hook","status":{"model":"m"}},
            {"source":"hook","status":null},
            {"source":"hook"},
            {"source":"capture"}]}"#;
        assert_eq!(
            parse_live_rows(body),
            LiveProbe::Rows {
                total: 3,
                with_status: 1
            }
        );
        assert_eq!(parse_live_rows(b"not json"), LiveProbe::Unreachable);
    }
}
