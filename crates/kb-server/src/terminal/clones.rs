//! `/api/term-clones`: a new project from a repository. The runner clones it
//! ([`RunnerRequest::MakeClone`], where the rules are); this module passes the words
//! on, and starts the session when the folder is there.
//!
//! - `POST /api/term-clones/look`: what a clone of an address would be, and whether
//!   one is there. A POST because an address is no part of a URL, which ends up in
//!   logs.
//! - `GET /api/term-clones/mine`: the repositories of whoever `gh` is signed in as on
//!   the host. Their names and sizes; no login is read or sent.
//! - `POST /api/term-clones`: begin one. The caller's `key` stands for ONE clone: a
//!   request that is repeated by a bad connection begins no second one.
//! - `GET /api/term-clones`: how far each is.
//! - `POST /api/term-clones/{key}`: stop it, try again, start its session, put it away.
//! - `POST /api/terms/{id}/first-message`: the message that was given with it, to the
//!   one page that writes it.
//!
//! All are of the terminal tier: [`gate_read`] and [`gate`] are the FIRST statement,
//! so token callers are refused and loopback does not bypass. There is no CLI verb.
//!
//! **Who starts the session.** The operator, when he pressed: this daemon does it for
//! him because his page may be closed by then. The launch is that of `POST
//! /api/terms`: the same checks, the same cap, the same audit line, under the name
//! `clone`. The runner hands the launch out once, so a daemon that stops halfway
//! starts nothing twice; the page then offers to start it. The message is typed by a
//! page, never by the daemon, and a tool's question about the new folder is his.
//!
//! No address, path, name or message is logged or on an event.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use super::files_read::ERR_TERMINAL_RUNNER_TOO_OLD;
use super::gate::{gate, gate_read, Problem};
use super::groups::is_group_id;
use super::launch_guard::cap_refusal;
use super::wire::{
    takes_model, CloneAct, CloneActData, Look, Renderer, RunnerReply, RunnerRequest, TermClone,
    TermCloneLook, TermClones, TermRepos,
};
use crate::middleware::Identity;
use crate::routes::terms::{
    bad_request, call, free_text, launch_body_for, no_store, parse_harness, runner_bad_reply,
    runner_err, TermItem,
};
use crate::state::KbHandles;

/// How often the runner is asked while something is fetched or waits.
const LOOK: Duration = Duration::from_secs(2);
/// How often after no answer, and how many times: a runner that restarts is back by
/// then, and the next page that asks wakes this again.
const AGAIN: Duration = Duration::from_secs(15);
const TRIES: u32 = 20;

/// Longest first message, in bytes.
const MESSAGE_MAX: usize = 8 * 1024;

const MADE: &str = "made";
const MAKING: &str = "making";

/// The clones as the runner said last.
#[derive(Debug, Default)]
pub(crate) struct ClonesBook {
    rows: Mutex<Vec<TermClone>>,
    changed: Notify,
    /// How many times in a row the runner gave no answer.
    silent: AtomicU32,
}

impl ClonesBook {
    fn rows(&self) -> MutexGuard<'_, Vec<TermClone>> {
        self.rows.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn all(&self, rows: Vec<TermClone>) {
        *self.rows() = rows;
    }

    /// What the runner said of one.
    fn one(&self, row: &TermClone) {
        let mut rows = self.rows();
        match rows.iter_mut().find(|r| r.key == row.key) {
            Some(old) => *old = row.clone(),
            None => rows.push(row.clone()),
        }
    }

    fn put_away(&self, key: &str) {
        self.rows().retain(|r| r.key != key);
    }

    /// One is being fetched, or its session is to start.
    fn is_busy(&self) -> bool {
        let busy = |r: &TermClone| r.state == MAKING || is_due(r);
        self.rows().iter().any(busy)
    }

