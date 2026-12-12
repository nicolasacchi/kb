//! `kb dispatch ls|show|wait|watch` — the READ side of the dispatch ledger
//! (kbt2 DISP12, sessctl unit U1.2).
//!
//! ZERO composition happens here. `GET /api/dispatch` and
//! `GET /api/dispatch/{id}` (kb-server's `routes::dispatch_api`) render every
//! act line once, naming WHO (actor label, harness, session id) did WHAT to
//! WHOM (the target) in WHICH state, and this module prints the daemon's
//! `text`. `--json` prints the response verbatim. Nothing here writes the
//! ledger: no verb in this file sends, approves or cancels anything.
//!
//! Exit codes (`wait`, mirroring `kb slate wait`): 0 the act was replied to ·
//! 1 error · 2 unknown id · 4 still open when `--timeout` ran out · 5 gone
//! (refused, expired, cancelled or ended without a reply). 3 is unused and
//! reserved. `ls`/`show`/`watch` use 0/1/2 only.

use crate::http;
use crate::sse::{open_events_stream, FrameReader};
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::time::Duration;

pub const EXIT_ERROR: i32 = 1;
pub const EXIT_UNKNOWN: i32 = 2;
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
        Outcome::Replied { .. } => 0,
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

/// `{id, state, reason, exit}` — the `--json` shape of `wait`.
pub(crate) fn wait_json(id: &str, o: &Outcome) -> Value {
    let (state, reason): (Option<String>, Option<String>) = match o {
        Outcome::Replied { state } => (Some(state.clone()), None),
        Outcome::Gone { state, reason } => (Some(state.clone()), reason.clone()),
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

struct Conn {
    base: String,
    bearer: Option<String>,
    json: bool,
}

impl Conn {
    async fn resolve(daemon: Option<&str>, bearer: Option<&str>, json: bool) -> Result<Self> {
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
    async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<(u16, Value, String)> {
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

fn die(c: &Conn, code: i32, msg: &str) -> ! {
    if c.json {
        println!("{}", json!({"error": msg, "exit": code}));
    } else {
        eprintln!("{msg}");
    }
    std::process::exit(code);
}

fn print_json(v: &Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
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
async fn reread(c: &Conn, id: &str) -> Result<(Option<Outcome>, Value, Option<String>)> {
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
    Ok((judge(&body), body, root))
}

fn state_of(v: &Value) -> String {
    v.get("state")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string()
}

fn finish(c: &Conn, id: &str, o: &Outcome, last: &Value) -> ! {
    if c.json {
        println!("{}", wait_json(id, o));
    } else {
        if let Some(t) = last.get("text").and_then(Value::as_str) {
            println!("{t}");
        }
        match o {
            Outcome::Replied { .. } => {}
            Outcome::Gone { state, reason } => eprintln!(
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
    }
    std::process::exit(exit_code(o));
}

/// `kb dispatch wait <id> [--timeout S]` (default 3600, 0 = forever).
pub async fn wait(
    id: &str,
    timeout_secs: u64,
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
        let (decided, body, root) = match reread(&c, id).await {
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
            let (decided, body, _) = match reread(&c, id).await {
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
}
