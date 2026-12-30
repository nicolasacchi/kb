//! `kb doctor --hooks` status-lane rows: are the two HOST-side pieces the
//! terminal status chips depend on installed, current, and feeding the
//! daemon? Pure diagnosis. Nothing here writes a file or executes an
//! artifact; the only process spawned is `git rev-parse` (via
//! `super::git_toplevel`, in `find_reference_hooks`) to locate the checkout.
//! The fix is printed text for the operator.
//!
//! * claude: the `statusLine` wrapper `kb-status-tee.sh` (settings are edited
//!   by hand; only `statusLine.command` is ever read from settings.json, and
//!   only the tee path is ever printed, never the wrapped command).
//! * omp: `kb-omp.ts`, symlinked by `install-omp-hooks.sh` to
//!   `<agent dir>/extensions/kb-memory.ts`, and the plugins' skills and
//!   commands, linked by the same script under `<agent dir>` (or already in
//!   `~/.agents`). One row: a current extension with one of those missing is
//!   a WARN.
//!
//! The reference copy is read from DISK (`<checkout>/plugins/kb-memory/hooks`),
//! never embedded: `plugins/` is in `.dockerignore`.
//!
//! The absent-harness AND the never-opted-in case (the harness dir exists but
//! the tee / extension was never installed; both are opt-in steps) are a SKIP
//! carrying the fix hint, not a WARN: this check set has no INFO level and
//! `--strict` never trips on SKIP. WARN is for an installed-but-broken
//! artifact (missing tee path, stale copy, dangling symlink).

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
    /// Claude Code's config dir: `$CLAUDE_CONFIG_DIR` (documented by Claude
    /// Code as the override for `~/.claude`), else `<home>/.claude`.
    pub claude_dir: Option<PathBuf>,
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
        let claude_dir =
            var("CLAUDE_CONFIG_DIR").or_else(|| home.as_ref().map(|h| h.join(".claude")));
        let omp_agent_dir = var("PI_CODING_AGENT_DIR")
            .or_else(|| var("OMP_AGENT_DIR"))
            .or_else(|| home.as_ref().map(|h| h.join(".omp").join("agent")));
        Self {
            home,
            claude_dir,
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
    /// Transport failure (connect/timeout/body read).
    Unreachable,
    /// The daemon answered with a non-2xx status.
    Refused(u16),
    /// A 2xx answer whose body is not the live-status shape.
    Malformed,
    Rows {
        total: usize,
        with_status: usize,
    },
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
    /// `LiveState` wire value (snake_case). A missing or unknown value is
    /// not counted.
    #[serde(default)]
    state: Option<String>,
}

/// The four states of a session that is still running; `finished` and
/// `presumed_ended` rows are history, not live sessions.
fn is_live_state(state: Option<&str>) -> bool {
    matches!(state, Some("working" | "stalled" | "waiting" | "cold"))
}

#[derive(serde::Deserialize)]
struct LiveStatusLite {
    #[serde(default)]
    sessions: Vec<LiveRowLite>,
}

/// Counts only registry-fed rows in a live state: a Tier-0 row rebuilt from a
/// landed capture (`source: "capture"`) and a `finished`/`presumed_ended` row
/// are not live sessions.
fn parse_live_rows(body: &[u8]) -> LiveProbe {
    match serde_json::from_slice::<LiveStatusLite>(body) {
        Ok(l) => {
            let live: Vec<&LiveRowLite> = l
                .sessions
                .iter()
                .filter(|r| r.source.as_deref() != Some("capture"))
                .filter(|r| is_live_state(r.state.as_deref()))
                .collect();
            LiveProbe::Rows {
                total: live.len(),
                with_status: live
                    .iter()
                    .filter(|r| r.status.as_ref().is_some_and(|s| !s.is_null()))
                    .count(),
            }
        }
        Err(_) => LiveProbe::Malformed,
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
    if !resp.status().is_success() {
        return LiveProbe::Refused(resp.status().as_u16());
    }
    match resp.bytes().await {
        Ok(b) => parse_live_rows(&b),
        Err(_) => LiveProbe::Unreachable,
    }
}

// ------------------------------------------------------------ file helpers

pub(super) fn is_executable(p: &Path) -> bool {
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

/// The tee named by a `statusLine.command`: the raw token (surrounding quotes
/// stripped; nothing else from the command is ever surfaced) and whether it
/// is the script argument of an interpreter (`bash`, `sh`, `zsh`, `env`),
/// in which case the file need not carry an exec bit.
#[derive(Debug, PartialEq, Eq)]
struct TeeRef<'a> {
    raw: &'a str,
    via_interpreter: bool,
}

fn tee_token(cmd: &str) -> Option<TeeRef<'_>> {
    let toks: Vec<&str> = cmd.split_whitespace().collect();
    let i = toks.iter().position(|t| t.contains(TEE_NAME))?;
    let via_interpreter = i > 0
        && matches!(
            toks[i - 1]
                .trim_matches(|c| c == '"' || c == '\'')
                .rsplit('/')
                .next(),
            Some("bash" | "sh" | "zsh" | "env")
        );
    Some(TeeRef {
        raw: toks[i].trim_matches(|c| c == '"' || c == '\''),
        via_interpreter,
    })
}

