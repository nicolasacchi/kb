//! When the operator last looked at a session, the same on every device
//! (`kb-term-looked/1`, one daemon-owned file).
//!
//! A page says when it was looked at and which turn it showed; every page then
//! knows what is new and what is still to be reviewed. The daemon keeps the
//! newest look per session, at most [`MAX_MARKS`] of them, and decides one thing
//! with it: what was looked at in the quiet hours is left out of the message at
//! their end ([`super::push`]).
//!
//! Routes (`/api/term-looked`, beside `/api/term-launches` and like it outside
//! `/api/terms/...`) are terminal-tier routes: every handler runs [`gate`] or
//! [`gate_read`] first. The store follows [`super::prompts`]: one daemon-wide
//! async lock held across the load-modify-write and the emit, the file IO on
//! the blocking pool, the whole mutation in one detached task.
//!
//! Looks commute (the newest one wins whatever the order), so a write needs no
//! `If-Match`. Taking one back names the look it takes back, and does nothing
//! once a later one is there. The file holds session ids, turn ids and times,
//! never text; ids are not logged.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use kb_core::paths::KbPaths;
use serde::{Deserialize, Serialize};

use super::prompts::{no_store, parse_body, problem, with_etag, write_private};
use crate::middleware::Identity;
use crate::state::KbHandles;
use crate::terminal::gate::{gate, gate_read};

/// The on-disk schema string.
pub const SCHEMA: &str = "kb-term-looked/1";
/// The sessions looked at last that are kept.
pub const MAX_MARKS: usize = 200;
/// A device's clock may be this far ahead. A look from further in the future
/// is taken as now: nothing would be new after it until then.
const AHEAD_MS: i64 = 5 * 60_000;

/// `urn:kb:errors:bad-look` — an id or a time is not valid (400).
pub(crate) const ERR_BAD_LOOK: &str = "urn:kb:errors:bad-look";
/// `urn:kb:errors:looked-corrupt` — the file is unreadable or has an unknown
/// schema; it is left untouched (500).
pub(crate) const ERR_LOOKED_CORRUPT: &str = "urn:kb:errors:looked-corrupt";
/// `urn:kb:errors:looked-io` — the file could not be read or written (500).
pub(crate) const ERR_LOOKED_IO: &str = "urn:kb:errors:looked-io";

// ---------------------------------------------------------------------------
// Wire + stored types
// ---------------------------------------------------------------------------

// (Plain comments, not doc comments: ts-rs would copy a doc comment into the
// generated TS files.)

// One look. `at`: epoch milliseconds. `turn`: the newest turn the conversation
// showed, null when the terminal's own screen was looked at.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermLook {
    pub session: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub at: i64,
    pub turn: Option<String>,
}

// The newest look of each session, oldest first.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct TermLookedList {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub rev: u64,
    pub looks: Vec<TermLook>,
}

// Take a look back: when the session's look is still the one of `at`, it is
// `was` again (null: it had none).
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermLookUndo {
    pub session: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub at: i64,
    pub was: Option<TermLook>,
}

// `POST` body. The looks are applied first.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermLookedWrite {
    #[serde(default)]
    pub looks: Vec<TermLook>,
    #[serde(default)]
    pub undo: Vec<TermLookUndo>,
}

// The `term.looked` SSE payload: the new revision. A client reads the list.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct TermLookedEvent {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub rev: u64,
}

