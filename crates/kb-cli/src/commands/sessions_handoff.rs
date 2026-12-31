//! `kb sessions handoff` — continue a session in omp or Claude Code, whatever
//! tool it came from.
//!
//! The source is the harness's own session file (omp tree or Claude projects
//! dir) when there is one, else kb's capture: found by file name in `--from` /
//! `KB_SESSIONS_DIR`, or fetched from the daemon, which knows every corpus. A
//! tool can stop writing its file and go on working, so a copy of kb's that
//! goes clearly further than the file is the source instead ([`newer_copy`]).
//! Three products, the first two built by [`kb_core::sessions::handoff`]:
//!
//! * **brief** (default) — deterministic, LLM-free text for the NEW session
//!   of the target harness. Written to a 0600 file under the XDG cache (or
//!   `--out`), printed with `--print`, or handed straight to the harness
//!   with `--launch` (argv, never a shell).
//! * **transplant** (`--transplant`) — a native session file placed where the
//!   target harness looks for it (`claude -r <id>` / `omp -r <id>`). Never
//!   overwrites an existing file; `--dry-run` writes nothing.
//! * **the session itself** — `--transplant --launch` into the tool the
//!   session came from, in the folder it belongs to, needs no copy: the
//!   harness resumes its own file under the original id ([`own_session`] says
//!   when that is safe).
//!
//! Every brief and transplant preamble opens with the
//! `[kb-handoff from <harness> session <id>]` marker, which the kb session
//! parser reads back as `continued_from` lineage.
//!
//! `--exact` is none of these: the copy of a session file that kb's own buttons
//! make, see [`super::sessions_exact`].
//!
//! The verb usually runs in the pane of a new terminal, so a failure is one
//! plain sentence, and `--launch` waits for a key before the pane goes away.

use anyhow::{anyhow, bail, Context, Result};
use std::ffi::OsString;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use kb_core::session_bundle::claude_project_slug;
use kb_core::sessions::handoff::brief::{render_brief, BriefOptions};
use kb_core::sessions::handoff::transplant::{new_session_id, plan_transplant, TransplantOptions};
use kb_core::sessions::handoff::{
    claude, omp, Conversation, HandoffError, Harness, SourceHarness, SourceKind, HANDOFF_SCHEMA,
};
use kb_core::sessions::links::{LinkKind, LinkState};
use kb_core::sessions::resume::is_plain_token;
use kb_core::sessions::LIVE_WINDOW_SECS;

use super::import::{expand_tilde, sanitize_sid};
use super::session_bundle::{
    resume_hint, whole_session_id, CaptureCorpus, CaptureTranscript, JoinedTranscript,
};
use super::session_link::OpensSession;
use super::session_processes::Processes;
use super::session_terminal::session_id_for;
use super::sessions_unsaved::{last_entry_at, newest_copy, unsaved_dir};
use crate::http;

/// Fallback for the `version` field of a transplanted Claude transcript when
/// `claude --version` is unavailable.
const FALLBACK_CLAUDE_VERSION: &str = "2.1.318";

const DEFAULT_DAEMON: &str = "http://127.0.0.1:4000";

/// One transcript can be 80 MB, and the daemon has to decode it first.
const DAEMON_TIMEOUT_SECS: u64 = 120;

/// How long a question to the daemon may take whose answer only helps to
/// decide.
const ASK_DAEMON_TIMEOUT_SECS: u64 = 3;

/// How much further than the session's own file kb's copy must go to be taken
/// instead. The last seconds of a session can be in one and not in the other.
const NEWER_BY_SECS: i64 = 120;

/// How long a question to the installed `omp` may take.
const ASK_OMP_TIMEOUT: Duration = Duration::from_secs(5);

/// The first omp major known to answer `omp session lease`. An older one could
/// take the words for a prompt, so it is not asked.
const OMP_LEASE_MAJOR: u32 = 19;

/// Claude Code's record of a running process is a few hundred bytes.
const CLAUDE_RECORD_MAX_BYTES: u64 = 64 * 1024;

/// Parsed `kb sessions handoff` flags.
pub struct HandoffArgs {
    pub session_id: String,
    /// `claude` | `omp`; `None` = the other harness than the source.
    pub to: Option<String>,
    pub transplant: bool,
    pub budget: Option<usize>,
    pub tail: Option<usize>,
    pub cwd: Option<PathBuf>,
    pub from_capture: bool,
    pub from: Option<PathBuf>,
    /// Daemon base URL; `None` = `$KB_DAEMON_URL`, else the local default.
    pub daemon: Option<String>,
    pub claude_config_dir: Option<PathBuf>,
    pub out: Option<PathBuf>,
    pub print: bool,
    pub launch: bool,
    pub dry_run: bool,
    pub json: bool,
}

/// What a run produced, for the human / `--json` renderers.
struct Report {
    mode: &'static str,
    chars: Option<usize>,
    truncated: Vec<String>,
    brief_path: Option<PathBuf>,
    transcript_path: Option<PathBuf>,
    new_session_id: Option<String>,
    omitted_turns: Option<usize>,
    command: String,
    launch: Option<LaunchNote>,
}

/// What `--launch` does with a transplant's arguments, and why.
struct LaunchNote {
    /// `resume` (the session itself) | `transplant` (the copy).
    way: &'static str,
    why: String,
    command: String,
}

/// Run the verb. Every failure is one sentence on stderr and exit code 1: no
/// error chain, because the reader is looking at a terminal pane.
pub async fn run(args: HandoffArgs, bearer: Option<&str>) -> Result<()> {
    let wait = args.launch && !args.json && !args.dry_run;
    let Err(e) = handoff(args, bearer).await else {
        return Ok(());
    };
    eprintln!("{e}");
    if wait {
        wait_for_enter();
    }
    std::process::exit(1)
}

/// Keep the pane open until the operator has read it. Does nothing when nobody
/// can answer.
fn wait_for_enter() {
    use std::io::{BufRead as _, IsTerminal as _};
    let stdin = std::io::stdin();
    if !stdin.is_terminal() || !std::io::stderr().is_terminal() {
        return;
    }
    eprintln!("Press Enter to close.");
    let mut line = String::new();
    let _ = stdin.lock().read_line(&mut line);
}

pub(super) fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

async fn handoff(mut args: HandoffArgs, bearer: Option<&str>) -> Result<()> {
    validate_flags(&args)?;
    let home = home_dir()?;
    let invoke_dir = std::env::current_dir()
        .map_err(|_| anyhow!("the folder this command was started in is gone"))?;
    // An explicitly passed dir (absolute: the printed command runs after a
    // `cd`) must also reach the launched / printed `claude`; one inherited from
    // the environment reaches the child on its own.
    let explicit_cfg_dir = args
        .claude_config_dir
        .clone()
        .map(|p| absolutize(expand_tilde(p), &invoke_dir));
    let cfg_dir = explicit_cfg_dir
        .clone()
        .or_else(|| env_path("CLAUDE_CONFIG_DIR"));
    let named_target = match args.to.as_deref() {
        Some(t) => Some(
            Harness::parse(t)
                .ok_or_else(|| anyhow!("--to must be `claude` or `omp`, got `{t}`"))?,
        ),
        None => None,
    };
    if args.launch || args.transplant {
        if let Some(dir) = args.cwd.clone() {
            // Said before anything is read: a transcript can take a while.
            resolve_cwd(Some(dir), None, true)?;
        }
    }
    let lookup = SourceLookup {
        home: &home,
        claude_config_dir: cfg_dir.as_deref(),
        from_capture: args.from_capture,
        from: args.from.clone().map(expand_tilde),
        sessions_dir: env_path("KB_SESSIONS_DIR").map(expand_tilde),
        daemon: args
            .daemon
            .clone()
            .or_else(|| {
                std::env::var("KB_DAEMON_URL")
                    .ok()
                    .filter(|u| !u.is_empty())
            })
            .unwrap_or_else(|| DEFAULT_DAEMON.to_string())
            .trim_end_matches('/')
            .to_string(),
        bearer,
        unsaved_dir: unsaved_dir(),
        proc_root: PathBuf::from("/proc"),
    };

    let raw = find_source(&mut args.session_id, &lookup).await?;
    let newer = match &raw {
        Some(hit) => newer_copy(hit, &lookup).await,
        None => None,
    };
    let own = match &raw {
        Some(_) if args.transplant && newer.is_some() => Some(Err(NEWER_WHY.to_string())),
        Some(hit) if args.transplant => {
            let target = named_target.unwrap_or_else(|| hit.harness().other());
            Some(own_session(&args, hit, target, &lookup).await)
        }
        _ => None,
    };
    if args.launch {
        if let Some(Ok(own)) = &own {
            println!(
                "Resuming {} session {} itself: {OWN_WHY}",
                own.harness.as_str(),
                own.session_id
            );
            kb_core::stdio::stdout().flush()?;
            let cmd = resume_process(
                own.harness,
                &own.session_id,
                &own.cwd,
                explicit_cfg_dir.as_deref(),
            );
            return exec_harness(cmd, own.harness);
        }
    }

    let conv = match (&raw, newer) {
        (Some(hit), Some(newer)) => {
            let mut conv = read_newer(hit, newer, &lookup).await?;
            if !args.transplant {
                // A transplant says it as the reason for the copy.
                eprintln!("note: {NEWER_WHY}");
                conv.notes.push(NEWER_WHY.to_string());
            }
            conv
        }
        (Some(hit), None) => read_raw(hit)?,
        (None, _) => read_capture(&args.session_id, &lookup).await?,
    };
    let target = named_target.unwrap_or_else(|| conv.harness.other());
    if args.transplant {
        let way = own.unwrap_or_else(|| Err(why_a_copy(&args, conv.harness, target)));
        let source = (conv.harness.as_str(), conv.session_id.clone());
        let placed = run_transplant(
            &args,
            conv,
            target,
            &way,
            &home,
            cfg_dir.as_deref(),
            explicit_cfg_dir.as_deref(),
        )?;
        if !args.dry_run {
            // The copy is there now. In the pane of a new terminal the daemon has
            // this pair already and cannot confirm who asks: it says no.
            let link = OpensSession {
                request: format!("handoff-{}", placed.session_id),
                kind: LinkKind::Handover,
                from: (source.0, &source.1),
                child: (target.as_str(), &placed.session_id),
            };
            link.tell(&lookup.daemon, bearer, LinkState::Opened).await;
        }
        match placed.launch {
            Some(cmd) => exec_harness(cmd, target),
            None => Ok(()),
        }
    } else {
        run_brief(
            &args,
            &conv,
            target,
            &home,
            explicit_cfg_dir.as_deref(),
            &invoke_dir,
        )
    }
}

fn validate_flags(a: &HandoffArgs) -> Result<()> {
    if a.print && a.launch {
        bail!("--print and --launch are mutually exclusive");
    }
    if a.json && (a.print || a.launch) {
        bail!("--json cannot be combined with --print or --launch (stdout is the one JSON object)");
    }
    if a.launch && a.dry_run {
        bail!("--launch and --dry-run are mutually exclusive");
    }
    if a.transplant {
        if a.tail.is_some() {
            bail!("--tail applies to the brief only; a transplant carries the tail by --budget");
        }
        if a.print {
            bail!("--print renders the brief; it cannot be combined with --transplant");
        }
        if a.out.is_some() {
            bail!("--out names the brief file; it cannot be combined with --transplant");
        }
    } else if a.print && a.out.is_some() {
        bail!("--print writes the brief to stdout; it cannot be combined with --out");
    }
    Ok(())
}

