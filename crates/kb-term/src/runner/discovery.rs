//! Discovery: state-free listing of sessions.
//!
//! The runner has no database. [`list_sessions`] globs
//! `<run-dir>/s/*.sock`; for each stem passing [`valid_id`] it reads the
//! `@kb_*` user options and the pane facts. A socket that is not answered
//! (BPH-S1) is either GONE (tmux says no server is there: the row is filled
//! from the terminal's launch and exit records and carries `ended`) or
//! UNRESPONSIVE (no answer within 2 s, or an error nobody recognises: it may
//! be alive, so it carries `unresponsive` and nothing else). Both stay
//! `stale: true` for readers that predate the split, and nothing is deleted
//! here. Terminals with no socket at all but a launch or exit record are
//! listed as gone too. Never exposes argv or env.
//!
//! Starting a tmux client costs hundreds of ms on a loaded host, so one
//! session is described by ONE process (a `;` chain, `description_argv`),
//! and a question about one session describes that session alone
//! (`describe_session`), never the whole listing. The listing asks
//! [`DESCRIBED_AT_ONCE`] holders at a time, so one that does not answer does
//! not add its whole 2 s to the wait for the others.

use std::future::Future;
use std::path::Path;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use serde::Serialize;

use crate::runner::grid::OWNER_OPTION;
use crate::runner::ids::valid_id;
use crate::runner::kill::is_no_server_answer;
use crate::runner::look::{FOLLOWS_OPTION, LOOK_OPTION};
use crate::runner::memory;
use crate::runner::meta::{clean_label, clean_title};
use crate::runner::persist::PASTE_ONLY_OPTION;
use crate::runner::records;
use crate::runner::supervisor::Supervisor;
use crate::runner::tmux::Tmux;
use crate::runner::{Runner, RunnerError};
use crate::wire::TermMeta;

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
    /// The terminal's look (`@kb_look`); absent for one that never got one.
    pub look: Option<crate::wire::Look>,
    /// Its program was started on a theme that follows the look.
    pub look_follows: bool,
    /// The holder did not answer inside the probe window (BPH-S1): it may be
    /// alive. `stale` is true as well, for readers that predate the split.
    pub unresponsive: bool,
    /// Why the terminal ended, for a terminal with no holder (BPH-S1).
    pub ended: Option<crate::wire::EndedInfo>,
    /// The cgroup memory of a live holder, filled by the listing only.
    pub memory: Option<crate::wire::MemoryFacts>,
    /// Label, pin and title; `None` when the holder has no pane to ask or
    /// does not answer.
    pub meta: Option<TermMeta>,
}

impl Serialize for SessionEntry {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let extras = usize::from(self.renderer.is_some())
            + usize::from(self.look.is_some())
            + usize::from(self.look_follows)
            + usize::from(self.unresponsive)
            + usize::from(self.ended.is_some())
            + usize::from(self.memory.is_some())
            + 3 * usize::from(self.meta.is_some());
        let mut map = s.serialize_map(Some(15 + extras))?;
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
        if let Some(look) = &self.look {
            map.serialize_entry("look", look)?;
        }
        if self.look_follows {
            map.serialize_entry("look_follows", &true)?;
        }
        if self.unresponsive {
            map.serialize_entry("unresponsive", &true)?;
        }
        if let Some(ended) = &self.ended {
            map.serialize_entry("ended", ended)?;
        }
        if let Some(memory) = &self.memory {
            map.serialize_entry("memory", memory)?;
        }
        if let Some(meta) = &self.meta {
            map.serialize_entry("label", &meta.label)?;
            map.serialize_entry("pinned", &meta.pinned)?;
            map.serialize_entry("title", &meta.title)?;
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
        look: entry.look,
        look_follows: entry.look_follows,
        unresponsive: entry.unresponsive,
        ended: entry.ended.clone(),
        memory: entry.memory.clone(),
        // The listing alone knows it (`runner::place`).
        place: None,
        browser: None,
        meta: entry.meta.clone(),
    }
}

/// The ids of every holder socket (`<run-dir>/s/*.sock`), sorted.
pub(crate) fn session_ids<S: Supervisor>(runner: &Runner<S>) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(runner.sessions_dir()) else {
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
    ids
}

/// How many holders a listing asks at the same time: each is a tmux process,
/// and starting those is what costs on a loaded host.
const DESCRIBED_AT_ONCE: usize = 4;

/// Await `questions`, at most [`DESCRIBED_AT_ONCE`] at a time. The answers
/// come back in the order of the questions, whichever was ready first.
async fn side_by_side<F: Future>(questions: Vec<F>) -> Vec<F::Output> {
    stream::iter(questions)
        .buffered(DESCRIBED_AT_ONCE)
        .collect()
        .await
}

/// Glob `<run-dir>/s/*.sock` and describe every holder, then add the
/// terminals that have no holder at all but left a record (BPH-S1): a paused
/// or killed terminal is listed as an `ended` row, never silently dropped.
pub async fn list_sessions<S: Supervisor>(runner: &Runner<S>) -> Vec<SessionEntry> {
    let dir = runner.sessions_dir();
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name())
        .filter_map(|n| n.into_string().ok())
        .collect();
    let mut ids: Vec<String> = names
        .iter()
        .filter_map(|n| n.strip_suffix(".sock").map(ToString::to_string))
        .filter(|id| valid_id(id))
        .collect();
    ids.sort();
    // Terminals with no socket: a directory that holds a launch or exit
    // record. A directory with neither (an upload dir, say) is not a terminal.
    let mut recorded: Vec<String> = names
        .iter()
        .filter(|n| valid_id(n) && ids.binary_search(n).is_err())
        .filter(|n| {
            let d = records::session_dir(&dir, n);
            d.join(records::EXIT_FILE).is_file() || d.join(records::LAUNCH_FILE).is_file()
        })
        .cloned()
        .collect();
    recorded.sort();
    let roots = &runner.roots();
    let rows: Vec<_> = ids
        .into_iter()
        .map(|id| async move {
            let mut entry = describe(runner, &id).await.entry;
            if !entry.stale {
                entry.memory = memory::row_facts(roots, &id, entry.pane_pid);
            }
            entry
        })
        .collect();
    let mut out = side_by_side(rows).await;
    for id in recorded {
        out.push(gone_entry(&dir, &id));
    }
    out
}