/// Expands a leading `~`, `~/`, `$HOME` or `${HOME}` against `home` (no other
/// variable is ever expanded). `None` when the result is not a plain absolute
/// path: relative, or still carrying `$`, a backtick or a glob character.
pub(super) fn resolve_home_path(raw: &str, home: &Path) -> Option<PathBuf> {
    let rest = if raw == "~" {
        Some("")
    } else {
        raw.strip_prefix("~/")
            .or_else(|| raw.strip_prefix("${HOME}"))
            .or_else(|| raw.strip_prefix("$HOME"))
    };
    let expanded = match rest {
        Some(r) => format!(
            "{}/{}",
            home.display().to_string().trim_end_matches('/'),
            r.trim_start_matches('/')
        ),
        None => raw.to_string(),
    };
    if expanded.contains(['$', '`', '*', '?', '[', '{', '(', ';', '|', '&']) {
        return None;
    }
    let p = PathBuf::from(expanded);
    p.is_absolute().then_some(p)
}

pub(super) fn claude_row(env: &StatusLaneEnv) -> (HookCheck, bool) {
    const ID: &str = "status-tee-claude";
    let (Some(home), Some(claude_dir)) = (&env.home, &env.claude_dir) else {
        return (HookCheck::skip(ID, "cannot resolve home"), false);
    };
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
            HookCheck::skip(
                ID,
                "~/.claude/settings.json is missing or unparseable; statusLine is not wrapped by the tee \
                 (opt-in: not installed)",
            )
            .with_fix(fix),
            true,
        );
    };
    let Some(tee_ref) = status_line_command(&settings).and_then(tee_token) else {
        return (
            HookCheck::skip(
                ID,
                "statusLine is not wrapped by the tee (opt-in: not installed)",
            )
            .with_fix(fix),
            true,
        );
    };
    let Some(tee) = resolve_home_path(tee_ref.raw, home) else {
        return (
            HookCheck::skip(ID, "tee path not a plain path; not checked"),
            true,
        );
    };
    let usable = if tee_ref.via_interpreter {
        tee.is_file()
    } else {
        is_executable(&tee)
    };
    if !usable {
        let need = if tee_ref.via_interpreter {
            "missing or not a file"
        } else {
            "missing or not executable"
        };
        return (
            HookCheck::warn(ID, format!("wrapped tee path {} is {need}", tee.display()))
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

/// The names of the plugins' skills (`skills/<name>/SKILL.md`) and commands
/// (`commands/<name>.md`) that omp finds neither in its agent dir nor in the
/// shared `~/.agents` / `~/.agent`. The list is read from the folders, as the
/// installer does.
fn unlinked_skills(reference_hooks: &Path, agent_dir: &Path, home: Option<&Path>) -> Vec<String> {
    let Some(plugins) = reference_hooks.parent().and_then(Path::parent) else {
        return Vec::new();
    };
    let entries = |dir: PathBuf| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect()
    };
    let linked = |kind: &str, name: &std::ffi::OsStr| {
        agent_dir.join(kind).join(name).exists()
            || home.is_some_and(|h| {
                [".agents", ".agent"]
                    .iter()
                    .any(|d| h.join(d).join(kind).join(name).exists())
            })
    };
    let mut missing = Vec::new();
    for plugin in entries(plugins.to_path_buf()) {
        for skill in entries(plugin.join("skills")) {
            if let Some(name) = skill.file_name() {
                if skill.join("SKILL.md").is_file() && !linked("skills", name) {
                    missing.push(name.to_string_lossy().into_owned());
                }
            }
        }
        for command in entries(plugin.join("commands")) {
            if let Some(name) = command.file_name() {
                let md = command.extension().is_some_and(|x| x == "md");
                if md && command.is_file() && !linked("commands", name) {
                    let name = name.to_string_lossy();
                    missing.push(format!("/{}", name.trim_end_matches(".md")));
                }
            }
        }
    }
    missing.sort();
    missing
}

/// A passing extension row turns into a WARN when skills are not linked. Any
/// other row already says what to do.
fn with_omp_skills(env: &StatusLaneEnv, row: HookCheck) -> HookCheck {
    let (Some(dir), Some(hooks)) = (&env.omp_agent_dir, &env.reference_hooks_dir) else {
        return row;
    };
    if row.status != CheckStatus::Pass {
        return row;
    }
    let missing = unlinked_skills(hooks, dir, env.home.as_deref());
    if missing.is_empty() {
        return row;
    }
    HookCheck::warn(
        row.id,
        format!(
            "omp extension is current, but omp does not have these kb skills and commands: {}",
            missing.join(", ")
        ),
    )
    .with_fix(omp_fix(Some(hooks)))
}

fn omp_extension_row(env: &StatusLaneEnv) -> (HookCheck, bool) {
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
        // A dangling symlink is a broken install (WARN); no file at all is
        // the never-opted-in case (SKIP, same fix hint).
        let row = if is_link {
            HookCheck::warn(ID, what)
        } else {
            HookCheck::skip(ID, format!("{what} (opt-in)"))
        };
        return (row.with_fix(fix), true);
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
        LiveProbe::Refused(code) => HookCheck::skip(
            id,
            format!("daemon answered {code} - not checkable (GET /api/sessions/live-status)"),
        ),
        LiveProbe::Malformed => HookCheck::skip(
            id,
            "daemon answer was not the live-status shape - not checkable (GET /api/sessions/live-status)",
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
    let (ext, omp_present) = omp_extension_row(env);
    let claude_pass = claude.status == CheckStatus::Pass;
    // Missing skills say nothing about the status beat: judge the extension.
    let omp_pass = ext.status == CheckStatus::Pass;
    let omp = with_omp_skills(env, ext);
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
            claude_dir: Some(home.join(".claude")),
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

    /// The omp row as `status_lane_checks` prints it.
    fn omp_row(env: &StatusLaneEnv) -> (HookCheck, bool) {
        let (row, present) = omp_extension_row(env);
        (with_omp_skills(env, row), present)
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
                CheckStatus::Skip,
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
                CheckStatus::Skip,
                Some(TEE_NAME),
                "not wrapped",
            ),
            CCase(
                "command is not a string",
                |f| settings(f, r#"{"statusLine":{"command":["a","b"]}}"#),
                CheckStatus::Skip,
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
        assert_eq!(row.status, CheckStatus::Skip);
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
                CheckStatus::Skip,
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
            if want == CheckStatus::Warn || detail == "not installed" && name != "absent" {
                let fix = row.fix.unwrap();
                assert!(
                    fix.contains(&f.hooks.join(INSTALL_OMP_NAME).display().to_string()),
                    "{name}: {fix}"
                );
            }
        }
    }

    #[test]
    fn omp_missing_skills_warn_with_the_installer() {
        let f = fx(true);
        let plugin = f.hooks.parent().unwrap().to_path_buf();
        let skill = plugin.join("skills/kb-thing");
        fs::create_dir_all(&skill).unwrap();
        fs::write(skill.join("SKILL.md"), "x").unwrap();
        fs::create_dir_all(plugin.join("commands")).unwrap();
        fs::write(plugin.join("commands/kb-cmd.md"), "x").unwrap();
        fs::write(ext_dir(&f).join(EXT_INSTALLED_NAME), REF_EXT).unwrap();

        let (row, present) = omp_row(&f.env);
        assert!(present);
        assert_eq!(row.id, "status-ext-omp");
        assert_eq!(row.status, CheckStatus::Warn, "{}", row.detail);
        assert!(row.detail.contains("/kb-cmd"), "{}", row.detail);
        assert!(row.detail.contains("kb-thing"), "{}", row.detail);
        let fix = f.hooks.join(INSTALL_OMP_NAME).display().to_string();
        assert!(row.fix.unwrap().contains(&fix));

        // The status beat does not need the skills: the samples are still judged.
        let live = LiveProbes {
            claude: LiveProbe::Unreachable,
            omp: LiveProbe::Rows {
                total: 1,
                with_status: 0,
            },
        };
        let rows = status_lane_checks(&f.env, &live);
        assert_eq!(rows[1].status, CheckStatus::Warn, "{}", rows[1].detail);
        assert_eq!(rows[3].id, "status-samples-omp");
        assert_eq!(rows[3].status, CheckStatus::Warn, "{}", rows[3].detail);

        // One in the agent dir, one already in the shared folder: both count.
        let agent = f.env.omp_agent_dir.as_ref().unwrap().join("commands");
        fs::create_dir_all(&agent).unwrap();
        fs::write(agent.join("kb-cmd.md"), "x").unwrap();
        fs::create_dir_all(f.env.home.as_ref().unwrap().join(".agents/skills/kb-thing")).unwrap();
        let (row, _) = omp_row(&f.env);
        assert_eq!(row.status, CheckStatus::Pass, "{}", row.detail);
    }

    #[test]
    fn omp_absent_with_skills_is_skip() {
        let f = fx(true);
        let skill = f.hooks.parent().unwrap().join("skills/kb-thing");
        fs::create_dir_all(&skill).unwrap();
        fs::write(skill.join("SKILL.md"), "x").unwrap();
        let (row, present) = omp_row(&f.env);
        assert!(!present);
        assert_eq!(row.status, CheckStatus::Skip);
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
        assert_eq!(rows[0].status, CheckStatus::Skip);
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
        // harness dirs present but never opted in: SKIP, strict stays 0
        let n = fx(true);
        fs::create_dir_all(n.env.home.as_ref().unwrap().join(".claude")).unwrap();
        ext_dir(&n);
        let rows = status_lane_checks(&n.env, &live);
        assert!(
            rows.iter().all(|r| r.status == CheckStatus::Skip),
            "{rows:?}"
        );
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
            {"source":"hook","state":"working","status":{"model":"m"}},
            {"source":"hook","state":"waiting","status":null},
            {"source":"hook","state":"cold"},
            {"source":"capture","state":"working"}]}"#;
        assert_eq!(
            parse_live_rows(body),
            LiveProbe::Rows {
                total: 3,
                with_status: 1
            }
        );
        assert_eq!(parse_live_rows(b"not json"), LiveProbe::Malformed);
    }

    #[test]
    fn live_rows_count_only_live_states() {
        let row =
            |state: &str| format!(r#"{{"source":"hook","state":"{state}","status":{{"m":1}}}}"#);
        let all = [
            "working",
            "stalled",
            "waiting",
            "cold",
            "finished",
            "presumed_ended",
        ];
        let body = format!(
            r#"{{"sessions":[{}, {{"source":"hook","status":{{"m":1}}}}, {{"source":"hook","state":"bogus","status":{{"m":1}}}}]}}"#,
            all.iter().map(|s| row(s)).collect::<Vec<_>>().join(",")
        );
        assert_eq!(
            parse_live_rows(body.as_bytes()),
            LiveProbe::Rows {
                total: 4,
                with_status: 4
            }
        );
        // Only finished rows: nothing live to sample.
        let body = format!(
            r#"{{"sessions":[{},{}]}}"#,
            row("finished"),
            row("presumed_ended")
        );
        assert_eq!(
            parse_live_rows(body.as_bytes()),
            LiveProbe::Rows {
                total: 0,
                with_status: 0
            }
        );
    }

    #[test]
    fn refused_and_malformed_probes_say_what_happened() {
        let r = decide_samples("claude", true, true, LiveProbe::Refused(401));
        assert_eq!(r.status, CheckStatus::Skip);
        assert!(r.detail.contains("daemon answered 401"), "{}", r.detail);
        assert!(!r.detail.contains("unreachable"));
        let m = decide_samples("omp", true, true, LiveProbe::Malformed);
        assert_eq!(m.status, CheckStatus::Skip);
        assert!(
            m.detail.contains("not the live-status shape"),
            "{}",
            m.detail
        );
    }

    #[test]
    fn tee_token_and_path_resolution() {
        let t = tee_token("bash /x/kb-status-tee.sh -- echo hi").unwrap();
        assert_eq!(t.raw, "/x/kb-status-tee.sh");
        assert!(t.via_interpreter);
        let t = tee_token("\"/x/kb-status-tee.sh\" -- echo").unwrap();
        assert!(!t.via_interpreter);
        assert_eq!(t.raw, "/x/kb-status-tee.sh");
        assert!(tee_token("echo hi").is_none());
        let home = Path::new("/h");
        let r = |s| resolve_home_path(s, home);
        assert_eq!(
            r("~/a/kb-status-tee.sh"),
            Some(PathBuf::from("/h/a/kb-status-tee.sh"))
        );
        assert_eq!(r("$HOME/a"), Some(PathBuf::from("/h/a")));
        assert_eq!(r("${HOME}/a"), Some(PathBuf::from("/h/a")));
        assert_eq!(r("/abs/a"), Some(PathBuf::from("/abs/a")));
        assert_eq!(r("rel/a"), None);
        assert_eq!(r("$OTHER/a"), None);
        assert_eq!(r("/a/$(x)/b"), None);
        assert_eq!(r("/a/*/b"), None);
    }

    #[test]
    fn claude_tee_forms_resolve_like_the_harness_would() {
        // `~` and `$HOME` forms point at a real tee: no WARN.
        for form in ["~", "$HOME", "${HOME}"] {
            let f = fx(true);
            let home = f.env.home.clone().unwrap();
            let p = home.join("bin").join(TEE_NAME);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            write_exec(&p, REF_TEE);
            let cmd = format!("{form}/bin/{TEE_NAME} -- echo hi");
            settings(&f, &format!(r#"{{"statusLine":{{"command":"{cmd}"}}}}"#));
            let (row, _) = claude_row(&f.env);
            assert_eq!(row.status, CheckStatus::Pass, "{form}: {}", row.detail);
        }
        // Interpreter prefix: a non-executable file is fine.
        let f = fx(true);
        let p = f._t.path().join("cache").join(TEE_NAME);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, REF_TEE).unwrap();
        settings(
            &f,
            &format!(
                r#"{{"statusLine":{{"command":"bash {} -- echo hi"}}}}"#,
                p.display()
            ),
        );
        let (row, _) = claude_row(&f.env);
        assert_eq!(row.status, CheckStatus::Pass, "{}", row.detail);
        // The same non-executable file without an interpreter is a WARN.
        settings(&f, &wrap(&p));
        let (row, _) = claude_row(&f.env);
        assert_eq!(row.status, CheckStatus::Warn, "{}", row.detail);
        // An unresolvable path is a SKIP, never a WARN.
        for cmd in ["rel/kb-status-tee.sh -- x", "$OTHER/kb-status-tee.sh -- x"] {
            settings(&f, &format!(r#"{{"statusLine":{{"command":"{cmd}"}}}}"#));
            let (row, _) = claude_row(&f.env);
            assert_eq!(row.status, CheckStatus::Skip, "{cmd}");
            assert!(row.detail.contains("not a plain path"), "{}", row.detail);
        }
    }

    #[test]
    fn claude_config_dir_override_locates_settings() {
        let mut f = fx(true);
        let alt = f._t.path().join("alt-claude");
        fs::create_dir_all(&alt).unwrap();
        fs::write(alt.join("settings.json"), wrap(&f.hooks.join(TEE_NAME))).unwrap();
        f.env.claude_dir = Some(alt);
        let (row, present) = claude_row(&f.env);
        assert!(present);
        assert_eq!(row.status, CheckStatus::Pass, "{}", row.detail);
    }
}