pub(super) fn home_dir() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("HOME not set; cannot locate the harness session directories"))
}

// --- source resolution -------------------------------------------------------

struct SourceLookup<'a> {
    home: &'a Path,
    claude_config_dir: Option<&'a Path>,
    from_capture: bool,
    /// `--from`: the only corpus to look in when given.
    from: Option<PathBuf>,
    /// `KB_SESSIONS_DIR`.
    sessions_dir: Option<PathBuf>,
    /// Daemon base URL, no trailing slash.
    daemon: String,
    bearer: Option<&'a str>,
    /// Where kb keeps the sessions omp stopped saving.
    unsaved_dir: Option<PathBuf>,
    /// `/proc`.
    proc_root: PathBuf,
}

/// A raw harness session file that matched the requested id.
#[derive(Debug, PartialEq)]
enum RawHit {
    Omp(PathBuf),
    Claude(PathBuf),
}

impl RawHit {
    fn path(&self) -> &Path {
        match self {
            RawHit::Omp(p) | RawHit::Claude(p) => p,
        }
    }
    fn harness(&self) -> Harness {
        match self {
            RawHit::Omp(_) => Harness::Omp,
            RawHit::Claude(_) => Harness::Claude,
        }
    }
    /// The session id in the file's name: the one `-r` finds it by.
    fn file_id(&self) -> &str {
        let stem = self
            .path()
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        match self {
            RawHit::Omp(_) => stem.rsplit('_').next().unwrap_or(stem),
            RawHit::Claude(_) => stem,
        }
    }
}

fn raw_hits(id: &str, lk: &SourceLookup<'_>) -> Result<Vec<RawHit>> {
    let omp_root = omp::omp_sessions_root(lk.home);
    let mut hits: Vec<RawHit> = omp::locate_omp_session(&omp_root, id)
        .with_context(|| format!("the omp sessions in {} cannot be read", omp_root.display()))?
        .into_iter()
        .map(RawHit::Omp)
        .collect();
    let roots = claude::claude_projects_roots(lk.claude_config_dir, lk.home);
    hits.extend(
        claude::locate_claude_session(&roots, id)
            .context("the Claude Code sessions cannot be read")?
            .into_iter()
            .map(RawHit::Claude),
    );
    Ok(hits)
}

/// 0 hits → `None` (capture fallback), 1 → that hit, several → an error that
/// lists every candidate so the caller can pass a longer id prefix. The full id
/// of a session is never ambiguous: when its file lies in several places (two
/// accounts, a project that moved) the newest one wins.
fn pick_single(id: &str, mut hits: Vec<RawHit>) -> Result<Option<RawHit>> {
    if let Some(i) = hits
        .iter()
        .position(|h| h.file_id().eq_ignore_ascii_case(id))
    {
        return Ok(Some(hits.swap_remove(i)));
    }
    match hits.len() {
        0 => Ok(None),
        1 => Ok(hits.pop()),
        n => {
            let mut msg =
                format!("`{id}` matches {n} sessions; pass a longer id prefix to pick one:");
            for h in &hits {
                msg.push_str(&format!(
                    "\n  {:<6} {}",
                    h.harness().as_str(),
                    h.path().display()
                ));
            }
            bail!(msg)
        }
    }
}

/// The harness's own file of the session, when there is one here. An id of one
/// part of a long capture (`<id>-pNN`) names the session `<id>`.
fn find_raw(id: &str, lk: &SourceLookup<'_>) -> Result<Option<RawHit>> {
    if lk.from_capture {
        return Ok(None);
    }
    let hits = raw_hits(id, lk)?;
    let whole = whole_session_id(id);
    if hits.is_empty() && whole != id {
        return pick_single(whole, raw_hits(whole, lk)?);
    }
    pick_single(id, hits)
}

/// [`find_raw`] for what the operator typed, which may name the terminal of the
/// session: `named` becomes the session's id then. A session file here with a
/// bare id wins over a terminal with it, and `--from` names the only place to
/// look a bare id up in.
async fn find_source(named: &mut String, lk: &SourceLookup<'_>) -> Result<Option<RawHit>> {
    let is_address = named.contains('/');
    if !is_address {
        let raw = find_raw(named, lk)?;
        if raw.is_some() || lk.from.is_some() {
            return Ok(raw);
        }
    }
    let id = session_id_for(named, Some(&lk.daemon), lk.bearer).await?;
    if !is_address && id == *named {
        return Ok(None);
    }
    *named = id;
    find_raw(named, lk)
}

/// What a reader's refusal means to the operator. The reader's own reason can
/// quote the file, so it is not repeated.
fn unreadable(e: &HandoffError, what: &str) -> anyhow::Error {
    match e {
        HandoffError::Empty { .. } => {
            anyhow!("this session has no conversation, so there is nothing to continue")
        }
        HandoffError::NotASession { .. } => anyhow!("{what} is not a session kb can read"),
    }
}

fn read_raw(hit: &RawHit) -> Result<Conversation> {
    let shown = hit.path().to_string_lossy().into_owned();
    let text = std::fs::read_to_string(hit.path())
        .map_err(|e| anyhow!("the session file {shown} cannot be read: {e}"))?;
    let conv = match hit {
        RawHit::Omp(_) => omp::read_omp_session(&text, Some(shown.as_str())),
        RawHit::Claude(_) => {
            claude::read_claude_jsonl(&text, SourceKind::Raw, Some(shown.as_str()))
        }
    };
    conv.map_err(|e| unreadable(&e, &format!("the file {shown}")))
}

/// Read the source conversation out of kb's capture of it.
async fn read_capture(id: &str, lk: &SourceLookup<'_>) -> Result<Conversation> {
    conversation_of(load_capture(id, lk).await?)
}

fn conversation_of(found: CaptureTranscript) -> Result<Conversation> {
    let mut conv = claude::read_capture_jsonl(
        &found.jsonl,
        found.known_harness.as_deref(),
        Some(found.source.as_str()),
    )
    .map_err(|e| unreadable(&e, "kb's capture of this session"))?;
    let note = match conv.harness {
        SourceHarness::Omp => "source is a kb capture, not the omp session file: lossy for omp \
             (leaf chain only, tool results capped at 16384 chars, no images)"
            .to_string(),
        SourceHarness::Claude => {
            "source is a kb capture, not the Claude Code transcript".to_string()
        }
        other => format!(
            "source is a kb capture, not the {} session itself",
            other.as_str()
        ),
    };
    eprintln!("note: {note}");
    conv.notes.push(note);
    conv.notes.extend(found.notes);
    Ok(conv)
}

/// kb's capture of the session: `--from` alone when given, else the corpus of
/// this machine by file name, else the daemon.
async fn load_capture(id: &str, lk: &SourceLookup<'_>) -> Result<CaptureTranscript> {
    if let Some(dir) = &lk.from {
        return CaptureCorpus::open(dir)?
            .read_session(id)?
            .ok_or_else(|| anyhow!("kb has no capture of this session in {}", dir.display()));
    }
    let mut searched = None;
    if let Some(dir) = &lk.sessions_dir {
        // A dir that is not there any more is no answer: the daemon has one.
        if let Ok(corpus) = CaptureCorpus::open(dir) {
            if let Some(found) = corpus.read_session(id)? {
                return Ok(found);
            }
            searched = Some(dir);
        }
    }
    match capture_from_daemon(id, lk).await? {
        FromDaemon::Found(found) => Ok(found),
        FromDaemon::Unknown => {
            bail!("kb has no capture of this session, so it cannot be continued")
        }
        FromDaemon::NoAnswer => match searched {
            Some(dir) => bail!(
                "kb has no capture of this session in {}, and the kb daemon does not answer",
                dir.display()
            ),
            None => bail!(
                "the kb daemon does not answer, so kb cannot look up this session: start it with \
                 `kb daemon` and try again"
            ),
        },
    }
}

enum FromDaemon {
    Found(CaptureTranscript),
    /// The daemon answers and has no capture of the session.
    Unknown,
    NoAnswer,
}

/// Ask the daemon, which knows corpus and file of every session, for the
/// transcript: the chain of parts from the session's row, then each part's raw
/// text, joined like `kb sessions recover --chain`.
async fn capture_from_daemon(id: &str, lk: &SourceLookup<'_>) -> Result<FromDaemon> {
    let client = http::client_for_daemon(DAEMON_TIMEOUT_SECS, lk.bearer, &lk.daemon)?;
    let url = |id: &str| format!("{}{}", lk.daemon, session_path(id));
    let whole = whole_session_id(id);
    let mut names = vec![id];
    if whole != id {
        names.push(whole);
    }
    for name in names {
        let Ok(resp) = client.get(url(name)).send().await else {
            return Ok(FromDaemon::NoAnswer);
        };
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            continue;
        }
        let row: serde_json::Value = accepted(resp)?
            .json()
            .await
            .map_err(|_| anyhow!("the kb daemon gave an answer kb cannot read"))?;
        let mut parts: Vec<&str> = row["segment_chain"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        if parts.is_empty() {
            parts.push(name);
        }
        let mut joined = JoinedTranscript::default();
        for part in parts {
            let gone = |_| anyhow!("the kb daemon stopped answering while it sent this session");
            let resp = client
                .get(format!("{}/raw", url(part)))
                .send()
                .await
                .map_err(gone)?;
            joined.push(accepted(resp)?.text().await.map_err(gone)?);
        }
        let text = |key: &str| row[key].as_str().unwrap_or("");
        return Ok(FromDaemon::Found(CaptureTranscript {
            jsonl: joined.into_text(),
            known_harness: row["harness"].as_str().map(str::to_string),
            source: format!("{}/{}", text("kb"), text("source_relative")),
            notes: Vec::new(),
        }));
    }
    Ok(FromDaemon::Unknown)
}

fn accepted(resp: reqwest::Response) -> Result<reqwest::Response> {
    let status = resp.status();
    if !status.is_success() {
        bail!("the kb daemon did not hand over this session (HTTP {status})");
    }
    Ok(resp)
}

fn session_path(id: &str) -> String {
    format!("/api/sessions/{}", http::encode_path_segment(id))
}

/// One quick question to the daemon. No answer, or one kb cannot read, is no
/// opinion.
async fn ask_daemon(lk: &SourceLookup<'_>, path: &str) -> Option<serde_json::Value> {
    let client = http::client_for_daemon(ASK_DAEMON_TIMEOUT_SECS, lk.bearer, &lk.daemon).ok()?;
    let url = format!("{}{path}", lk.daemon);
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json().await.ok()
}

// --- kb's copy, when it goes further than the own file -----------------------

/// Why the session's own file is not the source.
const NEWER_WHY: &str = "kb has a newer copy than the session's own file";

/// A copy of a session that goes on where its own file stops.
#[derive(Debug, PartialEq)]
enum Newer {
    /// Kept on this machine, in omp's own format.
    Saved(PathBuf),
    /// The daemon's capture.
    Captured,
}

