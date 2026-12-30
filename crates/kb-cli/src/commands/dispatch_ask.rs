//! `kb dispatch ask <session|d-N> <question|-> [--max-turns N] [--timeout S]`
//! (kbt2 DISP36, sessctl unit U3.5) — a side question by linked fork.
//!
//! The daemon spawns NOTHING and runs no model. This verb does both halves
//! of the work on the asker's own machine and bill:
//!
//! 1. `POST /api/dispatch {kind:"ask"}` records the act. Consent is exactly
//!    `send`'s: an agent asking its own child is free, anything else waits
//!    for the operator's tap (this verb polls until the act is released, and
//!    exits 3 when the operator denies it or the window closes).
//! 2. Only once the act is released: `POST /api/dispatch/{id}/fork` (once,
//!    loopback or the daemon token) answers the target's harness session id and working
//!    directory.
//! 3. The fork runs HERE, as an argv vector (never a shell string), in that
//!    directory: `claude -p <prompt> --resume <id> --fork-session
//!    --session-id <new> --output-format json --permission-mode dontAsk
//!    --max-turns N`, or for omp `omp -p --fork <id> --session-id <new>
//!    <prompt>`. The id of the copy is chosen here, so that kb knows both ends
//!    of the pair ([`super::session_link`]). No budget flag: the operator
//!    ruled no spend cap, the bounds are `--max-turns`, `--timeout` and the
//!    daemon's rate cap). The original session is only read.
//! 4. `POST /api/dispatch/{id}/fork-report` records the fork's session id and
//!    answer (scrubbed and capped by the daemon) as a `reply` linked to the
//!    act, or the failure reason. The answer is printed on stdout.
//!
//! ARGV SAFETY: the prompt handed to the harness always starts with the fixed
//! [`PREFIX`] sentence, so it can never begin with `-` and be taken for a
//! flag, whatever the question holds. The resume id comes from the daemon and
//! is checked here as well (a plain token that does not start with `-`).
//!
//! Exits: 0 answered · 1 error · 2 unknown act or target · 3 refused (the
//! daemon, a denial, an expired wait, an unsupported harness, dispatch off) ·
//! 4 the fork timed out · 5 the fork failed.

use super::dispatch::{
    base_is_local, die, normalise_prompt, print_json, sender_session, text_arg, Conn, EXIT_ERROR,
    EXIT_GONE, EXIT_REFUSED, EXIT_TIMEOUT, EXIT_UNKNOWN,
};
use super::session_link::OpensSession;
use crate::http;
use anyhow::{anyhow, Result};
use kb_core::sessions::handoff::transplant::new_session_id;
use kb_core::sessions::handoff::Harness;
use kb_core::sessions::links::{LinkKind, LinkState};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::time::Duration;

/// Every prompt starts with this, so a question can never be a flag.
pub(crate) const PREFIX: &str =
    "Side question about this session (answer briefly, change nothing): ";
pub(crate) const DEFAULT_MAX_TURNS: u32 = 3;
pub(crate) const DEFAULT_TIMEOUT_SECS: u64 = 300;
/// The fork's stdout is read up to this many bytes.
pub(crate) const STDOUT_CAP: u64 = 1024 * 1024;
/// How long a `pending-operator` ask is awaited (the daemon's consent window
/// plus slack).
const PENDING_WAIT_SECS: u64 = 330;
const POLL_SECS: u64 = 1;

/// Env var that overrides the `claude` binary (tests).
pub(crate) const CLAUDE_BIN_ENV: &str = "KB_DISPATCH_CLAUDE_BIN";
/// Env var that overrides the `omp` binary (tests).
pub(crate) const OMP_BIN_ENV: &str = "KB_DISPATCH_OMP_BIN";