/// The terminals that ended (BPH-S1): every directory with a record and no
/// answering holder. Reads files and sockets-by-name only; no process is
/// started, so the op is safe under any load.
pub fn ended_rows<S: Supervisor>(runner: &Runner<S>) -> Vec<crate::wire::EndedRow> {
    let dir = runner.sessions_dir();
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = rd
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_id(n))
        .filter(|n| {
            records::session_dir(&dir, n)
                .join(records::EXIT_FILE)
                .is_file()
        })
        .collect();
    ids.sort();
    let mut rows = Vec::new();
    for id in ids {
        let Some(exit) = records::read_exit(&records::session_dir(&dir, &id)) else {
            continue;
        };
        // A live holder with a `pausing` record is not an ended row yet.
        if exit.info.state == crate::wire::ExitState::Pausing && runner.holder_socket(&id).exists()
        {
            continue;
        }
        let entry = gone_entry(&dir, &id);
        rows.push(crate::wire::EndedRow {
            harness: entry
                .harness
                .as_deref()
                .and_then(crate::wire::Harness::parse),
            cwd: entry.cwd,
            started_unix: entry.started_unix,
            resume_sid: entry.resume_sid,
            renderer: entry.renderer,
            ended: exit.info,
            id,
        });
    }
    rows
}

/// A terminal with no holder, described from its records (BPH-S1). The row
/// is `stale` (older readers treat it as a leftover) and carries `ended`:
/// its exit record, or `reason: unknown` when nothing was written (a holder
/// that died before this runner version, or a record that was lost).
pub(crate) fn gone_entry(sessions_dir: &Path, id: &str) -> SessionEntry {
    let dir = records::session_dir(sessions_dir, id);
    let launch = records::read_launch(&dir);
    let exit = records::read_exit(&dir);
    SessionEntry {
        id: id.to_string(),
        harness: launch.as_ref().map(|l| l.harness.clone()),
        cwd: launch.as_ref().map(|l| l.cwd.clone()),
        started_unix: launch.as_ref().map(|l| l.started_unix),
        resume_sid: launch.as_ref().and_then(|l| l.resume_sid.clone()),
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
        renderer: launch
            .as_ref()
            .and_then(|l| l.renderer.as_deref())
            .and_then(crate::wire::Renderer::parse)
            .filter(|r| *r == crate::wire::Renderer::Fullscreen),
        look: launch
            .as_ref()
            .and_then(|l| l.look.as_deref())
            .and_then(crate::wire::Look::parse),
        // No program runs: nothing follows.
        look_follows: false,
        unresponsive: false,
        ended: Some(exit.map(|r| r.info).unwrap_or_else(|| {
            crate::wire::EndedInfo::new(
                crate::wire::ExitState::Done,
                crate::wire::EndReason::Unknown,
                crate::wire::EndedBy::Unknown,
            )
        })),
        memory: None,
        meta: None,
    }
}

/// What one holder answered about itself.
pub(crate) struct Description {
    /// The session as the listing shows it.
    pub entry: SessionEntry,
    /// The durable `@kb_paste_only` flag (`false` when unset or stale). Not
    /// part of the listing: it is read in the same process so a first
    /// keystroke does not need one of its own.
    pub paste_only: bool,
}

/// Describe session `id` alone, whatever else runs on the host. `None` when
/// `id` is no session id or has no holder socket (nothing is started then);
/// a socket that does not answer is a stale entry, as in the listing.
pub(crate) async fn describe_session<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
) -> Option<Description> {
    if !valid_id(id) || !runner.holder_socket(id).exists() {
        return None;
    }
    Some(describe(runner, id).await)
}

/// How long a holder has to answer before it is listed as stale.
const DESCRIBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Printed after each option of a description. An unset option prints
/// nothing at all, so the values cannot be told apart without it. Plain
/// text: `display-message` expands `#` and `%`.
const FIELD_END: &str = "kb-term:end-of-field";

/// [`FIELD_END`] on a line of its own: what stands between the last option
/// and the pane facts.
const LAST_FIELD_END: &str = "\nkb-term:end-of-field\n";

/// The options a description reads, in the order it prints them. `@kb_cwd`
/// is the one value with free text (a directory name may hold anything but
/// NUL), so it comes last: the options before it are counted from the front
/// and the pane facts start after the last [`LAST_FIELD_END`], so no
/// directory name can shift another field. The label and the title are free
/// text too, and they are part of the pane facts' one line: neither can
/// stand on a line of its own.
const DESCRIBED_OPTIONS: [&str; 11] = [
    "@kb_harness",
    "@kb_started",
    "@kb_resume_sid",
    "@kb_anchor_pid",
    "@kb_conf_version",
    OWNER_OPTION,
    "@kb_renderer",
    LOOK_OPTION,
    FOLLOWS_OPTION,
    PASTE_ONLY_OPTION,
    "@kb_cwd",
];

/// The one tmux command line that describes a holder: a `;` chain of the
/// same `show-options -gqv` reads the single-option readers use, then the
/// pane facts. The pane facts come last because they are the only command
/// here that can fail on a holder that answers (one with no pane yet), and
/// tmux drops the rest of a chain after a failure.
fn description_argv() -> Vec<&'static str> {
    let mut argv = Vec::with_capacity(DESCRIBED_OPTIONS.len() * 8 + 5);
    for option in DESCRIBED_OPTIONS {
        argv.extend(["show-options", "-gqv", option, ";"]);
        argv.extend(["display-message", "-p", FIELD_END, ";"]);
    }
    argv.extend(["display-message", "-p", "-t", "kb", PANE_FACTS_FORMAT]);
    argv
}