    /// How many are worth a look: all that have no session.
    pub(crate) fn to_show(&self) -> Option<u64> {
        let n = self.rows().iter().filter(|r| r.term.is_none()).count();
        (n > 0).then_some(n as u64)
    }

    /// Say on each terminal whether a first message waits for it.
    pub(crate) fn name_rows(&self, items: &mut [TermItem]) {
        let rows = self.rows();
        let waiting: Vec<&str> = rows
            .iter()
            .filter(|r| r.message)
            .filter_map(|r| r.term.as_deref())
            .collect();
        for item in items {
            // Never what the runner's reply may carry under this name.
            item.first_message = waiting.contains(&item.id.as_str()).then_some(true);
        }
    }

    fn key_of(&self, term: &str) -> Option<String> {
        let rows = self.rows();
        let row = rows.iter().find(|r| r.term.as_deref() == Some(term));
        row.map(|r| r.key.clone())
    }

    fn wake(&self) {
        self.silent.store(0, Ordering::Relaxed);
        self.changed.notify_one();
    }
}

/// Its session is to start now.
fn is_due(row: &TermClone) -> bool {
    row.state == MADE && row.waits && row.term.is_none()
}

/// The task that starts the sessions. `at_boot`: ask the runner at once, for a
/// daemon before this one may have begun something.
pub(crate) fn spawn_task(state: Arc<KbHandles>, at_boot: bool) -> tokio::task::JoinHandle<()> {
    let mut shutdown = state.shutdown.subscribe();
    tokio::spawn(async move {
        let mut nap = at_boot.then_some(Duration::ZERO);
        loop {
            tokio::select! {
                _ = shutdown.wait_for(|&down| down) => return,
                _ = state.terminals.clones.changed.notified() => {}
                _ = tokio::time::sleep(nap.unwrap_or_default()), if nap.is_some() => {}
            }
            nap = pass(&state).await;
        }
    })
}

/// Ask how far they are and start what is ready. How long until the next look;
/// `None`: nothing is to come.
async fn pass(state: &Arc<KbHandles>) -> Option<Duration> {
    if !state.config.read().await.terminal.enabled() {
        return None;
    }
    let book = &state.terminals.clones;
    match call(state, &RunnerRequest::Clones {}).await {
        Ok(RunnerReply::Ok { data }) => {
            let clones = serde_json::from_value::<TermClones>(data).ok()?.clones;
            book.silent.store(0, Ordering::Relaxed);
            let due: Vec<String> = clones
                .iter()
                .filter(|r| is_due(r))
                .map(|r| r.key.clone())
                .collect();
            book.all(clones);
            for key in due {
                start(state, &key).await;
            }
            book.is_busy().then_some(LOOK)
        }
        // A runner that knows no clones has none.
        Ok(RunnerReply::Err { .. }) => None,
        Err(_) => {
            let silent = book.silent.fetch_add(1, Ordering::Relaxed);
            (silent < TRIES).then_some(AGAIN)
        }
    }
}

async fn act_on(state: &Arc<KbHandles>, key: &str, act: CloneAct) -> Option<CloneActData> {
    let key = key.to_string();
    let asked = call(state, &RunnerRequest::CloneAct { key, act }).await;
    let Ok(RunnerReply::Ok { data }) = asked else {
        return None;
    };
    let done: CloneActData = serde_json::from_value(data).ok()?;
    state.terminals.clones.one(&done.row);
    Some(done)
}

/// Start the session of a clone that is there.
async fn start(state: &Arc<KbHandles>, key: &str) {
    let Some(taken) = act_on(state, key, CloneAct::Take {}).await else {
        return;
    };
    let (Some(launch), Some(folder)) = (taken.launch, taken.row.folder) else {
        return;
    };
    let started = match serde_json::from_str::<serde_json::Value>(&launch) {
        Ok(mut body) if body.is_object() => {
            body["cwd"] = folder.into();
            launch_body_for(state, &body, "clone").await
        }
        _ => Err("The terminal did not start.".to_string()),
    };
    let (term, why) = match started {
        Ok(term) => (Some(term), None),
        Err(why) => (None, Some(why)),
    };
    let said = CloneAct::Started {
        term: term.clone(),
        why,
    };
    // The page waits for this word; the runner may just be busy.
    for _ in 0..3 {
        if act_on(state, key, said.clone()).await.is_some() {
            break;
        }
        tokio::time::sleep(LOOK).await;
    }
    if let Some(term) = term {
        // Its row says now that a message waits.
        super::events::emit_row_changed(state, &term);
    }
}

