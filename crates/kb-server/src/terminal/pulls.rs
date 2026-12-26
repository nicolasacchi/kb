//! Which pull requests the agents in the terminals opened:
//! `GET /api/term-pulls`.
//!
//! A capture names the ones its session opened with `gh pr create`
//! (`kb_core::sessions::checks::OpenedPull`, in the evidence of its row). This
//! route puts together those of every session that is bound to a terminal now. A
//! long session is captured in parts, and each part names its own. How a pull
//! request stands is not known here: kb asks no forge and never calls kb-code.
//! The page asks kb-code for that.
//!
//! "Merge when green" is a message to the agent, which the page sends like any
//! other. What the daemon keeps of it is that the operator waits for the end
//! (`POST /api/term-pulls/merge`): when a later capture of the session has GitHub's
//! word that the pull request is merged (`SessionEvidence::merged`), his devices
//! get one message ([`super::push`]). `<state>/term-merges.json`
//! (`kb-term-merges/1`) holds these for a day: ids, a number, a time.
//!
//! Terminal tier: each handler runs its gate first. Derived per request; a
//! capture that lands (`session.captured`) is what changes the answer.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use kb_core::paths::KbPaths;
use kb_core::sessions::checks::{parse_evidence, OpenedPull, SessionEvidence};
use kb_core::sessions::live::Holder;
use kb_core::sessions::resume::is_plain_token;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;

use super::prompts::{bad_request, no_store, parse_body, problem};
use super::push::{self, Kind};
use crate::middleware::Identity;
use crate::routes::buffered_join;
use crate::routes::sessions::session_chain_parts;
use crate::routes::CorpusFut;
use crate::state::KbHandles;
use crate::terminal::gate::{gate, gate_read};

/// The newest pull requests of a session that are told of.
const MAX_PER_SESSION: usize = 40;
const SCHEMA: &str = "kb-term-merges/1";
/// Nobody waits for the end of a merge longer than this.
const WAIT_SECS: i64 = 86_400;
/// So many are waited for; over it the oldest is forgotten.
const WAITS_MAX: usize = 100;

// (Plain comments, not doc comments: ts-rs would copy a doc comment into the
// generated TS files.)

// A pull request on github.com. `repo` is `owner/name`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TermPull {
    pub repo: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub number: u64,
    // Its agent was told to merge it when its checks have passed, less than a day
    // ago, and it is not known to have done so. Absent otherwise.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub asked: bool,
}

// `POST /api/term-pulls/merge` body: whose agent was told to merge which.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermMergeAsked {
    pub session: String,
    pub repo: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub number: u64,
}

// The ones a session opened, oldest first.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct TermSessionPulls {
    pub session: String,
    pub pulls: Vec<TermPull>,
}

// The sessions in the terminals that opened any.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct TermPulls {
    pub sessions: Vec<TermSessionPulls>,
}

/// Those of one session, from its `parts` in order; `of` has what each part
/// opened. A later part that tells of the same one again does not move it.
fn in_order(parts: &[String], of: &HashMap<String, Vec<OpenedPull>>) -> Vec<TermPull> {
    let mut pulls: Vec<TermPull> = Vec::new();
    for pull in parts.iter().filter_map(|p| of.get(p)).flatten() {
        let pull = TermPull {
            repo: pull.repo.clone(),
            number: pull.number,
            asked: false,
        };
        if !pulls.contains(&pull) {
            pulls.push(pull);
        }
    }
    pulls.split_off(pulls.len().saturating_sub(MAX_PER_SESSION))
}

/// A session and the pull requests its capture tells of.
type Told = (String, Vec<OpenedPull>);

/// What each capture in `ids` tells of its part of a session: the pull requests
/// that `which` takes from its evidence.
async fn told(
    state: &Arc<KbHandles>,
    ids: Vec<String>,
    which: fn(SessionEvidence) -> Vec<OpenedPull>,
) -> HashMap<String, Vec<OpenedPull>> {
    let ids = &ids;
    let mut futs: Vec<CorpusFut<'_, Vec<Told>>> = Vec::new();
    for (kb, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let rows = ctx
                .storage
                .sessions_get_many(ids.clone())
                .await
                .inspect_err(|e| tracing::warn!(kb = %kb, error = %e, "term-pulls: read failed"))
                .unwrap_or_default();
            rows.into_iter()
                .filter_map(|row| {
                    let pulls = which(parse_evidence(row.evidence_json.as_deref()?)?);
                    (!pulls.is_empty()).then_some((row.session_id, pulls))
                })
                .collect()
        }));
    }
    let mut of = HashMap::new();
    for (id, pulls) in buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
    {
        of.entry(id).or_insert(pulls);
    }
    of
}