/// The arguments of `kb dispatch ask`.
#[derive(Debug, Clone)]
pub struct AskArgs {
    pub to: String,
    /// The question, or `-` to read it from stdin.
    pub question: String,
    pub max_turns: u32,
    pub timeout_secs: u64,
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

pub(crate) fn clamp_turns(n: u32) -> u32 {
    n.clamp(1, 10)
}

pub(crate) fn clamp_timeout(s: u64) -> u64 {
    s.clamp(10, 1800)
}

/// The `POST /api/dispatch` body of an ask.
pub(crate) fn ask_body(to: &str, text: &str, session_id: Option<&str>) -> Value {
    let mut b = json!({"kind": "ask", "to": to, "text": text});
    if let Some(s) = session_id {
        b["session_id"] = json!(s);
    }
    b
}

/// The body of `fork` and `fork-report` carries the claimed sender.
pub(crate) fn begin_body(session_id: Option<&str>) -> Value {
    match session_id {
        Some(s) => json!({"session_id": s}),
        None => json!({}),
    }
}

/// The `fork-report` body.
pub(crate) fn report_body(session_id: Option<&str>, r: &ForkResult) -> Value {
    let mut b = begin_body(session_id);
    match r {
        ForkResult::Answered {
            answer,
            fork_session,
        } => {
            b["outcome"] = json!("answered");
            b["answer"] = json!(answer);
            if let Some(f) = fork_session {
                b["fork_session_id"] = json!(f);
            }
        }
        ForkResult::Failed { reason, .. } => {
            b["outcome"] = json!("failed");
            b["reason"] = json!(reason);
        }
    }
    b
}

/// A harness session id as it may ride an argv: a plain token that cannot
/// be taken for a flag.
pub(crate) fn resume_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
}

/// The full prompt of the fork.
pub(crate) fn prompt_of(question: &str) -> String {
    format!("{PREFIX}{question}")
}

/// The argument vector (WITHOUT the program) of a fork, or why none exists.
/// `new_id` is the id the copy gets. The question is always inside the prefixed
/// prompt, never a bare argument.
pub(crate) fn fork_argv(
    harness: &str,
    resume_id: &str,
    new_id: &str,
    question: &str,
    max_turns: u32,
) -> Result<Vec<OsString>, String> {
    if !resume_id_ok(resume_id) {
        return Err("the daemon named a session id that cannot ride an argv".into());
    }
    let prompt = prompt_of(question);
    let v: Vec<String> = match harness {
        "claude" => vec![
            "-p".into(),
            prompt,
            "--resume".into(),
            resume_id.into(),
            "--fork-session".into(),
            "--session-id".into(),
            new_id.into(),
            "--output-format".into(),
            "json".into(),
            "--permission-mode".into(),
            "dontAsk".into(),
            "--max-turns".into(),
            clamp_turns(max_turns).to_string(),
        ],
        "omp" => vec![
            "-p".into(),
            "--fork".into(),
            resume_id.into(),
            "--session-id".into(),
            new_id.into(),
            prompt,
        ],
        other => return Err(format!("no fork is known for the {other} harness")),
    };
    Ok(v.into_iter().map(OsString::from).collect())
}

/// The program of a harness's fork.
pub(crate) fn fork_bin(harness: &str) -> OsString {
    let (var, default) = if harness == "omp" {
        (OMP_BIN_ENV, "omp")
    } else {
        (CLAUDE_BIN_ENV, "claude")
    };
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| OsString::from(default))
}

/// What a fork came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ForkResult {
    Answered {
        answer: String,
        fork_session: Option<String>,
    },
    Failed {
        /// One of the daemon's closed failure reasons.
        reason: &'static str,
        fork_session: Option<String>,
    },
}

/// Read the `--output-format json` result of `claude -p`: one result object
/// (or, tolerated, an array holding one, or JSON lines ending in one).
pub(crate) fn parse_claude(stdout: &str, resume_id: &str) -> ForkResult {
    let text = stdout.trim();
    let mut found: Option<Value> = None;
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        found = match v {
            Value::Array(items) => items
                .into_iter()
                .rev()
                .find(|i| i.get("type").and_then(Value::as_str) == Some("result")),
            other => Some(other),
        };
    } else {
        for line in text.lines().rev() {
            if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                if v.get("type").and_then(Value::as_str) == Some("result") {
                    found = Some(v);
                    break;
                }
            }
        }
    }
    let Some(v) = found else {
        return ForkResult::Failed {
            reason: "fork-error",
            fork_session: None,
        };
    };
    let fork_session = v
        .get("session_id")
        .and_then(Value::as_str)
        .filter(|s| *s != resume_id && resume_id_ok(s))
        .map(str::to_string);
    let subtype = v.get("subtype").and_then(Value::as_str).unwrap_or("");
    let is_error = v.get("is_error").and_then(Value::as_bool).unwrap_or(false);
    if subtype.contains("max_turns") {
        return ForkResult::Failed {
            reason: "fork-max-turns",
            fork_session,
        };
    }
    if is_error || (!subtype.is_empty() && subtype != "success") {
        return ForkResult::Failed {
            reason: "fork-failed",
            fork_session,
        };
    }
    let answer = v
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if answer.is_empty() {
        ForkResult::Failed {
            reason: "fork-no-answer",
            fork_session,
        }
    } else {
        ForkResult::Answered {
            answer,
            fork_session,
        }
    }
}