async fn describe<S: Supervisor>(runner: &Runner<S>, id: &str) -> Description {
    let sock = runner.holder_socket(id);
    let mut entry = SessionEntry {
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
        look: None,
        look_follows: false,
        unresponsive: false,
        ended: None,
        memory: None,
        meta: None,
    };
    let answer = runner
        .tmux
        .run(&sock, &description_argv(), Some(DESCRIBE_TIMEOUT))
        .await;
    // A holder with no pane fails the last command only: it printed its
    // options, so it is alive.
    let stdout = match answer {
        Ok(o) if o.ok || o.stdout.contains(FIELD_END) => o.stdout,
        // tmux ANSWERED that no server is there (connection refused, socket
        // inode left by a dead holder): the terminal is GONE. Its identity
        // and cause come from the records it left.
        Ok(o) if is_no_server_answer(&o.stderr) => {
            return Description {
                entry: gone_entry(&runner.sessions_dir(), id),
                paste_only: false,
            };
        }
        // No answer in time, a spawn failure, or an error nobody recognises:
        // it proves nothing about the holder, which may well be alive. It is
        // never reaped or resumed on this evidence.
        _ => {
            entry.unresponsive = true;
            return Description {
                entry,
                paste_only: false,
            };
        }
    };
    entry.stale = false;
    let paste_only = read_description(&stdout, &mut entry);
    Description { entry, paste_only }
}

/// Fill `entry` from the output of [`description_argv`] and return the
/// `paste_only` flag. A missing, empty or unparsable field leaves its fact
/// unset. The reads below follow [`DESCRIBED_OPTIONS`] one for one.
fn read_description(stdout: &str, entry: &mut SessionEntry) -> bool {
    if !stdout.contains(FIELD_END) {
        return false;
    }
    let mut fields = stdout.splitn(DESCRIBED_OPTIONS.len(), FIELD_END);
    let mut value = || {
        fields
            .next()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToString::to_string)
    };
    entry.harness = value();
    entry.started_unix = value().and_then(|s| s.parse().ok());
    entry.resume_sid = value();
    entry.anchor_pid = value().and_then(|s| s.parse().ok());
    entry.conf_version = value().and_then(|s| s.parse().ok()).unwrap_or(0);
    entry.grid_owner = value();
    // Only `fullscreen` is ever recorded; anything else reads as classic.
    entry.renderer = value()
        .and_then(|s| crate::wire::Renderer::parse(&s))
        .filter(|r| *r == crate::wire::Renderer::Fullscreen);
    entry.look = value().and_then(|s| crate::wire::Look::parse(&s));
    entry.look_follows = value().as_deref() == Some("1");
    let paste_only = value().as_deref() == Some("1");
    // What is left is `<cwd> LAST_FIELD_END <pane facts>`, split from the end.
    if let Some((cwd, facts)) = fields
        .next()
        .and_then(|rest| rest.rsplit_once(LAST_FIELD_END))
    {
        let cwd = cwd.trim();
        entry.cwd = (!cwd.is_empty()).then(|| cwd.to_string());
        if let Some(f) = parse_pane_facts(facts) {
            entry.pane_pid = f.pane_pid;
            entry.pane_dead = f.pane_dead;
            entry.exit_code = f.exit_code;
            entry.cols = f.cols;
            entry.rows = f.rows;
            entry.bracket_paste_flag = f.bracket_paste_flag;
            entry.meta = Some(f.meta);
        }
    }
    paste_only
}

/// The `display-message -p` format for the pane facts. TAB-separated:
/// `#{pane_dead_status}` is EMPTY for a live pane, and a whitespace split
/// collapses that empty field, shifting every later column (a live
/// 120x40 pane read as 40x1). tmux prints the value of a variable as it is,
/// so a label or a title that holds a format of its own stays text. The
/// title is the program's and comes last: whatever it holds, it ends no
/// other field.
const PANE_FACTS_FORMAT: &str = "#{pane_pid}\t#{pane_dead}\t#{pane_dead_status}\t#{window_width}\t#{window_height}\t#{bracket_paste_flag}\t#{host}\t#{@kb_pinned}\t#{@kb_label}\t#{pane_title}";

/// How many fields [`PANE_FACTS_FORMAT`] prints.
const PANE_FACTS: usize = 10;

/// Parsed [`PANE_FACTS_FORMAT`] output.
#[derive(Debug, PartialEq, Eq)]
struct PaneFacts {
    pane_pid: Option<u32>,
    pane_dead: bool,
    exit_code: Option<i32>,
    cols: Option<u16>,
    rows: Option<u16>,
    bracket_paste_flag: bool,
    meta: TermMeta,
}

