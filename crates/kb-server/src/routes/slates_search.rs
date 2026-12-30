//! `POST /api/slates-search`: the search over the posts of every board, for the
//! page Search and for `kb search`.
//!
//! The words travel in the body and are written nowhere. A search is a read: it
//! moves no cursor, marks nothing as seen and puts out no event.
//!
//! What is found, and in which order, is `kb_core::slate::find`; this module
//! reads the files. A board that cannot be read, or that the time was not
//! enough for, is named in the answer.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::Response;
use axum::response::IntoResponse;
use axum::Json;
use kb_core::find_words::Asked;
use kb_core::paths::KbPaths;
use kb_core::sessions::live::LivePolicy;
use kb_core::slate::find::{Board, BoardSearch, FoundPost, Only};
use kb_core::slate::{Post, Presence, SlateSlug};
use serde::{Deserialize, Serialize};

use crate::middleware::error_to_problem_json;
use crate::routes::slates::{list_slugs, load_for_read, presence_slice, read_ledger};
use crate::routes::terms::no_store;
use crate::routes::{ask_text, check_ask, read_ask, refuse_ask, MAX_ASK_CHARS};
use crate::state::KbHandles;

const FIELDS: &str = "text, board, tool, since_unix, until_unix, limit";

/// After this long no further board is read; the rest is named as late. The
/// command waits 6 s for each kind.
const READ_FOR: Duration = Duration::from_secs(4);
const DEFAULT_LIMIT: u32 = 20;

// What is asked. No `Debug`: the text must not reach a log line by accident.
// (Plain comments: ts-rs would copy doc comments into the generated TS file.)
//
// A field this daemon does not know is refused, as in `SessionsFindRequest`.
//
// `board`: one board by its name; absent, all of them. `tool`: the harness that
// wrote the post. `since_unix` (included) and `until_unix` (not included) are
// about the time of the post. `limit`: the most posts, 1 to 50.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SlatesSearchRequest {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "string"))]
    pub board: Option<SlateSlug>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub since_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub until_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub limit: Option<u32>,
}

/// The question, checked; its text is one line. Or the refusal.
#[allow(clippy::result_large_err)]
fn question(body: &[u8]) -> Result<SlatesSearchRequest, Response<Body>> {
    let mut ask: SlatesSearchRequest = read_ask(body, FIELDS)?;
    ask.text = ask_text(&ask.text, MAX_ASK_CHARS)?;
    check_ask(
        ask.since_unix,
        ask.until_unix,
        ask.tool.as_deref(),
        ask.limit,
    )?;
    Ok(ask)
}

// `archive` names one archive of the board (its number); the rest of the board
// was searched. Without it, nothing of the board was.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct UnreadBoard {
    pub board: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub archive: Option<u32>,
}

// `posts` have every word. `some` have some of the words; it is filled only
// when `posts` is empty. `more`: the list that is filled was cut at the limit.
// `boards`: how many were searched. `unreadable` and `late` were not.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct SlatesSearchResponse {
    pub posts: Vec<FoundPost>,
    pub some: Vec<FoundPost>,
    pub more: bool,
    pub boards: usize,
    pub unreadable: Vec<UnreadBoard>,
    pub late: Vec<String>,
    pub ms: u64,
}

/// `POST /api/slates-search`.
pub async fn search(State(state): State<Arc<KbHandles>>, body: Bytes) -> Response<Body> {
    let start = Instant::now();
    let ask = match question(&body) {
        Ok(ask) => ask,
        Err(refused) => return refused,
    };
    let Some(asked) = Asked::new(&ask.text) else {
        return refuse_ask("text holds nothing that can be looked for");
    };
    let now_unix = chrono::Utc::now().timestamp();
    let presence = presence_slice(&state, now_unix);
    let paths = state.paths.clone();
    let found = tokio::task::spawn_blocking(move || {
        look(&paths, asked, ask, now_unix, &presence, start + READ_FOR)
    })
    .await
    .unwrap_or_else(|e| {
        Err(kb_core::Error::Storage(format!(
            "board search join error: {e}"
        )))
    });
    no_store(match found {
        Ok(mut answer) => {
            answer.ms = start.elapsed().as_millis() as u64;
            Json(answer).into_response()
        }
        Err(e) => error_to_problem_json(&e),
    })
}