/// omp prints the answer as plain text; its copy has the id it was given.
pub(crate) fn parse_omp(stdout: &str, new_id: &str) -> ForkResult {
    let answer = stdout.trim();
    if answer.is_empty() {
        ForkResult::Failed {
            reason: "fork-no-answer",
            fork_session: None,
        }
    } else {
        ForkResult::Answered {
            answer: answer.to_string(),
            fork_session: Some(new_id.to_string()),
        }
    }
}

/// The exit code of a fork result.
pub(crate) fn exit_of(r: &ForkResult) -> i32 {
    match r {
        ForkResult::Answered { .. } => 0,
        ForkResult::Failed { reason, .. } if *reason == "fork-timeout" => EXIT_TIMEOUT,
        ForkResult::Failed { .. } => EXIT_GONE,
    }
}

/// What a non-2xx answer to the ask, fork or fork-report POST means:
/// `(exit code, message)`. A refusal of any kind (409, 403, 429, 503, a
/// disabled daemon) is exit 3; an unknown act or target is 2.
pub(crate) fn ask_refusal(status: u16, body: &Value, raw: &str) -> (i32, String) {
    if status == 404 && raw.trim().is_empty() {
        return (
            EXIT_REFUSED,
            "the dispatch tier is not enabled on this daemon (`[dispatch] enabled = false`)".into(),
        );
    }
    let detail = body
        .get("detail")
        .and_then(Value::as_str)
        .unwrap_or_else(|| raw.trim());
    let msg = if detail.is_empty() {
        format!("dispatch ask: HTTP {status}")
    } else {
        detail.to_string()
    };
    let ty = body.get("type").and_then(Value::as_str).unwrap_or("");
    if status == 404 && (ty.ends_with(":unknown-target") || ty.ends_with(":dispatch-unknown")) {
        return (EXIT_UNKNOWN, msg);
    }
    let code = if matches!(status, 403 | 409 | 429 | 503) {
        EXIT_REFUSED
    } else {
        EXIT_ERROR
    };
    (code, msg)
}

/// How an ask that was waiting for the operator ended, from its derived
/// state: `None` while still waiting.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Release {
    Released,
    Waiting,
    Gone(String),
}

pub(crate) fn release_of(state: &str) -> Release {
    match state {
        "pending-operator" => Release::Waiting,
        // `queued` is the released state; a fork already begun reads
        // `delivered`, which this verb never meets before its own begin.
        "queued" => Release::Released,
        other => Release::Gone(other.to_string()),
    }
}

// ---------------------------------------------------------------------------
// Running the fork
// ---------------------------------------------------------------------------

/// What the child process did.
#[derive(Debug)]
pub(crate) enum Ran {
    Finished { stdout: String, success: bool },
    TimedOut,
    SpawnFailed(String),
}

/// Run `bin args` in `cwd`: no shell, stdin closed, the caller's session id
/// variables removed (the fork must not claim to be the asker), stdout read
/// up to [`STDOUT_CAP`], the child killed when `timeout` passes.
pub(crate) async fn run_child(
    bin: &OsString,
    args: &[OsString],
    cwd: &std::path::Path,
    timeout: Duration,
) -> Ran {
    use tokio::io::AsyncReadExt;
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .env_remove("KB_SESSION_ID")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return Ran::SpawnFailed(e.kind().to_string()),
    };
    let Some(out) = child.stdout.take() else {
        return Ran::SpawnFailed("no stdout".into());
    };
    let work = async {
        let mut buf = Vec::new();
        let _ = out.take(STDOUT_CAP).read_to_end(&mut buf).await;
        let status = child.wait().await;
        (buf, status)
    };
    match tokio::time::timeout(timeout, work).await {
        Ok((buf, status)) => Ran::Finished {
            stdout: String::from_utf8_lossy(&buf).into_owned(),
            success: status.map(|s| s.success()).unwrap_or(false),
        },
        Err(_) => {
            let _ = child.kill().await;
            Ran::TimedOut
        }
    }
}

