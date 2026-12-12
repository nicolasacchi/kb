//! Discovery: state-free listing of sessions.
//!
//! The runner has no database. [`list_sessions`] globs
//! `<run-dir>/s/*.sock`; for each stem passing [`valid_id`] it reads the
//! `@kb_*` user options and the pane facts. A socket that does not answer
//! within 2 s is a stale entry (`{id, stale: true}`) and is NOT deleted
//! here. Never exposes argv or env.

use std::path::Path;
use std::time::Duration;

use serde::Serialize;

use crate::runner::ids::valid_id;
use crate::runner::supervisor::Supervisor;
use crate::runner::tmux::Tmux;
use crate::runner::{Runner, RunnerError};

/// One session as the list RPC reports it. All facts are `Option` because
/// a stale socket answers nothing; non-stale entries fill them in.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionEntry {
    /// Session id.
    pub id: String,
    /// Harness name (`@kb_harness`).
    pub harness: Option<String>,
    /// Working directory (`@kb_cwd`).
    pub cwd: Option<String>,
    /// Start time as unix seconds (`@kb_started`).
    pub started_unix: Option<i64>,
    /// Resume session id, if any.
    pub resume_sid: Option<String>,
    /// Pane pid.
    pub pane_pid: Option<u32>,
    /// Whether the pane is dead.
    pub pane_dead: bool,
    /// Exit code, if the pane is dead.
    pub exit_code: Option<i32>,
    /// Grid columns.
    pub cols: Option<u16>,
    /// Grid rows.
    pub rows: Option<u16>,
    /// Whether bracketed paste is enabled (reported for diagnostics).
    pub bracket_paste_flag: bool,
    /// Grid owner, if any (T9 fills this; always null in T8).
    pub grid_owner: Option<String>,
    /// `kb-term.conf` version the holder loaded.
    pub conf_version: u32,
    /// The anchor client pid, if known.
    pub anchor_pid: Option<u32>,
    /// Whether the socket did not answer.
    pub stale: bool,
    /// The terminal's renderer (`@kb_renderer`): `Some(Fullscreen)` only;
    /// absent means classic.
    pub renderer: Option<crate::wire::Renderer>,
}

impl Serialize for SessionEntry {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = s.serialize_map(Some(15 + usize::from(self.renderer.is_some())))?;
        map.serialize_entry("id", &self.id)?;
        map.serialize_entry("harness", &self.harness)?;
        map.serialize_entry("cwd", &self.cwd)?;
        map.serialize_entry("started_unix", &self.started_unix)?;
        map.serialize_entry("resume_sid", &self.resume_sid)?;
        map.serialize_entry("pane_pid", &self.pane_pid)?;
        map.serialize_entry("pane_dead", &self.pane_dead)?;
        map.serialize_entry("exit_code", &self.exit_code)?;
        map.serialize_entry("cols", &self.cols)?;
        map.serialize_entry("rows", &self.rows)?;
        map.serialize_entry("bracket_paste_flag", &self.bracket_paste_flag)?;
        map.serialize_entry("grid_owner", &self.grid_owner)?;
        map.serialize_entry("conf_version", &self.conf_version)?;
        map.serialize_entry("anchor_pid", &self.anchor_pid)?;
        map.serialize_entry("stale", &self.stale)?;
        if let Some(renderer) = &self.renderer {
            map.serialize_entry("renderer", renderer)?;
        }
        map.end()
    }
}

