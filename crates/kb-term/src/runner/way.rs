//! Another way of a conversation (WAYS-ACT): the copy it starts from, and the
//! change to it in a running terminal.
//!
//! **The copy** is made by the host's own `kb` (`kb sessions handoff <id>
//! --exact`, a fixed argument list), because kb reads the files of the tools and
//! this crate does not. It gets an empty environment but for the names a pane
//! gets, no input, and a time limit; its answer is one JSON object, also when it
//! refuses.
//!
//! **The change** types `/resume <id>` in Claude Code or omp, which both open the
//! other conversation in the same process, and their start hook says which one
//! came up. The text of a person can be on that prompt, so:
//!
//! 1. the program in front must be the tool, and its input box empty as a whole
//!    ([`crate::runner::composer`]); a screen that is not known is not typed on;
//! 2. the text goes in WITHOUT Enter;
//! 3. the box is read again: it must hold exactly that text;
//! 4. only then Enter. Else what was typed is taken back, when the box still ends
//!    with it, and nothing is sent.
//!
//! The keys of all viewers wait meanwhile ([`Runner::hold_keys`]) and arrive
//! after it. Nothing here says that the conversation came up: only its start
//! beat does, which the daemon waits for and answers with [`swapped`].

use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::profiles;
use crate::runner::ids::valid_id;
use crate::runner::supervisor::Supervisor;
use crate::runner::tmux::Tmux;
use crate::runner::{composer, discovery, exec, memory, records, Runner, RunnerError};
use crate::wire::{TermTmuxFacts, WayCopyData};

/// The longest keys are held; the change itself ends before.
pub(crate) const HOLD_MAX: Duration = Duration::from_secs(20);

/// How long the box may take to show what was typed.
const SHOWN_WITHIN: Duration = Duration::from_secs(3);
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// A file of 500 MB on a slow disk.
const COPY_TIMEOUT: Duration = Duration::from_secs(90);

/// The answer is a few short fields.
const COPY_ANSWER_BYTES: u64 = 16 * 1024;

const COPY_SCHEMA: &str = "kb-exact-copy/1";

/// The host's `kb` is missing or does not know the option.
pub const TOO_OLD: &str = "copy:too_old";

/// What the host's `kb` can refuse a copy for, and the code it has here.
const COPY_CODES: [(&str, &str); 9] = [
    ("first_message", "copy:first_message"),
    ("no_message", "copy:no_message"),
    ("not_recognised", "copy:not_recognised"),
    ("open_call", "copy:open_call"),
    ("no_file", "copy:no_file"),
    ("ambiguous", "copy:ambiguous"),
    ("too_large", "copy:too_large"),
    ("exists", "copy:exists"),
    ("io", "copy:io"),
];

fn refused(code: &'static str, why: &str) -> RunnerError {
    RunnerError::Way(code, why.to_string())
}

// ---------------------------------------------------------------------------
// The copy
// ---------------------------------------------------------------------------