/// `GET /api/term-pulls`.
pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let bound: BTreeSet<String> = state
        .live_registry
        .snapshot(chrono::Utc::now().timestamp())
        .into_iter()
        .filter(|(row, _, _)| row.holder != Holder::Ended && row.term_bound_unix.is_some())
        .map(|(row, _, _)| row.session_id)
        .collect();
    let mut chains: Vec<(String, Vec<String>)> = Vec::with_capacity(bound.len());
    for session in bound {
        let parts = session_chain_parts(&state, &session).await;
        let ids = parts.into_iter().map(|p| p.session_id).collect();
        chains.push((session, ids));
    }
    let ids: Vec<String> = chains.iter().flat_map(|(_, ids)| ids.clone()).collect();
    let of = if ids.is_empty() {
        HashMap::new()
    } else {
        told(&state, ids, |e| e.pulls).await
    };
    let waits = waits(&state).await;
    let sessions = chains
        .into_iter()
        .map(|(session, parts)| {
            let mut pulls = in_order(&parts, &of);
            for pull in &mut pulls {
                pull.asked = waits
                    .iter()
                    .any(|w| w.session == session && w.is(&pull.repo, pull.number));
            }
            TermSessionPulls { session, pulls }
        })
        .filter(|s| !s.pulls.is_empty())
        .collect();
    no_store(axum::Json(TermPulls { sessions }).into_response())
}

// ---------------------------------------------------------------------------
// The merges somebody waits for
// ---------------------------------------------------------------------------

/// One pull request whose agent was told to merge it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Wait {
    session: String,
    repo: String,
    number: u64,
    at: i64,
}

