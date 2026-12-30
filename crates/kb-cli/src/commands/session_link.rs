//! Tell the daemon which session a command opens from which
//! (`POST /api/sessions/links`), so the page of either one leads to the other.
//!
//! Only from a session in a kb terminal, which the daemon can confirm; it writes
//! the pair as the act of that agent. Best effort and silent: no command waits
//! for it, fails with it or says anything about it, and an older daemon answers
//! 404.

use kb_core::sessions::links::{link_lines, LinkKind, LinkState, SessionWay};
use serde_json::{json, Value};

use super::dispatch::sender_session;
use crate::http;

const TIMEOUT_SECS: u64 = 3;

/// One act: a session of its own is opened from `from`.
pub(crate) struct OpensSession<'a> {
    /// The same one for every step of the act.
    pub request: String,
    pub kind: LinkKind,
    /// `(harness, session id)`.
    pub from: (&'a str, &'a str),
    pub child: (&'a str, &'a str),
}

/// The links in a session's detail, a line each. A field of a daemon this
/// version cannot read is no line.
pub(crate) fn lines_of(detail: &Value) -> Vec<String> {
    let origin: Option<SessionWay> = serde_json::from_value(detail["origin"].clone()).ok();
    let ways: Vec<SessionWay> = serde_json::from_value(detail["ways"].clone()).unwrap_or_default();
    link_lines(origin.as_ref(), &ways)
}

fn body(act: &OpensSession<'_>, state: LinkState, term: &str, session: Option<&str>) -> Value {
    let end = |(harness, session_id): (&str, &str)| json!({ "harness": harness, "session_id": session_id });
    let mut body = json!({
        "term": term,
        "request": act.request,
        "kind": act.kind,
        "state": state,
        "from": end(act.from),
        "child": end(act.child),
    });
    if let Some(session) = session {
        body["session"] = json!(session);
    }
    body
}

impl OpensSession<'_> {
    pub(crate) async fn tell(&self, daemon: &str, bearer: Option<&str>, state: LinkState) {
        let term = std::env::var("KB_TERM_ID").unwrap_or_default();
        let term = term.trim();
        if term.is_empty() {
            return;
        }
        let body = body(self, state, term, sender_session().as_deref());
        let Ok(client) = http::client_for_daemon(TIMEOUT_SECS, bearer, daemon) else {
            return;
        };
        let url = format!("{daemon}/api/sessions/links");
        let _ = client.post(url).json(&body).send().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_links_of_a_session_are_sentences() {
        let detail = json!({
            "origin": {
                "kind": "way", "harness": "claude", "session_id": "old", "title": "The plan",
                "captured": true, "left_at": {"n": 12}, "by": "you", "state": "opened",
                "proof": "act",
            },
            "ways": [{
                "kind": "handover", "harness": "omp", "session_id": "new",
                "captured": false, "left_at": {}, "by": "agent", "state": "opened",
                "proof": "act",
            }],
        });
        assert_eq!(
            lines_of(&detail),
            [
                "Another way, from message 12 of The plan [old]",
                "Handed over to omp: new (not saved)",
            ]
        );
        // A daemon from before the links, and one that says something new.
        assert!(lines_of(&json!({})).is_empty());
        assert!(lines_of(&json!({"origin": {"kind": "other"}})).is_empty());
    }

    #[test]
    fn the_body_names_both_ends_and_never_who_did_it() {
        let act = OpensSession {
            request: "ask-d-7".into(),
            kind: LinkKind::Question,
            from: ("omp", "old"),
            child: ("omp", "new"),
        };
        assert_eq!(
            body(&act, LinkState::Planned, "abcd1234", Some("me")),
            json!({
                "term": "abcd1234", "session": "me", "request": "ask-d-7",
                "kind": "question", "state": "planned",
                "from": {"harness": "omp", "session_id": "old"},
                "child": {"harness": "omp", "session_id": "new"},
            })
        );
        assert!(body(&act, LinkState::Opened, "abcd1234", None)
            .get("session")
            .is_none());
    }
}