/// Convert one discovered entry into the wire [`SessionInfo`] the list RPC
/// promises its consumers (`Request::List` answers `SessionInfo`s).
///
/// Stale sockets (which answer nothing) convert to a `SessionInfo` with
/// all facts null and `stale: true`, so the reply round-trips through
/// both `SessionInfo` contracts (kb-term's [`crate::wire`] and the
/// kb-server mirror) for live and stale entries alike.
pub fn session_entry_info(entry: &SessionEntry) -> crate::wire::SessionInfo {
    crate::wire::SessionInfo {
        id: entry.id.clone(),
        harness: entry
            .harness
            .as_deref()
            .and_then(crate::wire::Harness::parse),
        cwd: entry.cwd.clone(),
        started_unix: entry.started_unix,
        resume_sid: entry.resume_sid.clone(),
        pane_pid: entry.pane_pid,
        cols: entry.cols,
        rows: entry.rows,
        bracket_paste_flag: entry.bracket_paste_flag,
        pane_dead: entry.pane_dead,
        exit_code: entry.exit_code,
        grid_owner: entry.grid_owner.clone(),
        conf_version: entry.conf_version,
        anchor_pid: entry.anchor_pid,
        stale: entry.stale,
        renderer: entry.renderer,
    }
}

/// Glob `<run-dir>/s/*.sock` and describe every holder.
pub async fn list_sessions<S: Supervisor>(runner: &Runner<S>) -> Vec<SessionEntry> {
    let dir = runner.sessions_dir();
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name())
        .filter_map(|n| n.into_string().ok())
        .filter_map(|n| n.strip_suffix(".sock").map(ToString::to_string))
        .filter(|id| valid_id(id))
        .collect();
    ids.sort();
    let mut out = Vec::new();
    for id in ids {
        out.push(describe(runner, &id, &dir).await);
    }
    out
}

async fn describe<S: Supervisor>(runner: &Runner<S>, id: &str, _dir: &Path) -> SessionEntry {
    let sock = runner.holder_socket(id);
    let entry = SessionEntry {
        id: id.to_string(),
        harness: None,
        cwd: None,
        started_unix: None,
        resume_sid: None,
        pane_pid: None,
        pane_dead: false,
        exit_code: None,
        cols: None,
        rows: None,
        bracket_paste_flag: false,
        grid_owner: None,
        conf_version: 0,
        anchor_pid: None,
        stale: true,
        renderer: None,
    };
    // First probe: anything that does not answer in 2 s is stale.
    let probe = runner
        .tmux
        .run(
            &sock,
            &["show-options", "-gqv", "@kb_harness"],
            Some(Duration::from_secs(2)),
        )
        .await;
    if !matches!(&probe, Ok(o) if o.ok) {
        return entry;
    }
    let mut entry = SessionEntry {
        stale: false,
        ..entry
    };
    entry.harness = show_option(runner, &sock, "@kb_harness").await;
    entry.cwd = show_option(runner, &sock, "@kb_cwd").await;
    entry.started_unix = show_option(runner, &sock, "@kb_started")
        .await
        .and_then(|s| s.parse().ok());
    entry.resume_sid = show_option(runner, &sock, "@kb_resume_sid").await;
    entry.anchor_pid = show_option(runner, &sock, "@kb_anchor_pid")
        .await
        .and_then(|s| s.parse().ok());
    entry.conf_version = show_option(runner, &sock, "@kb_conf_version")
        .await
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    entry.grid_owner = show_option(runner, &sock, "@kb_owner_grid").await;
    // Only `fullscreen` is ever recorded; anything else reads as classic.
    entry.renderer = show_option(runner, &sock, "@kb_renderer")
        .await
        .and_then(|s| crate::wire::Renderer::parse(&s))
        .filter(|r| *r == crate::wire::Renderer::Fullscreen);
    // Pane facts.
    let out = runner
        .tmux
        .run(
            &sock,
            &["display-message", "-p", "-t", "kb", PANE_FACTS_FORMAT],
            None,
        )
        .await;
    if let Ok(out) = out {
        if out.ok {
            if let Some(f) = parse_pane_facts(&out.stdout) {
                entry.pane_pid = f.pane_pid;
                entry.pane_dead = f.pane_dead;
                entry.exit_code = f.exit_code;
                entry.cols = f.cols;
                entry.rows = f.rows;
                entry.bracket_paste_flag = f.bracket_paste_flag;
            }
        }
    }
    entry
}