/// The copy that goes clearly further than the session's own file, if kb has
/// one. A file that does not say when it was written is not compared.
async fn newer_copy(hit: &RawHit, lk: &SourceLookup<'_>) -> Option<Newer> {
    let own = last_entry_at(hit.path())?;
    let saved = match hit {
        RawHit::Omp(_) => lk
            .unsaved_dir
            .as_deref()
            .and_then(|dir| newest_copy(dir, hit.file_id())),
        RawHit::Claude(_) => None,
    };
    // `--from` names the only place kb's captures may come from.
    let captured = match lk.from {
        Some(_) => None,
        None => captured_until(hit.file_id(), lk).await,
    };
    let (until, newer) = match (saved, captured) {
        // A capture is made from the saved copy and holds less of it.
        (Some((at, path)), captured) if captured.is_none_or(|c| c <= at) => {
            (at, Newer::Saved(path))
        }
        (_, Some(at)) => (at, Newer::Captured),
        (_, None) => return None,
    };
    (until > own + NEWER_BY_SECS).then_some(newer)
}

/// Unix second of the last thing said in the daemon's newest capture.
async fn captured_until(id: &str, lk: &SourceLookup<'_>) -> Option<i64> {
    let row = ask_daemon(lk, &session_path(id)).await?;
    // A session captured in parts answers with its first part.
    let last = row["segment_chain"]
        .as_array()
        .and_then(|parts| parts.last()?.as_str())
        .filter(|last| *last != id);
    match last {
        Some(part) => ask_daemon(lk, &session_path(part)).await?["ended_at"].as_i64(),
        None => row["ended_at"].as_i64(),
    }
}

/// Read the copy [`newer_copy`] found. When that fails the own file does not
/// take its place: the end of the session would be missing without a word.
async fn read_newer(hit: &RawHit, newer: Newer, lk: &SourceLookup<'_>) -> Result<Conversation> {
    let read = match newer {
        Newer::Saved(path) => read_raw(&RawHit::Omp(path)),
        // From the daemon, which said that it is newer. A corpus on this
        // machine may hold an older one.
        Newer::Captured => match capture_from_daemon(hit.file_id(), lk).await {
            Ok(FromDaemon::Found(found)) => conversation_of(found),
            Ok(_) => Err(anyhow!("the kb daemon does not hand it over")),
            Err(e) => Err(e),
        },
    };
    read.map_err(|e| anyhow!("{NEWER_WHY}, but it cannot be used: {e}"))
}

// --- the session itself ------------------------------------------------------

/// A session its own tool can simply resume.
#[derive(Debug, PartialEq)]
struct OwnSession {
    harness: Harness,
    session_id: String,
    cwd: String,
}

/// Why the session itself is resumed.
const OWN_WHY: &str = "its own file is here and it belongs to this folder";

/// Whether `target` can resume the session under its own id, or the reason a
/// copy is needed: another tool, another folder, a file the tool would not
/// find, or a session that is running somewhere else (two writers on one file
/// would tangle it).
async fn own_session(
    args: &HandoffArgs,
    hit: &RawHit,
    target: Harness,
    lk: &SourceLookup<'_>,
) -> std::result::Result<OwnSession, String> {
    let own = resumable(args, hit, target, lk.home, lk.claude_config_dir)?;
    let held = held_by_tool(hit, &own.session_id, &lk.proc_root).await;
    match in_use(held, hit, &own, lk).await {
        Some(why) => Err(why),
        None => Ok(own),
    }
}

/// Everything [`own_session`] asks except whether the session is running.
fn resumable(
    args: &HandoffArgs,
    hit: &RawHit,
    target: Harness,
    home: &Path,
    cfg_dir: Option<&Path>,
) -> std::result::Result<OwnSession, String> {
    let harness = hit.harness();
    if harness != target {
        return Err(why_a_copy(args, harness.into(), target));
    }
    if args.budget.is_some() {
        return Err("--budget only means something for a copy".to_string());
    }
    let found = read_identity(hit)
        .filter(|i| is_plain_token(&i.session_id) && i.session_id == hit.file_id())
        .ok_or_else(|| "its own file does not say which session it holds".to_string())?;
    let folder = Path::new(&found.cwd)
        .canonicalize()
        .map_err(|_| format!("its folder {} is gone", found.cwd))?;
    let cwd = match args.cwd.clone() {
        Some(p) => {
            let p = expand_tilde(p);
            p.canonicalize()
                .map_err(|_| format!("the folder {} is gone", p.display()))?
        }
        None => folder.clone(),
    };
    if cwd != folder {
        return Err(format!(
            "the session belongs to the folder {}, not to {}",
            folder.display(),
            cwd.display()
        ));
    }
    let Some(cwd) = cwd.to_str().map(str::to_string) else {
        return Err("the name of its folder is not plain text".to_string());
    };
    if harness == Harness::Claude {
        // `claude -r` looks in one folder only: the one named after the cwd,
        // under the config dir it runs with.
        let looked_for =
            claude_transcript_path(&projects_base(cfg_dir, home), &cwd, &found.session_id);
        let same = match (looked_for.canonicalize(), hit.path().canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        if !same {
            return Err("its own file is not where Claude Code would look for it".to_string());
        }
    }
    Ok(OwnSession {
        harness,
        session_id: found.session_id,
        cwd,
    })
}

/// The reason for a copy that needs no look at the session's own file.
fn why_a_copy(args: &HandoffArgs, source: SourceHarness, target: Harness) -> String {
    if source != target {
        format!(
            "the session comes from {}, and {} continues it in a copy",
            source.as_str(),
            target.as_str()
        )
    } else if args.from_capture {
        "--from-capture asks for kb's capture".to_string()
    } else {
        format!(
            "{}'s own file of this session is not here, so the copy is made from kb's capture",
            target.as_str()
        )
    }
}

struct Identity {
    session_id: String,
    /// The folder the session was started in.
    cwd: String,
}

/// Whose session a file holds, from its first lines (a transcript can be 80 MB
/// and is not needed when the session is simply resumed).
fn read_identity(hit: &RawHit) -> Option<Identity> {
    use std::io::BufRead as _;
    let mut reader = std::io::BufReader::new(std::fs::File::open(hit.path()).ok()?);
    let mut line = Vec::new();
    let mut session_id: Option<String> = None;
    let mut cwd: Option<String> = None;
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line).ok()? == 0 {
            return None;
        }
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&line) else {
            continue;
        };
        let text = |key: &str| {
            v[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        match hit {
            RawHit::Omp(_) => {
                if v["type"] == "session" {
                    return Some(Identity {
                        session_id: text("id")?,
                        cwd: text("cwd")?,
                    });
                }
            }
            RawHit::Claude(_) => {
                session_id = session_id.or_else(|| text("sessionId"));
                cwd = cwd.or_else(|| text("cwd"));
                if let (Some(session_id), Some(cwd)) = (&session_id, &cwd) {
                    return Some(Identity {
                        session_id: session_id.clone(),
                        cwd: cwd.clone(),
                    });
                }
            }
        }
    }
}

/// Does a process write this session right now, by the record the tool itself
/// keeps? `None` when it keeps none.
async fn held_by_tool(hit: &RawHit, session_id: &str, proc_root: &Path) -> Option<bool> {
    match hit {
        // `<config dir>/projects/<slug>/<id>.jsonl`.
        RawHit::Claude(p) => p
            .ancestors()
            .nth(3)
            .and_then(|cfg| claude_running(&cfg.join("sessions"), session_id, proc_root)),
        RawHit::Omp(_) => omp_running(session_id).await,
    }
}

/// Why the session counts as running, or `None` when it can be taken over.
/// The tool's "no" (`held`) is not enough: an omp that stopped writing its file
/// has let go of it and still goes on. So the open files are looked at, and kb
/// is asked, which hears from every session at each turn. Only when nobody has
/// an answer does a file written in the last moments count as in use.
async fn in_use(
    held: Option<bool>,
    hit: &RawHit,
    own: &OwnSession,
    lk: &SourceLookup<'_>,
) -> Option<String> {
    const MAYBE: &str = "the session may still be running somewhere else";
    if held == Some(true) {
        return Some(MAYBE.to_string());
    }
    let running = Processes::under(&lk.proc_root);
    if running.have_open(hit.path()) {
        return Some("a running process still has files of the session open".to_string());
    }
    if running.are_listed() {
        if let Some(heard) = heard_from(own, lk).await {
            let tool = own.harness.as_str();
            return match &heard.term {
                // The terminal may be gone since kb last heard from it.
                Some(term) => running
                    .in_terminal(tool, term)
                    .then(|| format!("the session is still running in the terminal {term}")),
                None => running
                    .in_folder(tool, Path::new(&own.cwd))
                    .then(|| format!("{tool} is still running in the folder of the session")),
            };
        }
    }
    (held.is_none() && touched_lately(hit.path(), SystemTime::now())).then(|| MAYBE.to_string())
}

/// A session kb has heard from and not heard the end of.
struct Heard {
    /// The kb terminal it runs in.
    term: Option<String>,
}

/// What kb knows of the session from its hooks, or after a restart from the program
/// itself. A row built from a capture says nothing about a process.
async fn heard_from(own: &OwnSession, lk: &SourceLookup<'_>) -> Option<Heard> {
    let tool = own.harness.as_str();
    let path = format!("/api/sessions/live-status?harness={tool}");
    let answer = ask_daemon(lk, &path).await?;
    let row = answer["sessions"]
        .as_array()?
        .iter()
        .find(|row| row["session_id"].as_str() == Some(own.session_id.as_str()))?;
    let of_process =
        row["confidence"].as_str() == Some("observed") || row["source"].as_str() == Some("hook");
    let goes_on = of_process && matches!(row["holder"].as_str(), Some("agent" | "human"));
    goes_on.then(|| Heard {
        term: row["term"].as_str().map(str::to_string),
    })
}

/// Claude Code keeps `<pid>.json` for each of its processes, naming the
/// session. `None` when this version keeps none. A record outlives a crash and
/// a pid is used again, so the process must also have started when the record
/// says (field 22 of `stat`).
fn claude_running(records: &Path, session_id: &str, proc_root: &Path) -> Option<bool> {
    for entry in std::fs::read_dir(records).ok()?.flatten() {
        let small_file = entry
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= CLAUDE_RECORD_MAX_BYTES);
        if !small_file || entry.path().extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(v) = std::fs::read(entry.path())
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        else {
            continue;
        };
        if v["sessionId"].as_str() != Some(session_id) {
            continue;
        }
        let Some(pid) = v["pid"].as_u64() else {
            continue;
        };
        let started = match &v["procStart"] {
            serde_json::Value::String(s) => Some(s.trim().to_string()),
            serde_json::Value::Number(n) => Some(n.to_string()),
            _ => None,
        };
        match std::fs::read_to_string(proc_root.join(pid.to_string()).join("stat")) {
            Ok(stat) => {
                if started.is_none_or(|s| start_ticks(&stat) == Some(s.as_str())) {
                    return Some(true);
                }
            }
            // No process list to check against: believe the record.
            Err(_) if !proc_root.is_dir() => return Some(true),
            Err(_) => {}
        }
    }
    Some(false)
}

/// Field 22 (start time) of a `/proc/<pid>/stat` line, counted after the last
/// `)`: the command name before it may hold spaces and parentheses.
fn start_ticks(stat: &str) -> Option<&str> {
    stat[stat.rfind(')')? + 1..].split_whitespace().nth(19)
}

/// Ask omp who owns the session. `None` when this omp cannot say.
async fn omp_running(session_id: &str) -> Option<bool> {
    let version = ask_omp(&["--version"]).await?;
    if omp_major(&version)? < OMP_LEASE_MAJOR {
        return None;
    }
    let answer = ask_omp(&["session", "lease", "--json", "--", session_id]).await?;
    lease_held(&answer, session_id)
}