/// `t-` and the first 12 hex characters of a message's id.
fn is_turn_id(turn: &str) -> bool {
    let hex = turn.strip_prefix("t-").unwrap_or("");
    (1..=12).contains(&hex.len()) && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

fn copy_argv(sid: &str, to_sid: &str, before: Option<&str>) -> Result<Vec<String>, RunnerError> {
    // One word each, and never an option.
    let plain = |s: &str| profiles::resume_supported("claude", s);
    if !plain(sid) || !plain(to_sid) || !before.is_none_or(is_turn_id) {
        return Err(RunnerError::BadRequest(
            "a copy needs two plain session ids and a turn id".to_string(),
        ));
    }
    let mut argv = vec!["sessions", "handoff", sid, "--exact", "--json"];
    argv.extend(["--session-id", to_sid]);
    if let Some(turn) = before {
        argv.extend(["--before", turn]);
    }
    Ok(argv.into_iter().map(str::to_string).collect())
}

/// Copy the session `sid` up to the message `before`, as `to_sid`.
pub async fn copy(
    sid: &str,
    to_sid: &str,
    before: Option<&str>,
) -> Result<WayCopyData, RunnerError> {
    let argv = copy_argv(sid, to_sid, before)?;
    let Some(kb) = crate::doctor::harness_bin_path("kb") else {
        return Err(refused(TOO_OLD, "no kb on this host"));
    };
    let made = copy_with(&kb, &argv, exec::pane_env(), COPY_TIMEOUT).await?;
    if made.session_id == to_sid {
        Ok(made)
    } else {
        Err(refused("copy:failed", "kb answered for another session"))
    }
}

async fn copy_with(
    kb: &Path,
    argv: &[String],
    env: Vec<(OsString, OsString)>,
    limit: Duration,
) -> Result<WayCopyData, RunnerError> {
    let failed = || refused("copy:failed", "kb gave no answer");
    let mut child = Command::new(kb)
        .args(argv)
        .env_clear()
        .envs(env)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| failed())?;
    let stdout = child.stdout.take().ok_or_else(failed)?;
    let run = async {
        let mut out = Vec::new();
        let mut stdout = stdout.take(COPY_ANSWER_BYTES);
        stdout.read_to_end(&mut out).await?;
        // Closed, so that a longer answer ends too.
        drop(stdout);
        Ok::<_, std::io::Error>((out, child.wait().await?))
    };
    let (out, status) = tokio::time::timeout(limit, run)
        .await
        .map_err(|_| refused("copy:timeout", "the copy took too long"))?
        .map_err(|_| failed())?;
    // What the argument parser of an older kb ends with.
    if status.code() == Some(2) {
        return Err(refused(TOO_OLD, "kb on this host does not know the option"));
    }
    read_answer(&out)
}

fn read_answer(out: &[u8]) -> Result<WayCopyData, RunnerError> {
    #[derive(Deserialize)]
    struct Answer {
        schema: String,
        error: Option<Refusal>,
    }
    #[derive(Deserialize)]
    struct Refusal {
        code: String,
        message: String,
    }
    let failed = || refused("copy:failed", "kb gave no answer that can be read");
    let answer: Answer = serde_json::from_slice(out).map_err(|_| failed())?;
    if answer.schema != COPY_SCHEMA {
        return Err(failed());
    }
    if let Some(no) = answer.error {
        let known = COPY_CODES.iter().find(|(code, _)| *code == no.code);
        let code = known.map_or("copy:failed", |&(_, code)| code);
        return Err(RunnerError::Way(code, no.message));
    }
    serde_json::from_slice(out).map_err(|_| failed())
}

// ---------------------------------------------------------------------------
// The change
// ---------------------------------------------------------------------------

/// What tmux says of the terminal, and the text in the input box.
struct Seen {
    facts: TermTmuxFacts,
    typed: Option<String>,
}

async fn look<S: Supervisor>(runner: &Runner<S>, id: &str, harness: &str) -> Option<Seen> {
    let sock = runner.holder_socket(id);
    let argv = memory::tmux_facts_argv();
    let limit = Some(Duration::from_secs(3));
    let out = runner.tmux.run(&sock, &argv, limit).await.ok()?;
    out.ok.then(|| Seen {
        facts: memory::parse_tmux_facts(&out.stdout, Some(harness)),
        typed: memory::parse_typed(&out.stdout, harness),
    })
}

async fn send<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    keys: &[&str],
) -> Result<(), RunnerError> {
    let mut argv = vec!["send-keys", "-t", "kb"];
    argv.extend(keys);
    let sock = runner.holder_socket(id);
    let out = runner.tmux.run(&sock, &argv, None).await?;
    if out.ok {
        Ok(())
    } else {
        Err(RunnerError::TmuxFailed("send-keys failed".to_string()))
    }
}