/// The `display-message -p` format for the pane facts. TAB-separated:
/// `#{pane_dead_status}` is EMPTY for a live pane, and a whitespace split
/// collapses that empty field, shifting every later column (a live
/// 120x40 pane read as 40x1).
const PANE_FACTS_FORMAT: &str = "#{pane_pid}\t#{pane_dead}\t#{pane_dead_status}\t#{window_width}\t#{window_height}\t#{bracket_paste_flag}";

/// Parsed [`PANE_FACTS_FORMAT`] output.
#[derive(Debug, PartialEq, Eq)]
struct PaneFacts {
    pane_pid: Option<u32>,
    pane_dead: bool,
    exit_code: Option<i32>,
    cols: Option<u16>,
    rows: Option<u16>,
    bracket_paste_flag: bool,
}

/// Parse one line of [`PANE_FACTS_FORMAT`] output. Fields are split on
/// TAB and empty fields are kept, so a live pane's empty exit status
/// cannot shift the grid columns.
fn parse_pane_facts(stdout: &str) -> Option<PaneFacts> {
    let line = stdout.lines().next()?;
    let parts: Vec<&str> = line.split('\t').collect();
    if parts.len() < 5 {
        return None;
    }
    let pane_dead = parts[1] == "1";
    Some(PaneFacts {
        pane_pid: parts[0].parse().ok(),
        pane_dead,
        exit_code: if pane_dead {
            parts[2].parse().ok()
        } else {
            None
        },
        cols: parts[3].parse().ok(),
        rows: parts[4].parse().ok(),
        bracket_paste_flag: parts.get(5) == Some(&"1"),
    })
}

async fn show_option<S: Supervisor>(runner: &Runner<S>, sock: &Path, key: &str) -> Option<String> {
    let out = runner
        .tmux
        .run(sock, &["show-options", "-gqv", key], None)
        .await
        .ok()?;
    if out.ok && !out.stdout.trim().is_empty() {
        Some(out.stdout.trim().to_string())
    } else {
        None
    }
}

/// The working directory the session was LAUNCHED in (`@kb_cwd`), or
/// `None` when the holder does not answer or never recorded one. Only an
/// absolute path is returned. FXLS reads files relative to it; the live
/// cwd of the pane process is deliberately not consulted (the agent can
/// change it).
pub(crate) async fn launch_cwd<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
) -> Option<std::path::PathBuf> {
    let sock = runner.holder_socket(id);
    let raw = show_option(runner, &sock, "@kb_cwd").await?;
    let p = std::path::PathBuf::from(raw);
    p.is_absolute().then_some(p)
}

/// The unix time the session was LAUNCHED at (`@kb_started`), or `None`
/// when the holder does not answer or never recorded one (FILERECENT).
pub(crate) async fn launch_started<S: Supervisor>(runner: &Runner<S>, id: &str) -> Option<i64> {
    let sock = runner.holder_socket(id);
    show_option(runner, &sock, "@kb_started")
        .await?
        .parse()
        .ok()
}

/// The pids of every client attached to the holder (for adopt checks).
pub async fn client_pids<S: Supervisor>(runner: &Runner<S>, id: &str) -> Vec<u32> {
    let sock = runner.holder_socket(id);
    let out = runner
        .tmux
        .run(&sock, &["list-clients", "-F", "#{client_pid}"], None)
        .await;
    match out {
        Ok(out) if out.ok => out
            .stdout
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .collect(),
        _ => Vec::new(),
    }
}

