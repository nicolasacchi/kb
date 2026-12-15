//! `kb dispatch ls|show|wait|watch|new|send|resume|stop|reply` — the dispatch
//! ledger (kbt2 DISP12, sessctl unit U1.2; `new` is DISP22, unit U2.2; `send`,
//! `stop`, `reply` and `wait --until` are DISP23, unit U2.3; `resume` is
//! DISP32, unit U3.2).
//!
//! ZERO composition happens here. `GET /api/dispatch` and
//! `GET /api/dispatch/{id}` (kb-server's `routes::dispatch_api`) render every
//! act line once, naming WHO (actor label, harness, session id) did WHAT to
//! WHOM (the target) in WHICH state, and this module prints the daemon's
//! `text`. `--json` prints the response verbatim. `ls`/`show`/`wait`/`watch`
//! write nothing; `new` is the one write verb: it posts a typed `start` intent
//! (`POST /api/dispatch`) and prints the daemon's text. The daemon records the
//! act, enforces the caps, creates the terminal through its runner and pastes
//! the first prompt once the child is ready; this verb never attaches to,
//! types into or launches anything.
//!
//! Exit codes (`wait`, mirroring `kb slate wait`): 0 the act was replied to ·
//! 1 error · 2 unknown id · 4 still open when `--timeout` ran out · 5 gone
//! (refused, expired, cancelled or ended without a reply). `ls`/`show`/
//! `watch` use 0/1/2 only. `new`: 0 accepted (queued or pending-operator) ·
//! 1 error · 3 refused by the daemon (a cap, a pause, a blocked target:
//! HTTP 409, 429, 503).
//!
//! `resume <session> <text|->` posts `{kind: "resume", to, text}` and has the
//! exits of `send` (a session still running, never captured, without a known
//! directory, or too large is the daemon refusing: 3).
//!
//! `send`, `stop` and `reply` post a typed intent exactly like `new` (the
//! sender is the claimed `KB_SESSION_ID`) and print the daemon's `text`; their
//! exits: 0 accepted (delivered, queued, or recorded pending-operator) · 1
//! error · 2 unknown act id (`stop`/`reply`) · 3 refused (HTTP 409, 429, 503,
//! or an unknown or unreachable target).
//!
//! `claim <d-N> --session SID` and `report <d-N> --session SID --outcome
//! delivered|failed [--reason R]` (DISP35) are the omp extension's seam, not
//! a human's verbs: the target session's extension takes the act's text once
//! (printed alone, or `{id, text}` under `--json`) and then reports what
//! happened. Exits: 0 done · 1 error · 2 unknown act · 3 refused (HTTP 403,
//! 409, 429, 503: not the target, already claimed, bound to kb-term, paused,
//! ...). Only `claim` can be refused for not being loopback: the daemon
//! answers it (it returns the act's raw text) to a loopback caller only, even
//! with the daemon token. `report` (and `fork-report`) are answered to a
//! loopback caller OR the daemon token.
//!
//! `ask <session|d-N> <question|->` (DISP36, unit U3.5) is a side question by
//! linked fork and lives in `commands::dispatch_ask`: it records an `ask` act
//! (consent as `send`), and only once released runs the harness's own fork
//! on THIS machine, then reports the answer back as a linked row. The daemon
//! spawns nothing.
//!
//! `wait <id> --until delivered|seen|replied|terminal`: 0 reached · 1 error ·
//! 2 unknown id · 3 `refused:*` · 4 still open at `--timeout` · 5 expired,
//! cancelled or ended. Without `--until` the table above holds.

use crate::http;
use crate::sse::{open_events_stream, FrameReader};
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::time::Duration;

pub const EXIT_ERROR: i32 = 1;
pub const EXIT_UNKNOWN: i32 = 2;
pub const EXIT_REFUSED: i32 = 3;
pub const EXIT_TIMEOUT: i32 = 4;
pub const EXIT_GONE: i32 = 5;

/// The SSE subscription every follower uses: the one event type, no payload
/// filter (the `session` read filter follows the thread chain, which the
/// event filter does not, so followers re-read instead of trusting it).
pub(crate) const EVENTS_QUERY: &str = "types=dispatch.updated";

/// How often a waiter re-reads when no frame arrived (a slow safety net, far
/// slower than the SSE seed).
const FALLBACK_REREAD_SECS: u64 = 30;

/// Where a derived state sits for a waiter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StateClass {
    /// `pending-operator|queued|delivered|seen`: may still change.
    Open,
    /// `replied`: the positive terminal state.
    Replied,
    /// `refused:*|expired|cancelled|ended`: it will never be replied to.
    Gone,
}

pub(crate) fn classify_state(state: &str) -> StateClass {
    match state {
        "replied" => StateClass::Replied,
        "expired" | "cancelled" | "ended" => StateClass::Gone,
        s if s.starts_with("refused:") || s == "refused" => StateClass::Gone,
        _ => StateClass::Open,
    }
}

/// How a `wait` ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    Replied {
        state: String,
    },
    /// `--until` only: the state asked for (or a later one) was reached.
    Reached {
        state: String,
    },
    /// `--until` only: the act ended `refused:<reason>`.
    Refused {
        state: String,
        reason: Option<String>,
    },
    Gone {
        state: String,
        reason: Option<String>,
    },
    TimedOut {
        state: String,
    },
    Unknown,
    Error(String),
}

pub(crate) fn exit_code(o: &Outcome) -> i32 {
    match o {
        Outcome::Replied { .. } | Outcome::Reached { .. } => 0,
        Outcome::Refused { .. } => EXIT_REFUSED,
        Outcome::Gone { .. } => EXIT_GONE,
        Outcome::TimedOut { .. } => EXIT_TIMEOUT,
        Outcome::Unknown => EXIT_UNKNOWN,
        Outcome::Error(_) => EXIT_ERROR,
    }
}

/// The reason a gone act is gone: the `refused:<reason>` suffix, else the
/// last reason any row of its thread carries.
fn gone_reason(show: &Value, state: &str) -> Option<String> {
    if let Some(r) = state.strip_prefix("refused:") {
        return Some(r.to_string());
    }
    show.get("thread")
        .and_then(Value::as_array)
        .and_then(|rows| {
            rows.iter()
                .rev()
                .find_map(|r| r.get("reason").and_then(Value::as_str))
        })
        .map(str::to_string)
}

/// Judge one `GET /api/dispatch/{id}` body. `None` = still open.
pub(crate) fn judge(show: &Value) -> Option<Outcome> {
    let state = show.get("state").and_then(Value::as_str)?.to_string();
    match classify_state(&state) {
        StateClass::Open => None,
        StateClass::Replied => Some(Outcome::Replied { state }),
        StateClass::Gone => {
            let reason = gone_reason(show, &state);
            Some(Outcome::Gone { state, reason })
        }
    }
}

/// What `wait --until` waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until {
    Delivered,
    Seen,
    Replied,
    /// Any final state.
    Terminal,
}

impl Until {
    /// Parse the `--until` word.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "delivered" => Some(Until::Delivered),
            "seen" => Some(Until::Seen),
            "replied" => Some(Until::Replied),
            "terminal" => Some(Until::Terminal),
            _ => None,
        }
    }

    fn reached(self, state: &str) -> bool {
        match self {
            Until::Delivered => matches!(state, "delivered" | "seen" | "replied"),
            Until::Seen => matches!(state, "seen" | "replied"),
            Until::Replied => state == "replied",
            // Every other final state ends the wait with its own exit code
            // (3 refused, 5 expired, cancelled or ended): see `judge_until`.
            Until::Terminal => state == "replied",
        }
    }
}