/// The major of `omp/19.8.14`.
fn omp_major(version: &str) -> Option<u32> {
    version
        .trim()
        .rsplit('/')
        .next()?
        .split('.')
        .next()?
        .parse()
        .ok()
}

/// Read `{"held": [...], "unknown": [...]}`; an id in neither list is free.
fn lease_held(answer: &str, session_id: &str) -> Option<bool> {
    let v: serde_json::Value = serde_json::from_str(answer.trim()).ok()?;
    let names = |key: &str| {
        v[key]
            .as_array()
            .map(|ids| ids.iter().any(|id| id.as_str() == Some(session_id)))
    };
    if names("held")? {
        Some(true)
    } else if names("unknown").unwrap_or(false) {
        None
    } else {
        Some(false)
    }
}

async fn ask_omp(args: &[&str]) -> Option<String> {
    let run = tokio::process::Command::new("omp")
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(ASK_OMP_TIMEOUT, run)
        .await
        .ok()?
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn touched_lately(path: &Path, now: SystemTime) -> bool {
    let window = Duration::from_secs(LIVE_WINDOW_SECS.unsigned_abs());
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|at| match now.duration_since(at) {
            Ok(age) => age < window,
            // Written after `now` was read.
            Err(_) => true,
        })
}

// --- cwd ---------------------------------------------------------------------

/// The target working directory plus an optional warning for the caller.
/// `need_dir` (launch / transplant) makes a missing directory an error. A
/// folder is never created: an agent in an empty one would look for the work
/// that is not there.
fn resolve_cwd(
    flag: Option<PathBuf>,
    conv_cwd: Option<&str>,
    need_dir: bool,
) -> Result<(String, Option<String>)> {
    if let Some(p) = flag {
        let p = expand_tilde(p);
        return match p.canonicalize() {
            Ok(c) if c.is_dir() => Ok((c.to_string_lossy().into_owned(), None)),
            Ok(_) if need_dir => bail!("{} is not a folder: choose another one", p.display()),
            Err(_) if need_dir => bail!("the folder {} is gone: choose another one", p.display()),
            _ => Ok((
                p.to_string_lossy().into_owned(),
                Some(format!(
                    "--cwd {} is not an existing directory",
                    p.display()
                )),
            )),
        };
    }
    match conv_cwd {
        Some(c) if Path::new(c).is_dir() => {
            let abs = Path::new(c)
                .canonicalize()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| c.to_string());
            Ok((abs, None))
        }
        Some(c) => {
            let gone = format!("the session's folder {c} is gone: choose another one with --cwd");
            if need_dir {
                bail!(gone)
            }
            Ok((c.to_string(), Some(gone)))
        }
        None if need_dir => {
            bail!("kb does not know the folder of this session: choose one with --cwd")
        }
        None => {
            let here = std::env::current_dir()
                .context("the current folder is gone")?
                .to_string_lossy()
                .into_owned();
            Ok((
                here,
                Some("the session recorded no cwd; using the current directory".to_string()),
            ))
        }
    }
}

// --- brief -------------------------------------------------------------------

fn run_brief(
    args: &HandoffArgs,
    conv: &Conversation,
    target: Harness,
    home: &Path,
    explicit_cfg_dir: Option<&Path>,
    invoke_dir: &Path,
) -> Result<()> {
    let (cwd, warning) = resolve_cwd(args.cwd.clone(), conv.cwd.as_deref(), args.launch)?;
    let mut opts = BriefOptions::new(target);
    if let Some(b) = args.budget {
        opts.budget_chars = b;
    }
    if let Some(t) = args.tail {
        opts.tail_turns = t;
    }
    let brief = render_brief(conv, &opts);

    if args.print {
        if let Some(w) = &warning {
            eprintln!("warning: {w}");
        }
        return super::write_stdout(brief.text.as_bytes());
    }
    if args.launch {
        // Replace this process: the target harness owns the terminal now.
        let mut cmd = std::process::Command::new(target.as_str());
        cmd.arg(&brief.text).current_dir(&cwd);
        apply_claude_config_dir(&mut cmd, target, explicit_cfg_dir);
        return exec_harness(cmd, target);
    }

    let file = match args.out.clone() {
        Some(o) => absolutize(expand_tilde(o), invoke_dir),
        None => brief_cache_path(
            std::env::var_os("XDG_CACHE_HOME"),
            Some(home),
            &conv.session_id,
            target,
        )?,
    };
    if !args.dry_run {
        write_private(&file, brief.text.as_bytes())?;
    }
    let mut notes = conv.notes.clone();
    notes.extend(warning);
    let report = Report {
        mode: "brief",
        chars: Some(brief.text.chars().count()),
        truncated: brief.truncated,
        command: brief_command(&cwd, target, &file, explicit_cfg_dir),
        brief_path: Some(file),
        transcript_path: None,
        new_session_id: None,
        omitted_turns: None,
        launch: None,
    };
    emit(conv, target, &cwd, &notes, &report, args.dry_run, args.json)
}

/// `$XDG_CACHE_HOME/kb/handoff/<sid>-to-<target>.md`, falling back to
/// `<home>/.cache/…` when the variable is unset, empty or not absolute (the
/// XDG spec says to ignore a relative value).
fn brief_cache_path(
    xdg_cache_home: Option<OsString>,
    home: Option<&Path>,
    session_id: &str,
    target: Harness,
) -> Result<PathBuf> {
    let base = match xdg_cache_home
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        Some(x) => x,
        None => home
            .ok_or_else(|| anyhow!("neither XDG_CACHE_HOME nor HOME is set; pass --out <FILE>"))?
            .join(".cache"),
    };
    Ok(base.join("kb").join("handoff").join(format!(
        "{}-to-{}.md",
        sanitize_sid(session_id),
        target.as_str()
    )))
}

/// POSIX single-quote `s` for a copy-paste command; plain tokens stay bare.
pub(crate) fn sh_quote(s: &str) -> String {
    let plain = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    if plain {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// `p` itself when absolute, else `p` joined onto `base`. Printed commands run
/// after a `cd`, and an absolute path cannot be mistaken for an option.
fn absolutize(p: PathBuf, base: &Path) -> PathBuf {
    if p.is_absolute() {
        p
    } else {
        base.join(p)
    }
}

/// `CLAUDE_CONFIG_DIR=<dir> ` for a copy-paste command that starts `claude`
/// against an explicitly chosen config dir; empty otherwise.
fn claude_env_prefix(target: Harness, cfg_dir: Option<&Path>) -> String {
    match (target, cfg_dir) {
        (Harness::Claude, Some(d)) => {
            format!("CLAUDE_CONFIG_DIR={} ", sh_quote(&d.to_string_lossy()))
        }
        _ => String::new(),
    }
}

/// Point a spawned `claude` at an explicitly chosen config dir.
fn apply_claude_config_dir(
    cmd: &mut std::process::Command,
    target: Harness,
    cfg_dir: Option<&Path>,
) {
    if let (Harness::Claude, Some(d)) = (target, cfg_dir) {
        cmd.env("CLAUDE_CONFIG_DIR", d);
    }
}

fn brief_command(
    cwd: &str,
    target: Harness,
    file: &Path,
    explicit_cfg_dir: Option<&Path>,
) -> String {
    format!(
        "cd {} && {}{} \"$(cat {})\"",
        sh_quote(cwd),
        claude_env_prefix(target, explicit_cfg_dir),
        target.as_str(),
        sh_quote(&file.to_string_lossy())
    )
}

/// The copy-paste command that resumes a transplanted session.
fn transplant_command(
    cwd: &str,
    target: Harness,
    session_id: &str,
    explicit_cfg_dir: Option<&Path>,
) -> String {
    match target {
        Harness::Claude => format!(
            "cd {} && {}{}",
            sh_quote(cwd),
            claude_env_prefix(target, explicit_cfg_dir),
            resume_hint("claude", session_id, None)
        ),
        Harness::Omp => resume_hint("omp", session_id, None),
    }
}

/// The process that resumes `session_id` (argv, never a shell).
fn resume_process(
    target: Harness,
    session_id: &str,
    cwd: &str,
    explicit_cfg_dir: Option<&Path>,
) -> std::process::Command {
    let mut cmd = std::process::Command::new(target.as_str());
    cmd.args(["-r", session_id]).current_dir(cwd);
    apply_claude_config_dir(&mut cmd, target, explicit_cfg_dir);
    cmd
}

/// Write `bytes` to `path` (parents created), mode 0600, replacing an earlier
/// brief for the same session.
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| anyhow!("cannot create {}: {e}", parent.display()))?;
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| anyhow!("cannot write {}: {e}", path.display()))?;
    // `mode` only applies on creation; tighten a pre-existing file too.
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    f.write_all(bytes)
        .map_err(|e| anyhow!("cannot write {}: {e}", path.display()))
}

// --- transplant --------------------------------------------------------------

/// The copy that [`run_transplant`] made, and what `--launch` starts.
struct Placed {
    session_id: String,
    launch: Option<std::process::Command>,
}

fn run_transplant(
    args: &HandoffArgs,
    conv: Conversation,
    target: Harness,
    way: &std::result::Result<OwnSession, String>,
    home: &Path,
    cfg_dir: Option<&Path>,
    explicit_cfg_dir: Option<&Path>,
) -> Result<Placed> {
    let (cwd, warning) = resolve_cwd(args.cwd.clone(), conv.cwd.as_deref(), true)?;
    let plan = plan_transplant(
        &conv,
        &TransplantOptions {
            target,
            new_session_id: new_session_id(target),
            cwd: cwd.clone(),
            now: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            tail_budget_chars: args
                .budget
                .unwrap_or(TransplantOptions::DEFAULT_TAIL_BUDGET_CHARS),
            tool_result_max_chars: TransplantOptions::DEFAULT_TOOL_RESULT_MAX_CHARS,
            target_model: None,
        },
    );

    let (path, contents) = match target {
        Harness::Claude => {
            let base = projects_base(cfg_dir, home);
            let version = claude_version();
            (
                claude_transcript_path(&base, &cwd, &plan.new_session_id),
                claude::write_claude_transcript(&plan, &version),
            )
        }
        Harness::Omp => {
            let tmp = std::env::temp_dir();
            let file =
                omp::write_omp_session(&plan, &home.to_string_lossy(), &tmp.to_string_lossy());
            (
                omp::omp_sessions_root(home)
                    .join(&file.bucket)
                    .join(&file.file_name),
                file.contents,
            )
        }
    };
    if !args.dry_run {
        create_new_private(&path, contents.as_bytes())?;
    }

    let mut notes = conv.notes.clone();
    notes.extend(warning);
    let command = transplant_command(&cwd, target, &plan.new_session_id, explicit_cfg_dir);
    let launch = match way {
        Ok(own) => LaunchNote {
            way: "resume",
            why: OWN_WHY.to_string(),
            command: transplant_command(&own.cwd, own.harness, &own.session_id, explicit_cfg_dir),
        },
        Err(why) => LaunchNote {
            way: "transplant",
            why: why.clone(),
            command: command.clone(),
        },
    };
    let report = Report {
        mode: "transplant",
        chars: None,
        truncated: Vec::new(),
        brief_path: None,
        transcript_path: Some(path),
        new_session_id: Some(plan.new_session_id.clone()),
        omitted_turns: Some(plan.omitted_turns),
        command,
        launch: Some(launch),
    };
    emit(
        &conv,
        target,
        &cwd,
        &notes,
        &report,
        args.dry_run,
        args.json,
    )?;

    let mut launch = None;
    if args.launch {
        kb_core::stdio::stdout().flush()?;
        launch = Some(resume_process(
            target,
            &plan.new_session_id,
            &cwd,
            explicit_cfg_dir,
        ));
    }
    Ok(Placed {
        session_id: plan.new_session_id,
        launch,
    })
}

