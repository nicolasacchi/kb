//! `POST /api/sessions/other-end`: which session a message between two sessions
//! came from or went to (PEERMSG).
//!
//! The two transcripts share one thing, the id of the message, so that is the
//! one proof ([`peer::holds`]): the session whose own record says that it did
//! the other half. A name proves nothing, two sessions can have the same one; it
//! only says which capture is read first. No capture with the record, no
//! answer: a session that is not saved yet, or runs on another machine.
//!
//! Asked when a person opens a message, never for a list. A read: it is a POST
//! because the name travels in the body, and a proxy logs whole addresses.

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::Response;
use axum::response::IntoResponse;
use kb_core::sessions::{peer, HARNESS_DEFAULT};
use serde::{Deserialize, Serialize};

use crate::routes::past_text::title_of;
use crate::routes::sessions::lookup_session;
use crate::routes::terms::no_store;
use crate::routes::{buffered_join, read_ask, refuse_ask, CorpusFut};
use crate::state::KbHandles;

const FIELDS: &str = "msg_id, sent, at_unix, name";

/// How long before it is taken up a message can have been sent. A session that
/// has work of its own reads it later.
const SENT_BEFORE: i64 = 6 * 60 * 60;
/// How far the two records of one message may lie apart otherwise, in seconds.
const NEAR: i64 = 120;
/// A session is known from its first capture on, which is saved at the end of its
/// first turn: it can have the message before that.
const SAVED_AFTER: i64 = 24 * 60 * 60;
/// The sessions of that time that are looked at in one corpus.
const MAX_ROWS: u32 = 200;
/// How much is read for one answer.
const MAX_FILES: usize = 40;
const MAX_BYTES: u64 = 256 * 1024 * 1024;
/// How many copies of a conversation are followed back.
const MAX_BACK: usize = 8;

/// One at a time: each may read many files.
static READING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

// `msg_id`, `sent`, `name`: as the item `PeerMessage` of a conversation has
// them. `at_unix`: when it stands in that conversation.
// (Plain comments: ts-rs would copy doc comments into the generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OtherEndRequest {
    pub msg_id: String,
    pub sent: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub at_unix: i64,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub name: Option<String>,
}

// `null`: no saved session is known to have the other half of it.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct OtherEndReply {
    pub session: Option<OtherEnd>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct OtherEnd {
    pub session_id: String,
    pub title: String,
}

/// `POST /api/sessions/other-end`.
pub async fn find(State(state): State<Arc<KbHandles>>, body: Bytes) -> Response<Body> {
    let ask: OtherEndRequest = match read_ask(&body, FIELDS) {
        Ok(ask) => ask,
        Err(refused) => return refused,
    };
    let Some(msg_id) = peer::message_id(&ask.msg_id) else {
        return refuse_ask("msg_id must be the id of a message");
    };
    // The other session did what this one did not.
    let other_sent = !ask.sent;
    let files = candidates(&state, &ask).await;
    let session = {
        let _one = READING.lock().await;
        match first_that_holds(files, &msg_id, other_sent).await {
            Some(found) => first_of_its_copies(&state, found, &msg_id, other_sent).await,
            None => None,
        }
    };
    no_store(axum::Json(OtherEndReply { session }).into_response())
}

/// A session and its newest capture.
struct Candidate {
    session_id: String,
    called_so: bool,
    /// How long after the message its first capture was saved.
    late: i64,
    path: PathBuf,
}

/// The sessions that may have run when the message went: those of that name
/// first, then those that were known by then.
async fn candidates(state: &KbHandles, ask: &OtherEndRequest) -> Vec<Candidate> {
    let at = ask.at_unix;
    let since = at.saturating_sub(if ask.sent { NEAR } else { SENT_BEFORE });
    let until = at.saturating_add(SAVED_AFTER);
    let mut futs: Vec<CorpusFut<'_, Vec<Candidate>>> = Vec::new();
    for (kb, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let rows = ctx
                .storage
                .sessions_active_between(since, until, MAX_ROWS)
                .await;
            let rows = rows.unwrap_or_else(|e| {
                tracing::warn!(kb = %kb, error = %e, "other end of a message: no answer");
                Vec::new()
            });
            let of_the_tool = rows.into_iter().filter(|r| r.harness == HARNESS_DEFAULT);
            let of_the_tool = of_the_tool.map(|r| Candidate {
                called_so: ask.name.is_some() && r.title == ask.name,
                late: r.started_at.saturating_sub(at.saturating_add(NEAR)).max(0),
                path: ctx.source_path.join(&r.source_relative),
                session_id: r.session_id,
            });
            of_the_tool.collect()
        }));
    }
    let found = buffered_join(futs, state.fanout_cap).await;
    let mut out: Vec<Candidate> = found.into_iter().flatten().collect();
    // Stable: the newest of each corpus stays first.
    out.sort_by_key(|c| (!c.called_so, c.late));
    out
}

/// The first session whose capture has the record, while the budget lasts.
async fn first_that_holds(files: Vec<Candidate>, msg_id: &str, sent: bool) -> Option<String> {
    let msg_id = msg_id.to_string();
    let read = tokio::task::spawn_blocking(move || {
        let mut left = MAX_BYTES;
        for one in files.into_iter().take(MAX_FILES) {
            let Ok(meta) = std::fs::metadata(&one.path) else {
                continue;
            };
            let Some(rest) = left.checked_sub(meta.len()) else {
                continue;
            };
            left = rest;
            if holds(&one.path, &msg_id, sent) {
                return Some(one.session_id);
            }
        }
        None
    });
    read.await.ok().flatten()
}

fn holds(path: &std::path::Path, msg_id: &str, sent: bool) -> bool {
    let Ok(html) = std::fs::read_to_string(path) else {
        return false;
    };
    html.contains(msg_id)
        && kb_core::sessions::recover_jsonl_from_capture(&html)
            .is_some_and(|jsonl| peer::holds(&jsonl, msg_id, sent))
}

/// A copy of a conversation has its messages too. The one that sent or got this
/// one is the first of them that has it.
async fn first_of_its_copies(
    state: &Arc<KbHandles>,
    found: String,
    msg_id: &str,
    sent: bool,
) -> Option<OtherEnd> {
    let links = crate::session_links::known(state).await;
    let mut session = lookup_session(state, &found).await?;
    for _ in 0..MAX_BACK {
        let origin = links.origin_of(state, &session.session_id);
        let Some(origin) = origin.and_then(|o| o.session_id) else {
            break;
        };
        let Some(before) = lookup_session(state, &origin).await else {
            break;
        };
        let path = state
            .session_kbs()
            .into_iter()
            .find(|(kb, _)| kb.as_str() == before.kb)
            .map(|(_, ctx)| ctx.source_path.join(&before.source_relative));
        let Some(path) = path else {
            break;
        };
        let id = msg_id.to_string();
        let has_it = tokio::task::spawn_blocking(move || holds(&path, &id, sent)).await;
        if !has_it.unwrap_or(false) {
            break;
        }
        session = before;
    }
    let title = title_of(&session, &session.session_id);
    Some(OtherEnd {
        title,
        session_id: session.session_id,
    })
}
