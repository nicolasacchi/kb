//! A go-back in an omp session, the moment it happens (WAYS-LEFT).
//!
//! When a person goes back in omp's session tree, omp moves its place in memory
//! and writes nothing until the next message. kb's extension inside omp hears it
//! and says it here, `POST /api/sessions/went-back`, so that the Conversation
//! view shows what was left behind at once. No row is written into the
//! person's session file for it.
//!
//! **What is kept.** Two entry ids per session, no text, in memory only. The
//! file wins: as soon as it holds an entry newer than the go-back, the report
//! says nothing any more ([`WentBack::last`]). After a restart of the daemon the
//! go-back shows with the next message, as it does without the extension.
//!
//! **Who may say it.** The posture of `POST /api/sessions/writing`: taken only
//! for a session that is omp and that the live registry holds as the VERIFIED
//! binding of a terminal.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::http::Response;
use axum::response::IntoResponse;
use axum::Json;
use kb_core::sessions::omp_tail::WentBack;
use serde::{Deserialize, Serialize};

use crate::routes::terms::{bad_request, no_store};
use crate::state::KbHandles;

/// Sessions remembered, at most; the one reported longest ago goes.
pub const SESSIONS: usize = 64;
/// Bytes of an entry id, at most. omp's are 8 characters.
const ID_MAX_BYTES: usize = 128;

/// Session id -> its last reported go-back, oldest report first.
#[derive(Debug, Default)]
pub struct WentBackBook {
    kept: Mutex<VecDeque<(String, WentBack)>>,
}

impl WentBackBook {
    pub fn put(&self, sid: &str, back: WentBack) {
        let mut kept = self.kept.lock().unwrap_or_else(|p| p.into_inner());
        kept.retain(|(s, _)| s != sid);
        kept.push_back((sid.to_string(), back));
        while kept.len() > SESSIONS {
            kept.pop_front();
        }
    }

    pub fn of(&self, sid: &str) -> Option<WentBack> {
        let kept = self.kept.lock().unwrap_or_else(|p| p.into_inner());
        kept.iter().find(|(s, _)| s == sid).map(|(_, b)| b.clone())
    }
}

/// The body of `POST /api/sessions/went-back`. Unknown fields are ignored: the
/// extension and the daemon are updated separately.
#[derive(Deserialize)]
pub struct WentBackBody {
    session_id: String,
    /// Where the conversation stands now; `null`: before the first message.
    leaf: Option<String>,
    /// The newest entry of the session at that moment.
    last: String,
}

#[derive(Serialize)]
struct WentBackReply {
    taken: bool,
}

/// `POST /api/sessions/went-back`: `{taken}`.
pub async fn report(
    State(state): State<Arc<KbHandles>>,
    body: Result<Json<WentBackBody>, JsonRejection>,
) -> Response<Body> {
    let Ok(Json(body)) = body else {
        return bad_request("invalid body");
    };
    let is_id = |id: &String| !id.is_empty() && id.len() <= ID_MAX_BYTES;
    if !is_id(&body.last) || !body.leaf.as_ref().is_none_or(is_id) {
        return bad_request("invalid entry id");
    }
    let taken = take(&state, body).await;
    no_store(Json(WentBackReply { taken }).into_response())
}

async fn take(state: &Arc<KbHandles>, body: WentBackBody) -> bool {
    if !state.config.read().await.terminal.enabled() {
        return false;
    }
    let sid = body.session_id;
    let now_unix = chrono::Utc::now().timestamp();
    // The VERIFIED binding only, as for the tail that shows it.
    let registry = &state.live_registry;
    let term = registry.term_for_session(&sid, now_unix);
    let row = term.and_then(|term| registry.session_for_term(&term, now_unix));
    if !row.is_some_and(|(row, _, _)| row.session_id == sid && row.harness == "omp") {
        return false;
    }
    let WentBackBody { leaf, last, .. } = body;
    state.terminals.went_back.put(&sid, WentBack { leaf, last });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn back(leaf: &str) -> WentBack {
        WentBack {
            leaf: Some(leaf.into()),
            last: "e9".into(),
        }
    }

    #[test]
    fn the_newest_report_of_a_session_counts_and_the_book_is_bounded() {
        let book = WentBackBook::default();
        book.put("s0", back("e1"));
        book.put("s0", back("e2"));
        assert_eq!(book.of("s0"), Some(back("e2")));
        for n in 1..=SESSIONS {
            book.put(&format!("s{n}"), back("e1"));
        }
        assert_eq!(book.of("s0"), None);
        assert_eq!(book.of("s1"), Some(back("e1")));
        assert_eq!(book.kept.lock().unwrap().len(), SESSIONS);
    }
}