/// Judge one `GET /api/dispatch/{id}` body against `--until`. `None` = keep
/// waiting. Reached wins; then `refused:*` (3); then expired, cancelled or
/// ended (5); a terminal wait that lands on `refused:*` reports the refusal.
pub(crate) fn judge_until(show: &Value, until: Until) -> Option<Outcome> {
    let state = show.get("state").and_then(Value::as_str)?.to_string();
    if until.reached(&state) && !state.starts_with("refused:") && state != "refused" {
        return Some(Outcome::Reached { state });
    }
    if classify_state(&state) == StateClass::Gone {
        let reason = gone_reason(show, &state);
        return Some(if state.starts_with("refused") {
            Outcome::Refused { state, reason }
        } else {
            Outcome::Gone { state, reason }
        });
    }
    None
}

/// `{id, state, reason, exit}` — the `--json` shape of `wait`.
pub(crate) fn wait_json(id: &str, o: &Outcome) -> Value {
    let (state, reason): (Option<String>, Option<String>) = match o {
        Outcome::Replied { state } | Outcome::Reached { state } => (Some(state.clone()), None),
        Outcome::Refused { state, reason } | Outcome::Gone { state, reason } => {
            (Some(state.clone()), reason.clone())
        }
        Outcome::TimedOut { state } => (Some(state.clone()), Some("timeout".into())),
        Outcome::Unknown => (None, Some("unknown".into())),
        Outcome::Error(m) => (None, Some(m.clone())),
    };
    json!({"id": id, "state": state, "reason": reason, "exit": exit_code(o)})
}