/// Ask the runner, whose answer is a `T`.
async fn ask<T: DeserializeOwned>(
    state: &Arc<KbHandles>,
    req: &RunnerRequest,
) -> Result<T, Response<Body>> {
    match call(state, req).await? {
        RunnerReply::Ok { data } => serde_json::from_value(data).map_err(|_| runner_bad_reply()),
        // It names the op it does not know, all of which came at once.
        RunnerReply::Err { code, message }
            if code == "bad-request" && message.contains("unknown variant `") =>
        {
            Err(no_store(Problem::response(
                ERR_TERMINAL_RUNNER_TOO_OLD,
                StatusCode::CONFLICT,
                "Conflict",
                "update kb-termd".to_string(),
            )))
        }
        RunnerReply::Err { code, message } => Err(runner_err(&code, &message)),
    }
}

fn answer<T: Serialize>(status: StatusCode, body: T) -> Response<Body> {
    no_store((status, Json(body)).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LookBody {
    address: String,
    parent: String,
    #[serde(default)]
    name: Option<String>,
}

/// `POST /api/term-clones/look`
pub async fn look(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let Ok(LookBody {
        address,
        parent,
        name,
    }) = serde_json::from_slice(&body)
    else {
        return bad_request("send `address` and `parent`, and `name` for a name");
    };
    if !free_text(&address) || !free_text(&parent) || !name.as_deref().is_none_or(free_text) {
        return bad_request("`address`, `parent` and `name` are plain text");
    }
    let req = RunnerRequest::CloneLook {
        address,
        parent,
        name,
    };
    match ask::<TermCloneLook>(&state, &req).await {
        Ok(look) => answer(StatusCode::OK, look),
        Err(e) => e,
    }
}

/// `GET /api/term-clones/mine`
pub async fn mine(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    match ask::<TermRepos>(&state, &RunnerRequest::MyRepos {}).await {
        Ok(repos) => answer(StatusCode::OK, repos),
        Err(e) => e,
    }
}

/// `GET /api/term-clones`
pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    match ask::<TermClones>(&state, &RunnerRequest::Clones {}).await {
        Ok(clones) => {
            let book = &state.terminals.clones;
            book.all(clones.clones.clone());
            if clones.clones.iter().any(is_due) {
                book.wake();
            }
            answer(StatusCode::OK, clones)
        }
        Err(e) => e,
    }
}

/// How the session starts: what `POST /api/terms` takes for a fresh one, without the
/// folder, which is not there yet.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CloneLaunch {
    harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    renderer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rules: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    look: Option<Look>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    own_theme: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group: Option<String>,
}