/// Read the `@kb_exit_keys` option as a key list (kill RPC).
pub async fn exit_keys<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
) -> Result<Vec<String>, RunnerError> {
    let sock = runner.holder_socket(id);
    let out = runner
        .tmux
        .run(&sock, &["show-options", "-gqv", "@kb_exit_keys"], None)
        .await?;
    if !out.ok {
        return Err(RunnerError::NotFound(format!("no holder for {id}")));
    }
    let keys: Vec<String> = serde_json::from_str(out.stdout.trim())
        .unwrap_or_else(|_| vec!["C-c".to_string(), "C-c".to_string(), "C-d".to_string()]);
    Ok(keys)
}
/// Read the `@kb_exit_steps` option as structured steps (kill RPC).
/// `None` when the option is absent or unparseable (older holders).
pub async fn exit_steps<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
) -> Option<Vec<crate::profiles::OwnedExitStep>> {
    let sock = runner.holder_socket(id);
    let out = runner
        .tmux
        .run(&sock, &["show-options", "-gqv", "@kb_exit_steps"], None)
        .await
        .ok()?;
    if !out.ok {
        return None;
    }
    let raw = out.stdout.trim();
    if raw.is_empty() {
        return None;
    }
    serde_json::from_str(raw).ok()
}

/// Read the `@kb_anchor_pid` option (kill/adopt paths).
pub async fn anchor_pid<S: Supervisor>(runner: &Runner<S>, id: &str) -> Option<u32> {
    show_option(runner, &runner.holder_socket(id), "@kb_anchor_pid")
        .await
        .and_then(|s| s.parse().ok())
}

/// The pane pid + server pid of a live holder (kill/diagnostics).
pub async fn pane_and_server_pids<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
) -> (Option<u32>, Option<u32>) {
    let sock = runner.holder_socket(id);
    let pane = runner
        .tmux
        .run(
            &sock,
            &["display-message", "-p", "-t", "kb", "#{pane_pid}"],
            None,
        )
        .await;
    let pane = match pane {
        Ok(out) if out.ok => out.stdout.trim().parse().ok(),
        _ => None,
    };
    let server = runner
        .tmux
        .run(&sock, &["display-message", "-p", "#{pid}"], None)
        .await;
    let server = match server {
        Ok(out) if out.ok => out.stdout.trim().parse().ok(),
        _ => None,
    };
    (pane, server)
}