/// Parse [`PANE_FACTS_FORMAT`] output. Fields are split on TAB and empty
/// fields are kept, so a live pane's empty exit status cannot shift the
/// grid columns; everything after the ninth TAB is the title.
fn parse_pane_facts(stdout: &str) -> Option<PaneFacts> {
    let parts: Vec<&str> = stdout.splitn(PANE_FACTS, '\t').collect();
    let [pid, dead, exit, cols, rows, paste, host, pinned, label, title] = parts[..] else {
        return None;
    };
    let pane_dead = dead == "1";
    Some(PaneFacts {
        pane_pid: pid.parse().ok(),
        pane_dead,
        exit_code: if pane_dead { exit.parse().ok() } else { None },
        cols: cols.parse().ok(),
        rows: rows.parse().ok(),
        bracket_paste_flag: paste == "1",
        meta: TermMeta {
            label: clean_label(label),
            pinned: pinned == "1",
            title: clean_title(title, host),
        },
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

/// A host for tests: three holder sockets and a tmux stand-in that logs one
/// line per process, so a test can count what an action starts and see which
/// holder it asked.
#[cfg(test)]
pub(crate) mod fake_host {
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::time::Duration;

    use crate::runner::config::RunnerConfig;
    use crate::runner::supervisor::fake::FakeSupervisor;
    use crate::runner::Runner;

    /// The sessions the host has.
    pub(crate) const IDS: [&str; 3] = ["aaaa1111", "bbbb2222", "cccc3333"];

    /// The stand-in runs a `;` chain the way tmux does: every command in
    /// turn, in one process; a write changes nothing it answers. Its panes
    /// are 132x37 with bracketed paste on, on a machine called `host-1`;
    /// an attached client draws one byte once its pty is raw, as tmux does,
    /// then records its raw input in `typed.bin`. While the
    /// file `down` exists no holder answers, and while `no-pane` exists a
    /// holder answers for its options but fails on its pane. A holder with a
    /// file `silent-<id>` never answers, and while `together` exists a holder
    /// answers only once every holder has been asked.
    const SCRIPT: &str = r##"#!/bin/sh
printf '%s\n' "$*" >> '__DIR__/calls.log'
if [ -e '__DIR__/down' ]; then exit 1; fi
if [ -e '__DIR__/gone' ]; then echo 'error connecting to x (Connection refused)' >&2; exit 1; fi
id=${2##*/}
id=${id%.sock}
if [ -e "__DIR__/silent-$id" ]; then exec sleep 30; fi
if [ -e '__DIR__/together' ]; then
  : > "__DIR__/asked-$id"
  for other in __IDS__; do
    while [ ! -e "__DIR__/asked-$other" ]; do sleep 0.02; done
  done
fi
case "$*" in
  *attach-session*) stty raw -echo; printf .; : > '__DIR__/ready'; exec cat >> '__DIR__/typed.bin' ;;
esac
shift 2
cmd=
for word in "$@" ';'; do
  if [ "$word" != ';' ]; then cmd="$cmd $word"; continue; fi
  case "$cmd" in
__OPTIONS__
  ' set-option '*) ;;
  *'#{pane_pid}'*)
    if [ -e '__DIR__/no-pane' ]; then exit 1; fi
    printf '4242\t0\t\t132\t37\t1\thost-1\t%s\t%s\t%s\n' '__PINNED__' '__LABEL__' '__TITLE__' ;;
  *' #{pane_id}') echo '%0' ;;
  ' list-clients '*) if [ -e '__DIR__/clients' ]; then cat '__DIR__/clients'; fi ;;
  *'#{@kb_pinned}'*) printf '%s\t%s\n' '__PINNED__' '__LABEL__' ;;
  *' #{window_width} #{window_height}') echo '132 37' ;;
  ' display-message -p #{bracket_paste_flag}') echo 1 ;;
  ' display-message -p '*) printf '%s\n' "${cmd# display-message -p }" ;;
  esac
  cmd=