/// The projects dir of the Claude Code that will be started.
fn projects_base(cfg_dir: Option<&Path>, home: &Path) -> PathBuf {
    match cfg_dir {
        Some(d) => d.join("projects"),
        None => home.join(".claude").join("projects"),
    }
}

/// `<projects base>/<slug(cwd)>/<id>.jsonl`.
fn claude_transcript_path(projects_base: &Path, cwd: &str, session_id: &str) -> PathBuf {
    projects_base
        .join(claude_project_slug(cwd))
        .join(format!("{session_id}.jsonl"))
}

/// Create `path` exclusively (mode 0600): a collision is an error, an
/// existing session is never touched.
fn create_new_private(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| anyhow!("cannot create {}: {e}", parent.display()))?;
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                anyhow!("{} already exists and is not overwritten", path.display())
            } else {
                anyhow!("cannot create {}: {e}", path.display())
            }
        })?;
    f.write_all(bytes)
        .map_err(|e| anyhow!("cannot write {}: {e}", path.display()))
}

/// First token of `claude --version` output (`2.1.318 (Claude Code)`).
fn parse_claude_version(stdout: &str) -> Option<String> {
    let tok = stdout.split_whitespace().next()?;
    tok.chars()
        .next()
        .filter(char::is_ascii_digit)
        .map(|_| tok.to_string())
}

/// The installed Claude Code version for the transcript's `version` field;
/// best effort, [`FALLBACK_CLAUDE_VERSION`] on any failure.
fn claude_version() -> String {
    std::process::Command::new("claude")
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| parse_claude_version(&s))
        .unwrap_or_else(|| FALLBACK_CLAUDE_VERSION.to_string())
}

/// Where a kb terminal keeps the operator's standing rules for the session it
/// starts (`kb_term::profiles::RULES_ENV`; this crate does not depend on it).
const TERM_RULES_ENV: &str = "KB_TERM_RULES_FILE";

/// The arguments that add those rules to the system prompt of `target`, as
/// `kb_term::profiles::rules_args` gives them. A file that is gone adds none.
fn term_rules_args(target: Harness, file: Option<String>) -> Vec<String> {
    let Some(file) = file.filter(|f| Path::new(f).is_file()) else {
        return Vec::new();
    };
    match target {
        Harness::Claude => vec!["--append-system-prompt-file".to_string(), file],
        Harness::Omp => vec![format!("--append-system-prompt={file}")],
    }
}

/// Set by a kb terminal that wants the session it starts to follow its light
/// or dark look (`kb_term::profiles::AUTO_THEME_ENV`).
const TERM_AUTO_THEME_ENV: &str = "KB_TERM_AUTO_THEME";

/// The arguments for that, for this one session and never in the operator's
/// settings. omp reads its themes from the terminal's own overlay.
fn term_theme_args(target: Harness, asked: bool) -> &'static [&'static str] {
    match target {
        Harness::Claude if asked => &["--settings", r#"{"theme":"auto"}"#],
        _ => &[],
    }
}

/// Replace the process with the target harness (no shell). Only returns on
/// failure.
fn exec_harness(mut cmd: std::process::Command, target: Harness) -> Result<()> {
    // Not for the children of the harness: a session they start is another one.
    cmd.env_remove(TERM_RULES_ENV);
    cmd.env_remove(TERM_AUTO_THEME_ENV);
    let auto_theme = std::env::var_os(TERM_AUTO_THEME_ENV).is_some();
    cmd.args(term_theme_args(target, auto_theme));
    cmd.args(term_rules_args(target, std::env::var(TERM_RULES_ENV).ok()));
    let err = cmd.exec();
    if err.kind() == std::io::ErrorKind::NotFound {
        bail!(
            "`{}` is not installed on this machine, or not on the PATH",
            target.as_str()
        );
    }
    bail!("could not launch `{}`: {err}", target.as_str())
}

// --- output ------------------------------------------------------------------

fn kind_str(k: SourceKind) -> &'static str {
    match k {
        SourceKind::Raw => "raw",
        SourceKind::Capture => "capture",
    }
}