/// Whether an SSE frame concerns the act being waited on: its own row, a row
/// acting on it, or anything in its thread (same root).
pub(crate) fn frame_relevant(data: Option<&str>, id: &str, root: Option<&str>) -> bool {
    let envelope: Value = serde_json::from_str(data.unwrap_or("{}")).unwrap_or(Value::Null);
    let p = envelope.get("payload").unwrap_or(&envelope);
    let field = |k: &str| p.get(k).and_then(Value::as_str);
    field("id") == Some(id)
        || field("of") == Some(id)
        || root.is_some_and(|r| field("root") == Some(r))
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

pub(crate) struct Conn {
    pub(crate) base: String,
    pub(crate) bearer: Option<String>,
    pub(crate) json: bool,
}

impl Conn {
    pub(crate) async fn resolve(
        daemon: Option<&str>,
        bearer: Option<&str>,
        json: bool,
    ) -> Result<Self> {
        let base = http::detect_daemon(daemon, bearer).await.ok_or_else(|| {
            anyhow!(
                "daemon not reachable{} — start it with `kb daemon`",
                daemon.map(|d| format!(" at {d}")).unwrap_or_default()
            )
        })?;
        Ok(Self {
            base,
            bearer: bearer.map(str::to_string),
            json,
        })
    }

    /// `GET`, returning `(status, parsed body, raw text)`.
    pub(crate) async fn get(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<(u16, Value, String)> {
        let client = http::client_with_timeout_and_bearer(15, self.bearer.as_deref())?;
        let resp = client
            .get(format!("{}{path}", self.base))
            .query(query)
            .send()
            .await
            .map_err(|e| anyhow!("GET {path} failed: {e}"))?;
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        let body = serde_json::from_str(&text).unwrap_or(Value::Null);
        Ok((status, body, text))
    }
}

/// What a non-2xx answer means: `(exit code, message)`.
fn refusal(status: u16, body: &Value, raw: &str, what: &str) -> (i32, String) {
    if status == 404 && raw.trim().is_empty() {
        return (
            EXIT_ERROR,
            "the dispatch tier is not enabled on this daemon (`[dispatch] enabled = false`)".into(),
        );
    }
    let detail = body
        .get("detail")
        .and_then(Value::as_str)
        .unwrap_or_else(|| raw.trim());
    let code =
        if status == 404 && body.get("code").and_then(Value::as_str) == Some("dispatch-unknown") {
            EXIT_UNKNOWN
        } else {
            EXIT_ERROR
        };
    let msg = if detail.is_empty() {
        format!("{what}: HTTP {status}")
    } else {
        detail.to_string()
    };
    (code, msg)
}

pub(crate) fn die(c: &Conn, code: i32, msg: &str) -> ! {
    if c.json {
        println!("{}", json!({"error": msg, "exit": code}));
    } else {
        eprintln!("{msg}");
    }
    std::process::exit(code);
}

pub(crate) fn print_json(v: &Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

// ---------------------------------------------------------------------------
// new
// ---------------------------------------------------------------------------

/// The arguments of `kb dispatch new`.
#[derive(Debug, Clone)]
pub struct NewArgs {
    pub cwd: String,
    pub harness: String,
    pub parent_session: Option<String>,
    /// The prompt text, or `-` to read it from stdin.
    pub prompt: String,
}

/// The `KB_SESSION_ID` of the calling agent session, when it is set.
pub(crate) fn sender_session() -> Option<String> {
    std::env::var("KB_SESSION_ID")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// An absolute `cwd`: a relative one is resolved against the current dir.
pub(crate) fn absolute_cwd(cwd: &str) -> String {
    let p = std::path::Path::new(cwd);
    if p.is_absolute() {
        return cwd.to_string();
    }
    match std::env::current_dir() {
        Ok(d) => d.join(p).to_string_lossy().into_owned(),
        Err(_) => cwd.to_string(),
    }
}

/// A prompt as the daemon accepts it: CRLF and lone CR become LF (the
/// daemon refuses control bytes other than tab and newline).
pub(crate) fn normalise_prompt(p: &str) -> String {
    p.replace("\r\n", "\n").replace('\r', "\n")
}

/// Is the daemon base URL on this host (so a relative `--cwd` resolves
/// against the right directory)?
pub(crate) fn base_is_local(base: &str) -> bool {
    let host = base
        .split("://")
        .last()
        .unwrap_or(base)
        .split('/')
        .next()
        .unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let host = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host.split(':').next().unwrap_or("")
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

/// The `POST /api/dispatch` body for a start. The sender is the claimed
/// `KB_SESSION_ID` (absent outside an agent session).
pub(crate) fn new_body(a: &NewArgs, prompt: &str, session_id: Option<&str>) -> Value {
    let mut b = json!({
        "kind": "start",
        "harness": a.harness,
        "cwd": absolute_cwd(&a.cwd),
        "prompt": prompt,
    });
    if let Some(s) = session_id {
        b["session_id"] = json!(s);
    }
    if let Some(p) = &a.parent_session {
        b["parent_session"] = json!(p);
    }
    b
}

/// What a non-2xx answer to `new` means: `(exit code, message)`. 409, 429
/// and 503 are the daemon REFUSING (exit 3); everything else is an error.
pub(crate) fn new_refusal(status: u16, body: &Value, raw: &str) -> (i32, String) {
    if status == 404 && raw.trim().is_empty() {
        return (
            EXIT_ERROR,
            "the dispatch tier is not enabled on this daemon (`[dispatch] enabled = false`)".into(),
        );
    }
    let detail = body
        .get("detail")
        .and_then(Value::as_str)
        .unwrap_or_else(|| raw.trim());
    let msg = if detail.is_empty() {
        format!("dispatch new: HTTP {status}")
    } else {
        detail.to_string()
    };
    let code = if matches!(status, 409 | 429 | 503) {
        EXIT_REFUSED
    } else {
        EXIT_ERROR
    };
    (code, msg)
}

/// `kb dispatch new --cwd <dir> --harness claude|omp [--parent-session <sid>]
/// <prompt|->`.
pub async fn new(
    a: NewArgs,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let c = Conn::resolve(daemon, bearer, json_out).await?;
    let prompt = if a.prompt == "-" {
        std::io::read_to_string(std::io::stdin())
            .map_err(|e| anyhow!("could not read the prompt from stdin: {e}"))?
    } else {
        a.prompt.clone()
    };
    if !base_is_local(&c.base) && !std::path::Path::new(&a.cwd).is_absolute() {
        die(
            &c,
            EXIT_ERROR,
            "--cwd must be an absolute path on the daemon's host when --daemon is not local",
        );
    }
    let prompt = normalise_prompt(&prompt);
    let body = new_body(&a, &prompt, sender_session().as_deref());
    let client = http::client_with_timeout_and_bearer(30, c.bearer.as_deref())?;
    let resp = client
        .post(format!("{}/api/dispatch", c.base))
        .json(&body)
        .send()
        .await
        .map_err(|e| anyhow!("POST /api/dispatch failed: {e}"))?;
    let status = resp.status().as_u16();
    let raw = resp.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        let (code, msg) = new_refusal(status, &parsed, &raw);
        die(&c, code, &msg);
    }
    if json_out {
        return print_json(&parsed);
    }
    match parsed.get("text").and_then(Value::as_str) {
        Some(t) => println!("{t}"),
        None => println!("{raw}"),
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// send / stop / reply
// ---------------------------------------------------------------------------

/// The `POST /api/dispatch` body for a send.
pub(crate) fn send_body(to: &str, text: &str, session_id: Option<&str>) -> Value {
    let mut b = json!({"kind": "send", "to": to, "text": text});
    if let Some(s) = session_id {
        b["session_id"] = json!(s);
    }
    b
}

/// The `POST /api/dispatch` body for a resume (DISP32).
pub(crate) fn resume_body(to: &str, text: &str, session_id: Option<&str>) -> Value {
    let mut b = json!({"kind": "resume", "to": to, "text": text});
    if let Some(s) = session_id {
        b["session_id"] = json!(s);
    }
    b
}

/// The `POST /api/dispatch` body for an interrupt (DISP33).
pub(crate) fn interrupt_body(to: &str, text: &str, session_id: Option<&str>) -> Value {
    let mut b = json!({"kind": "interrupt", "to": to, "text": text});
    if let Some(s) = session_id {
        b["session_id"] = json!(s);
    }
    b
}

/// The `POST /api/dispatch` body for a stop.
pub(crate) fn stop_body(of: &str, session_id: Option<&str>) -> Value {
    let mut b = json!({"kind": "stop", "of": of});
    if let Some(s) = session_id {
        b["session_id"] = json!(s);
    }
    b
}

/// The `POST /api/dispatch` body for a reply.
pub(crate) fn reply_body(of: &str, text: &str, session_id: Option<&str>) -> Value {
    let mut b = json!({"kind": "reply", "of": of, "text": text});
    if let Some(s) = session_id {
        b["session_id"] = json!(s);
    }
    b
}

/// What a non-2xx answer to `send`/`stop`/`reply` means: `(exit code,
/// message)`. Like `new`, 409/429/503 are the daemon REFUSING (3); so is an
/// unknown or unreachable TARGET (404 `unknown-target`). An unknown act id
/// (404 `dispatch-unknown`) is exit 2.
pub(crate) fn act_refusal(status: u16, body: &Value, raw: &str) -> (i32, String) {
    let ty = body.get("type").and_then(Value::as_str).unwrap_or("");
    if status == 404 && !raw.trim().is_empty() {
        let detail = body
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or_else(|| raw.trim());
        if ty.ends_with(":unknown-target") {
            return (EXIT_REFUSED, detail.to_string());
        }
        if ty.ends_with(":dispatch-unknown") {
            return (EXIT_UNKNOWN, detail.to_string());
        }
    }
    new_refusal(status, body, raw)
}

/// Read a text argument: `-` is stdin; CRLF and lone CR become LF.
pub(crate) fn text_arg(arg: &str) -> Result<String> {
    let raw = if arg == "-" {
        std::io::read_to_string(std::io::stdin())
            .map_err(|e| anyhow!("could not read the text from stdin: {e}"))?
    } else {
        arg.to_string()
    };
    Ok(normalise_prompt(&raw))
}

/// POST one typed act and print the daemon's `text` (or `--json` verbatim).
async fn post_act(
    body: Value,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let c = Conn::resolve(daemon, bearer, json_out).await?;
    let client = http::client_with_timeout_and_bearer(30, c.bearer.as_deref())?;
    let resp = client
        .post(format!("{}/api/dispatch", c.base))
        .json(&body)
        .send()
        .await
        .map_err(|e| anyhow!("POST /api/dispatch failed: {e}"))?;
    let status = resp.status().as_u16();
    let raw = resp.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        let (code, msg) = act_refusal(status, &parsed, &raw);
        die(&c, code, &msg);
    }
    if json_out {
        return print_json(&parsed);
    }
    match parsed.get("text").and_then(Value::as_str) {
        Some(t) => println!("{t}"),
        None => println!("{raw}"),
    }
    Ok(())
}

/// `kb dispatch send <session|d-N> <text|->`.
pub async fn send(
    to: &str,
    text: &str,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let text = text_arg(text)?;
    post_act(
        send_body(to, &text, sender_session().as_deref()),
        json_out,
        daemon,
        bearer,
    )
    .await
}

/// `kb dispatch resume <session> <text|->` (DISP32).
pub async fn resume(
    session: &str,
    text: &str,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let text = text_arg(text)?;
    post_act(
        resume_body(session, &text, sender_session().as_deref()),
        json_out,
        daemon,
        bearer,
    )
    .await
}

/// `kb dispatch interrupt <session|d-N> <text|->` (DISP33): asks the daemon
/// to stop the target's current turn and then deliver `text`. The act ALWAYS
/// waits for the operator's tap (there is no verb that approves it).
pub async fn interrupt(
    to: &str,
    text: &str,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let text = text_arg(text)?;
    post_act(
        interrupt_body(to, &text, sender_session().as_deref()),
        json_out,
        daemon,
        bearer,
    )
    .await
}

/// The `POST /api/dispatch/{id}/permit` body (DISP42).
pub(crate) fn permit_body(allow: bool, session_id: Option<&str>) -> Value {
    let mut b = json!({"decision": if allow { "allow" } else { "deny" }});
    if let Some(s) = session_id {
        b["session_id"] = json!(s);
    }
    b
}

/// `kb dispatch permit <d-N> --allow|--deny` (DISP42): an agent PROPOSES a
/// decision on a permission request. The daemon records it as a card that
/// names the agent and waits for the operator; there is no verb that decides.
pub async fn permit(
    id: &str,
    allow: bool,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let c = Conn::resolve(daemon, bearer, json_out).await?;
    let client = http::client_with_timeout_and_bearer(30, c.bearer.as_deref())?;
    let resp = client
        .post(format!("{}/api/dispatch/{id}/permit", c.base))
        .json(&permit_body(allow, sender_session().as_deref()))
        .send()
        .await
        .map_err(|e| anyhow!("POST /api/dispatch/{id}/permit failed: {e}"))?;
    let status = resp.status().as_u16();
    let raw = resp.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        let (code, msg) = permit_refusal(status, &parsed, &raw);
        die(&c, code, &msg);
    }
    if json_out {
        return print_json(&parsed);
    }
    match parsed.get("text").and_then(Value::as_str) {
        Some(t) => println!("{t}"),
        None => println!("{raw}"),
    }
    Ok(())
}

/// What a non-2xx answer to `permit` means: like the other acts, plus the
/// daemon refusing an anonymous proposal (`session-required`, no
/// `KB_SESSION_ID`), which is a refusal (exit 3), not a usage error.
pub(crate) fn permit_refusal(status: u16, body: &Value, raw: &str) -> (i32, String) {
    let ty = body.get("type").and_then(Value::as_str).unwrap_or("");
    if status == 400 && ty.ends_with(":session-required") {
        let detail = body
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or_else(|| raw.trim());
        return (EXIT_REFUSED, detail.to_string());
    }
    act_refusal(status, body, raw)
}

/// `kb dispatch stop <d-N>`.
pub async fn stop(
    of: &str,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    post_act(
        stop_body(of, sender_session().as_deref()),
        json_out,
        daemon,
        bearer,
    )
    .await
}

/// `kb dispatch reply <d-N> <text|->`.
pub async fn reply(
    of: &str,
    text: &str,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let text = text_arg(text)?;
    post_act(
        reply_body(of, &text, sender_session().as_deref()),
        json_out,
        daemon,
        bearer,
    )
    .await
}

// ---------------------------------------------------------------------------
// answer (a Claude AskUserQuestion, DISP41)
// ---------------------------------------------------------------------------

/// The `POST /api/dispatch` body for an answer: one exact option label per
/// recorded question, in order.
pub(crate) fn answer_body(of: &str, options: &[String], session_id: Option<&str>) -> Value {
    let mut b = json!({"kind": "answer", "of": of, "options": options});
    if let Some(s) = session_id {
        b["session_id"] = json!(s);
    }
    b
}

/// What a non-2xx answer to `answer` means. Like the other acts, with the
/// ask hook being off (a bodiless 404) and an option the question did not
/// offer both read as the daemon REFUSING (exit 3); an unknown question is 2.
pub(crate) fn answer_refusal(status: u16, body: &Value, raw: &str) -> (i32, String) {
    if status == 404 && raw.trim().is_empty() {
        return (
            EXIT_REFUSED,
            "answering questions is off on this daemon (`[dispatch] ask_hook = false`)".into(),
        );
    }
    let ty = body.get("type").and_then(Value::as_str).unwrap_or("");
    if status == 400
        && (ty.ends_with(":option-not-offered") || ty.ends_with(":question-unsupported"))
    {
        let detail = body
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or_else(|| raw.trim());
        return (EXIT_REFUSED, detail.to_string());
    }
    act_refusal(status, body, raw)
}

/// `kb dispatch answer <d-N> --option <label> [--option <label> ...]`.
///
/// Answers a question a Claude session asked (`AskUserQuestion`) and the
/// ask hook recorded. One `--option` per question, each EXACTLY one of the
/// offered labels; free text is not supported. An agent's answer always
/// waits for the operator's tap. Exit 0 accepted (queued, or pending the
/// operator) · 1 error · 2 unknown question · 3 refused (stale question, a
/// label that was not offered, a pause, off).
pub async fn answer(
    of: &str,
    options: &[String],
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let body = answer_body(of, options, sender_session().as_deref());
    let c = Conn::resolve(daemon, bearer, json_out).await?;
    let client = http::client_with_timeout_and_bearer(30, c.bearer.as_deref())?;
    let resp = client
        .post(format!("{}/api/dispatch", c.base))
        .json(&body)
        .send()
        .await
        .map_err(|e| anyhow!("POST /api/dispatch failed: {e}"))?;
    let status = resp.status().as_u16();
    let raw = resp.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        let (code, msg) = answer_refusal(status, &parsed, &raw);
        die(&c, code, &msg);
    }
    if json_out {
        return print_json(&parsed);
    }
    match parsed.get("text").and_then(Value::as_str) {
        Some(t) => println!("{t}"),
        None => println!("{raw}"),
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// claim / report (the omp extension seam, DISP35)
// ---------------------------------------------------------------------------

/// The `POST /api/dispatch/{id}/claim` body.
pub(crate) fn claim_body(session: &str) -> Value {
    json!({"session_id": session})
}

/// The `POST /api/dispatch/{id}/report` body.
pub(crate) fn report_body(session: &str, outcome: &str, reason: Option<&str>) -> Value {
    let mut b = json!({"session_id": session, "outcome": outcome});
    if let Some(r) = reason {
        b["reason"] = json!(r);
    }
    b
}

/// What a non-2xx answer to `claim`/`report` means: `(exit code, message)`.
/// The daemon REFUSING is exit 3: 409 (already claimed, not queued, bound to
/// kb-term, expired, hands-off, not claimed, already reported), 403 (not the
/// target, not the claimer, not loopback), 429, 503. An unknown act id is 2.
pub(crate) fn claim_refusal(status: u16, body: &Value, raw: &str) -> (i32, String) {
    if status == 403 && !raw.trim().is_empty() {
        let detail = body
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or_else(|| raw.trim());
        return (EXIT_REFUSED, detail.to_string());
    }
    act_refusal(status, body, raw)
}

/// POST one claim or report and print the answer: `--json` verbatim, else
/// `text_field` (the claim's text) or the derived state (a report's).
async fn post_seam(
    path: String,
    body: Value,
    json_out: bool,
    plain_field: &str,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let c = Conn::resolve(daemon, bearer, json_out).await?;
    let client = http::client_with_timeout_and_bearer(30, c.bearer.as_deref())?;
    let resp = client
        .post(format!("{}{path}", c.base))
        .json(&body)
        .send()
        .await
        .map_err(|e| anyhow!("POST {path} failed: {e}"))?;
    let status = resp.status().as_u16();
    let raw = resp.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        let (code, msg) = claim_refusal(status, &parsed, &raw);
        die(&c, code, &msg);
    }
    if json_out {
        return print_json(&parsed);
    }
    match parsed.get(plain_field).and_then(Value::as_str) {
        Some(t) => println!("{t}"),
        None => println!("{raw}"),
    }
    Ok(())
}

/// `kb dispatch claim <d-N> --session SID`: the target session's own
/// extension takes the act's text, once. Prints only the text (`--json`: the
/// answer). Loopback-only on the daemon, even with the token: the answer is
/// the raw text of the act.
pub async fn claim(
    id: &str,
    session: &str,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    post_seam(
        format!("/api/dispatch/{}/claim", http::encode_path_segment(id)),
        claim_body(session),
        json_out,
        "text",
        daemon,
        bearer,
    )
    .await
}

/// `kb dispatch report <d-N> --session SID --outcome delivered|failed
/// [--reason R]`: the claiming session says what happened to the text.
pub async fn report(
    id: &str,
    session: &str,
    outcome: &str,
    reason: Option<&str>,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    post_seam(
        format!("/api/dispatch/{}/report", http::encode_path_segment(id)),
        report_body(session, outcome, reason),
        json_out,
        "state",
        daemon,
        bearer,
    )
    .await
}

// ---------------------------------------------------------------------------
// ls / show
// ---------------------------------------------------------------------------

/// The `ls` filters, as they ride the query string.
#[derive(Debug, Default, Clone)]
pub struct LsArgs {
    pub session: Option<String>,
    pub state: Option<String>,
    pub root: Option<String>,
    pub kind: Option<String>,
    pub limit: Option<usize>,
    pub cursor: Option<u64>,
}

pub(crate) fn ls_query(a: &LsArgs) -> Vec<(&'static str, String)> {
    let mut q = Vec::new();
    if let Some(v) = &a.session {
        q.push(("session", v.clone()));
    }
    if let Some(v) = &a.state {
        q.push(("state", v.clone()));
    }
    if let Some(v) = &a.root {
        q.push(("root", v.clone()));
    }
    if let Some(v) = &a.kind {
        q.push(("kind", v.clone()));
    }
    if let Some(v) = a.limit {
        q.push(("limit", v.to_string()));
    }
    if let Some(v) = a.cursor {
        q.push(("cursor", v.to_string()));
    }
    q
}

/// `kb dispatch ls`.
pub async fn ls(
    a: LsArgs,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let c = Conn::resolve(daemon, bearer, json_out).await?;
    let (status, body, raw) = c.get("/api/dispatch", &ls_query(&a)).await?;
    if !(200..300).contains(&status) {
        let (code, msg) = refusal(status, &body, &raw, "dispatch ls");
        die(&c, code, &msg);
    }
    if json_out {
        return print_json(&body);
    }
    let items = body
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = std::io::stdout().lock();
    for it in &items {
        if let Some(t) = it.get("text").and_then(Value::as_str) {
            if writeln!(out, "{t}").is_err() {
                return Ok(());
            }
        }
    }
    if let Some(next) = body.get("next_cursor").and_then(Value::as_u64) {
        eprintln!("more: kb dispatch ls --cursor {next}");
    }
    Ok(())
}

/// `kb dispatch rules`: LIST the operator's standing permission rules (DISP43).
/// Read-only by construction: there is no verb that creates or revokes one;
/// that is the operator's own gesture in the Dispatch board.
pub async fn rules(json_out: bool, daemon: Option<&str>, bearer: Option<&str>) -> Result<()> {
    let c = Conn::resolve(daemon, bearer, json_out).await?;
    let (status, body, raw) = c.get("/api/dispatch/rules", &[]).await?;
    if !(200..300).contains(&status) {
        let (code, msg) = refusal(status, &body, &raw, "dispatch rules");
        die(&c, code, &msg);
    }
    if json_out {
        return print_json(&body);
    }
    let list = body
        .get("rules")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if list.is_empty() {
        println!("no standing permission rules");
        return Ok(());
    }
    for r in &list {
        println!("{}", rule_line(r));
    }
    Ok(())
}

/// One line of the rule list (pure; unit-tested).
fn rule_line(r: &Value) -> String {
    let s = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("?");
    let scope = r.get("scope");
    let sc = |k: &str| {
        scope
            .and_then(|v| v.get(k))
            .and_then(Value::as_str)
            .unwrap_or("?")
    };
    let n = |k: &str| r.get(k).and_then(Value::as_i64).unwrap_or(0);
    let mut line = format!(
        "{} {} {} {} {} {:?} for {}:{}",
        s("id"),
        s("state"),
        s("effect"),
        s("tool"),
        s("match"),
        s("pattern"),
        sc("kind"),
        sc("value"),
    );
    if s("state") == "active" {
        let left = n("remaining_secs");
        line.push_str(&format!(" ({}m left)", (left + 59) / 60));
    }
    line.push_str(&format!(" used {}", n("use_count")));
    let note = s("note");
    if !note.is_empty() && note != "?" {
        line.push_str(&format!(" - {note}"));
    }
    line
}

/// `kb dispatch show <id>`.
pub async fn show(
    id: &str,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let c = Conn::resolve(daemon, bearer, json_out).await?;
    let (status, body, raw) = c
        .get(
            &format!("/api/dispatch/{}", http::encode_path_segment(id)),
            &[],
        )
        .await?;
    if !(200..300).contains(&status) {
        let (code, msg) = refusal(status, &body, &raw, "dispatch show");
        die(&c, code, &msg);
    }
    if json_out {
        return print_json(&body);
    }
    if let Some(t) = body.get("text").and_then(Value::as_str) {
        println!("{t}");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// wait
// ---------------------------------------------------------------------------

/// One seed/re-read for `wait`: `Ok(Some(outcome))` when decided,
/// `Ok(None)` while open (with the body, for the root and the final text).
async fn reread(
    c: &Conn,
    id: &str,
    until: Option<Until>,
) -> Result<(Option<Outcome>, Value, Option<String>)> {
    let (status, body, raw) = c
        .get(
            &format!("/api/dispatch/{}", http::encode_path_segment(id)),
            &[],
        )
        .await?;
    if !(200..300).contains(&status) {
        let (code, msg) = refusal(status, &body, &raw, "dispatch wait");
        let o = if code == EXIT_UNKNOWN {
            Outcome::Unknown
        } else {
            Outcome::Error(msg)
        };
        return Ok((Some(o), Value::Null, None));
    }
    let root = body.get("root").and_then(Value::as_str).map(str::to_string);
    let decided = match until {
        Some(u) => judge_until(&body, u),
        None => judge(&body),
    };
    Ok((decided, body, root))
}

fn state_of(v: &Value) -> String {
    v.get("state")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string()
}

/// DISPBIND: the extra line for a start that ended `refused:not-ready` (the
/// terminal never bound a session in time; nothing was blocked and nothing
/// was typed). The read routes do not expose the terminal id, so the line
/// says where to look instead of naming it.
pub(crate) fn not_ready_line(o: &Outcome, _last: &Value) -> Option<String> {
    let (Outcome::Refused { state, reason } | Outcome::Gone { state, reason }) = o else {
        return None;
    };
    if state != "refused:not-ready" && reason.as_deref() != Some("not-ready") {
        return None;
    }
    Some(
        "the terminal was left open in kb-term (see the terminals page); nothing was typed. The \
         harness may be waiting at its folder-trust prompt for a directory it has not trusted: \
         open the terminal, answer it, then start again"
            .to_string(),
    )
}

fn finish(c: &Conn, id: &str, o: &Outcome, last: &Value) -> ! {
    if c.json {
        println!("{}", wait_json(id, o));
    } else {
        if let Some(t) = last.get("text").and_then(Value::as_str) {
            println!("{t}");
        }
        match o {
            Outcome::Replied { .. } | Outcome::Reached { .. } => {}
            Outcome::Refused { state, reason } | Outcome::Gone { state, reason } => eprintln!(
                "{id} is gone ({state}{})",
                reason
                    .as_deref()
                    .filter(|r| !state.ends_with(*r))
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default()
            ),
            Outcome::TimedOut { state } => eprintln!("{id} still open ({state}) at the timeout"),
            Outcome::Unknown => eprintln!("{id}: no such dispatch act"),
            Outcome::Error(m) => eprintln!("{m}"),
        }
        if let Some(line) = not_ready_line(o, last) {
            eprintln!("{line}");
        }
    }
    std::process::exit(exit_code(o));
}

/// `kb dispatch wait <id> [--until delivered|seen|replied|terminal]
/// [--timeout S]` (default 3600, 0 = forever).
pub async fn wait(
    id: &str,
    timeout_secs: u64,
    until: Option<Until>,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let c = Conn::resolve(daemon, bearer, json_out).await?;
    let deadline =
        (timeout_secs > 0).then(|| tokio::time::Instant::now() + Duration::from_secs(timeout_secs));
    let mut backoff = 1u64;
    let mut last = Value::Null;
    loop {
        // Subscribe FIRST, then seed: a row landing between the two is then
        // seen as a frame, not lost.
        let stream = open_events_stream(&c.base, c.bearer.as_deref(), None, EVENTS_QUERY).await;
        let mut reader = match stream {
            Ok(r) => Some(FrameReader::from_response(r)),
            Err(e) => {
                eprintln!("[kb dispatch wait] {e}; retrying in {backoff}s");
                None
            }
        };
        let (decided, body, root) = match reread(&c, id, until).await {
            Ok(t) => t,
            Err(e) => finish(&c, id, &Outcome::Error(e.to_string()), &last),
        };
        if !body.is_null() {
            last = body;
        }
        if let Some(o) = decided {
            finish(&c, id, &o, &last);
        }
        let Some(r) = reader.as_mut() else {
            if sleep_or_deadline(deadline, backoff).await {
                finish(
                    &c,
                    id,
                    &Outcome::TimedOut {
                        state: state_of(&last),
                    },
                    &last,
                );
            }
            backoff = (backoff * 2).min(30);
            continue;
        };
        backoff = 1;
        // Follow frames; re-read on a relevant one or after the safety-net
        // interval. A closed stream falls out to reconnect + reseed.
        loop {
            let next = tokio::select! {
                biased;
                _ = sleep_until_opt(deadline) => {
                    finish(&c, id, &Outcome::TimedOut { state: state_of(&last) }, &last);
                }
                f = tokio::time::timeout(Duration::from_secs(FALLBACK_REREAD_SECS), r.next_frame()) => f,
            };
            let reread_now = match next {
                Err(_elapsed) => true,
                Ok(Ok(Some(frame))) => {
                    (frame.event.as_deref() == Some("dispatch.updated")
                        && frame_relevant(frame.data.as_deref(), id, root.as_deref()))
                        || matches!(frame.event.as_deref(), Some("lag") | Some("gap"))
                }
                Ok(Ok(None)) | Ok(Err(_)) => break,
            };
            if !reread_now {
                continue;
            }
            let (decided, body, _) = match reread(&c, id, until).await {
                Ok(t) => t,
                Err(e) => finish(&c, id, &Outcome::Error(e.to_string()), &last),
            };
            if !body.is_null() {
                last = body;
            }
            if let Some(o) = decided {
                finish(&c, id, &o, &last);
            }
        }
        if sleep_or_deadline(deadline, backoff).await {
            finish(
                &c,
                id,
                &Outcome::TimedOut {
                    state: state_of(&last),
                },
                &last,
            );
        }
        backoff = (backoff * 2).min(30);
    }
}

async fn sleep_until_opt(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(d).await,
        None => std::future::pending::<()>().await,
    }
}

/// Sleep `secs`, or until the deadline; true when the deadline passed.
async fn sleep_or_deadline(deadline: Option<tokio::time::Instant>, secs: u64) -> bool {
    let nap = tokio::time::sleep(Duration::from_secs(secs));
    tokio::select! {
        _ = nap => deadline.is_some_and(|d| tokio::time::Instant::now() >= d),
        _ = sleep_until_opt(deadline) => true,
    }
}

// ---------------------------------------------------------------------------
// watch
// ---------------------------------------------------------------------------

/// The seen set of `watch`: act id -> last printed state. Seeded from the
/// first read WITHOUT printing; afterwards only a NEW act or a CHANGED state
/// is reported, so the connect-time event replay (which re-reads the same
/// ledger) prints nothing.
#[derive(Debug, Default)]
pub(crate) struct Seen {
    states: HashMap<String, String>,
}

impl Seen {
    pub(crate) fn seed(&mut self, items: &[Value]) {
        for it in items {
            if let (Some(id), Some(st)) = (field(it, "id"), field(it, "state")) {
                self.states.insert(id.to_string(), st.to_string());
            }
        }
    }

    /// Items that are new or whose state changed, oldest first (the list is
    /// newest first). Updates the set.
    pub(crate) fn diff<'a>(&mut self, items: &'a [Value]) -> Vec<&'a Value> {
        let mut out = Vec::new();
        for it in items.iter().rev() {
            let (Some(id), Some(st)) = (field(it, "id"), field(it, "state")) else {
                continue;
            };
            if self.states.get(id).map(String::as_str) != Some(st) {
                self.states.insert(id.to_string(), st.to_string());
                out.push(it);
            }
        }
        out
    }
}

fn field<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

async fn read_items(c: &Conn, session: Option<&str>) -> Result<Vec<Value>> {
    let mut q = vec![("limit", "200".to_string())];
    if let Some(s) = session {
        q.push(("session", s.to_string()));
    }
    let (status, body, raw) = c.get("/api/dispatch", &q).await?;
    if !(200..300).contains(&status) {
        let (code, msg) = refusal(status, &body, &raw, "dispatch watch");
        die(c, code, &msg);
    }
    Ok(body
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

/// Print what `Seen::diff` found; false when stdout is closed.
fn emit(c: &Conn, fresh: &[&Value]) -> bool {
    let mut out = std::io::stdout().lock();
    for it in fresh {
        let line = if c.json {
            serde_json::to_string(it).unwrap_or_default()
        } else {
            field(it, "text").unwrap_or_default().to_string()
        };
        if writeln!(out, "{line}").is_err() {
            return false;
        }
    }
    out.flush().is_ok()
}

/// `kb dispatch watch [--session S] [--timeout S]`.
pub async fn watch(
    session: Option<&str>,
    timeout_secs: Option<u64>,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let c = Conn::resolve(daemon, bearer, json_out).await?;
    let deadline = timeout_secs.map(|s| tokio::time::Instant::now() + Duration::from_secs(s));
    let mut seen = Seen::default();
    seen.seed(&read_items(&c, session).await?);
    eprintln!(
        "[kb dispatch watch] following{}",
        session.map(|s| format!(" session {s}")).unwrap_or_default()
    );
    let mut backoff = 1u64;
    loop {
        let stream = open_events_stream(&c.base, c.bearer.as_deref(), None, EVENTS_QUERY).await;
        let resp = match stream {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[kb dispatch watch] {e}; retrying in {backoff}s");
                if sleep_or_deadline(deadline, backoff).await {
                    return Ok(());
                }
                backoff = (backoff * 2).min(30);
                continue;
            }
        };
        backoff = 1;
        let mut reader = FrameReader::from_response(resp);
        // Whatever landed while we were away.
        if !emit(&c, &seen.diff(&read_items(&c, session).await?)) {
            return Ok(());
        }
        loop {
            let frame = tokio::select! {
                biased;
                _ = sleep_until_opt(deadline) => return Ok(()),
                f = reader.next_frame() => f,
            };
            let Ok(Some(frame)) = frame else { break };
            if frame.event.as_deref() != Some("dispatch.updated") {
                continue;
            }
            // Coalesce a burst (the connect replay) into one re-read.
            while let Ok(Ok(Some(_))) =
                tokio::time::timeout(Duration::from_millis(50), reader.next_frame()).await
            {
            }
            if !emit(&c, &seen.diff(&read_items(&c, session).await?)) {
                return Ok(());
            }
        }
        eprintln!("[kb dispatch watch] stream closed; reconnecting in {backoff}s");
        if sleep_or_deadline(deadline, backoff).await {
            return Ok(());
        }
        backoff = (backoff * 2).min(30);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, state: &str) -> Value {
        json!({"id": id, "state": state, "text": format!("{id} {state}")})
    }

    /// DISP31: agents can never approve. The consent routes sit behind the
    /// terminal-tier gate (which refuses token callers); on top of that no
    /// CLI verb names an approve, a deny or an edit of a pending act.
    #[test]
    fn the_dispatch_verb_enum_has_no_approve_deny_or_edit() {
        let main = include_str!("../main.rs");
        let from = main
            .find("enum DispatchAction {")
            .expect("the DispatchAction enum");
        let rest = &main[from..];
        let body = &rest[..rest.find("\n}\n").expect("end of enum")];
        let variants: Vec<&str> = body
            .lines()
            .filter(|l| l.starts_with("    ") && !l.starts_with("     "))
            .filter_map(|l| l.trim().split(|c: char| !c.is_alphanumeric()).next())
            .filter(|w| w.chars().next().is_some_and(|c| c.is_ascii_uppercase()))
            .collect();
        assert!(
            variants.contains(&"Ls") && variants.contains(&"Send"),
            "{variants:?}"
        );
        for banned in ["Approve", "Deny", "Edit", "Release"] {
            assert!(!variants.contains(&banned), "{banned} must not be a verb");
        }
    }

    /// DISP43: standing rules are the operator's gesture. The CLI lists them
    /// and nothing else: no verb (and no function in this module) creates or
    /// revokes one.
    #[test]
    fn rules_are_listed_by_the_cli_and_never_written() {
        let main = include_str!("../main.rs");
        let from = main
            .find("enum DispatchAction {")
            .expect("the DispatchAction enum");
        let rest = &main[from..];
        let body = &rest[..rest.find("\n}\n").expect("end of enum")];
        assert!(body.contains("\n    Rules,"), "the list verb exists");
        for banned in [
            "CreateRule",
            "RevokeRule",
            "AddRule",
            "Revoke",
            "Rule {",
            "Rule,",
        ] {
            assert!(!body.contains(banned), "{banned} must not be a verb");
        }
        let src = include_str!("dispatch.rs");
        let prod = &src[..src.find("#[cfg(test)]").expect("test module")];
        assert!(!prod.contains("/revoke"), "no revoke call");
        assert!(
            !prod.contains(".post(\"/api/dispatch/rules"),
            "no create call"
        );
    }

    #[test]
    fn a_rule_is_one_line_with_its_time_left_and_use() {
        let r = json!({
            "id": "d-7", "state": "active", "effect": "allow", "tool": "Bash",
            "match": "prefix", "pattern": "npm test",
            "scope": {"kind": "session", "value": "s-1"},
            "remaining_secs": 3_000, "use_count": 2, "note": "tests"
        });
        assert_eq!(
            rule_line(&r),
            "d-7 active allow Bash prefix \"npm test\" for session:s-1 (50m left) used 2 - tests"
        );
        let done = json!({"id": "d-8", "state": "revoked", "effect": "deny", "tool": "Write",
            "match": "exact", "pattern": "/a", "scope": {"kind": "harness", "value": "claude"},
            "remaining_secs": 0, "use_count": 0, "note": ""});
        assert_eq!(
            rule_line(&done),
            "d-8 revoked deny Write exact \"/a\" for harness:claude used 0"
        );
    }

    #[test]
    fn state_classes() {
        for s in ["pending-operator", "queued", "delivered", "seen"] {
            assert_eq!(classify_state(s), StateClass::Open, "{s}");
        }
        assert_eq!(classify_state("replied"), StateClass::Replied);
        for s in [
            "refused:denied",
            "refused:cap",
            "expired",
            "cancelled",
            "ended",
        ] {
            assert_eq!(classify_state(s), StateClass::Gone, "{s}");
        }
    }

    #[test]
    fn exit_code_table() {
        let st = |s: &str| s.to_string();
        assert_eq!(
            exit_code(&Outcome::Replied {
                state: st("replied")
            }),
            0
        );
        assert_eq!(exit_code(&Outcome::Error(st("x"))), 1);
        assert_eq!(exit_code(&Outcome::Unknown), 2);
        assert_eq!(
            exit_code(&Outcome::TimedOut {
                state: st("queued")
            }),
            4
        );
        for s in ["refused:denied", "expired", "cancelled", "ended"] {
            let o = judge(&json!({"state": s})).unwrap();
            assert_eq!(exit_code(&o), 5, "{s}");
        }
        for s in ["pending-operator", "queued", "delivered", "seen"] {
            assert!(judge(&json!({"state": s})).is_none(), "{s} is still open");
        }
        assert_eq!(exit_code(&judge(&json!({"state": "replied"})).unwrap()), 0);
    }

    #[test]
    fn wait_json_shape() {
        let gone = judge(&json!({"state": "refused:denied"})).unwrap();
        assert_eq!(
            wait_json("d-6", &gone),
            json!({"id": "d-6", "state": "refused:denied", "reason": "denied", "exit": 5})
        );
        let ended = judge(&json!({
            "state": "ended",
            "thread": [{"reason": null}, {"reason": "session closed"}]
        }))
        .unwrap();
        assert_eq!(wait_json("d-9", &ended)["reason"], "session closed");
        let t = Outcome::TimedOut {
            state: "queued".into(),
        };
        assert_eq!(
            wait_json("d-1", &t),
            json!({"id": "d-1", "state": "queued", "reason": "timeout", "exit": 4})
        );
        assert_eq!(wait_json("d-x", &Outcome::Unknown)["exit"], 2);
    }

    #[test]
    fn frames_relevant_by_id_of_or_root() {
        let f = |p: Value| Some(json!({"v": 1, "payload": p}).to_string());
        assert!(frame_relevant(
            f(json!({"id": "d-3"})).as_deref(),
            "d-3",
            None
        ));
        assert!(frame_relevant(
            f(json!({"id": "d-4", "of": "d-3"})).as_deref(),
            "d-3",
            None
        ));
        assert!(frame_relevant(
            f(json!({"id": "d-9", "root": "d-1"})).as_deref(),
            "d-3",
            Some("d-1")
        ));
        assert!(!frame_relevant(
            f(json!({"id": "d-9", "root": "d-2"})).as_deref(),
            "d-3",
            Some("d-1")
        ));
        assert!(!frame_relevant(None, "d-3", None));
    }

    #[test]
    fn watch_seeds_silently_then_reports_only_new_acts_and_state_changes() {
        let mut seen = Seen::default();
        // Newest first, as the daemon lists them.
        seen.seed(&[item("d-2", "queued"), item("d-1", "delivered")]);
        // The connect-time replay re-reads the same ledger: nothing prints.
        let same = [item("d-2", "queued"), item("d-1", "delivered")];
        assert!(seen.diff(&same).is_empty());
        // A new act and a state change, printed oldest first.
        let next = [
            item("d-3", "pending-operator"),
            item("d-2", "delivered"),
            item("d-1", "delivered"),
        ];
        let ids: Vec<&str> = seen
            .diff(&next)
            .iter()
            .map(|v| v["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["d-2", "d-3"]);
        // And once printed it is not printed again.
        assert!(seen.diff(&next).is_empty());
    }

    #[test]
    fn ls_query_carries_only_the_flags_given() {
        assert!(ls_query(&LsArgs::default()).is_empty());
        let q = ls_query(&LsArgs {
            session: Some("s-1".into()),
            state: Some("refused".into()),
            limit: Some(5),
            cursor: Some(9),
            ..LsArgs::default()
        });
        assert_eq!(
            q,
            vec![
                ("session", "s-1".to_string()),
                ("state", "refused".to_string()),
                ("limit", "5".to_string()),
                ("cursor", "9".to_string()),
            ]
        );
    }

    #[test]
    fn refusal_maps_unknown_to_2_and_disabled_to_1() {
        let (c, _) = refusal(404, &Value::Null, "", "x");
        assert_eq!(c, 1);
        let (c, m) = refusal(
            404,
            &json!({"code": "dispatch-unknown", "detail": "dispatch-unknown: no dispatch act"}),
            "{}",
            "x",
        );
        assert_eq!(c, 2);
        assert!(m.contains("no dispatch act"));
        let (c, _) = refusal(500, &Value::Null, "boom", "x");
        assert_eq!(c, 1);
    }

    #[test]
    fn new_body_carries_the_claimed_sender_and_an_absolute_cwd() {
        let a = NewArgs {
            cwd: "/work/proj".into(),
            harness: "omp".into(),
            parent_session: None,
            prompt: "x".into(),
        };
        assert_eq!(
            new_body(&a, "do it", Some("s-1")),
            json!({"kind":"start","harness":"omp","cwd":"/work/proj","prompt":"do it","session_id":"s-1"})
        );
        // No sender outside an agent session; a parent is forwarded.
        let b = NewArgs {
            parent_session: Some("s-0".into()),
            ..a.clone()
        };
        assert_eq!(
            new_body(&b, "p", None),
            json!({"kind":"start","harness":"omp","cwd":"/work/proj","prompt":"p","parent_session":"s-0"})
        );
        let rel = NewArgs {
            cwd: "sub/dir".into(),
            ..a
        };
        let cwd = new_body(&rel, "p", None)["cwd"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(std::path::Path::new(&cwd).is_absolute(), "{cwd}");
        assert!(cwd.ends_with("sub/dir"), "{cwd}");
    }

    #[test]
    fn crlf_prompts_are_normalised_and_remote_bases_are_not_local() {
        assert_eq!(normalise_prompt("a\r\nb\rc\nd"), "a\nb\nc\nd");
        for local in [
            "http://127.0.0.1:4000",
            "http://localhost:4000/",
            "http://[::1]:4000",
        ] {
            assert!(base_is_local(local), "{local}");
        }
        for remote in [
            "https://kb.example.org",
            "http://10.0.0.5:4000",
            "http://localhost.evil.test",
        ] {
            assert!(!base_is_local(remote), "{remote}");
        }
    }

    #[test]
    fn new_exit_codes_409_429_503_are_refusals_the_rest_errors() {
        let problem = json!({"detail": "d-3 refused: rate-cap"});
        for st in [409u16, 429, 503] {
            assert_eq!(new_refusal(st, &problem, "").0, EXIT_REFUSED, "{st}");
        }
        for st in [400u16, 401, 413, 500, 502] {
            assert_eq!(new_refusal(st, &problem, "").0, EXIT_ERROR, "{st}");
        }
        let (code, msg) = new_refusal(404, &Value::Null, "");
        assert_eq!(code, EXIT_ERROR);
        assert!(msg.contains("not enabled"), "{msg}");
        assert_eq!(new_refusal(429, &problem, "").1, "d-3 refused: rate-cap");
    }
    #[test]
    fn a_not_ready_start_says_the_terminal_is_still_open() {
        // The shape `GET /api/dispatch/{id}` emits: state, text, thread rows
        // (seq, id, at, kind, actor, state, reason, text), no `to`.
        let show = json!({"state": "refused:not-ready", "text": "d-1 ...", "thread": [
            {"seq": 2, "id": "d-1", "kind": "outcome", "state": "refused",
             "reason": "not-ready", "text": ""}]});
        let o = judge_until(&show, Until::Terminal).unwrap();
        assert_eq!(
            not_ready_line(&o, &show).as_deref(),
            Some(
                "the terminal was left open in kb-term (see the terminals page); nothing was typed. \
                 The harness may be waiting at its folder-trust prompt for a directory it has not \
                 trusted: open the terminal, answer it, then start again"
            )
        );
        let blocked = json!({"state": "refused:target-blocked"});
        let o = judge_until(&blocked, Until::Terminal).unwrap();
        assert_eq!(not_ready_line(&o, &blocked), None);
    }

    #[test]
    fn until_words_parse_and_reach_in_order() {
        assert_eq!(Until::parse("delivered"), Some(Until::Delivered));
        assert_eq!(Until::parse("terminal"), Some(Until::Terminal));
        assert_eq!(Until::parse("soon"), None);
        let reached = |u: Until, s: &str| judge_until(&json!({"state": s}), u);
        for (u, yes, no) in [
            (
                Until::Delivered,
                vec!["delivered", "seen", "replied"],
                vec!["queued", "pending-operator"],
            ),
            (
                Until::Seen,
                vec!["seen", "replied"],
                vec!["queued", "delivered"],
            ),
            (Until::Replied, vec!["replied"], vec!["delivered", "seen"]),
            (Until::Terminal, vec!["replied"], vec!["queued", "seen"]),
        ] {
            for s in yes {
                assert_eq!(
                    reached(u, s),
                    Some(Outcome::Reached { state: s.into() }),
                    "{u:?} {s}"
                );
            }
            for s in no {
                assert_eq!(reached(u, s), None, "{u:?} {s} keeps waiting");
            }
        }
    }

    #[test]
    fn until_exit_codes_refused_is_3_gone_is_5_reached_is_0() {
        for u in [
            Until::Delivered,
            Until::Seen,
            Until::Replied,
            Until::Terminal,
        ] {
            let o = judge_until(&json!({"state": "refused:target-blocked"}), u).unwrap();
            assert_eq!(exit_code(&o), 3, "{u:?}");
            assert_eq!(
                wait_json("d-4", &o),
                json!({"id": "d-4", "state": "refused:target-blocked",
                       "reason": "target-blocked", "exit": 3})
            );
            for s in ["expired", "cancelled", "ended"] {
                let o = judge_until(&json!({"state": s}), u).unwrap();
                assert_eq!(exit_code(&o), 5, "{u:?} {s}");
            }
        }
        let o = judge_until(&json!({"state": "seen"}), Until::Delivered).unwrap();
        assert_eq!(exit_code(&o), 0);
        assert_eq!(wait_json("d-1", &o)["exit"], 0);
        // Without --until nothing changed: refused is still 5.
        assert_eq!(
            exit_code(&judge(&json!({"state": "refused:denied"})).unwrap()),
            5
        );
    }

    #[test]
    fn typed_act_bodies() {
        assert_eq!(
            send_body("d-1", "hi", Some("s-1")),
            json!({"kind": "send", "to": "d-1", "text": "hi", "session_id": "s-1"})
        );
        assert_eq!(
            send_body("s-2", "hi", None),
            json!({"kind": "send", "to": "s-2", "text": "hi"})
        );
        assert_eq!(
            resume_body("old-1", "go", Some("s-1")),
            json!({"kind": "resume", "to": "old-1", "text": "go", "session_id": "s-1"})
        );
        assert_eq!(
            resume_body("old-1", "go", None),
            json!({"kind": "resume", "to": "old-1", "text": "go"})
        );
        assert_eq!(
            interrupt_body("s-2", "stop", Some("s-1")),
            json!({"kind": "interrupt", "to": "s-2", "text": "stop", "session_id": "s-1"})
        );
        assert_eq!(
            interrupt_body("d-1", "stop", None),
            json!({"kind": "interrupt", "to": "d-1", "text": "stop"})
        );
        assert_eq!(
            stop_body("d-3", Some("s-1")),
            json!({"kind": "stop", "of": "d-3", "session_id": "s-1"})
        );
        assert_eq!(
            reply_body("d-3", "done", None),
            json!({"kind": "reply", "of": "d-3", "text": "done"})
        );
        assert_eq!(
            permit_body(true, Some("s-1")),
            json!({"decision": "allow", "session_id": "s-1"})
        );
        assert_eq!(permit_body(false, None), json!({"decision": "deny"}));
    }

    #[test]
    fn answer_body_carries_the_labels_in_order() {
        let opts = vec!["Green".to_string(), "No".to_string()];
        assert_eq!(
            answer_body("d-4", &opts, Some("s-1")),
            json!({"kind": "answer", "of": "d-4", "options": ["Green", "No"], "session_id": "s-1"})
        );
        assert_eq!(
            answer_body("d-4", &opts[..1], None),
            json!({"kind": "answer", "of": "d-4", "options": ["Green"]})
        );
    }

    #[test]
    fn answer_refusals_map_to_exit_codes() {
        let prob = |ty: &str| json!({"type": format!("urn:kb:errors:{ty}"), "detail": "d-9 x"});
        for (status, ty, want) in [
            (409, "stale-block", 3),
            (400, "option-not-offered", 3),
            (400, "question-unsupported", 3),
            (404, "dispatch-unknown", 2),
            (503, "dispatch-paused", 3),
            (400, "bad-request", 1),
        ] {
            let b = prob(ty);
            let (code, _) = answer_refusal(status, &b, &b.to_string());
            assert_eq!(code, want, "{status} {ty}");
        }
        // A bodiless 404 is the ask hook being off: a refusal, not an error.
        let (code, msg) = answer_refusal(404, &Value::Null, "");
        assert_eq!(code, 3);
        assert!(msg.contains("ask_hook"), "{msg}");
    }

    #[test]
    fn act_refusals_map_to_the_documented_exit_codes() {
        let prob =
            |ty: &str| json!({"type": format!("urn:kb:errors:{ty}"), "detail": "d-9 refused"});
        for (status, ty, want) in [
            (409, "cycle", 3),
            (409, "duplicate", 3),
            (409, "target-blocked", 3),
            (429, "rate-cap", 3),
            (503, "dispatch-paused", 3),
            (404, "unknown-target", 3),
            (404, "dispatch-unknown", 2),
            (400, "bad-request", 1),
            (500, "dispatch-failed", 1),
        ] {
            let b = prob(ty);
            let (code, msg) = act_refusal(status, &b, &b.to_string());
            assert_eq!(code, want, "{status} {ty}");
            assert!(msg.contains("d-9"), "{msg}");
        }
        // A bodiless 404 is the tier being off.
        let (code, msg) = act_refusal(404, &Value::Null, "");
        assert_eq!(code, 1);
        assert!(msg.contains("not enabled"), "{msg}");
    }
}
