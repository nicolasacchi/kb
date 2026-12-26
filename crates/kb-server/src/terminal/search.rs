//! `POST /api/terms/search` (SEARCH): one text, looked for in the screens
//! and the scroll-back of every terminal.
//!
//! A relay like its siblings: the runner (`kb-term`) reads the terminals
//! under its own limits and answers the lines. It is a POST because the text
//! is content: it travels in the body, never in a URL, and neither it nor a
//! hit is logged, put on an event or kept. The gate is the FIRST statement,
//! the one of every terminal POST ([`gate`]), which is stricter than the one
//! the GETs of terminal text use: the Origin must be there.
//!
//! One search at a time per daemon. A second one is refused at once (409
//! `terminal-conflict`) instead of waiting: each one starts a tmux process
//! per terminal on the host.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, Response, StatusCode};
use axum::response::IntoResponse;
use axum::Extension;
use serde::Deserialize;

use crate::middleware::Identity;
use crate::routes::terms::{
    bad_request, no_store, payload_too_large, runner_bad_reply, runner_err, runner_for,
};
use crate::state::KbHandles;
use crate::terminal::files_read::{failure, ERR_TERMINAL_RUNNER_TOO_OLD};
use crate::terminal::gate::{gate, Problem, ERR_TERMINAL_CONFLICT};
use crate::terminal::wire::{RunnerReply, RunnerRequest, TermSearchReply};

/// The largest request body the route parses before a 413.
const MAX_BODY_BYTES: usize = 8 * 1024;

/// The longest text, in characters, and the shortest without the blanks
/// around it (the runner applies the same rule).
const MAX_TEXT_CHARS: usize = 200;
const MIN_TEXT_CHARS: usize = 2;

/// What an old runner's `bad-request` message must contain (serde's
/// unknown-variant wording for the op name).
const UNKNOWN_OP_MARKER: &str = "unknown variant `search`";

// No `Debug`: the text must not be formatted into a log line or a panic
// message by accident.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchBody {
    text: String,
}

/// The rule for the text. The refusal never repeats it.
fn text_ok(text: &str) -> bool {
    text.trim().chars().count() >= MIN_TEXT_CHARS
        && text.chars().count() <= MAX_TEXT_CHARS
        && !text.chars().any(char::is_control)
}

/// The text of a search request, or the refusal. Shared with the search over
/// the past conversations (`search_past`), which is asked with the same body.
#[allow(clippy::result_large_err)]
pub(super) fn text_of(body: &Bytes) -> Result<String, Response<Body>> {
    if body.len() > MAX_BODY_BYTES {
        return Err(payload_too_large("request body over 8 KiB"));
    }
    let Ok(SearchBody { text }) = serde_json::from_slice(body) else {
        return Err(bad_request("malformed search body"));
    };
    if !text_ok(&text) {
        return Err(bad_request("text must be 2 to 200 characters on one line"));
    }
    Ok(text)
}

fn conflict(urn: &'static str, detail: &str) -> Response<Body> {
    no_store(Problem::response(
        urn,
        StatusCode::CONFLICT,
        "Conflict",
        detail.to_string(),
    ))
}

/// `POST /api/terms/search`.
pub async fn search(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let text = match text_of(&body) {
        Ok(text) => text,
        Err(e) => return e,
    };
    let Ok(_running) = state.terminals.search_lock.try_lock() else {
        return conflict(
            ERR_TERMINAL_CONFLICT,
            "another search is running; try again in a moment",
        );
    };
    let req = RunnerRequest::Search { text };
    let runner = runner_for(&state).await;
    match runner.call(&req).await {
        Err(e) => failure(e),
        Ok(RunnerReply::Err { code, message })
            if code == "bad-request" && message.contains(UNKNOWN_OP_MARKER) =>
        {
            conflict(
                ERR_TERMINAL_RUNNER_TOO_OLD,
                "this kb-term cannot search; update kb-termd",
            )
        }
        Ok(RunnerReply::Err { code, message }) => runner_err(&code, &message),
        Ok(RunnerReply::Ok { data }) => match serde_json::from_value::<TermSearchReply>(data) {
            Ok(reply) => no_store(axum::Json(reply).into_response()),
            Err(_) => runner_bad_reply(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_rule_is_the_runners() {
        let longest = "é".repeat(MAX_TEXT_CHARS);
        for ok in ["ab", " a b ", "日本", longest.as_str()] {
            assert!(text_ok(ok), "{ok:?}");
        }
        let long = "é".repeat(MAX_TEXT_CHARS + 1);
        for bad in [
            "",
            "a",
            " a ",
            "   ",
            "a\nb",
            "a\tb",
            "a\u{1b}b",
            long.as_str(),
        ] {
            assert!(!text_ok(bad), "{bad:?}");
        }
    }
}