fn emit(
    conv: &Conversation,
    target: Harness,
    cwd: &str,
    notes: &[String],
    r: &Report,
    dry_run: bool,
    json: bool,
) -> Result<()> {
    if json {
        let mut obj = serde_json::json!({
            "schema": HANDOFF_SCHEMA,
            "mode": r.mode,
            "source": {
                "harness": conv.harness.as_str(),
                "session_id": conv.session_id,
                "kind": kind_str(conv.source_kind),
                "path": conv.source_path,
            },
            "target": target.as_str(),
            "cwd": cwd,
            "notes": notes,
            "command": r.command,
            "dry_run": dry_run,
        });
        let map = obj.as_object_mut().expect("object literal");
        if let Some(c) = r.chars {
            map.insert("chars".into(), c.into());
            map.insert("truncated".into(), serde_json::json!(r.truncated));
        }
        if let Some(p) = &r.brief_path {
            map.insert("brief_path".into(), p.display().to_string().into());
        }
        if let Some(p) = &r.transcript_path {
            map.insert("transcript_path".into(), p.display().to_string().into());
        }
        if let Some(id) = &r.new_session_id {
            map.insert("new_session_id".into(), id.clone().into());
        }
        if let Some(n) = r.omitted_turns {
            map.insert("omitted_turns".into(), n.into());
        }
        if let Some(l) = &r.launch {
            map.insert(
                "launch".into(),
                serde_json::json!({ "way": l.way, "why": l.why, "command": l.command }),
            );
        }
        println!("{}", serde_json::to_string_pretty(&obj)?);
        return Ok(());
    }

    let verb = match (r.mode, dry_run) {
        ("brief", false) => "Wrote handoff brief",
        ("brief", true) => "Would write handoff brief (dry run)",
        (_, false) => "Placed transplanted session",
        (_, true) => "Would place transplanted session (dry run)",
    };
    println!(
        "{verb}: {} session {} -> {}",
        conv.harness.as_str(),
        conv.session_id,
        target.as_str()
    );
    println!(
        "  source:     {} ({})",
        conv.source_path.as_deref().unwrap_or("-"),
        kind_str(conv.source_kind)
    );
    println!("  cwd:        {cwd}");
    if let Some(p) = &r.brief_path {
        println!("  brief:      {}", p.display());
    }
    if let Some(c) = r.chars {
        println!("  chars:      {c}");
    }
    if !r.truncated.is_empty() {
        println!("  truncated:  {}", r.truncated.join(", "));
    }
    if let Some(p) = &r.transcript_path {
        println!("  transcript: {}", p.display());
    }
    if let Some(id) = &r.new_session_id {
        println!("  new id:     {id}");
    }
    if let Some(n) = r.omitted_turns {
        println!("  omitted:    {n} older turn(s) not carried verbatim");
    }
    match &r.launch {
        Some(l) if l.way == "resume" => {
            let why = &l.why;
            println!("  --launch:   continues the session itself, no copy: {why}");
        }
        Some(l) => println!("  a copy:     {}", l.why),
        None => {}
    }
    for n in notes {
        println!("  note:       {n}");
    }
    println!();
    println!(
        "{}",
        if r.mode == "brief" {
            "Start the new session with:"
        } else {
            "Resume it with:"
        }
    );
    println!("  {}", r.command);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::session_processes::fake;
    use super::*;

    const OMP_ID: &str = "01a1e4a1-0d74-7548-9455-e37ffe71b0a1";
    const CLAUDE_ID: &str = "08cb5496-12c0-498a-b5ca-5838b38116b0";

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn the_rules_of_the_terminal_go_on_to_the_harness_it_starts() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("rules.md");
        let named = file.to_string_lossy().into_owned();
        assert!(term_rules_args(Harness::Claude, None).is_empty());
        assert!(term_rules_args(Harness::Claude, Some(named.clone())).is_empty());
        write(&file, "Answer in Italian.");
        assert_eq!(
            term_rules_args(Harness::Claude, Some(named.clone())),
            ["--append-system-prompt-file".to_string(), named.clone()]
        );
        assert_eq!(
            term_rules_args(Harness::Omp, Some(named.clone())),
            [format!("--append-system-prompt={named}")]
        );
    }

    #[test]
    fn a_terminal_that_asks_for_it_gets_a_claude_that_follows_its_look() {
        assert_eq!(
            term_theme_args(Harness::Claude, true),
            ["--settings", r#"{"theme":"auto"}"#]
        );
        assert!(term_theme_args(Harness::Claude, false).is_empty());
        assert!(term_theme_args(Harness::Omp, true).is_empty());
    }

    fn omp_fixture(home: &Path, id: &str) -> PathBuf {
        let p = home
            .join(".omp/agent/sessions/-tmp-x")
            .join(format!("2026-11-16T15-00-00-000Z_{id}.jsonl"));
        write(
            &p,
            &format!(
                "{{\"type\":\"session\",\"version\":3,\"id\":\"{id}\",\"timestamp\":\"2026-11-16T15:00:00.000Z\",\"cwd\":\"/tmp/x\"}}\n\
                 {{\"type\":\"message\",\"id\":\"u0000001\",\"parentId\":null,\"timestamp\":\"2026-11-16T15:00:02.000Z\",\"message\":{{\"role\":\"user\",\"content\":[{{\"type\":\"text\",\"text\":\"hi\"}}],\"attribution\":\"user\",\"timestamp\":1794841202000}}}}\n"
            ),
        );
        p
    }

    fn claude_fixture(home: &Path, id: &str) -> PathBuf {
        let p = home
            .join(".claude/projects/-tmp-x")
            .join(format!("{id}.jsonl"));
        write(
            &p,
            &format!(
                "{{\"type\":\"user\",\"uuid\":\"bd77bd0f-0000-4000-8000-000000000001\",\"parentUuid\":null,\"timestamp\":\"2026-11-16T10:00:00.000Z\",\"sessionId\":\"{id}\",\"cwd\":\"/tmp/x\",\"message\":{{\"role\":\"user\",\"content\":\"hello\"}}}}\n"
            ),
        );
        p
    }

    /// Port 1 answers nobody: a test that reaches for a daemon by accident
    /// says so instead of finding the developer's own.
    const NO_DAEMON: &str = "http://127.0.0.1:1";

    fn lookup<'a>(home: &'a Path, from: Option<PathBuf>) -> SourceLookup<'a> {
        SourceLookup {
            home,
            claude_config_dir: None,
            from_capture: false,
            from,
            sessions_dir: None,
            daemon: NO_DAEMON.to_string(),
            bearer: None,
            unsaved_dir: None,
            proc_root: PathBuf::from("/proc"),
        }
    }

    async fn load_conversation(id: &str, lk: &SourceLookup<'_>) -> Result<Conversation> {
        match find_raw(id, lk)? {
            Some(hit) => read_raw(&hit),
            None => read_capture(id, lk).await,
        }
    }

    fn base_args(session_id: &str) -> HandoffArgs {
        HandoffArgs {
            session_id: session_id.into(),
            to: None,
            transplant: false,
            budget: None,
            tail: None,
            cwd: None,
            from_capture: false,
            from: None,
            daemon: None,
            claude_config_dir: None,
            out: None,
            print: false,
            launch: false,
            dry_run: false,
            json: false,
        }
    }

    #[test]
    fn sh_quote_leaves_plain_tokens_and_escapes_everything_else() {
        assert_eq!(sh_quote("/home/u/proj-1/x.md"), "/home/u/proj-1/x.md");
        assert_eq!(sh_quote("/home/my dir"), "'/home/my dir'");
        assert_eq!(sh_quote("it's"), "'it'\\''s'");
        assert_eq!(sh_quote("a$(rm -rf)b"), "'a$(rm -rf)b'");
        assert_eq!(sh_quote(""), "''");
    }

    #[test]
    fn brief_command_quotes_cwd_and_file() {
        let cmd = brief_command("/w/my proj", Harness::Claude, Path::new("/c/a b.md"), None);
        assert_eq!(cmd, "cd '/w/my proj' && claude \"$(cat '/c/a b.md')\"");
        let cmd = brief_command("/w", Harness::Omp, Path::new("/c/x.md"), None);
        assert_eq!(cmd, "cd /w && omp \"$(cat /c/x.md)\"");
    }

    #[test]
    fn brief_command_sets_config_dir_only_for_claude() {
        let d = Path::new("/cfg dir");
        let cmd = brief_command("/w", Harness::Claude, Path::new("/c/x.md"), Some(d));
        assert_eq!(
            cmd,
            "cd /w && CLAUDE_CONFIG_DIR='/cfg dir' claude \"$(cat /c/x.md)\""
        );
        let cmd = brief_command("/w", Harness::Omp, Path::new("/c/x.md"), Some(d));
        assert_eq!(cmd, "cd /w && omp \"$(cat /c/x.md)\"");
    }

    #[test]
    fn transplant_command_carries_config_dir_only_when_given() {
        let sid = "08cb5496-12c0-498a-b5ca-5838b38116b0";
        assert_eq!(
            transplant_command("/w", Harness::Claude, sid, None),
            format!("cd /w && claude -r {sid}")
        );
        assert_eq!(
            transplant_command("/w", Harness::Claude, sid, Some(Path::new("/c/d"))),
            format!("cd /w && CLAUDE_CONFIG_DIR=/c/d claude -r {sid}")
        );
        assert_eq!(
            transplant_command("/w", Harness::Claude, sid, Some(Path::new("/c d"))),
            format!("cd /w && CLAUDE_CONFIG_DIR='/c d' claude -r {sid}")
        );
        assert_eq!(
            transplant_command("/w", Harness::Omp, sid, Some(Path::new("/c/d"))),
            format!("omp -r {sid}")
        );
    }

    #[test]
    fn apply_claude_config_dir_sets_env_only_for_claude() {
        let env_of = |target, cfg: Option<&Path>| {
            let mut cmd = std::process::Command::new("x");
            apply_claude_config_dir(&mut cmd, target, cfg);
            cmd.get_envs()
                .find(|(k, _)| *k == "CLAUDE_CONFIG_DIR")
                .and_then(|(_, v)| v.map(|v| v.to_os_string()))
        };
        assert_eq!(
            env_of(Harness::Claude, Some(Path::new("/c/d"))),
            Some(OsString::from("/c/d"))
        );
        assert_eq!(env_of(Harness::Claude, None), None);
        assert_eq!(env_of(Harness::Omp, Some(Path::new("/c/d"))), None);
    }

    #[test]
    fn absolutize_resolves_relative_paths_against_the_given_dir() {
        let base = Path::new("/inv/dir");
        assert_eq!(
            absolutize(PathBuf::from("brief.md"), base),
            PathBuf::from("/inv/dir/brief.md")
        );
        // A leading dash can no longer be taken for an option by `cat`.
        let p = absolutize(PathBuf::from("-x.md"), base);
        assert_eq!(p, PathBuf::from("/inv/dir/-x.md"));
        assert!(p.is_absolute());
        assert_eq!(
            absolutize(PathBuf::from("/abs/b.md"), base),
            PathBuf::from("/abs/b.md")
        );
    }

    #[test]
    fn cache_path_prefers_absolute_xdg_then_falls_back_to_home() {
        let home = Path::new("/home/u");
        let p = brief_cache_path(Some("/xdg".into()), Some(home), OMP_ID, Harness::Claude).unwrap();
        assert_eq!(
            p,
            PathBuf::from(format!("/xdg/kb/handoff/{OMP_ID}-to-claude.md"))
        );
        for bad in [None, Some(OsString::new()), Some("relative/cache".into())] {
            let p = brief_cache_path(bad, Some(home), OMP_ID, Harness::Omp).unwrap();
            assert_eq!(
                p,
                PathBuf::from(format!("/home/u/.cache/kb/handoff/{OMP_ID}-to-omp.md"))
            );
        }
        assert!(brief_cache_path(None, None, OMP_ID, Harness::Omp).is_err());
    }

    #[test]
    fn claude_version_is_the_first_numeric_token() {
        assert_eq!(
            parse_claude_version("2.1.320 (Claude Code)\n").as_deref(),
            Some("2.1.320")
        );
        assert_eq!(parse_claude_version("command not found"), None);
        assert_eq!(parse_claude_version(""), None);
    }

    #[tokio::test]
    async fn single_omp_hit_is_read_raw() {
        let home = tempfile::tempdir().unwrap();
        let path = omp_fixture(home.path(), OMP_ID);
        let conv = load_conversation("01a1e4a1", &lookup(home.path(), None))
            .await
            .unwrap();
        assert_eq!(conv.harness, Harness::Omp);
        assert_eq!(conv.session_id, OMP_ID);
        assert_eq!(conv.source_kind, SourceKind::Raw);
        assert_eq!(conv.source_path.as_deref(), Some(path.to_str().unwrap()));
    }

    #[tokio::test]
    async fn single_claude_hit_is_read_raw() {
        let home = tempfile::tempdir().unwrap();
        claude_fixture(home.path(), CLAUDE_ID);
        let conv = load_conversation("08cb5496", &lookup(home.path(), None))
            .await
            .unwrap();
        assert_eq!(conv.harness, Harness::Claude);
        assert_eq!(conv.session_id, CLAUDE_ID);
        assert_eq!(conv.source_kind, SourceKind::Raw);
    }

    #[tokio::test]
    async fn several_hits_error_listing_every_candidate() {
        let home = tempfile::tempdir().unwrap();
        let omp_path = omp_fixture(home.path(), "abc00000-0d74-7548-9455-e37ffe71b0a1");
        let claude_path = claude_fixture(home.path(), "abc11111-12c0-498a-b5ca-5838b38116b0");
        let err = load_conversation("abc", &lookup(home.path(), None))
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("longer id prefix"), "{err}");
        assert!(err.contains(omp_path.to_str().unwrap()), "{err}");
        assert!(err.contains(claude_path.to_str().unwrap()), "{err}");
    }

    #[tokio::test]
    async fn no_raw_hit_falls_through_to_the_capture_corpus() {
        let home = tempfile::tempdir().unwrap();
        omp_fixture(home.path(), OMP_ID);
        let empty_corpus = tempfile::tempdir().unwrap();
        // Unknown id: nothing raw, and the (empty) corpus has no capture.
        let gone = format!(
            "kb has no capture of this session in {}",
            empty_corpus.path().display()
        );
        let mut lk = lookup(home.path(), Some(empty_corpus.path().into()));
        let err = load_conversation("deadbeef", &lk).await.unwrap_err();
        assert_eq!(err.to_string(), gone);
        // `--from-capture` skips an existing raw file entirely.
        lk.from_capture = true;
        let err = load_conversation(OMP_ID, &lk).await.unwrap_err();
        assert_eq!(err.to_string(), gone);
    }

    #[test]
    fn transcript_path_uses_the_claude_slug() {
        let p = claude_transcript_path(Path::new("/c/projects"), "/home/u/my.proj", "sid1");
        assert_eq!(p, PathBuf::from("/c/projects/-home-u-my-proj/sid1.jsonl"));
    }

    #[test]
    fn create_new_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a/b/x.jsonl");
        create_new_private(&p, b"one").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"one");
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let err = create_new_private(&p, b"two").unwrap_err().to_string();
        assert!(err.contains("already exists"), "{err}");
        assert_eq!(std::fs::read(&p).unwrap(), b"one");
    }

    #[test]
    fn cwd_must_exist_only_when_a_directory_is_needed() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().canonicalize().unwrap();
        let (c, w) = resolve_cwd(Some(real.clone()), Some("/nope"), true).unwrap();
        assert_eq!(c, real.to_string_lossy());
        assert!(w.is_none());
        let (c, w) = resolve_cwd(None, Some("/definitely/not/here"), false).unwrap();
        assert_eq!(c, "/definitely/not/here");
        assert!(w.unwrap().contains("--cwd"));
        let sentence = |r: Result<(String, Option<String>)>| r.unwrap_err().to_string();
        assert_eq!(
            sentence(resolve_cwd(None, Some("/definitely/not/here"), true)),
            "the session's folder /definitely/not/here is gone: choose another one with --cwd"
        );
        assert_eq!(
            sentence(resolve_cwd(Some("/definitely/not/here".into()), None, true)),
            "the folder /definitely/not/here is gone: choose another one"
        );
        assert!(!Path::new("/definitely/not/here").exists());
        assert_eq!(
            sentence(resolve_cwd(None, None, true)),
            "kb does not know the folder of this session: choose one with --cwd"
        );
    }

    #[test]
    fn flag_conflicts_are_rejected() {
        let base = || base_args("s");
        assert!(validate_flags(&base()).is_ok());
        assert!(validate_flags(&HandoffArgs {
            print: true,
            launch: true,
            ..base()
        })
        .is_err());
        assert!(validate_flags(&HandoffArgs {
            json: true,
            launch: true,
            ..base()
        })
        .is_err());
        assert!(validate_flags(&HandoffArgs {
            json: true,
            print: true,
            ..base()
        })
        .is_err());
        assert!(validate_flags(&HandoffArgs {
            transplant: true,
            tail: Some(3),
            ..base()
        })
        .is_err());
        assert!(validate_flags(&HandoffArgs {
            transplant: true,
            json: true,
            ..base()
        })
        .is_ok());
    }

    // --- the session itself ---

    /// A home whose session `id` of `harness` belongs to the real folder
    /// `<home>/work`, and that folder, canonical.
    fn home_with(harness: Harness, id: &str) -> (tempfile::TempDir, PathBuf, RawHit) {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("work")).unwrap();
        let work = home.path().join("work").canonicalize().unwrap();
        let cwd = work.to_str().unwrap();
        let hit = match harness {
            Harness::Claude => {
                let p = claude_transcript_path(&home.path().join(".claude/projects"), cwd, id);
                write(
                    &p,
                    &format!(
                        "{{\"type\":\"mode\",\"sessionId\":\"{id}\"}}\n\
                         {{\"type\":\"user\",\"uuid\":\"u1\",\"parentUuid\":null,\"sessionId\":\"{id}\",\"cwd\":\"{cwd}\",\"message\":{{\"role\":\"user\",\"content\":\"hello\"}}}}\n"
                    ),
                );
                RawHit::Claude(p)
            }
            Harness::Omp => {
                let p = home
                    .path()
                    .join(".omp/agent/sessions/-work")
                    .join(format!("2026-11-16T15-00-00-000Z_{id}.jsonl"));
                write(
                    &p,
                    &format!(
                        "{{\"type\":\"title\",\"v\":1,\"title\":\"t\"}}\n\
                         {{\"type\":\"session\",\"version\":3,\"id\":\"{id}\",\"cwd\":\"{cwd}\"}}\n"
                    ),
                );
                RawHit::Omp(p)
            }
        };
        (home, work, hit)
    }

    fn args_in(cwd: &Path) -> HandoffArgs {
        HandoffArgs {
            transplant: true,
            launch: true,
            cwd: Some(cwd.to_path_buf()),
            ..base_args("s")
        }
    }

    #[test]
    fn same_tool_and_same_folder_resume_the_original_id() {
        for (harness, id) in [(Harness::Claude, CLAUDE_ID), (Harness::Omp, OMP_ID)] {
            let (home, work, hit) = home_with(harness, id);
            // The folder can be named through a link.
            let link = home.path().join("link");
            std::os::unix::fs::symlink(&work, &link).unwrap();
            for args in [
                args_in(&work),
                args_in(&link),
                HandoffArgs {
                    cwd: None,
                    ..args_in(&work)
                },
            ] {
                let own = resumable(&args, &hit, harness, home.path(), None).unwrap();
                assert_eq!(own.session_id, id);
                assert_eq!(own.harness, harness);
                assert_eq!(Path::new(&own.cwd), work);
                let cmd = resume_process(own.harness, &own.session_id, &own.cwd, None);
                assert_eq!(cmd.get_program(), harness.as_str());
                assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["-r", id]);
                assert_eq!(cmd.get_current_dir(), Some(work.as_path()));
            }
        }
    }

    #[test]
    fn anything_that_speaks_against_it_means_a_copy() {
        let (home, work, hit) = home_with(Harness::Claude, CLAUDE_ID);
        let home = home.path();
        let why = |args: &HandoffArgs, target, cfg: Option<&Path>| {
            resumable(args, &hit, target, home, cfg).unwrap_err()
        };
        assert_eq!(
            why(&args_in(&work), Harness::Omp, None),
            "the session comes from claude, and omp continues it in a copy"
        );
        let other = home.join("other");
        std::fs::create_dir(&other).unwrap();
        assert!(why(&args_in(&other), Harness::Claude, None).contains("belongs to the folder"));
        let budget = HandoffArgs {
            budget: Some(5000),
            ..args_in(&work)
        };
        assert!(why(&budget, Harness::Claude, None).contains("--budget"));
        // Claude Code would run with a config dir that does not hold the file.
        assert!(why(&args_in(&work), Harness::Claude, Some(&other)).contains("would look for it"));
        std::fs::remove_dir(&work).unwrap();
        assert!(why(&args_in(&work), Harness::Claude, None).contains("is gone"));
        assert!(
            why_a_copy(&args_in(&work), SourceHarness::Claude, Harness::Claude)
                .contains("made from kb's capture")
        );
    }

    #[tokio::test]
    async fn a_claude_session_that_runs_elsewhere_is_copied() {
        let (home, work, hit) = home_with(Harness::Claude, CLAUDE_ID);
        let records = home.path().join(".claude/sessions");
        std::fs::create_dir(&records).unwrap();
        let args = args_in(&work);
        let lk = lookup(home.path(), None);
        let own = own_session(&args, &hit, Harness::Claude, &lk).await;
        assert!(own.is_ok(), "{own:?}");
        // This test process stands in for the running Claude Code.
        write(
            &records.join("1.json"),
            &format!(
                "{{\"pid\":{},\"sessionId\":\"{CLAUDE_ID}\"}}",
                std::process::id()
            ),
        );
        let why = own_session(&args, &hit, Harness::Claude, &lk)
            .await
            .unwrap_err();
        assert!(why.contains("running somewhere else"), "{why}");
    }

    #[test]
    fn a_claude_record_counts_only_for_the_process_that_wrote_it() {
        let tmp = tempfile::tempdir().unwrap();
        let records = tmp.path().join("sessions");
        let proc_root = tmp.path().join("proc");
        assert_eq!(
            claude_running(&records, "s1", &proc_root),
            None,
            "this Claude Code keeps no records"
        );
        write(
            &records.join("42.json"),
            r#"{"pid":42,"sessionId":"s1","procStart":"777"}"#,
        );
        write(&records.join("43.json"), "not json");
        std::fs::create_dir(&proc_root).unwrap();
        assert_eq!(claude_running(&records, "s1", &proc_root), Some(false));
        let stat = |start: &str| format!("42 (cl) x) S {} {start} 0", ["0"; 18].join(" "));
        write(&proc_root.join("42/stat"), &stat("888"));
        assert_eq!(claude_running(&records, "s1", &proc_root), Some(false));
        write(&proc_root.join("42/stat"), &stat("777"));
        assert_eq!(claude_running(&records, "s1", &proc_root), Some(true));
        assert_eq!(claude_running(&records, "s2", &proc_root), Some(false));
    }

    #[test]
    fn omp_answers_are_read_and_an_unknown_one_is_no_answer() {
        assert_eq!(omp_major("omp/19.8.14\n"), Some(19));
        assert_eq!(omp_major("omp (dev)"), None);
        let held = r#"{"held":["a"],"unknown":["b"]}"#;
        assert_eq!(lease_held(held, "a"), Some(true));
        assert_eq!(lease_held(held, "b"), None);
        assert_eq!(lease_held(held, "c"), Some(false));
        assert_eq!(lease_held("Unknown action: lease", "a"), None);
        assert_eq!(lease_held("{}", "a"), None);
    }

    #[test]
    fn a_file_written_just_now_counts_as_in_use() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("s.jsonl");
        write(&p, "{}");
        let at = std::fs::metadata(&p).unwrap().modified().unwrap();
        let window = Duration::from_secs(LIVE_WINDOW_SECS.unsigned_abs());
        assert!(touched_lately(&p, at));
        assert!(!touched_lately(&p, at + window));
    }

    #[test]
    fn the_full_id_is_never_ambiguous() {
        let hits = || {
            vec![
                RawHit::Claude("/new/abc.jsonl".into()),
                RawHit::Claude("/old/abc.jsonl".into()),
                RawHit::Claude("/old/abcd.jsonl".into()),
            ]
        };
        assert_eq!(
            pick_single("abc", hits()).unwrap(),
            Some(RawHit::Claude("/new/abc.jsonl".into()))
        );
        assert!(pick_single("ab", hits()).is_err());
    }

    #[tokio::test]
    async fn a_part_id_finds_the_harness_file_of_the_whole_session() {
        let home = tempfile::tempdir().unwrap();
        omp_fixture(home.path(), OMP_ID);
        let conv = load_conversation(&format!("{OMP_ID}-p03"), &lookup(home.path(), None))
            .await
            .unwrap();
        assert_eq!(conv.session_id, OMP_ID);
        assert_eq!(conv.source_kind, SourceKind::Raw);
    }

    // --- captures ---

    fn record(sid: &str, text: &str) -> String {
        format!(
            "{{\"sessionId\":\"{sid}\",\"type\":\"user\",\"cwd\":\"/tmp/x\",\"message\":{{\"role\":\"user\",\"content\":\"{text}\"}}}}\n"
        )
    }

    #[tokio::test]
    async fn the_envelope_names_a_harness_the_transcript_does_not() {
        let home = tempfile::tempdir().unwrap();
        let corpus = tempfile::tempdir().unwrap();
        let sid = "ses_01HXYZ";
        let name = format!("session-20260301T090000Z-{}.html", sanitize_sid(sid));
        write(
            &corpus.path().join(name),
            &format!(
                "<html><head><meta name=\"kb-harness\" content=\"opencode\"></head><body><pre>{}</pre></body></html>",
                record(sid, "hi")
            ),
        );
        let conv = load_conversation(sid, &lookup(home.path(), Some(corpus.path().into())))
            .await
            .unwrap();
        assert_eq!(conv.harness, SourceHarness::Opencode);
        assert_eq!(conv.session_id, sid);
    }

    /// Answers each path in `routes` with its body, everything else with 404.
    async fn fake_daemon(routes: Vec<(String, String)>) -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match sock.read(&mut buf).await {
                        Ok(n) if n > 0 => head.extend_from_slice(&buf[..n]),
                        _ => break,
                    }
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("");
                let (status, body) = match routes.iter().find(|(p, _)| p == path) {
                    Some((_, body)) => ("200 OK", body.as_str()),
                    None => ("404 Not Found", ""),
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            }
        });
        base
    }

    #[tokio::test]
    async fn a_terminal_names_the_last_session_that_ran_in_it() {
        let (home, _work, _hit) = home_with(Harness::Omp, OMP_ID);
        let term = "ab12cd34ef";
        let sessions = serde_json::json!({
            "term": term,
            "sessions": [{ "session_id": OMP_ID }, { "session_id": "older" }],
        });
        let mut lk = lookup(home.path(), None);
        lk.daemon = fake_daemon(vec![
            ("/api/identity".to_string(), "{}".to_string()),
            (
                format!("/api/sessions/by-terminal/{term}"),
                sessions.to_string(),
            ),
        ])
        .await;
        for typed in [
            term.to_string(),
            format!("https://kb.example.com/terminals/{term}"),
        ] {
            let mut named = typed.clone();
            let raw = find_source(&mut named, &lk).await.unwrap();
            assert!(matches!(raw, Some(RawHit::Omp(_))), "{typed}");
            assert_eq!(named, OMP_ID, "{typed}");
        }

        // A daemon that does not know the terminal: the id stays as typed and is
        // looked up as a session; the address says what is missing.
        lk.daemon = fake_daemon(vec![
            ("/api/identity".to_string(), "{}".to_string()),
            (
                format!("/api/sessions/by-terminal/{term}"),
                r#"{"sessions":[]}"#.to_string(),
            ),
        ])
        .await;
        let mut named = term.to_string();
        assert!(find_source(&mut named, &lk).await.unwrap().is_none());
        assert_eq!(named, term);
        let mut named = format!("/terminals/{term}");
        let e = find_source(&mut named, &lk).await.unwrap_err();
        assert!(e.to_string().contains("no captured session"), "{e}");
    }

    #[tokio::test]
    async fn without_a_corpus_the_daemon_gives_the_whole_session() {
        let home = tempfile::tempdir().unwrap();
        let empty = tempfile::tempdir().unwrap();
        let sid = "s-1";
        let row = format!(
            "{{\"kb\":\"sessions\",\"source_relative\":\"a.html\",\"harness\":\"grok\",\"segment_chain\":[\"{sid}\",\"{sid}-p02\"]}}"
        );
        let second = format!(
            "{{\"sessionId\":\"{sid}-p02\",\"type\":\"adapter-meta\",\"segmentOf\":\"{sid}\",\"segmentIdx\":2}}\n{}",
            record(sid, "two")
        );
        let daemon = fake_daemon(vec![
            (format!("/api/sessions/{sid}"), row),
            (format!("/api/sessions/{sid}/raw"), record(sid, "one")),
            (format!("/api/sessions/{sid}-p02/raw"), second),
        ])
        .await;
        // No KB_SESSIONS_DIR, one without the session, and one that is gone.
        for dir in [
            None,
            Some(empty.path().to_path_buf()),
            Some(empty.path().join("gone")),
        ] {
            let mut lk = lookup(home.path(), None);
            lk.sessions_dir = dir;
            lk.daemon = daemon.clone();
            // The daemon knows the first part under the bare id alone.
            for id in [sid.to_string(), format!("{sid}-p01")] {
                let conv = load_conversation(&id, &lk).await.unwrap();
                assert_eq!(conv.session_id, sid);
                assert_eq!(conv.harness, SourceHarness::Grok);
                let texts: Vec<String> = conv.turns.iter().map(|t| t.text()).collect();
                assert_eq!(texts, ["one", "two"]);
                assert_eq!(conv.source_path.as_deref(), Some("sessions/a.html"));
            }
            let err = load_conversation("other", &lk).await.unwrap_err();
            assert_eq!(
                err.to_string(),
                "kb has no capture of this session, so it cannot be continued"
            );
        }
        let err = load_conversation(sid, &lookup(home.path(), None))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("start it with `kb daemon`"));
    }

    // --- is it running, and which copy is newer ---

    /// An omp session omp calls free, and a `/proc` with nothing in it.
    fn free_omp_session() -> (tempfile::TempDir, RawHit, OwnSession, PathBuf) {
        let (home, work, hit) = home_with(Harness::Omp, OMP_ID);
        let own = resumable(&args_in(&work), &hit, Harness::Omp, home.path(), None).unwrap();
        let proc_root = home.path().join("proc");
        std::fs::create_dir(&proc_root).unwrap();
        (home, hit, own, proc_root)
    }

    /// The live-status answer of a daemon with one row for [`OMP_ID`].
    fn live_row(holder: &str, confidence: &str, term: Option<&str>) -> (String, String) {
        let mut row = serde_json::json!({
            "session_id": OMP_ID, "harness": "omp", "holder": holder, "confidence": confidence,
        });
        if let Some(term) = term {
            row["term"] = term.into();
        }
        (
            "/api/sessions/live-status?harness=omp".to_string(),
            serde_json::json!({ "sessions": [row] }).to_string(),
        )
    }

    #[tokio::test]
    async fn a_session_kb_has_heard_from_runs_while_its_terminal_does() {
        let (home, hit, own, proc_root) = free_omp_session();
        let mut lk = lookup(home.path(), None);
        lk.proc_root = proc_root.clone();
        lk.daemon = fake_daemon(vec![live_row("human", "observed", Some("t1"))]).await;
        // omp in the same folder, but in another terminal: this one was closed.
        let folder = Path::new(&own.cwd);
        fake::process(&proc_root, fake::PID, &["omp"], folder, Some("t2"));
        assert_eq!(in_use(Some(false), &hit, &own, &lk).await, None);
        // Not even a file written a moment ago speaks against that.
        assert_eq!(in_use(None, &hit, &own, &lk).await, None);
        fake::process(&proc_root, fake::PID + 1, &["omp"], folder, Some("t1"));
        assert_eq!(
            in_use(Some(false), &hit, &own, &lk).await.as_deref(),
            Some("the session is still running in the terminal t1")
        );
    }

    #[tokio::test]
    async fn without_a_terminal_the_folder_of_the_tool_decides() {
        let (home, hit, own, proc_root) = free_omp_session();
        let mut lk = lookup(home.path(), None);
        lk.proc_root = proc_root.clone();
        lk.daemon = fake_daemon(vec![live_row("agent", "observed", None)]).await;
        let (elsewhere, folder) = (Path::new("/"), Path::new(&own.cwd));
        fake::process(&proc_root, fake::PID, &["omp"], elsewhere, None);
        assert_eq!(in_use(Some(false), &hit, &own, &lk).await, None);
        fake::process(&proc_root, fake::PID + 1, &["omp"], folder, None);
        let why = in_use(Some(false), &hit, &own, &lk).await.unwrap();
        assert!(why.contains("in the folder of the session"), "{why}");
        // A session that ended, and one kb only has a capture of.
        for (holder, confidence) in [("none", "observed"), ("human", "presumed")] {
            lk.daemon = fake_daemon(vec![live_row(holder, confidence, None)]).await;
            assert_eq!(in_use(Some(false), &hit, &own, &lk).await, None);
        }
    }

    /// kb has restarted: the runner told it of the session, and no beat yet.
    #[tokio::test]
    async fn a_session_a_restarted_kb_knows_from_its_program_runs_too() {
        let (home, hit, own, proc_root) = free_omp_session();
        let mut lk = lookup(home.path(), None);
        lk.proc_root = proc_root.clone();
        let (path, body) = live_row("human", "presumed", Some("t1"));
        let mut body: serde_json::Value = serde_json::from_str(&body).unwrap();
        body["sessions"][0]["source"] = "hook".into();
        lk.daemon = fake_daemon(vec![(path, body.to_string())]).await;
        fake::process(
            &proc_root,
            fake::PID,
            &["omp"],
            Path::new(&own.cwd),
            Some("t1"),
        );
        assert_eq!(
            in_use(Some(false), &hit, &own, &lk).await.as_deref(),
            Some("the session is still running in the terminal t1")
        );
    }

    #[tokio::test]
    async fn an_open_file_of_the_session_is_enough_without_a_daemon() {
        let (home, hit, own, proc_root) = free_omp_session();
        let mut lk = lookup(home.path(), None);
        lk.proc_root = proc_root.clone();
        assert_eq!(in_use(Some(false), &hit, &own, &lk).await, None);
        // The fixture was written a moment ago, and nobody has an answer.
        assert!(in_use(None, &hit, &own, &lk).await.is_some());
        fake::process(&proc_root, fake::PID, &["omp"], Path::new("/"), None);
        let folder = hit.path().canonicalize().unwrap().with_extension("");
        let part = folder.join("Task.jsonl");
        fake::opens(&proc_root, fake::PID, part.to_str().unwrap());
        let why = in_use(Some(false), &hit, &own, &lk).await.unwrap();
        assert!(why.contains("files of the session open"), "{why}");
    }

    /// The daemon's row of [`OMP_ID`], captured until `ended`.
    fn captured(ended: i64) -> (String, String) {
        (
            format!("/api/sessions/{OMP_ID}"),
            format!("{{\"harness\":\"omp\",\"ended_at\":{ended}}}"),
        )
    }

    /// When the last entry of [`omp_fixture`] was written.
    fn fixture_end() -> i64 {
        kb_core::timeparse::parse_iso_utc("2026-11-16T15:00:02.000Z").unwrap()
    }

    #[tokio::test]
    async fn a_capture_is_the_source_only_when_it_goes_clearly_further() {
        let home = tempfile::tempdir().unwrap();
        let hit = RawHit::Omp(omp_fixture(home.path(), OMP_ID));
        let mut lk = lookup(home.path(), None);
        assert_eq!(newer_copy(&hit, &lk).await, None, "no daemon");
        let end = fixture_end();
        for (ended, want) in [
            (end - 9000, None),
            (end + NEWER_BY_SECS, None),
            (end + NEWER_BY_SECS + 1, Some(Newer::Captured)),
        ] {
            lk.daemon = fake_daemon(vec![captured(ended)]).await;
            assert_eq!(newer_copy(&hit, &lk).await, want, "{}", ended - end);
        }
        // `--from`: no capture from anywhere else.
        lk.from = Some(home.path().to_path_buf());
        assert_eq!(newer_copy(&hit, &lk).await, None);
    }

    #[tokio::test]
    async fn the_last_part_says_how_far_a_capture_goes_and_all_parts_are_read() {
        let home = tempfile::tempdir().unwrap();
        let hit = RawHit::Omp(omp_fixture(home.path(), OMP_ID));
        let end = fixture_end();
        let part = format!("{OMP_ID}-p02");
        let first = serde_json::json!({
            "harness": "omp", "ended_at": end, "segment_chain": [OMP_ID, part],
        });
        let mut lk = lookup(home.path(), None);
        lk.daemon = fake_daemon(vec![
            (format!("/api/sessions/{OMP_ID}"), first.to_string()),
            (
                format!("/api/sessions/{part}"),
                format!("{{\"ended_at\":{}}}", end + 9000),
            ),
            (
                format!("/api/sessions/{OMP_ID}/raw"),
                record(OMP_ID, "first"),
            ),
            (format!("/api/sessions/{part}/raw"), record(&part, "two")),
        ])
        .await;
        let newer = newer_copy(&hit, &lk).await.unwrap();
        assert_eq!(newer, Newer::Captured);
        let conv = read_newer(&hit, newer, &lk).await.unwrap();
        assert_eq!(conv.source_kind, SourceKind::Capture);
        let texts: Vec<String> = conv.turns.iter().map(|t| t.text()).collect();
        assert_eq!(texts, ["first", "two"]);
        // The daemon went away in between: that is said, and the shorter own
        // file is not taken in silence.
        lk.daemon = NO_DAEMON.to_string();
        let err = read_newer(&hit, Newer::Captured, &lk).await.unwrap_err();
        assert!(err.to_string().starts_with(NEWER_WHY), "{err}");
    }

    #[tokio::test]
    async fn the_copy_saved_on_this_machine_wins_unless_the_capture_goes_further() {
        let home = tempfile::tempdir().unwrap();
        let hit = RawHit::Omp(omp_fixture(home.path(), OMP_ID));
        let dir = home.path().join("unsaved");
        let copy = dir.join(format!("{OMP_ID}.jsonl"));
        let own = std::fs::read_to_string(hit.path()).unwrap();
        write(
            &copy,
            &format!(
                "{own}{{\"type\":\"message\",\"id\":\"u0000002\",\"parentId\":\"u0000001\",\"timestamp\":\"2026-11-18T09:00:00.000Z\",\"message\":{{\"role\":\"user\",\"content\":\"two days on\"}}}}\n"
            ),
        );
        let saved_end = kb_core::timeparse::parse_iso_utc("2026-11-18T09:00:00.000Z").unwrap();
        let mut lk = lookup(home.path(), None);
        lk.unsaved_dir = Some(dir);
        assert_eq!(
            newer_copy(&hit, &lk).await,
            Some(Newer::Saved(copy.clone())),
            "no daemon is needed"
        );
        for (ended, want) in [
            (saved_end, Newer::Saved(copy.clone())),
            (saved_end + 60, Newer::Captured),
        ] {
            lk.daemon = fake_daemon(vec![captured(ended)]).await;
            assert_eq!(newer_copy(&hit, &lk).await, Some(want));
        }
        let conv = read_newer(&hit, Newer::Saved(copy.clone()), &lk)
            .await
            .unwrap();
        assert_eq!(conv.session_id, OMP_ID);
        assert_eq!(conv.source_path.as_deref(), copy.to_str());
        assert_eq!(conv.turns.last().unwrap().text(), "two days on");
    }

    #[test]
    fn a_reader_error_never_quotes_the_transcript() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("2026_s.jsonl");
        write(&p, "{\"type\":\"private words\"}\n");
        let err = read_raw(&RawHit::Omp(p.clone())).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!("the file {} is not a session kb can read", p.display())
        );
        write(
            &p,
            "{\"type\":\"session\",\"id\":\"s\"}\n{\"type\":\"private words\"}\n",
        );
        assert_eq!(
            read_raw(&RawHit::Omp(p)).unwrap_err().to_string(),
            "this session has no conversation, so there is nothing to continue"
        );
    }
}