/// Run the fork for `harness` and read its result.
pub(crate) async fn run_fork(
    harness: &str,
    resume_id: &str,
    new_id: &str,
    cwd: &str,
    question: &str,
    max_turns: u32,
    timeout: Duration,
) -> ForkResult {
    let failed = |reason| ForkResult::Failed {
        reason,
        fork_session: None,
    };
    let args = match fork_argv(harness, resume_id, new_id, question, max_turns) {
        Ok(a) => a,
        Err(why) => {
            eprintln!("{why}");
            return failed("fork-error");
        }
    };
    let dir = std::path::Path::new(cwd);
    if !dir.is_dir() {
        eprintln!("the target's working directory is not on this machine: {cwd}");
        return failed("fork-error");
    }
    match run_child(&fork_bin(harness), &args, dir, timeout).await {
        Ran::TimedOut => failed("fork-timeout"),
        Ran::SpawnFailed(why) => {
            eprintln!("could not start the {harness} fork: {why}");
            failed("fork-error")
        }
        Ran::Finished { stdout, success } => {
            let parsed = if harness == "omp" {
                parse_omp(&stdout, new_id)
            } else {
                parse_claude(&stdout, resume_id)
            };
            match parsed {
                // A non-zero exit with a usable answer is still an answer;
                // one without is a plain failure.
                ForkResult::Failed {
                    reason: "fork-no-answer",
                    fork_session,
                } if !success => ForkResult::Failed {
                    reason: "fork-failed",
                    fork_session,
                },
                other => other,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The verb
// ---------------------------------------------------------------------------

async fn post(c: &Conn, path: &str, body: &Value) -> Result<(u16, Value, String)> {
    let client = http::client_with_timeout_and_bearer(30, c.bearer.as_deref())?;
    let resp = client
        .post(format!("{}{path}", c.base))
        .json(body)
        .send()
        .await
        .map_err(|e| anyhow!("POST {path} failed: {e}"))?;
    let status = resp.status().as_u16();
    let raw = resp.text().await.unwrap_or_default();
    let parsed = serde_json::from_str(&raw).unwrap_or(Value::Null);
    Ok((status, parsed, raw))
}

/// `POST` and die with the mapped exit on a non-2xx answer.
async fn post_or_die(c: &Conn, path: &str, body: &Value) -> Result<Value> {
    let (status, parsed, raw) = post(c, path, body).await?;
    if !(200..300).contains(&status) {
        let (code, msg) = ask_refusal(status, &parsed, &raw);
        die(c, code, &msg);
    }
    Ok(parsed)
}

/// Wait until a `pending-operator` ask is released; exit 3 when it is not.
async fn await_release(c: &Conn, id: &str) -> Result<()> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(PENDING_WAIT_SECS);
    eprintln!(
        "{id} is waiting for the operator's approval (nothing has run); approving runs a fork \
         that costs tokens on the operator's account"
    );
    loop {
        let (status, body, raw) = c
            .get(
                &format!("/api/dispatch/{}", http::encode_path_segment(id)),
                &[],
            )
            .await?;
        if !(200..300).contains(&status) {
            let (code, msg) = ask_refusal(status, &body, &raw);
            die(c, code, &msg);
        }
        let state = body
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        match release_of(state) {
            Release::Released => return Ok(()),
            Release::Gone(s) => die(c, EXIT_REFUSED, &format!("{id} was not approved ({s})")),
            Release::Waiting => {}
        }
        if tokio::time::Instant::now() >= deadline {
            die(
                c,
                EXIT_REFUSED,
                &format!("{id} was not approved in time; nothing ran"),
            );
        }
        tokio::time::sleep(Duration::from_secs(POLL_SECS)).await;
    }
}

fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// `kb dispatch ask <session|d-N> <question|-> [--max-turns N] [--timeout S]`.
pub async fn ask(
    a: AskArgs,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let c = Conn::resolve(daemon, bearer, json_out).await?;
    // A daemon on another address is fine when this caller holds its token
    // (a containerised daemon published on a host port reads as a bridge
    // address to the daemon, and a remote one is the operator's choice); the
    // fork still runs here, and `run_fork` refuses a working directory that
    // does not exist on this machine before it spawns anything.
    if !base_is_local(&c.base) && c.bearer.is_none() {
        die(
            &c,
            EXIT_ERROR,
            "ask runs the fork on this machine, where the target session lives: \
             point --daemon at a local daemon, or reach it with the daemon token",
        );
    }
    let question = normalise_prompt(&text_arg(&a.question)?);
    let sid = sender_session();
    let sid = sid.as_deref();

    // 1. The act. Consent is send's.
    let made = post_or_die(&c, "/api/dispatch", &ask_body(&a.to, &question, sid)).await?;
    let id = field(&made, "id").to_string();
    if id.is_empty() {
        die(&c, EXIT_ERROR, "the daemon answered the ask without an id");
    }
    if release_of(field(&made, "state")) == Release::Waiting {
        await_release(&c, &id).await?;
    }

    // 2. Released: take the resume id and the cwd, once.
    let enc = http::encode_path_segment(&id);
    let begun = post_or_die(&c, &format!("/api/dispatch/{enc}/fork"), &begin_body(sid)).await?;
    let (harness, resume_id, cwd) = (
        field(&begun, "harness").to_string(),
        field(&begun, "resume_id").to_string(),
        field(&begun, "cwd").to_string(),
    );

    // 3. The fork, here. kb learns the pair before the copy exists.
    let target = if harness == "omp" {
        Harness::Omp
    } else {
        Harness::Claude
    };
    let new_id = new_session_id(target);
    let link = OpensSession {
        request: format!("ask-{id}"),
        kind: LinkKind::Question,
        from: (&harness, &resume_id),
        child: (&harness, &new_id),
    };
    link.tell(&c.base, c.bearer.as_deref(), LinkState::Planned)
        .await;
    let result = run_fork(
        &harness,
        &resume_id,
        &new_id,
        &cwd,
        &question,
        a.max_turns,
        Duration::from_secs(clamp_timeout(a.timeout_secs)),
    )
    .await;

    // 4. Report it, then print the answer.
    let ended = match &result {
        ForkResult::Answered { .. } => LinkState::Opened,
        ForkResult::Failed { .. } => LinkState::Failed,
    };
    link.tell(&c.base, c.bearer.as_deref(), ended).await;
    let reported = post(
        &c,
        &format!("/api/dispatch/{enc}/fork-report"),
        &report_body(sid, &result),
    )
    .await;
    let report_err = match reported {
        Ok((status, parsed, raw)) if !(200..300).contains(&status) => {
            Some(ask_refusal(status, &parsed, &raw).1)
        }
        Ok(_) => None,
        Err(e) => Some(e.to_string()),
    };
    if let Some(why) = &report_err {
        eprintln!("could not record the result on {id}: {why}");
    }
    let (fork_session, code) = match &result {
        ForkResult::Answered { fork_session, .. } | ForkResult::Failed { fork_session, .. } => {
            (fork_session.clone(), exit_of(&result))
        }
    };
    let code = if code == 0 && report_err.is_some() {
        EXIT_ERROR
    } else {
        code
    };
    if json_out {
        let (outcome, answer, reason) = match &result {
            ForkResult::Answered { answer, .. } => ("answered", Some(answer.as_str()), None),
            ForkResult::Failed { reason, .. } => ("failed", None, Some(*reason)),
        };
        print_json(&json!({
            "id": id,
            "fork_session_id": fork_session,
            "outcome": outcome,
            "answer": answer,
            "reason": reason,
            "exit": code,
        }))?;
    } else {
        match &result {
            ForkResult::Answered { answer, .. } => {
                println!("{answer}");
                match &fork_session {
                    Some(f) => eprintln!("{id}: answered by fork session {f}"),
                    None => eprintln!("{id}: answered"),
                }
            }
            ForkResult::Failed { reason, .. } => eprintln!("{id}: the fork failed ({reason})"),
        }
    }
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strs(v: &[OsString]) -> Vec<String> {
        v.iter().map(|s| s.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn the_claude_argv_is_exactly_these_flags_in_order() {
        let a = strs(&fork_argv("claude", "sess-1", "new-1", "what did I say?", 3).unwrap());
        assert_eq!(
            a,
            vec![
                "-p",
                &prompt_of("what did I say?"),
                "--resume",
                "sess-1",
                "--fork-session",
                "--session-id",
                "new-1",
                "--output-format",
                "json",
                "--permission-mode",
                "dontAsk",
                "--max-turns",
                "3",
            ]
        );
        for banned in ["--no-session-persistence", "--max-budget-usd", "--model"] {
            assert!(!a.iter().any(|x| x == banned), "{banned}");
        }
    }

    #[test]
    fn the_omp_argv_is_a_fork_with_an_id_of_its_own() {
        let a = strs(&fork_argv("omp", "sess-1", "new-1", "q", 3).unwrap());
        assert_eq!(
            a,
            vec![
                "-p",
                "--fork",
                "sess-1",
                "--session-id",
                "new-1",
                &prompt_of("q")
            ]
        );
    }

    #[test]
    fn a_hostile_question_is_one_prefixed_argument_never_a_flag_or_a_shell_fragment() {
        let qs = [
            "it's \"quoted\"",
            "a; rm -rf /",
            "$(id) `id` ${HOME}",
            "line one\nline two\n--resume x",
            "-- --resume other --fork-session",
            "--dangerously-skip-permissions",
            "-p",
            "/compact",
            "&& echo pwned | cat > /tmp/x",
            "",
        ];
        for q in qs {
            for h in ["claude", "omp"] {
                let args = fork_argv(h, "sess-1", "new-1", q, 3).unwrap();
                let prompts: Vec<&OsString> = args
                    .iter()
                    .filter(|a| a.to_string_lossy().contains("Side question about"))
                    .collect();
                assert_eq!(prompts.len(), 1, "{h} {q:?}");
                let p = prompts[0].to_string_lossy();
                assert!(p.starts_with(PREFIX), "{h} {q:?}");
                assert!(p.ends_with(q), "{h} {q:?}");
                assert!(!p.starts_with('-'));
                // Every other argument is exactly what a plain question gives.
                let base = fork_argv(h, "sess-1", "new-1", "x", 3).unwrap();
                assert_eq!(args.len(), base.len(), "{h} {q:?}");
                let at = base
                    .iter()
                    .position(|a| a.to_string_lossy().contains("Side question about"))
                    .unwrap();
                for (i, (got, want)) in args.iter().zip(&base).enumerate() {
                    if i != at {
                        assert_eq!(got, want, "{h} {q:?} arg {i}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_resume_id_that_could_be_a_flag_is_refused() {
        for bad in ["", "-x", "--resume", "a b", "a;b", "a\nb", "$(x)"] {
            assert!(
                fork_argv("claude", bad, "new-1", "q", 3).is_err(),
                "{bad:?}"
            );
        }
        assert!(fork_argv("claude", "0b1f-22aa_x.y:z", "new-1", "q", 3).is_ok());
        assert!(fork_argv("codex", "sess", "new-1", "q", 3).is_err());
    }

    #[test]
    fn bounds_clamp() {
        assert_eq!(
            (clamp_turns(0), clamp_turns(3), clamp_turns(99)),
            (1, 3, 10)
        );
        assert_eq!(
            (clamp_timeout(0), clamp_timeout(300), clamp_timeout(99_999)),
            (10, 300, 1800)
        );
        let a = strs(&fork_argv("claude", "s", "new-1", "q", 99).unwrap());
        assert_eq!(a.last().map(String::as_str), Some("10"));
    }

    #[test]
    fn claude_json_is_read_for_answer_fork_and_failures() {
        let ok = r#"{"type":"result","subtype":"success","is_error":false,"result":" ZEBRA \n","session_id":"fork-9","num_turns":1}"#;
        assert_eq!(
            parse_claude(ok, "orig"),
            ForkResult::Answered {
                answer: "ZEBRA".into(),
                fork_session: Some("fork-9".into())
            }
        );
        // The same id as the original is never named as the fork.
        let same = r#"{"type":"result","subtype":"success","result":"x","session_id":"orig"}"#;
        assert_eq!(
            parse_claude(same, "orig"),
            ForkResult::Answered {
                answer: "x".into(),
                fork_session: None
            }
        );
        let turns =
            r#"{"type":"result","subtype":"error_max_turns","is_error":false,"session_id":"f"}"#;
        assert!(matches!(
            parse_claude(turns, "o"),
            ForkResult::Failed {
                reason: "fork-max-turns",
                ..
            }
        ));
        let err = r#"{"type":"result","subtype":"success","is_error":true,"result":"boom"}"#;
        assert!(matches!(
            parse_claude(err, "o"),
            ForkResult::Failed {
                reason: "fork-failed",
                ..
            }
        ));
        let empty = r#"{"type":"result","subtype":"success","is_error":false,"result":"  "}"#;
        assert!(matches!(
            parse_claude(empty, "o"),
            ForkResult::Failed {
                reason: "fork-no-answer",
                ..
            }
        ));
        assert!(matches!(
            parse_claude("not json", "o"),
            ForkResult::Failed {
                reason: "fork-error",
                ..
            }
        ));
        // An array and trailing JSON lines are tolerated.
        let arr = r#"[{"type":"system"},{"type":"result","subtype":"success","result":"A"}]"#;
        assert!(matches!(
            parse_claude(arr, "o"),
            ForkResult::Answered { .. }
        ));
        let lines = "{\"type\":\"system\"}\n{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"B\"}\n";
        assert!(matches!(
            parse_claude(lines, "o"),
            ForkResult::Answered { .. }
        ));
    }

    #[test]
    fn omp_text_is_the_answer() {
        assert_eq!(
            parse_omp("  FORKED\n", "new-1"),
            ForkResult::Answered {
                answer: "FORKED".into(),
                fork_session: Some("new-1".into())
            }
        );
        assert!(matches!(
            parse_omp(" \n", "new-1"),
            ForkResult::Failed {
                reason: "fork-no-answer",
                ..
            }
        ));
    }

    #[test]
    fn exit_codes() {
        let ans = ForkResult::Answered {
            answer: "a".into(),
            fork_session: None,
        };
        let f = |reason| ForkResult::Failed {
            reason,
            fork_session: None,
        };
        assert_eq!(exit_of(&ans), 0);
        assert_eq!(exit_of(&f("fork-timeout")), 4);
        for r in [
            "fork-failed",
            "fork-max-turns",
            "fork-no-answer",
            "fork-error",
        ] {
            assert_eq!(exit_of(&f(r)), 5, "{r}");
        }
    }

    #[test]
    fn refusals_map_to_exit_codes() {
        let prob = |ty: &str| json!({"type": format!("urn:kb:errors:{ty}"), "detail": "d"});
        assert_eq!(ask_refusal(404, &Value::Null, "").0, 3);
        assert_eq!(ask_refusal(404, &prob("unknown-target"), "x").0, 2);
        assert_eq!(ask_refusal(404, &prob("dispatch-unknown"), "x").0, 2);
        for st in [403, 409, 429, 503] {
            assert_eq!(ask_refusal(st, &prob("whatever"), "x").0, 3, "{st}");
        }
        assert_eq!(ask_refusal(500, &prob("dispatch-failed"), "x").0, 1);
    }

    #[test]
    fn release_follows_the_derived_state() {
        assert_eq!(release_of("queued"), Release::Released);
        assert_eq!(release_of("pending-operator"), Release::Waiting);
        for s in ["refused:denied", "expired", "cancelled", "ended"] {
            assert_eq!(release_of(s), Release::Gone(s.into()));
        }
    }

    #[test]
    fn bodies_carry_the_claimed_sender_only_when_there_is_one() {
        assert_eq!(
            ask_body("s-1", "q", Some("me")),
            json!({"kind": "ask", "to": "s-1", "text": "q", "session_id": "me"})
        );
        assert_eq!(
            ask_body("s-1", "q", None),
            json!({"kind": "ask", "to": "s-1", "text": "q"})
        );
        assert_eq!(begin_body(None), json!({}));
        let r = ForkResult::Failed {
            reason: "fork-timeout",
            fork_session: None,
        };
        assert_eq!(
            report_body(Some("me"), &r),
            json!({"session_id": "me", "outcome": "failed", "reason": "fork-timeout"})
        );
        let r = ForkResult::Answered {
            answer: "a".into(),
            fork_session: Some("f".into()),
        };
        assert_eq!(
            report_body(None, &r),
            json!({"outcome": "answered", "answer": "a", "fork_session_id": "f"})
        );
    }
}