impl CloneLaunch {
    /// Said now, and not when the repository is there.
    fn check(&self) -> Result<(), &'static str> {
        let harness = parse_harness(&self.harness).ok_or("unknown harness")?;
        let whole = |name: &str| Renderer::parse(name).is_some();
        if !self.renderer.as_deref().is_none_or(whole)
            || (self.renderer.is_some() && !Renderer::has_fullscreen(harness))
        {
            return Err("unknown renderer for this harness");
        }
        let model = self.model.as_deref();
        if !model.is_none_or(|m| takes_model(harness, m)) {
            return Err("model must be one name, for claude, codex, grok or omp");
        }
        if !self.group.as_deref().is_none_or(is_group_id) {
            return Err("invalid group id");
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MakeBody {
    key: String,
    address: String,
    parent: String,
    name: String,
    #[serde(default)]
    latest: bool,
    #[serde(default)]
    modules: bool,
    launch: CloneLaunch,
    #[serde(default)]
    message: Option<String>,
}

/// `POST /api/term-clones`: 202 with one that is fetched, 201 with one that is there,
/// 200 with one that failed and why.
pub async fn make(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let Ok(body) = serde_json::from_slice::<MakeBody>(&body) else {
        return bad_request("send `key`, `address`, `parent`, `name` and `launch`");
    };
    let words = [&body.key, &body.address, &body.parent, &body.name];
    if !words.into_iter().all(|w| free_text(w)) {
        return bad_request("`key`, `address`, `parent` and `name` are plain text");
    }
    if let Err(why) = body.launch.check() {
        return bad_request(why);
    }
    let message = body.message.filter(|m| !m.trim().is_empty());
    if message.as_ref().is_some_and(|m| m.len() > MESSAGE_MAX) {
        return bad_request("the first message is too long");
    }
    let Ok(launch) = serde_json::to_string(&body.launch) else {
        return bad_request("malformed launch");
    };
    if let Err(e) = may_start(&state).await {
        return e;
    }
    let req = RunnerRequest::MakeClone {
        key: body.key,
        address: body.address,
        parent: body.parent,
        name: body.name,
        latest: body.latest,
        modules: body.modules,
        harness: body.launch.harness,
        launch,
        message,
    };
    let asked = ask::<TermClone>(&state, &req).await;
    let (resp, outcome) = match asked {
        Err(e) => (e, "refused"),
        Ok(row) => {
            state.terminals.clones.one(&row);
            state.terminals.clones.wake();
            let (status, outcome) = match row.state.as_str() {
                MADE => (StatusCode::CREATED, "made"),
                MAKING => (StatusCode::ACCEPTED, "making"),
                _ => (StatusCode::OK, "failed"),
            };
            (answer(status, row), outcome)
        }
    };
    tracing::info!(identity = ?identity.user, outcome, "repository clone request");
    resp
}

/// Where launching is off nothing is fetched for a session either.
async fn may_start(state: &Arc<KbHandles>) -> Result<(), Response<Body>> {
    match state.config.read().await.terminal.max_terms() {
        0 => Err(cap_refusal(0, 0)),
        _ => Ok(()),
    }
}

/// What a page may do with a clone. The rest of [`CloneAct`] is this daemon's.
#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
enum ActBody {
    Stop {},
    Seen {},
    Start {},
    Again {
        new_key: String,
        #[serde(default)]
        latest: bool,
    },
}

/// `POST /api/term-clones/{key}`: the clone as it is then; for `again` the new one.
pub async fn act(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(key): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let Ok(body) = serde_json::from_slice::<ActBody>(&body) else {
        return bad_request("send `do`: stop, seen, start, or again with `new_key`");
    };
    if !free_text(&key) {
        return bad_request("no such clone key");
    }
    let (act, what) = match body {
        ActBody::Stop {} => (CloneAct::Stop {}, "stop"),
        ActBody::Seen {} => (CloneAct::Seen {}, "seen"),
        ActBody::Start {} => (CloneAct::Start {}, "start"),
        ActBody::Again { new_key, latest } => (CloneAct::Again { new_key, latest }, "again"),
    };
    if matches!(act, CloneAct::Start {} | CloneAct::Again { .. }) {
        if let Err(e) = may_start(&state).await {
            return e;
        }
    }
    let book = &state.terminals.clones;
    // Whatever takes its place is what the runner answers with.
    let is_over = matches!(act, CloneAct::Seen {} | CloneAct::Again { .. });
    let req = RunnerRequest::CloneAct {
        key: key.clone(),
        act,
    };
    let asked = ask::<CloneActData>(&state, &req).await;
    tracing::info!(identity = ?identity.user, what, ok = asked.is_ok(), "repository clone act");
    match asked {
        Err(e) => e,
        Ok(done) => {
            if is_over {
                book.put_away(&key);
            }
            if what != "seen" {
                book.one(&done.row);
                book.wake();
            }
            answer(StatusCode::OK, done.row)
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MessageBody {
    page: String,
    take: bool,
}

// The message that was given before the terminal could start. `text`: absent when
// another page writes it, or there is none.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
struct TermFirstMessage {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    text: Option<String>,
}

/// `POST /api/terms/{id}/first-message`: to show it (`take: false`), or to write it.
/// The page that takes it first is the only one that gets it from then on.
pub async fn first_message(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let Ok(MessageBody { page, take }) = serde_json::from_slice(&body) else {
        return bad_request("send `page` and `take`");
    };
    if !free_text(&page) {
        return bad_request("`page` is plain text");
    }
    let book = &state.terminals.clones;
    let text = match book.key_of(&id) {
        None => None,
        Some(key) => {
            let act = CloneAct::Message { page, take };
            let req = RunnerRequest::CloneAct { key, act };
            match ask::<CloneActData>(&state, &req).await {
                Ok(done) => {
                    book.one(&done.row);
                    if take && done.text.is_some() {
                        // The other pages stop showing it.
                        super::events::emit_row_changed(&state, &id);
                    }
                    done.text
                }
                Err(e) => return e,
            }
        }
    };
    answer(StatusCode::OK, TermFirstMessage { text })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(key: &str, state: &str) -> TermClone {
        TermClone {
            key: key.to_string(),
            state: state.to_string(),
            label: "acme/garden".to_string(),
            address: "https://github.com/acme/garden".to_string(),
            harness: "claude".to_string(),
            folder: None,
            branch: None,
            latest: false,
            modules: false,
            step: None,
            percent: None,
            bytes: None,
            large: false,
            why: None,
            left: None,
            waits: true,
            term: None,
            not_started: None,
            message: true,
        }
    }

    #[test]
    fn the_book_counts_what_has_no_session_and_finds_the_message_of_one() {
        let book = ClonesBook::default();
        assert_eq!((book.to_show(), book.is_busy()), (None, false));
        book.one(&row("a", MAKING));
        assert_eq!((book.to_show(), book.is_busy()), (Some(1), true));
        let mut started = row("a", MADE);
        started.waits = false;
        started.term = Some("abcd1234".to_string());
        book.one(&started);
        assert_eq!((book.to_show(), book.is_busy()), (None, false));
        assert_eq!(book.key_of("abcd1234").as_deref(), Some("a"));
        assert_eq!(book.key_of("ffff0000"), None);
        book.one(&row("b", "failed"));
        assert_eq!((book.to_show(), book.is_busy()), (Some(1), false));
        book.put_away("b");
        assert_eq!(book.to_show(), None);
    }

    #[test]
    fn a_launch_that_could_not_start_is_refused_at_once() {
        let check = |json: &str| {
            let launch = serde_json::from_str::<CloneLaunch>(json);
            launch.is_ok_and(|l| l.check().is_ok())
        };
        assert!(check(r#"{"harness":"claude"}"#));
        assert!(check(
            r#"{"harness":"omp","renderer":"fullscreen","rules":false,"model":"a/b","look":"dark","own_theme":true}"#
        ));
        for bad in [
            r#"{"harness":"sh"}"#,
            r#"{"harness":"claude","cwd":"/w"}"#,
            r#"{"harness":"claude","argv":["sh"]}"#,
            r#"{"harness":"claude","model":"-x"}"#,
            r#"{"harness":"codex","renderer":"fullscreen"}"#,
            r#"{"harness":"claude","renderer":"other"}"#,
            r#"{"harness":"claude","group":"x"}"#,
        ] {
            assert!(!check(bad), "{bad}");
        }
    }
}