/// Open the conversation `to_sid` in the terminal `id`.
pub async fn swap<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    to_sid: &str,
) -> Result<(), RunnerError> {
    if !valid_id(id) {
        return Err(RunnerError::InvalidId);
    }
    let busy = || refused("way:busy", "another operation holds this terminal");
    let lock = runner.id_lock(id).await;
    let _held = lock.try_lock().ok_or_else(busy)?;
    let described = discovery::describe_session(runner, id)
        .await
        .filter(|d| !d.entry.stale)
        .ok_or_else(|| RunnerError::NotFound(format!("no live holder for {id}")))?;
    let harness = described.entry.harness.clone().unwrap_or_default();
    if !matches!(harness.as_str(), "claude" | "omp") {
        return Err(RunnerError::BadRequest(
            "only Claude Code and omp change the conversation".to_string(),
        ));
    }
    if !profiles::resume_supported(&harness, to_sid) {
        return Err(RunnerError::BadRequest(
            "to_sid is not a plain session id".to_string(),
        ));
    }
    let dir = records::session_dir(&runner.sessions_dir(), id);
    if dir.join(records::EXIT_FILE).exists() || runner.is_pausing(id) {
        return Err(busy());
    }
    let _keys = runner.hold_keys(id).ok_or_else(busy)?;

    let seen = look(runner, id, &harness).await;
    let seen = seen.ok_or_else(|| refused("way:unread", "the terminal could not be read"))?;
    let command = seen.facts.pane_command.as_deref();
    let in_front = command.is_some_and(|c| memory::foreground_ok(&harness, c));
    if !in_front || seen.facts.panes != Some(1) {
        return Err(refused("way:foreground", "another program is in front"));
    }
    match seen.facts.composer_empty {
        Some(true) => {}
        Some(false) => return Err(refused("way:text", "there is text on the prompt")),
        None => return Err(refused("way:unread", "the prompt could not be read")),
    }

    let text = format!("/resume {to_sid}");
    let sent = send(runner, id, &["-l", &text]).await;
    let want = composer::squeezed(&text);
    let until = tokio::time::Instant::now() + SHOWN_WITHIN;
    let mut typed = None;
    while sent.is_ok() {
        typed = look(runner, id, &harness).await.and_then(|s| s.typed);
        if typed.as_deref() == Some(&*want) {
            return send(runner, id, &["Enter"]).await;
        }
        if tokio::time::Instant::now() >= until {
            break;
        }
        tokio::time::sleep(LOOK_EVERY).await;
    }
    // Something else is in the box too, or it is not to be seen.
    if typed.is_some_and(|t| t.ends_with(&want)) {
        let count = text.chars().count().to_string();
        send(runner, id, &["-N", &count, "BSpace"]).await?;
        return Err(refused("way:changed", "other text came on the prompt"));
    }
    sent?;
    Err(refused(
        "way:left",
        "the prompt did not hold what was typed, and nothing was sent",
    ))
}

/// `to_sid` is open in the terminal `id` now: the fact a pause and a start of the
/// runner read.
pub async fn swapped<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    to_sid: &str,
) -> Result<(), RunnerError> {
    if !valid_id(id) {
        return Err(RunnerError::InvalidId);
    }
    let lock = runner.id_lock(id).await;
    let _held = lock.lock().await;
    let missing = || RunnerError::NotFound(format!("no session {id}"));
    let described = discovery::describe_session(runner, id).await;
    let described = described.filter(|d| !d.entry.stale).ok_or_else(missing)?;
    let harness = described.entry.harness.clone().unwrap_or_default();
    if !profiles::resume_supported(&harness, to_sid) {
        return Err(RunnerError::BadRequest(
            "to_sid is not a plain session id".to_string(),
        ));
    }
    let sock = runner.holder_socket(id);
    let argv = ["set-option", "-g", "@kb_resume_sid", to_sid];
    if !runner.tmux.run(&sock, &argv, None).await?.ok {
        return Err(missing());
    }
    let dir = records::session_dir(&runner.sessions_dir(), id);
    if let Some(mut launch) = records::read_launch(&dir) {
        launch.resume_sid = Some(to_sid.to_string());
        records::write_launch(&dir, &launch).map_err(|e| RunnerError::Io(e.to_string()))?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "way_tests.rs"]
mod tests;