/// `capture-pane` for the read/history RPCs (interim).
pub async fn capture_pane<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    history: bool,
) -> Result<String, RunnerError> {
    let sock = runner.holder_socket(id);
    let mut args = vec!["capture-pane", "-p", "-J"];
    if history {
        args.extend(["-S", "-"]);
    }
    args.extend(["-t", "kb"]);
    let out = runner.tmux.run(&sock, &args, None).await?;
    if !out.ok {
        return Err(RunnerError::NotFound(format!("no pane for {id}")));
    }
    Ok(out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The exact live-pane line tmux prints: the empty
    /// `#{pane_dead_status}` field must not shift the grid columns.
    #[test]
    fn live_pane_facts_keep_the_grid_despite_the_empty_exit_status() {
        let f = parse_pane_facts("23517\t0\t\t120\t40\t1\n").unwrap();
        assert_eq!(f.pane_pid, Some(23517));
        assert!(!f.pane_dead);
        assert_eq!(f.exit_code, None);
        assert_eq!((f.cols, f.rows), (Some(120), Some(40)));
        assert!(f.bracket_paste_flag);
        let f = parse_pane_facts("23517\t0\t\t120\t40\t0\n").unwrap();
        assert!(!f.bracket_paste_flag);
    }

    #[test]
    fn dead_pane_facts_parse_the_exit_status() {
        let f = parse_pane_facts("23517\t1\t127\t120\t40\t0\n").unwrap();
        assert!(f.pane_dead);
        assert_eq!(f.exit_code, Some(127));
        assert_eq!((f.cols, f.rows), (Some(120), Some(40)));
    }

    #[test]
    fn pane_facts_format_is_tab_separated_and_garbage_is_none() {
        assert!(!PANE_FACTS_FORMAT.contains(' '));
        assert_eq!(PANE_FACTS_FORMAT.matches('\t').count(), 5);
        assert_eq!(parse_pane_facts(""), None);
        assert_eq!(parse_pane_facts("1 2 3 4 5"), None);
    }

    /// The tmux fake answers the pane-facts query in tmux 3.7c's literal-TAB
    /// shape (empty dead-status field and all), so a describe-style parse of
    /// its output keeps the grid; the grid's own query is unchanged.
    #[tokio::test]
    async fn the_tmux_fake_answers_pane_facts_in_the_real_tab_format() {
        use crate::runner::tmux::fake::FakeTmux;
        let fake = FakeTmux::new();
        *fake.size.lock().unwrap() = (132, 37);
        let sock = std::path::Path::new("/nonexistent/s/abcd1234.sock");
        let out = fake
            .run(
                sock,
                &["display-message", "-p", "-t", "kb", PANE_FACTS_FORMAT],
                None,
            )
            .await
            .unwrap();
        assert!(out.stdout.contains('\t'), "TAB-separated: {:?}", out.stdout);
        let f = parse_pane_facts(&out.stdout).expect("the fake's reply parses");
        assert_eq!((f.cols, f.rows), (Some(132), Some(37)));
        assert!(!f.pane_dead && f.exit_code.is_none());
        let grid = fake
            .run(
                sock,
                &[
                    "display-message",
                    "-p",
                    "-t",
                    "kb",
                    "#{window_width} #{window_height}",
                ],
                None,
            )
            .await
            .unwrap();
        assert_eq!(grid.stdout, "132 37\n");
    }

    /// FUTERM: `describe()` itself (not just the parser) over a tmux that
    /// answers in the real literal-TAB shape with an EMPTY
    /// `#{pane_dead_status}` field: the grid survives the empty field.
    #[tokio::test]
    async fn describe_reads_the_grid_from_tab_separated_pane_facts() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let script = root.path().join("tmux.sh");
        let body = "#!/bin/sh\n\
             case \"$*\" in\n\
             *'#{pane_pid}'*) printf '4242\\t0\\t\\t132\\t37\\t1\\n' ;;\n\
             *@kb_harness*) echo omp ;;\n\
             esac\n\
             exit 0\n";
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cfg = crate::runner::config::RunnerConfig::test_config(
            root.path().join("run"),
            script.to_string_lossy().into_owned(),
            std::path::PathBuf::from("/dev/null"),
        );
        let runner =
            Runner::with_supervisor(cfg, crate::runner::supervisor::fake::FakeSupervisor::new());
        let entry = describe(&runner, "abcd1234", &runner.sessions_dir()).await;
        assert!(!entry.stale, "the holder answered");
        assert_eq!(entry.harness.as_deref(), Some("omp"));
        assert_eq!(entry.pane_pid, Some(4242));
        assert!(!entry.pane_dead && entry.exit_code.is_none());
        assert_eq!((entry.cols, entry.rows), (Some(132), Some(37)));
        assert!(entry.bracket_paste_flag);
    }

    /// FSR2: `describe()` surfaces `@kb_renderer=fullscreen` as the typed
    /// renderer and serialises it; a holder without the option (or with any
    /// other value) lists no renderer at all, byte-identical to before.
    #[tokio::test]
    async fn describe_reports_the_fullscreen_renderer_only() {
        use std::os::unix::fs::PermissionsExt;
        for (reply, expect) in [
            ("fullscreen", Some(crate::wire::Renderer::Fullscreen)),
            ("classic", None),
            ("", None),
        ] {
            let root = tempfile::tempdir().unwrap();
            let script = root.path().join("tmux.sh");
            let body = format!(
                "#!/bin/sh\n\
                 case \"$*\" in\n\
                 *'#{{pane_pid}}'*) printf '4242\\t0\\t\\t132\\t37\\t1\\n' ;;\n\
                 *@kb_harness*) echo claude ;;\n\
                 *@kb_renderer*) echo '{reply}' ;;\n\
                 esac\n\
                 exit 0\n"
            );
            std::fs::write(&script, body).unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            let cfg = crate::runner::config::RunnerConfig::test_config(
                root.path().join("run"),
                script.to_string_lossy().into_owned(),
                std::path::PathBuf::from("/dev/null"),
            );
            let runner = Runner::with_supervisor(
                cfg,
                crate::runner::supervisor::fake::FakeSupervisor::new(),
            );
            let entry = describe(&runner, "abcd1234", &runner.sessions_dir()).await;
            assert!(!entry.stale, "the holder answered");
            assert_eq!(entry.renderer, expect, "reply {reply:?}");
            let json = serde_json::to_string(&entry).unwrap();
            assert_eq!(
                json.contains("\"renderer\":\"fullscreen\""),
                expect.is_some(),
                "{json}"
            );
            assert_eq!(json.contains("renderer"), expect.is_some(), "{json}");
            let info = session_entry_info(&entry);
            assert_eq!(info.renderer, expect);
        }
    }

    #[test]
    fn list_item_never_serialises_argv_or_env() {
        let entry = SessionEntry {
            id: "abcd1234".to_string(),
            harness: Some("omp".to_string()),
            cwd: Some("/work/proj".to_string()),
            started_unix: Some(1_234_567_890),
            resume_sid: None,
            pane_pid: Some(4242),
            pane_dead: false,
            exit_code: None,
            cols: Some(120),
            rows: Some(40),
            bracket_paste_flag: false,
            grid_owner: None,
            conf_version: 2,
            anchor_pid: Some(99),
            stale: false,
            renderer: None,
        };
        let json = serde_json::to_string(&entry).unwrap();
        assert!(!json.contains("argv"), "list items must not carry argv");
        assert!(!json.contains("env"), "list items must not carry env");
        assert!(json.contains("\"harness\":\"omp\""));
        assert!(json.contains("\"anchor_pid\":99"));
        assert!(json.contains("\"conf_version\":2"));
    }

    /// The list RPC's `SessionInfo` array parses as `SessionInfo`s for
    /// live entries AND stale sockets (null facts, `stale: true`): one
    /// type covers both, and every entry round-trips.
    #[test]
    fn list_entries_convert_to_deserializable_session_info() {
        use crate::wire::SessionInfo;
        let live = SessionEntry {
            id: "abcd1234".to_string(),
            harness: Some("omp".to_string()),
            cwd: Some("/work/proj".to_string()),
            started_unix: Some(1_234_567_890),
            resume_sid: Some("resume-1".to_string()),
            pane_pid: Some(4242),
            pane_dead: false,
            exit_code: None,
            cols: Some(120),
            rows: Some(40),
            bracket_paste_flag: true,
            grid_owner: None,
            conf_version: 2,
            anchor_pid: Some(99),
            stale: false,
            renderer: None,
        };
        let info = session_entry_info(&live);
        assert_eq!(info.id, "abcd1234");
        assert_eq!(info.harness, Some(crate::wire::Harness::Omp));
        assert_eq!(info.pane_pid, Some(4242));
        assert!(!info.stale);
        let json = serde_json::to_string(&info).unwrap();
        let back: SessionInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(back, info, "SessionInfo must round-trip");
        let stale = SessionEntry {
            id: "deadbeef".to_string(),
            harness: None,
            cwd: None,
            started_unix: None,
            resume_sid: None,
            pane_pid: None,
            pane_dead: false,
            exit_code: None,
            cols: None,
            rows: None,
            bracket_paste_flag: false,
            grid_owner: None,
            conf_version: 0,
            anchor_pid: None,
            stale: true,
            renderer: None,
        };
        let info = session_entry_info(&stale);
        assert!(info.stale);
        assert_eq!(info.id, "deadbeef");
        assert!(
            info.harness.is_none() && info.cwd.is_none() && info.pane_pid.is_none(),
            "stale facts must be explicit nulls"
        );
        let json = serde_json::to_string(&info).unwrap();
        assert!(json.contains("\"harness\":null"), "explicit null: {json}");
        assert!(json.contains("\"stale\":true"));
        let back: SessionInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(back, info, "stale SessionInfo must round-trip");
    }
}