done
exit 0
"##;

    pub(crate) struct FakeHost {
        pub(crate) runner: Runner<FakeSupervisor>,
        dir: tempfile::TempDir,
    }

    impl FakeHost {
        /// A host whose holders all carry `options`; any other option reads
        /// as unset (`show-options -gqv` prints nothing). `pane_title` is
        /// the title of their panes, tmux's own default when not given.
        pub(crate) fn new(options: &[(&str, &str)]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let value = |key: &str| options.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
            let answers: Vec<String> = options
                .iter()
                .map(|(k, v)| format!("  ' show-options -gqv {k}') printf '%s\\n' '{v}' ;;"))
                .collect();
            let body = SCRIPT
                .replace("__DIR__", &dir.path().display().to_string())
                .replace("__IDS__", &IDS.join(" "))
                .replace("__OPTIONS__", &answers.join("\n"))
                .replace("__PINNED__", value("@kb_pinned").unwrap_or_default())
                .replace("__LABEL__", value("@kb_label").unwrap_or_default())
                .replace("__TITLE__", value("pane_title").unwrap_or("host-1"));
            let script = dir.path().join("tmux.sh");
            crate::write_script::write_script(&script, body).unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            let sessions = dir.path().join("run").join("s");
            std::fs::create_dir_all(&sessions).unwrap();
            for id in IDS {
                std::fs::write(sessions.join(format!("{id}.sock")), b"").unwrap();
            }
            let cfg = RunnerConfig::test_config(
                dir.path().join("run"),
                script.to_string_lossy().into_owned(),
                PathBuf::from("/dev/null"),
            );
            FakeHost {
                runner: Runner::with_supervisor(cfg, FakeSupervisor::new()),
                dir,
            }
        }

        /// The argument list of every process started so far, in order.
        pub(crate) fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.path().join("calls.log"))
                .unwrap_or_default()
                .lines()
                .map(ToString::to_string)
                .collect()
        }

        /// What every holder answers to `list-clients`.
        pub(crate) fn set_clients(&self, lines: &str) {
            std::fs::write(self.dir.path().join("clients"), format!("{lines}\n")).unwrap();
        }

        /// From now on no holder answers.
        pub(crate) fn stop_answering(&self) {
            std::fs::write(self.dir.path().join("down"), b"").unwrap();
        }

        /// From now on holder `id` alone never answers.
        pub(crate) fn silence(&self, id: &str) {
            std::fs::write(self.dir.path().join(format!("silent-{id}")), b"").unwrap();
        }

        /// From now on a holder answers only once all of them were asked.
        pub(crate) fn answer_together(&self) {
            std::fs::write(self.dir.path().join("together"), b"").unwrap();
        }

        /// From now on tmux answers, for every holder, that no server is
        /// there (a dead holder's leftover socket).
        pub(crate) fn holders_are_gone(&self) {
            std::fs::write(self.dir.path().join("gone"), b"").unwrap();
        }

        /// From now on no holder has a pane.
        pub(crate) fn drop_panes(&self) {
            std::fs::write(self.dir.path().join("no-pane"), b"").unwrap();
        }

        /// Wait until a hidden client is attached with its pty raw (its
        /// start is logged by then).
        pub(crate) async fn client_attached(&self) {
            let ready = self.dir.path().join("ready");
            Self::wait_until("the hidden client", || ready.exists()).await;
        }

        /// Wait until the hidden client has received exactly `want`.
        pub(crate) async fn typed(&self, want: &[u8]) {
            let file = self.dir.path().join("typed.bin");
            Self::wait_until("the typed bytes", || {
                std::fs::read(&file).is_ok_and(|b| b == want)
            })
            .await;
        }

        async fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
            let start = std::time::Instant::now();
            while !ok() {
                assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "timed out waiting for {what}"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake_host::{FakeHost, IDS};
    use super::*;

    /// The exact live-pane line tmux prints: the empty
    /// `#{pane_dead_status}` field must not shift the grid columns.
    #[test]
    fn live_pane_facts_keep_the_grid_despite_the_empty_exit_status() {
        let f = parse_pane_facts("23517\t0\t\t120\t40\t1\thost-1\t\t\thost-1\n").unwrap();
        assert_eq!(f.pane_pid, Some(23517));
        assert!(!f.pane_dead);
        assert_eq!(f.exit_code, None);
        assert_eq!((f.cols, f.rows), (Some(120), Some(40)));
        assert!(f.bracket_paste_flag);
        assert_eq!(f.meta, TermMeta::default(), "nothing set is known unset");
        let f = parse_pane_facts("23517\t0\t\t120\t40\t0\thost-1\t\t\thost-1\n").unwrap();
        assert!(!f.bracket_paste_flag);
    }

    #[test]
    fn dead_pane_facts_parse_the_exit_status() {
        let f = parse_pane_facts("23517\t1\t127\t120\t40\t0\thost-1\t\t\thost-1\n").unwrap();
        assert!(f.pane_dead);
        assert_eq!(f.exit_code, Some(127));
        assert_eq!((f.cols, f.rows), (Some(120), Some(40)));
    }

    #[test]
    fn pane_facts_format_is_tab_separated_and_garbage_is_none() {
        assert!(!PANE_FACTS_FORMAT.contains(' '));
        assert_eq!(PANE_FACTS_FORMAT.matches('\t').count(), PANE_FACTS - 1);
        assert_eq!(parse_pane_facts(""), None);
        assert_eq!(parse_pane_facts("1 2 3 4 5"), None);
    }

    /// The title is whatever the program wrote: a TAB or a line break in it
    /// ends no other field, and is not in the listed title either.
    #[test]
    fn a_title_with_tabs_and_line_breaks_stays_one_title() {
        let f = parse_pane_facts(
            "7\t0\t\t120\t40\t1\thost-1\t1\tmy label\ta\tb\n9\t1\t3\u{202e}c \u{1b}\n",
        )
        .unwrap();
        assert_eq!((f.pane_pid, f.pane_dead), (Some(7), false));
        assert_eq!((f.cols, f.rows), (Some(120), Some(40)));
        assert_eq!(
            f.meta,
            TermMeta {
                label: Some("my label".to_string()),
                pinned: true,
                title: Some("ab913c".to_string()),
            }
        );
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
        let host = FakeHost::new(&[("@kb_harness", "omp")]);
        let entry = describe(&host.runner, IDS[0]).await.entry;
        assert!(!entry.stale, "the holder answered");
        assert_eq!(entry.harness.as_deref(), Some("omp"));
        assert_eq!(entry.pane_pid, Some(4242));
        assert!(!entry.pane_dead && entry.exit_code.is_none());
        assert_eq!((entry.cols, entry.rows), (Some(132), Some(37)));
        assert!(entry.bracket_paste_flag);
    }

    /// One description is one process, and every fact it carries lands in
    /// its own field.
    #[tokio::test]
    async fn one_description_is_one_process_and_reads_every_fact() {
        let host = FakeHost::new(&[
            ("@kb_harness", "claude"),
            ("@kb_cwd", "/work/proj"),
            ("@kb_started", "1700000000"),
            ("@kb_resume_sid", "resume-1"),
            ("@kb_anchor_pid", "99"),
            ("@kb_conf_version", "2"),
            ("@kb_owner_grid", "kb-term"),
            ("@kb_renderer", "fullscreen"),
            ("@kb_look", "light"),
            ("@kb_look_follows", "1"),
            ("@kb_paste_only", "1"),
            ("@kb_label", "release"),
            ("@kb_pinned", "1"),
            ("pane_title", "fix the parser"),
        ]);
        let d = describe_session(&host.runner, IDS[1]).await.unwrap();
        assert_eq!(
            d.entry,
            SessionEntry {
                id: IDS[1].to_string(),
                harness: Some("claude".to_string()),
                cwd: Some("/work/proj".to_string()),
                started_unix: Some(1_700_000_000),
                resume_sid: Some("resume-1".to_string()),
                pane_pid: Some(4242),
                pane_dead: false,
                exit_code: None,
                cols: Some(132),
                rows: Some(37),
                bracket_paste_flag: true,
                grid_owner: Some("kb-term".to_string()),
                conf_version: 2,
                anchor_pid: Some(99),
                stale: false,
                renderer: Some(crate::wire::Renderer::Fullscreen),
                look: Some(crate::wire::Look::Light),
                look_follows: true,
                unresponsive: false,
                ended: None,
                memory: None,
                meta: Some(TermMeta {
                    label: Some("release".to_string()),
                    pinned: true,
                    title: Some("fix the parser".to_string()),
                }),
            }
        );
        assert!(d.paste_only);
        let calls = host.calls();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert!(calls[0].contains(&format!("{}.sock", IDS[1])), "{calls:?}");
    }

    /// An option that is not set prints nothing: it reads as unset, and the
    /// options around it keep their own values.
    #[tokio::test]
    async fn an_unset_option_reads_as_unset() {
        let host = FakeHost::new(&[("@kb_started", "1700000000"), ("@kb_cwd", "/work/proj")]);
        let d = describe_session(&host.runner, IDS[0]).await.unwrap();
        assert!(!d.entry.stale && !d.paste_only);
        assert_eq!(d.entry.started_unix, Some(1_700_000_000));
        assert_eq!(d.entry.cwd.as_deref(), Some("/work/proj"));
        assert_eq!(d.entry.harness, None);
        assert_eq!(d.entry.resume_sid, None);
        assert_eq!(d.entry.anchor_pid, None);
        assert_eq!(d.entry.conf_version, 0);
        assert_eq!(d.entry.grid_owner, None);
        assert_eq!(d.entry.renderer, None);
        assert_eq!((d.entry.look, d.entry.look_follows), (None, false));
        assert_eq!(d.entry.meta, Some(TermMeta::default()));
        assert_eq!((d.entry.cols, d.entry.rows), (Some(132), Some(37)));

        let bare = FakeHost::new(&[]);
        let d = describe_session(&bare.runner, IDS[0]).await.unwrap();
        assert!(!d.entry.stale, "a holder with no options still answers");
        assert_eq!((d.entry.harness, d.entry.cwd), (None, None));
        assert_eq!(d.entry.pane_pid, Some(4242));
    }

    /// The directory name is free text: one that spells the field separator
    /// moves neither the options before it nor the pane facts after it.
    #[tokio::test]
    async fn a_directory_named_like_the_separator_shifts_no_field() {
        let cwd = format!("/work/a\n{FIELD_END}\nb");
        let host = FakeHost::new(&[("@kb_harness", "omp"), ("@kb_cwd", cwd.as_str())]);
        let d = describe_session(&host.runner, IDS[0]).await.unwrap();
        assert_eq!(d.entry.harness.as_deref(), Some("omp"));
        assert_eq!(d.entry.cwd.as_deref(), Some(cwd.as_str()));
        assert_eq!(d.entry.pane_pid, Some(4242));
        assert_eq!((d.entry.cols, d.entry.rows), (Some(132), Some(37)));
    }

    /// A label or a title that spells the separator, or a format, is text
    /// like any other.
    #[tokio::test]
    async fn a_label_or_title_named_like_the_separator_shifts_no_field() {
        for text in [FIELD_END, "#{pane_pid} #(id)", "a;b \\ $HOME %H"] {
            let host = FakeHost::new(&[
                ("@kb_harness", "omp"),
                ("@kb_cwd", "/work/proj"),
                ("@kb_label", text),
                ("pane_title", text),
            ]);
            let d = describe_session(&host.runner, IDS[0]).await.unwrap();
            assert_eq!(d.entry.harness.as_deref(), Some("omp"));
            assert_eq!(d.entry.cwd.as_deref(), Some("/work/proj"));
            assert_eq!((d.entry.cols, d.entry.rows), (Some(132), Some(37)));
            let meta = d.entry.meta.expect("a holder with a pane knows them");
            assert_eq!(meta.label.as_deref(), Some(text));
            assert_eq!(meta.title.as_deref(), Some(text));
            assert!(!meta.pinned);
        }
    }

    /// A holder that prints its options and then fails on the pane facts is
    /// alive without a grid; one that prints nothing and fails is stale.
    #[tokio::test]
    async fn a_holder_without_a_pane_is_live_and_a_silent_one_is_stale() {
        let host = FakeHost::new(&[("@kb_harness", "omp"), ("@kb_cwd", "/work/proj")]);
        host.drop_panes();
        let d = describe_session(&host.runner, IDS[0]).await.unwrap();
        assert!(!d.entry.stale, "it printed its options");
        assert_eq!(d.entry.harness.as_deref(), Some("omp"));
        assert_eq!(d.entry.cwd.as_deref(), Some("/work/proj"));
        assert_eq!((d.entry.pane_pid, d.entry.cols), (None, None));

        host.stop_answering();
        let d = describe_session(&host.runner, IDS[0]).await.unwrap();
        assert!(d.entry.stale && d.entry.harness.is_none());
        assert_eq!(d.entry.meta, None, "not known, so absent from the row");
        assert_eq!(host.calls().len(), 2, "a silent holder is not asked twice");
    }

    /// The listing costs one process per holder; asking about an id with no
    /// holder costs none.
    #[tokio::test]
    async fn a_listing_starts_one_process_per_holder_and_an_unknown_id_none() {
        let host = FakeHost::new(&[("@kb_harness", "omp")]);
        for id in ["dddd4444", "../aaaa1111", ""] {
            assert!(describe_session(&host.runner, id).await.is_none(), "{id:?}");
        }
        assert!(host.calls().is_empty());
        let ids: Vec<String> = list_sessions(&host.runner)
            .await
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, IDS);
        assert_eq!(host.calls().len(), IDS.len());
    }

    /// `side_by_side` over one answer per entry of `millis`: the virtual time
    /// it took, and the most answers that were awaited at once.
    async fn ask_side_by_side(millis: &[u64]) -> (u128, usize) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let running = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        let (running, most) = (&running, &most);
        let questions: Vec<_> = millis
            .iter()
            .copied()
            .enumerate()
            .map(|(i, ms)| async move {
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                most.fetch_max(now, Ordering::SeqCst);
                if ms > 0 {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                }
                running.fetch_sub(1, Ordering::SeqCst);
                i
            })
            .collect();
        let start = tokio::time::Instant::now();
        let answers = side_by_side(questions).await;
        let took = start.elapsed().as_millis();
        assert_eq!(answers, (0..millis.len()).collect::<Vec<_>>(), "in order");
        (took, most.load(Ordering::SeqCst))
    }

    /// Nine answers of 100 ms are three steps, not nine, and never more than
    /// four are awaited at once.
    #[tokio::test(start_paused = true)]
    async fn nine_answers_take_three_steps_with_at_most_four_at_once() {
        assert_eq!(ask_side_by_side(&[100; 9]).await, (300, 4));
        // The first is the slowest of its step: the order holds all the same.
        assert_eq!(ask_side_by_side(&[90, 60, 30, 10]).await, (90, 4));
        assert_eq!(ask_side_by_side(&[]).await, (0, 0));
    }

    /// One answer that takes the whole limit costs that limit once, wherever
    /// it stands, and four of them side by side cost it once too.
    #[tokio::test(start_paused = true)]
    async fn a_silent_one_costs_its_limit_once() {
        let limit = DESCRIBE_TIMEOUT.as_millis();
        for silent in 0..9 {
            let mut millis = [0; 9];
            millis[silent] = limit as u64;
            assert_eq!(ask_side_by_side(&millis).await.0, limit, "at {silent}");
        }
        assert_eq!(ask_side_by_side(&[limit as u64; 4]).await, (limit, 4));
    }

    /// The listing itself asks side by side: these holders answer only once
    /// all of them were asked, so asking one after the other loses every row
    /// but the last.
    #[tokio::test]
    async fn a_listing_asks_its_holders_side_by_side() {
        let host = FakeHost::new(&[("@kb_harness", "omp")]);
        host.answer_together();
        let listed = list_sessions(&host.runner).await;
        let ids: Vec<&str> = listed.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, IDS);
        assert!(listed.iter().all(|e| !e.stale), "{listed:?}");
        assert_eq!(host.calls().len(), IDS.len(), "one process per holder");
    }

    /// A holder that never answers keeps its place, is `unresponsive` and
    /// `stale`, and changes nothing in the rows around it.
    #[tokio::test]
    async fn a_silent_holder_changes_no_other_row_of_the_listing() {
        let host = FakeHost::new(&[("@kb_harness", "omp"), ("@kb_cwd", "/work/proj")]);
        write_records(
            &host.runner.sessions_dir(),
            "0000aaaa",
            crate::wire::EndReason::Signal,
        );
        host.silence(IDS[1]);
        let listed = list_sessions(&host.runner).await;
        let ids: Vec<&str> = listed.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, [IDS[0], IDS[1], IDS[2], "0000aaaa"], "ended rows last");
        assert_eq!(host.calls().len(), IDS.len(), "one process per holder");
        let silent = &listed[1];
        assert!(silent.stale && silent.unresponsive);
        assert!(silent.ended.is_none() && silent.harness.is_none());
        for live in [&listed[0], &listed[2]] {
            assert!(!live.stale && !live.unresponsive && live.ended.is_none());
            assert_eq!(live.harness.as_deref(), Some("omp"));
            assert_eq!(live.cwd.as_deref(), Some("/work/proj"));
        }
        assert!(listed[3].stale && listed[3].ended.is_some());
    }

    /// FSR2: `describe()` surfaces `@kb_renderer=fullscreen` as the typed
    /// renderer and serialises it; a holder without the option (or with any
    /// other value) lists no renderer at all, byte-identical to before.
    #[tokio::test]
    async fn describe_reports_the_fullscreen_renderer_only() {
        for (reply, expect) in [
            ("fullscreen", Some(crate::wire::Renderer::Fullscreen)),
            ("classic", None),
            ("", None),
        ] {
            let host = FakeHost::new(&[("@kb_harness", "claude"), ("@kb_renderer", reply)]);
            let entry = describe(&host.runner, IDS[0]).await.entry;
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
            look: None,
            look_follows: false,
            unresponsive: false,
            ended: None,
            memory: None,
            meta: None,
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
            look: None,
            look_follows: false,
            unresponsive: false,
            ended: None,
            memory: None,
            meta: Some(TermMeta {
                label: Some("release".to_string()),
                pinned: true,
                title: None,
            }),
        };
        let info = session_entry_info(&live);
        assert_eq!(info.id, "abcd1234");
        assert_eq!(info.harness, Some(crate::wire::Harness::Omp));
        assert_eq!(info.pane_pid, Some(4242));
        assert!(!info.stale);
        let json = serde_json::to_string(&info).unwrap();
        assert!(
            json.contains(r#""label":"release","pinned":true,"title":null"#),
            "{json}"
        );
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
            look: None,
            look_follows: false,
            unresponsive: false,
            ended: None,
            memory: None,
            meta: None,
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
        for key in ["label", "pinned", "title"] {
            assert!(!json.contains(key), "{key} is not known: {json}");
        }
        let back: SessionInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(back, info, "stale SessionInfo must round-trip");
    }

    fn write_records(sdir: &std::path::Path, id: &str, reason: crate::wire::EndReason) {
        let dir = sdir.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        records::write_launch(
            &dir,
            &records::LaunchRecord {
                schema: records::LAUNCH_SCHEMA.to_string(),
                harness: "omp".to_string(),
                cwd: "/work/proj".to_string(),
                started_unix: 1_700_000_000,
                resume_sid: Some("sid-9".to_string()),
                renderer: None,
                look: Some("light".to_string()),
                own_theme: false,
            },
        )
        .unwrap();
        let mut info = crate::wire::EndedInfo::new(
            crate::wire::ExitState::Done,
            reason,
            crate::wire::EndedBy::Host,
        );
        info.at_unix = Some(1_700_000_500);
        assert!(records::create_exit_exclusive(&dir, &records::ExitRecord::new(info)).unwrap());
    }

    /// BPH-S1: tmux ANSWERING that no server is there is GONE (the row is
    /// filled from the terminal's records and says why it ended), while a
    /// holder that is merely silent is UNRESPONSIVE (it may be alive, so
    /// nothing is claimed about it). Both stay `stale` for older readers.
    #[tokio::test]
    async fn a_dead_holder_is_gone_and_a_silent_one_is_unresponsive() {
        let host = FakeHost::new(&[("@kb_harness", "omp")]);
        write_records(
            &host.runner.sessions_dir(),
            IDS[0],
            crate::wire::EndReason::OomKill,
        );
        host.holders_are_gone();
        let d = describe_session(&host.runner, IDS[0]).await.unwrap();
        assert!(d.entry.stale && !d.entry.unresponsive);
        assert_eq!(d.entry.harness.as_deref(), Some("omp"));
        assert_eq!(d.entry.cwd.as_deref(), Some("/work/proj"));
        assert_eq!(d.entry.resume_sid.as_deref(), Some("sid-9"));
        assert_eq!(d.entry.look, Some(crate::wire::Look::Light));
        let ended = d.entry.ended.expect("a gone row says why");
        assert_eq!(ended.reason, crate::wire::EndReason::OomKill);
        assert_eq!(ended.at_unix, Some(1_700_000_500));
        // No record at all: still gone, never invented: reason unknown.
        let d = describe_session(&host.runner, IDS[1]).await.unwrap();
        assert!(d.entry.stale && !d.entry.unresponsive);
        assert_eq!(
            d.entry.ended.unwrap().reason,
            crate::wire::EndReason::Unknown
        );

        let silent = FakeHost::new(&[("@kb_harness", "omp")]);
        write_records(
            &silent.runner.sessions_dir(),
            IDS[0],
            crate::wire::EndReason::OomKill,
        );
        silent.stop_answering();
        let d = describe_session(&silent.runner, IDS[0]).await.unwrap();
        assert!(d.entry.stale && d.entry.unresponsive);
        assert!(
            d.entry.ended.is_none(),
            "a silent holder is not declared dead"
        );
        assert!(d.entry.harness.is_none());
    }

    /// The wire form: `unresponsive` and `ended` appear only when true, so a
    /// live row is byte-identical to one from a runner that predates them.
    #[tokio::test]
    async fn the_new_row_fields_are_additive_on_the_wire() {
        let host = FakeHost::new(&[("@kb_harness", "omp")]);
        let live = describe(&host.runner, IDS[0]).await.entry;
        let json = serde_json::to_string(&session_entry_info(&live)).unwrap();
        for key in ["unresponsive", "ended", "memory"] {
            assert!(!json.contains(key), "{key} must be absent: {json}");
        }
        let json = serde_json::to_string(&live).unwrap();
        for key in ["unresponsive", "ended", "memory"] {
            assert!(!json.contains(key), "{key} must be absent: {json}");
        }
        write_records(
            &host.runner.sessions_dir(),
            IDS[0],
            crate::wire::EndReason::Signal,
        );
        host.holders_are_gone();
        let gone = describe(&host.runner, IDS[0]).await.entry;
        let info = session_entry_info(&gone);
        let json = serde_json::to_string(&info).unwrap();
        assert!(json.contains("\"stale\":true"), "{json}");
        assert!(json.contains("\"reason\":\"signal\""), "{json}");
        let back: crate::wire::SessionInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(back, info);
    }

    /// A terminal with no socket but a record is listed (as ended); a
    /// directory with no record (an upload dir) is not a terminal.
    #[tokio::test]
    async fn the_listing_includes_ended_terminals_that_left_only_a_record() {
        let host = FakeHost::new(&[("@kb_harness", "omp")]);
        let sdir = host.runner.sessions_dir();
        write_records(&sdir, "eeee5555", crate::wire::EndReason::PausedMemory);
        std::fs::create_dir_all(sdir.join("ffff6666")).unwrap();
        std::fs::write(sdir.join("ffff6666").join("upload.bin"), b"x").unwrap();
        // Launch record only: a holder that vanished without an exit record.
        std::fs::create_dir_all(sdir.join("gggg7777")).unwrap();
        records::write_launch(
            &sdir.join("gggg7777"),
            &records::LaunchRecord {
                schema: records::LAUNCH_SCHEMA.to_string(),
                harness: "claude".to_string(),
                cwd: "/w".to_string(),
                started_unix: 5,
                resume_sid: None,
                renderer: None,
                look: None,
                own_theme: false,
            },
        )
        .unwrap();
        let listed = list_sessions(&host.runner).await;
        let ids: Vec<&str> = listed.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec![IDS[0], IDS[1], IDS[2], "eeee5555", "gggg7777"]);
        let paused = &listed[3];
        assert!(paused.stale && !paused.unresponsive);
        assert_eq!(
            paused.ended.as_ref().unwrap().reason,
            crate::wire::EndReason::PausedMemory
        );
        assert_eq!(paused.harness.as_deref(), Some("omp"));
        let lost = &listed[4];
        assert_eq!(
            lost.ended.as_ref().unwrap().reason,
            crate::wire::EndReason::Unknown
        );
        assert_eq!(lost.harness.as_deref(), Some("claude"));
        // Live rows carry no `ended`.
        assert!(listed[..3].iter().all(|e| e.ended.is_none() && !e.stale));
    }

    /// The `ended` op: only terminals with an exit record, read from files;
    /// a live holder's `pausing` record is not an ended row yet. No process
    /// is started.
    #[tokio::test]
    async fn the_ended_op_lists_exit_records_and_starts_no_process() {
        let host = FakeHost::new(&[]);
        let sdir = host.runner.sessions_dir();
        write_records(&sdir, "eeee5555", crate::wire::EndReason::OomKill);
        // A final record whose leftover socket still exists: ended.
        write_records(&sdir, IDS[0], crate::wire::EndReason::Failed);
        // A pausing record with a live socket: not yet.
        let dir = sdir.join(IDS[1]);
        std::fs::create_dir_all(&dir).unwrap();
        let mut info = crate::wire::EndedInfo::new(
            crate::wire::ExitState::Pausing,
            crate::wire::EndReason::PausedManual,
            crate::wire::EndedBy::Operator,
        );
        info.at_unix = Some(3);
        records::create_exit_exclusive(&dir, &records::ExitRecord::new(info)).unwrap();
        let rows = ended_rows(&host.runner);
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec![IDS[0], "eeee5555"]);
        assert_eq!(rows[1].ended.reason, crate::wire::EndReason::OomKill);
        assert_eq!(rows[1].harness, Some(crate::wire::Harness::Omp));
        assert_eq!(rows[1].cwd.as_deref(), Some("/work/proj"));
        assert!(host.calls().is_empty(), "{:?}", host.calls());
    }
}