/// Read the boards that were asked for and look in each. Blocking.
fn look(
    paths: &KbPaths,
    asked: Asked,
    ask: SlatesSearchRequest,
    now_unix: i64,
    presence: &[Presence],
    until: Instant,
) -> kb_core::Result<SlatesSearchResponse> {
    // `list_slugs` answers "none" when it cannot read the directory.
    match std::fs::read_dir(paths.state.join("slates")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let mut search = BoardSearch::new(
        asked,
        Only {
            tool: ask.tool,
            since: ask.since_unix,
            until: ask.until_unix,
        },
    );
    let (mut boards, mut unreadable, mut late) = (0, Vec::new(), Vec::new());
    for slug in list_slugs(paths) {
        if ask.board.as_ref().is_some_and(|only| *only != slug) {
            continue;
        }
        if Instant::now() >= until {
            late.push(slug.to_string());
            continue;
        }
        let unread = |archive| UnreadBoard {
            board: slug.to_string(),
            archive,
        };
        match read_board(paths, &slug) {
            Ok(Some((board, silent))) => {
                unreadable.extend(silent.into_iter().map(|n| unread(Some(n))));
                boards += 1;
                search.read(board);
            }
            // Purged since it was listed.
            Ok(None) => {}
            Err(_) => unreadable.push(unread(None)),
        }
    }
    let limit = ask.limit.unwrap_or(DEFAULT_LIMIT) as usize;
    let found = search.finish(limit, now_unix, &LivePolicy::default(), presence);
    Ok(SlatesSearchResponse {
        posts: found.all,
        some: found.some,
        more: found.more,
        boards,
        unreadable,
        late,
        ms: 0,
    })
}

/// A board with its archives, and the numbers of the archives that cannot be
/// read. `None`: there is no such board any more.
pub(super) fn read_board(
    paths: &KbPaths,
    slug: &SlateSlug,
) -> kb_core::Result<Option<(Board, Vec<u32>)>> {
    // The ledger BEFORE its archives: with a rotation in between, a post is
    // then read twice, which `Board` settles. The other way it is missed.
    let Some(loaded) = load_for_read(paths, slug, true)? else {
        return Ok(None);
    };
    let files = archives(paths, slug)?;
    let mut old: Vec<Vec<Post>> = Vec::with_capacity(files.len());
    let mut silent = Vec::new();
    for (generation, file) in files {
        match read_ledger(&file) {
            Ok(posts) => old.push(posts),
            Err(_) => silent.push(generation),
        }
    }
    Ok(Some((Board::new(slug.clone(), loaded.posts, old), silent)))
}

/// The archives of a board, `ledger.<n>.jsonl`, by number.
fn archives(paths: &KbPaths, slug: &SlateSlug) -> std::io::Result<Vec<(u32, PathBuf)>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(paths.slate_dir(slug))? {
        let entry = entry?;
        let name = entry.file_name();
        let number = name
            .to_str()
            .and_then(|n| n.strip_prefix("ledger."))
            .and_then(|n| n.strip_suffix(".jsonl"))
            .and_then(|n| n.parse::<u32>().ok());
        if let Some(number) = number {
            out.push((number, entry.path()));
        }
    }
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(body: &str) -> Option<u16> {
        question(body.as_bytes()).err().map(|r| r.status().as_u16())
    }

    #[test]
    fn a_question_is_checked_and_an_unknown_choice_is_not_dropped() {
        let ask = question(br#"{"text": " backup ", "board": "notes"}"#).ok();
        let ask = ask.map(|a| (a.text, a.board.map(|b| b.to_string())));
        assert_eq!(ask, Some(("backup".to_string(), Some("notes".to_string()))));
        for refused in [
            "",
            r#"{"board": "notes"}"#,
            r#"{"text": ""}"#,
            r#"{"text": "x", "project": "notes"}"#,
            r#"{"text": "x", "board": "../notes"}"#,
            r#"{"text": "x", "board": ""}"#,
            r#"{"text": "x", "tool": "emacs"}"#,
            r#"{"text": "x", "limit": 51}"#,
            r#"{"text": "x", "since_unix": 9, "until_unix": 8}"#,
        ] {
            assert_eq!(status(refused), Some(400), "{refused}");
        }
    }

    #[test]
    fn a_board_the_time_was_not_enough_for_is_named() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke".to_string());
        for name in ["attic", "shed"] {
            let slug = SlateSlug::new(name).unwrap();
            std::fs::create_dir_all(paths.slate_dir(&slug)).unwrap();
            let meta = kb_core::slate::SlateMeta::new(&slug, 1);
            let meta = serde_json::to_vec(&meta).unwrap();
            std::fs::write(paths.slate_meta_file(&slug), meta).unwrap();
        }
        let look_until = |until| {
            let ask: SlatesSearchRequest = serde_json::from_str(r#"{"text": "paint"}"#).unwrap();
            let asked = Asked::new(&ask.text).unwrap();
            let answer = look(&paths, asked, ask, 1, &[], until).ok().unwrap();
            (answer.boards, answer.late)
        };
        let now = Instant::now();
        let late = vec!["attic".to_string(), "shed".to_string()];
        assert_eq!(look_until(now), (0, late));
        assert_eq!(
            look_until(now + Duration::from_secs(3600)),
            (2, Vec::<String>::new())
        );
    }
}