// ---------------------------------------------------------------------------
// The store (sync; the handler holds the daemon-wide lock around it)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
struct Doc {
    schema: String,
    rev: u64,
    looks: Vec<TermLook>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StoreError {
    BadLook(&'static str),
    Corrupt,
    Io,
}

/// What [`apply`] did. `changed` is false when every look was older than the
/// one that is kept: no rev bump, no file write, no event.
#[derive(Debug)]
pub(crate) struct Applied {
    pub list: TermLookedList,
    pub changed: bool,
}

/// `^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$`, as the page checks it.
fn is_session(id: &str) -> bool {
    id.len() <= 128
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

/// `t-` and 1 to 12 hex digits: what `turn_id_from_uuid` gives.
fn is_turn(id: &str) -> bool {
    id.strip_prefix("t-").is_some_and(|hex| {
        (1..=12).contains(&hex.len()) && hex.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

fn check(mut look: TermLook, now_ms: i64) -> Result<TermLook, StoreError> {
    if !is_session(&look.session) {
        return Err(StoreError::BadLook("invalid session id"));
    }
    if look.at <= 0 {
        return Err(StoreError::BadLook("`at` must be a time in milliseconds"));
    }
    if look.turn.as_deref().is_some_and(|t| !is_turn(t)) {
        return Err(StoreError::BadLook("invalid turn id"));
    }
    if look.at > now_ms + AHEAD_MS {
        look.at = now_ms;
    }
    Ok(look)
}

fn load_doc(paths: &KbPaths) -> Result<Doc, StoreError> {
    let bytes = match std::fs::read(paths.term_looked_file()) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Doc {
                schema: SCHEMA.to_string(),
                rev: 0,
                looks: Vec::new(),
            })
        }
        Err(_) => {
            tracing::warn!("term-looked: file unreadable");
            return Err(StoreError::Io);
        }
    };
    match serde_json::from_slice::<Doc>(&bytes) {
        Ok(doc) if doc.schema == SCHEMA => Ok(doc),
        _ => {
            tracing::warn!("term-looked: file refused (corrupt or unknown schema), left untouched");
            Err(StoreError::Corrupt)
        }
    }
}

fn save_doc(paths: &KbPaths, doc: &Doc) -> Result<(), StoreError> {
    let bytes = serde_json::to_vec(doc).map_err(|_| StoreError::Io)?;
    write_private(&paths.term_looked_file(), &bytes).map_err(|_| {
        tracing::warn!("term-looked: file write failed");
        StoreError::Io
    })
}

pub(crate) fn read_list(paths: &KbPaths) -> Result<TermLookedList, StoreError> {
    let Doc { rev, looks, .. } = load_doc(paths)?;
    Ok(TermLookedList { rev, looks })
}

/// Put `look` in the place of the session's old one; `None` only removes it.
fn replace(looks: &mut Vec<TermLook>, session: &str, look: Option<TermLook>) {
    looks.retain(|l| l.session != session);
    looks.extend(look);
}

/// Apply one write whole, or refuse it whole. The CALLER holds the lock.
pub(crate) fn apply(
    paths: &KbPaths,
    write: TermLookedWrite,
    now_ms: i64,
) -> Result<Applied, StoreError> {
    if write.looks.len() > MAX_MARKS || write.undo.len() > MAX_MARKS {
        return Err(StoreError::BadLook("too many looks in one request"));
    }
    let mut doc = load_doc(paths)?;
    let kept = |looks: &[TermLook], session: &str| {
        looks.iter().find(|l| l.session == session).map(|l| l.at)
    };
    let before = doc.looks.clone();
    for look in write.looks {
        let look = check(look, now_ms)?;
        if kept(&doc.looks, &look.session).is_none_or(|at| at < look.at) {
            let session = look.session.clone();
            replace(&mut doc.looks, &session, Some(look));
        }
    }
    for undo in write.undo {
        let was = undo.was.map(|w| check(w, now_ms)).transpose()?;
        if was.as_ref().is_some_and(|w| w.session != undo.session) {
            return Err(StoreError::BadLook("`was` is of another session"));
        }
        if kept(&doc.looks, &undo.session) == Some(undo.at) {
            replace(&mut doc.looks, &undo.session, was);
        }
    }
    doc.looks
        .sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.session.cmp(&b.session)));
    let over = doc.looks.len().saturating_sub(MAX_MARKS);
    doc.looks.drain(..over);
    let changed = doc.looks != before;
    if changed {
        doc.rev += 1;
        save_doc(paths, &doc)?;
    }
    Ok(Applied {
        list: TermLookedList {
            rev: doc.rev,
            looks: doc.looks,
        },
        changed,
    })
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

fn list_response(list: &TermLookedList) -> Response<Body> {
    match serde_json::to_vec(list) {
        Ok(bytes) => {
            let json = [(header::CONTENT_TYPE, "application/json")];
            with_etag(no_store((json, bytes).into_response()), list.rev)
        }
        Err(_) => refused(StoreError::Io),
    }
}

fn refused(e: StoreError) -> Response<Body> {
    let internal = StatusCode::INTERNAL_SERVER_ERROR;
    match e {
        StoreError::BadLook(why) => {
            problem(ERR_BAD_LOOK, StatusCode::BAD_REQUEST, "Bad Request", why)
        }
        StoreError::Corrupt => problem(
            ERR_LOOKED_CORRUPT,
            internal,
            "Internal Server Error",
            "what was looked at is unreadable or has an unknown schema; the file was left untouched",
        ),
        StoreError::Io => problem(
            ERR_LOOKED_IO,
            internal,
            "Internal Server Error",
            "what was looked at could not be read or written",
        ),
    }
}

/// `GET /api/term-looked` — the newest look of each session.
pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    // A rename is atomic, so a reader never sees a torn file; no lock.
    let paths = Arc::clone(&state.paths);
    match tokio::task::spawn_blocking(move || read_list(&paths)).await {
        Ok(Ok(list)) => list_response(&list),
        Ok(Err(e)) => refused(e),
        Err(_) => refused(StoreError::Io),
    }
}

/// `POST /api/term-looked` — looks, and looks to take back; answers the list.
pub async fn write(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let parsed: TermLookedWrite = match parse_body(&body) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let owner = Arc::clone(&state);
    let task = tokio::spawn(async move {
        let guard = owner.terminals.looked_lock.lock().await;
        let paths = Arc::clone(&owner.paths);
        let now_ms = chrono::Utc::now().timestamp_millis();
        let joined = tokio::task::spawn_blocking(move || apply(&paths, parsed, now_ms)).await;
        let out = joined.unwrap_or(Err(StoreError::Io));
        if let Ok(applied) = &out {
            if applied.changed {
                let event = TermLookedEvent {
                    rev: applied.list.rev,
                };
                owner.bus.emit(
                    "term.looked",
                    serde_json::to_value(event).unwrap_or(serde_json::Value::Null),
                );
            }
        }
        drop(guard);
        out
    });
    match task.await.unwrap_or(Err(StoreError::Io)) {
        Ok(applied) => list_response(&applied.list),
        Err(e) => refused(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_766_500_000_000;

    fn paths() -> (tempfile::TempDir, KbPaths) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "looked");
        std::fs::create_dir_all(&paths.state).unwrap();
        (tmp, paths)
    }

    fn look(session: &str, at: i64) -> TermLook {
        TermLook {
            session: session.to_string(),
            at,
            turn: Some("t-0a1b2c".to_string()),
        }
    }

    fn looks(looks: Vec<TermLook>) -> TermLookedWrite {
        TermLookedWrite {
            looks,
            undo: Vec::new(),
        }
    }

    fn undo(session: &str, at: i64, was: Option<TermLook>) -> TermLookedWrite {
        TermLookedWrite {
            looks: Vec::new(),
            undo: vec![TermLookUndo {
                session: session.to_string(),
                at,
                was,
            }],
        }
    }

    #[test]
    fn the_newest_look_wins_in_whatever_order_they_come() {
        let (_tmp, paths) = paths();
        let a = apply(&paths, looks(vec![look("s1", 20), look("s2", 10)]), NOW).unwrap();
        assert!(a.changed);
        assert_eq!(a.list.rev, 1);
        let ids: Vec<&str> = a.list.looks.iter().map(|l| l.session.as_str()).collect();
        assert_eq!(ids, ["s2", "s1"], "oldest first");
        // The phone comes back with what it saw earlier.
        let b = apply(&paths, looks(vec![look("s1", 15), look("s2", 10)]), NOW).unwrap();
        assert!(!b.changed);
        assert_eq!(b.list.rev, 1);
        let c = apply(&paths, looks(vec![look("s2", 30)]), NOW).unwrap();
        assert_eq!(c.list.looks, [look("s1", 20), look("s2", 30)]);
        assert_eq!(read_list(&paths).unwrap().looks, c.list.looks);
    }

    #[test]
    fn a_look_is_taken_back_only_while_it_is_the_newest() {
        let (_tmp, paths) = paths();
        apply(&paths, looks(vec![look("s1", 10)]), NOW).unwrap();
        apply(&paths, looks(vec![look("s1", 20)]), NOW).unwrap();
        let back = apply(&paths, undo("s1", 20, Some(look("s1", 10))), NOW).unwrap();
        assert_eq!(back.list.looks, [look("s1", 10)]);
        // Somebody really looked in between: that stays.
        apply(&paths, looks(vec![look("s1", 40)]), NOW).unwrap();
        let late = apply(&paths, undo("s1", 20, None), NOW).unwrap();
        assert!(!late.changed);
        let none = apply(&paths, undo("s1", 40, None), NOW).unwrap();
        assert!(none.list.looks.is_empty());
    }

    #[test]
    fn a_clock_far_ahead_counts_as_now_and_a_little_ahead_is_kept() {
        let (_tmp, paths) = paths();
        let write = looks(vec![look("s1", NOW + 60_000), look("s2", NOW + 86_400_000)]);
        let list = apply(&paths, write, NOW).unwrap().list;
        assert_eq!(list.looks, [look("s2", NOW), look("s1", NOW + 60_000)]);
    }

    #[test]
    fn only_the_newest_are_kept() {
        let (_tmp, paths) = paths();
        for part in 0..3 {
            let write = (0..100).map(|n| look(&format!("s{part}-{n}"), part * 1000 + n + 1));
            apply(&paths, looks(write.collect()), NOW).unwrap();
        }
        let list = read_list(&paths).unwrap();
        assert_eq!(list.looks.len(), MAX_MARKS);
        assert_eq!(list.looks[0].session, "s1-0");
    }

    #[test]
    fn a_bad_one_refuses_the_whole_write_and_a_foreign_file_is_left_alone() {
        let (_tmp, paths) = paths();
        for bad in [
            look("", 1),
            look("a b", 1),
            look("-x", 1),
            look("s1", 0),
            TermLook {
                turn: Some("turn text".into()),
                ..look("s1", 1)
            },
        ] {
            let write = looks(vec![look("ok", 1), bad]);
            assert!(matches!(
                apply(&paths, write, NOW),
                Err(StoreError::BadLook(_))
            ));
        }
        assert!(matches!(
            apply(&paths, undo("s1", 5, Some(look("s2", 1))), NOW),
            Err(StoreError::BadLook(_))
        ));
        assert!(!paths.term_looked_file().exists());
        std::fs::write(paths.term_looked_file(), "{\"schema\":\"other/1\"}").unwrap();
        let out = apply(&paths, looks(vec![look("s1", 1)]), NOW);
        assert_eq!(out.unwrap_err(), StoreError::Corrupt);
        let text = std::fs::read_to_string(paths.term_looked_file()).unwrap();
        assert_eq!(text, "{\"schema\":\"other/1\"}");
    }

    #[test]
    fn the_event_says_the_revision_and_nothing_else() {
        let v = serde_json::to_value(TermLookedEvent { rev: 3 }).unwrap();
        let got: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(got, crate::routes::schema::TERM_LOOKED_KEYS);
    }
}