impl Wait {
    fn is(&self, repo: &str, number: u64) -> bool {
        self.number == number && self.repo.eq_ignore_ascii_case(repo)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Waits {
    schema: String,
    waits: Vec<Wait>,
}

/// Held around every read and write of the file.
#[derive(Debug, Default)]
pub(crate) struct Merges(tokio::sync::Mutex<()>);

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

fn read(paths: &KbPaths, now: i64) -> Vec<Wait> {
    let Ok(bytes) = std::fs::read(paths.term_merges_file()) else {
        return Vec::new();
    };
    let doc: Waits = serde_json::from_slice(&bytes).unwrap_or_default();
    if doc.schema != SCHEMA {
        tracing::warn!("term-merges.json cannot be read; it is written anew");
        return Vec::new();
    }
    let mut waits = doc.waits;
    waits.retain(|w| now - w.at < WAIT_SECS);
    waits
}

/// Change the list. `false`: it could not be written.
async fn change(state: &Arc<KbHandles>, f: impl FnOnce(&mut Vec<Wait>) + Send + 'static) -> bool {
    let _one = state.terminals.merges.0.lock().await;
    let paths = Arc::clone(&state.paths);
    let done = tokio::task::spawn_blocking(move || {
        let mut waits = read(&paths, now_unix());
        f(&mut waits);
        let doc = Waits {
            schema: SCHEMA.to_string(),
            waits,
        };
        let bytes = serde_json::to_vec(&doc).unwrap_or_default();
        kb_core::fsx::write_atomic_private(&paths.term_merges_file(), &bytes)
    })
    .await;
    let written = matches!(done, Ok(Ok(())));
    if !written {
        tracing::warn!("term-merges.json could not be written");
    }
    written
}

async fn waits(state: &Arc<KbHandles>) -> Vec<Wait> {
    let _one = state.terminals.merges.0.lock().await;
    let paths = Arc::clone(&state.paths);
    let read = tokio::task::spawn_blocking(move || read(&paths, now_unix()));
    read.await.unwrap_or_default()
}

/// `owner/name`, as GitHub has them.
fn is_repo(repo: &str) -> bool {
    let plain = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    repo.len() <= 140
        && repo
            .split_once('/')
            .is_some_and(|(o, n)| plain(o) && plain(n))
}

/// `POST /api/term-pulls/merge` — the page told an agent to merge one; tell the
/// operator when that is done.
pub async fn merge_asked(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let asked: TermMergeAsked = match parse_body(&body) {
        Ok(asked) => asked,
        Err(e) => return e,
    };
    if !is_plain_token(&asked.session) || !is_repo(&asked.repo) || asked.number == 0 {
        return bad_request("a session, an owner/name and a number");
    }
    let wait = Wait {
        session: asked.session,
        repo: asked.repo,
        number: asked.number,
        at: now_unix(),
    };
    let written = change(&state, move |waits| {
        waits.retain(|w| w.session != wait.session || !w.is(&wait.repo, wait.number));
        waits.push(wait);
        let over = waits.len().saturating_sub(WAITS_MAX);
        waits.drain(..over);
    })
    .await;
    if !written {
        return problem(
            "urn:kb:errors:merges-io",
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal Server Error",
            "This could not be saved: no message will say when it is merged.",
        );
    }
    no_store(StatusCode::NO_CONTENT.into_response())
}

/// The task that looks at each capture for a merge somebody waits for. It ends
/// with the shutdown signal.
pub(crate) fn spawn_task(state: Arc<KbHandles>) -> tokio::task::JoinHandle<()> {
    let mut rx = state.bus.subscribe();
    let mut shutdown = state.shutdown.subscribe();
    tokio::spawn(async move {
        loop {
            let captured = tokio::select! {
                _ = shutdown.wait_for(|&down| down) => break,
                r = rx.recv() => match r {
                    Ok(env) if env.type_ == "session.captured" => env.payload,
                    Err(RecvError::Closed) => break,
                    // A missed one is made up for by the next capture of the session.
                    Ok(_) | Err(RecvError::Lagged(_)) => continue,
                },
            };
            if let Some(id) = captured.get("session_id").and_then(|s| s.as_str()) {
                look(&state, id).await;
            }
        }
    })
}

/// Look at the capture `id`, which may be a later part of a long session.
async fn look(state: &Arc<KbHandles>, id: &str) {
    let mut open = waits(state).await;
    open.retain(|w| id.starts_with(&w.session));
    if open.is_empty() {
        return;
    }
    let mut of = told(state, vec![id.to_string()], |e| e.merged).await;
    let merged = of.remove(id).unwrap_or_default();
    open.retain(|w| merged.iter().any(|p| w.is(&p.repo, p.number)));
    for done in open {
        let gone = done.clone();
        // Not told twice: it is off the list first.
        if !change(state, move |waits| waits.retain(|w| *w != gone)).await {
            continue;
        }
        let now = now_unix();
        if let Some(term) = state.live_registry.term_for_session(&done.session, now) {
            push::say_number(state, Kind::Merged, &term, done.number, now).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parts_of_a_long_session_are_read_as_one() {
        let pull = |number| OpenedPull {
            repo: "acme/shop".into(),
            number,
        };
        let of = HashMap::from([
            ("s-p02".to_string(), vec![pull(3), pull(1)]),
            ("s".to_string(), vec![pull(1), pull(2)]),
            ("s-p03".to_string(), (10..60).map(pull).collect()),
        ]);
        let parts = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let numbers = |pulls: Vec<TermPull>| pulls.iter().map(|p| p.number).collect::<Vec<_>>();
        assert_eq!(numbers(in_order(&parts(&["s", "s-p02"]), &of)), [1, 2, 3]);
        let long = numbers(in_order(&parts(&["s", "s-p02", "s-p03"]), &of));
        assert_eq!((long.len(), long[0], long[39]), (MAX_PER_SESSION, 20, 59));
        assert!(in_order(&parts(&["t"]), &of).is_empty());
    }

    #[tokio::test]
    async fn a_merge_is_waited_for_by_its_name_and_not_for_longer_than_a_day() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(KbPaths::rooted_at(tmp.path(), "tmerge"));
        let state = Arc::new(KbHandles::new("tmerge".into(), paths, chrono::Utc::now()));
        let wait = |number, at| Wait {
            session: "s1".into(),
            repo: "Acme/Shop".into(),
            number,
            at,
        };
        let now = now_unix();
        let two = [wait(1, now - WAIT_SECS), wait(2, now)];
        assert!(change(&state, move |w| w.extend(two)).await);
        let open = waits(&state).await;
        assert_eq!(open, [wait(2, now)]);
        assert!(open[0].is("acme/shop", 2) && !open[0].is("acme/shop", 1));
        // A capture of another session, and one that does not tell of it.
        look(&state, "s2").await;
        look(&state, "s1-p02").await;
        assert_eq!(waits(&state).await.len(), 1);
    }

    #[test]
    fn a_repository_is_an_owner_and_a_name() {
        assert!(is_repo("acme/shop.front"));
        for bad in [
            "shop",
            "/shop",
            "acme/",
            "acme/shop/x",
            "acme/sh op",
            "a;b/c",
        ] {
            assert!(!is_repo(bad), "{bad}");
        }
    }
}
