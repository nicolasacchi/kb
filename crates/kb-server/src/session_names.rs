//! The names a person gave to sessions (`kb-session-names/1`, one daemon-owned
//! file `<state>/session-names.json`).
//!
//! A given name comes before every automatic one, wherever a session is shown or
//! searched, until it is taken back. It is kept by session id and nowhere else:
//! no transcript, capture or file of Claude Code or omp is written. It belongs
//! to that one conversation (all parts of a long one). A copy, a fork, a session
//! that continues another and a helper are other sessions and have no name until
//! somebody gives them one.
//!
//! `PUT /api/sessions/{session_id}/name` is the write, `GET` says what is kept
//! (a page shows a name, and not who made it). Renaming a terminal whose
//! session is verified goes through [`put`] too (`routes::terms::set_meta`), and
//! while a session runs in a terminal the two have one name.
//!
//! Who may rename: whoever may use `/api` (invariant #4). A name is metadata of
//! a session, like the tags of a document: it starts nothing and types nothing,
//! so the terminal tier's gate would only keep it from the session page of
//! somebody who has no terminals. Who gave it is written beside it. The reader
//! and guest Hosts have no such route and are shown automatic names only. The
//! CLI has no verb for it: the name is the person's, not an agent's.
//!
//! The names are held in memory; a file that cannot be read shows none, refuses
//! every write and is left as it is. A name never rides an event or a log.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use kb_core::find_words::{fold, Asked, Folded};
use kb_core::paths::KbPaths;
use kb_core::sessions::live::{scrub_line, LineScrub, NameSource};
use kb_core::storage::sqlite::SessionRow;
use serde::{Deserialize, Serialize};

use crate::middleware::{error_to_problem_json, Identity};
use crate::state::KbHandles;
use crate::terminal::gate::Problem;

/// The on-disk schema string.
pub const SCHEMA: &str = "kb-session-names/1";
/// The length of a name, as the runner cuts the name of a terminal.
pub const NAME_MAX_CHARS: usize = 40;
/// Names that are kept. One more is refused, none is dropped.
pub const MAX_NAMES: usize = 5000;
const MAX_BODY_BYTES: usize = 16 * 1024;

/// `urn:kb:errors:bad-session-name` — the name cannot be kept (400).
pub(crate) const ERR_BAD_NAME: &str = "urn:kb:errors:bad-session-name";
/// `urn:kb:errors:session-names-full` — [`MAX_NAMES`] are kept (409).
pub(crate) const ERR_NAMES_FULL: &str = "urn:kb:errors:session-names-full";
/// `urn:kb:errors:session-names-unreadable` — the file is unreadable or of an
/// unknown schema and was left untouched, or could not be written (500).
pub(crate) const ERR_NAMES_UNREADABLE: &str = "urn:kb:errors:session-names-unreadable";

// (Plain comments, not doc comments: ts-rs would copy a doc comment into the
// generated TS files.)

// `PUT /api/sessions/{session_id}/name`. An empty name takes the given one back.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionNameWrite {
    pub name: String,
}

// The name as it is kept; null when the automatic one is shown again.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionNameKept {
    pub session_id: String,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Given {
    name: String,
    /// Unix seconds.
    at: i64,
    /// The user who gave it.
    by: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Doc {
    schema: String,
    rev: u64,
    names: BTreeMap<String, Given>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NameError {
    /// It looks like a password or a key.
    Secret,
    Full,
    Unreadable,
}

impl NameError {
    /// What the person is told.
    pub(crate) fn sentence(&self) -> &'static str {
        match self {
            Self::Secret => "This looks like a password or a key. Choose other words.",
            Self::Full => "kb keeps 5000 names, and there is no room for one more.",
            Self::Unreadable => "The names could not be read or saved. Nothing was changed.",
        }
    }

    pub(crate) fn response(&self) -> Response<Body> {
        let (urn, status, title) = match self {
            Self::Secret => (ERR_BAD_NAME, StatusCode::BAD_REQUEST, "Bad Request"),
            Self::Full => (ERR_NAMES_FULL, StatusCode::CONFLICT, "Conflict"),
            Self::Unreadable => (
                ERR_NAMES_UNREADABLE,
                StatusCode::INTERNAL_SERVER_ERROR,
                "Internal Server Error",
            ),
        };
        Problem::response(urn, status, title, self.sentence().to_string())
    }
}

/// What `raw` is as a name: control, zero-width and text-direction characters
/// out, trimmed, cut at [`NAME_MAX_CHARS`]. `None` when nothing is left. The
/// runner cleans the name of a terminal the same way (`clean_label` in kb-term),
/// and so does the page (`cleanLabel` in `termPrefs.ts`).
fn clean(raw: &str) -> Option<String> {
    let blank = |c: char| c.is_whitespace() || c == '\u{feff}';
    let hidden = |c: char| {
        c.is_control()
            || matches!(
                c,
                '\u{61c}'
                    | '\u{200b}'..='\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
            )
    };
    let text: String = raw
        .chars()
        .filter(|c| !hidden(*c))
        .skip_while(|c| blank(*c))
        .take(NAME_MAX_CHARS)
        .collect();
    let text = text.trim_end_matches(blank);
    (!text.is_empty()).then(|| text.to_string())
}

/// `raw` as it would be kept, `None` for an empty one. Refused when the scrub
/// for secrets would change it: names are shown on every page and in messages.
pub(crate) fn checked(raw: &str) -> Result<Option<String>, NameError> {
    let one_line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    // The whole of it, before the cut: half a key is not seen as one.
    let whole = raw.chars().filter(|c| !c.is_control());
    let whole: String = whole.take(100 * NAME_MAX_CHARS).collect();
    match scrub_line(&whole, usize::MAX) {
        LineScrub::Empty => Ok(None),
        LineScrub::Text(t) if t == one_line(&whole) => Ok(clean(raw)),
        LineScrub::Text(_) | LineScrub::Secret => Err(NameError::Secret),
    }
}

/// The given names at one moment.
#[derive(Debug, Default)]
pub struct GivenNames {
    names: BTreeMap<String, Given>,
}

impl GivenNames {
    /// The name of a session. `segment_of`: the session it is a later part of,
    /// whose name is that of all its parts.
    pub fn of(&self, session_id: &str, segment_of: Option<&str>) -> Option<&str> {
        let whole = segment_of.unwrap_or(session_id);
        self.names.get(whole).map(|g| g.name.as_str())
    }

    /// The name of a session that runs.
    pub fn of_live(&self, session_id: &str) -> Option<&str> {
        self.of(session_id, None)
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// Put the given name in the place of the title a session came with, for
    /// what names sessions by their title.
    pub fn put_on(&self, row: &mut SessionRow) {
        self.put_on_title(&row.session_id, row.segment_of.as_deref(), &mut row.title);
    }

    /// [`Self::put_on`] for a row of another kind.
    pub fn put_on_title(
        &self,
        session_id: &str,
        segment_of: Option<&str>,
        title: &mut Option<String>,
    ) {
        if let Some(name) = self.of(session_id, segment_of) {
            *title = Some(name.to_string());
        }
    }

    /// Put the given name before every other in the ladder of a session that runs.
    pub fn put_first(&self, session_id: &str, rungs: &mut Vec<(NameSource, String)>) -> bool {
        let Some(name) = self.of_live(session_id) else {
            return false;
        };
        rungs.insert(0, (NameSource::Operator, name.to_string()));
        true
    }

    /// The sessions whose given name has what was asked: the whole phrase, or
    /// every word.
    pub fn found(&self, asked: &Asked) -> Vec<String> {
        self.ids(|name| {
            let name = Folded::new(name);
            asked.phrase_in(&name).is_some() || asked.all_in(&name)
        })
    }

    /// The sessions whose given name contains `typed`, big or small letters and
    /// accents aside.
    pub fn containing(&self, typed: &str) -> Vec<String> {
        let typed = fold(typed.trim());
        if typed.is_empty() {
            return Vec::new();
        }
        self.ids(|name| fold(name).contains(&typed))
    }

    fn ids(&self, wanted: impl Fn(&str) -> bool) -> Vec<String> {
        let found = self.names.iter().filter(|(_, g)| wanted(&g.name));
        found.map(|(sid, _)| sid.clone()).collect()
    }

    #[cfg(test)]
    pub(crate) fn test(names: &[(&str, &str)]) -> Self {
        let given = |name: &str| Given {
            name: name.to_string(),
            at: 0,
            by: "operator".to_string(),
        };
        let names = names.iter().map(|(s, n)| (s.to_string(), given(n)));
        Self {
            names: names.collect(),
        }
    }
}

fn load(paths: &KbPaths) -> Result<Doc, NameError> {
    let bytes = match std::fs::read(paths.session_names_file()) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Doc {
                schema: SCHEMA.to_string(),
                rev: 0,
                names: BTreeMap::new(),
            })
        }
        Err(_) => {
            tracing::warn!("session names: file unreadable");
            return Err(NameError::Unreadable);
        }
    };
    match serde_json::from_slice::<Doc>(&bytes) {
        Ok(doc) if doc.schema == SCHEMA => Ok(doc),
        _ => {
            tracing::warn!(
                "session names: file refused (corrupt or unknown schema), left as it is"
            );
            Err(NameError::Unreadable)
        }
    }
}

/// Keep `name` for `session_id`, or take it back with `None`. `None` when it is
/// so already and nothing was written. The CALLER holds the lock.
fn apply(
    paths: &KbPaths,
    session_id: &str,
    name: Option<String>,
    by: &str,
    now: i64,
) -> Result<Option<GivenNames>, NameError> {
    let mut doc = load(paths)?;
    if doc.names.get(session_id).map(|g| &g.name) == name.as_ref() {
        return Ok(None);
    }
    match name {
        Some(name) => {
            if doc.names.len() >= MAX_NAMES && !doc.names.contains_key(session_id) {
                return Err(NameError::Full);
            }
            let by = by.to_string();
            let given = Given { name, at: now, by };
            doc.names.insert(session_id.to_string(), given);
        }
        None => {
            doc.names.remove(session_id);
        }
    }
    doc.rev += 1;
    let bytes = serde_json::to_vec(&doc).map_err(|_| NameError::Unreadable)?;
    kb_core::fsx::write_atomic_private(&paths.session_names_file(), &bytes).map_err(|_| {
        tracing::warn!("session names: file write failed");
        NameError::Unreadable
    })?;
    Ok(Some(GivenNames { names: doc.names }))
}

/// The file's lock and what it says.
pub struct SessionNames {
    lock: tokio::sync::Mutex<()>,
    seen: RwLock<Arc<GivenNames>>,
}

impl SessionNames {
    pub(crate) fn open(paths: &KbPaths) -> Self {
        let names = load(paths).map(|doc| doc.names).unwrap_or_default();
        Self {
            lock: tokio::sync::Mutex::new(()),
            seen: RwLock::new(Arc::new(GivenNames { names })),
        }
    }

    /// The names as they are now. No file is read.
    pub fn seen(&self) -> Arc<GivenNames> {
        Arc::clone(&self.seen.read().unwrap_or_else(|e| e.into_inner()))
    }
}

/// Keep `name` (from [`checked`]) for the session, or take it back, and tell the
/// pages. The whole of it in one detached task: a request that goes away leaves
/// no half.
pub(crate) async fn put(
    state: &Arc<KbHandles>,
    session_id: &str,
    name: Option<String>,
    by: &str,
) -> Result<(), NameError> {
    let owner = Arc::clone(state);
    let (sid, by) = (session_id.to_string(), by.to_string());
    let task = tokio::spawn(async move {
        let _guard = owner.session_names.lock.lock().await;
        let paths = Arc::clone(&owner.paths);
        let now = chrono::Utc::now().timestamp();
        let id = sid.clone();
        let done = tokio::task::spawn_blocking(move || apply(&paths, &id, name, &by, now)).await;
        if let Some(names) = done.unwrap_or(Err(NameError::Unreadable))? {
            let seen = &owner.session_names.seen;
            *seen.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(names);
            // The links name the sessions at their ends.
            owner.terminals.links.touch();
            owner
                .bus
                .emit("session.named", serde_json::json!({ "session_id": sid }));
        }
        Ok::<(), NameError>(())
    });
    task.await.unwrap_or(Err(NameError::Unreadable))
}

/// The id a name is kept under: that of the whole conversation when `session_id`
/// is a later part of one. `None` for a session kb does not know.
async fn whole_id(state: &Arc<KbHandles>, session_id: &str) -> Option<String> {
    match crate::routes::sessions::lookup_session(state, session_id).await {
        Some(row) => Some(row.logical_key().to_string()),
        None => state.live_registry.row_of(session_id).map(|r| r.session_id),
    }
}

fn unknown() -> Response<Body> {
    let why = kb_core::Error::NotFound("kb does not know this session".to_string());
    error_to_problem_json(&why)
}

/// `GET /api/sessions/{session_id}/name`.
pub async fn read(
    State(state): State<Arc<KbHandles>>,
    Path(session_id): Path<String>,
) -> Response<Body> {
    let Some(session_id) = whole_id(&state, &session_id).await else {
        return unknown();
    };
    let names = state.session_names.seen();
    let name = names.of_live(&session_id).map(str::to_string);
    Json(SessionNameKept { session_id, name }).into_response()
}

/// `PUT /api/sessions/{session_id}/name`.
pub async fn write(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    let refuse = |why: &str| error_to_problem_json(&kb_core::Error::BadRequest(why.to_string()));
    if body.len() > MAX_BODY_BYTES {
        return refuse("request body over 16 KiB");
    }
    let Ok(asked) = serde_json::from_slice::<SessionNameWrite>(&body) else {
        return refuse("send {\"name\": \"…\"}; an empty name takes the given one back");
    };
    let name = match checked(&asked.name) {
        Ok(name) => name,
        Err(e) => return e.response(),
    };
    let Some(session_id) = whole_id(&state, &session_id).await else {
        return unknown();
    };
    if let Err(e) = put(&state, &session_id, name.clone(), &identity.user).await {
        return e.response();
    }
    // Its terminal has the same name, where the caller may touch a terminal.
    let gate = crate::terminal::gate::gate(&state, &headers, &identity);
    if gate.await.is_ok() {
        let label = name.as_deref().unwrap_or_default();
        match state.live_registry.bound_term_ignoring_silence(&session_id) {
            Some(term) => crate::routes::terms::name_terminal(&state, &term, label).await,
            None => {
                crate::routes::terms::name_ended_terminal(&state, &session_id, label).await;
            }
        }
    }
    Json(SessionNameKept { session_id, name }).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (tempfile::TempDir, KbPaths) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "names");
        std::fs::create_dir_all(&paths.state).unwrap();
        (tmp, paths)
    }

    fn give(paths: &KbPaths, sid: &str, name: &str) -> Result<Option<GivenNames>, NameError> {
        apply(paths, sid, checked(name)?, "ada", 7)
    }

    // The table of `clean_label` in kb-term: a terminal and its session show the
    // same name.
    #[test]
    fn a_name_is_cleaned_like_the_name_of_a_terminal() {
        for (raw, want) in [
            ("release", Some("release")),
            ("  two words \n", Some("two words")),
            ("a\tb\nc\u{0}\u{7f}\u{85}d", Some("abcd")),
            ("\u{202e}gpj\u{2066}.exe\u{200b}", Some("gpj.exe")),
            ("\u{61c}rtl", Some("rtl")),
            ("\u{feff} mark \u{feff}", Some("mark")),
            ("日本 🎉", Some("日本 🎉")),
            ("", None),
            (" \t\u{200d}\n ", None),
        ] {
            assert_eq!(clean(raw).as_deref(), want, "{raw:?}");
            assert_eq!(checked(raw), Ok(want.map(str::to_string)), "{raw:?}");
        }
        let long = "é".repeat(NAME_MAX_CHARS + 5);
        assert_eq!(clean(&long), Some("é".repeat(NAME_MAX_CHARS)));
        let blank_at_the_cut = format!("{} tail", "x".repeat(NAME_MAX_CHARS - 1));
        let cut = "x".repeat(NAME_MAX_CHARS - 1);
        assert_eq!(clean(&blank_at_the_cut), Some(cut));
    }

    #[test]
    fn what_looks_like_a_key_is_no_name() {
        let key = format!("ghp_{}", "a1B2".repeat(9));
        assert_eq!(checked(&key), Err(NameError::Secret));
        // Also where the cut would leave only half of it.
        let late = format!("{} {key}", "w".repeat(30));
        assert_eq!(checked(&late), Err(NameError::Secret));
    }

    #[test]
    fn a_name_stays_in_the_file_until_it_is_taken_back() {
        let (_tmp, paths) = paths();
        assert!(give(&paths, "s1", "Garden plan").unwrap().is_some());
        assert!(give(&paths, "s1", "Garden plan").unwrap().is_none());
        assert!(give(&paths, "s2", "Taxes").unwrap().is_some());
        let again = SessionNames::open(&paths).seen();
        assert_eq!(again.of_live("s1"), Some("Garden plan"));
        assert_eq!(again.of_live("s2"), Some("Taxes"));
        let doc = load(&paths).unwrap();
        assert_eq!((doc.rev, doc.names["s1"].by.as_str()), (2, "ada"));

        assert!(give(&paths, "s1", "  ").unwrap().is_some());
        let again = SessionNames::open(&paths).seen();
        assert_eq!(again.of_live("s1"), None);
        assert_eq!(again.of_live("s2"), Some("Taxes"));
        assert!(give(&paths, "s1", "").unwrap().is_none());
    }

    #[test]
    fn a_file_kb_cannot_read_is_left_as_it_is() {
        let (_tmp, paths) = paths();
        for text in [
            "{\"schema\":\"kb-session-names/9\",\"rev\":1,\"names\":{}}",
            "{",
        ] {
            std::fs::write(paths.session_names_file(), text).unwrap();
            assert!(SessionNames::open(&paths).seen().is_empty());
            let refused = give(&paths, "s1", "x").unwrap_err();
            assert_eq!(refused, NameError::Unreadable);
            let kept = std::fs::read_to_string(paths.session_names_file()).unwrap();
            assert_eq!(kept, text);
        }
    }

    #[test]
    fn one_name_too_many_is_refused_and_none_is_lost() {
        let (_tmp, paths) = paths();
        let one = |i: usize| (format!("s{i}"), "n".to_string());
        let full: Vec<(String, String)> = (0..MAX_NAMES).map(one).collect();
        let full: Vec<(&str, &str)> = full.iter().map(|(s, n)| (&**s, &**n)).collect();
        let doc = Doc {
            schema: SCHEMA.to_string(),
            rev: 1,
            names: GivenNames::test(&full).names,
        };
        let bytes = serde_json::to_vec(&doc).unwrap();
        std::fs::write(paths.session_names_file(), bytes).unwrap();
        assert_eq!(give(&paths, "new", "x").unwrap_err(), NameError::Full);
        // Another name for one that has one is no more names.
        let names = give(&paths, "s0", "other").unwrap().unwrap();
        assert_eq!(names.names.len(), MAX_NAMES);
        assert_eq!(names.of_live("s0"), Some("other"));
    }

    #[test]
    fn all_parts_have_the_name_and_no_other_session() {
        let names = GivenNames::test(&[("s1", "Garden plan")]);
        assert_eq!(names.of("s1-p02", Some("s1")), Some("Garden plan"));
        assert_eq!(names.of("s1-fork", None), None);
        let mut title = Some("what the program called it".to_string());
        names.put_on_title("s1-fork", None, &mut title);
        assert_eq!(title.as_deref(), Some("what the program called it"));
        names.put_on_title("s1", None, &mut title);
        assert_eq!(title.as_deref(), Some("Garden plan"));
    }

    #[test]
    fn a_given_name_is_the_first_rung() {
        let names = GivenNames::test(&[("s1", "Garden plan")]);
        let native = || vec![(NameSource::Native, "set later".to_string())];
        let mut rungs = native();
        assert!(names.put_first("s1", &mut rungs));
        assert_eq!(rungs[0], (NameSource::Operator, "Garden plan".to_string()));
        assert_eq!(rungs[1..], native());
        assert!(!names.put_first("s2", &mut rungs));
    }

    #[test]
    fn a_session_is_found_by_its_given_name() {
        let names = GivenNames::test(&[("a", "Città d'arte"), ("b", "Garden plan")]);
        let found = |typed: &str| names.found(&Asked::new(typed).unwrap());
        assert_eq!(found("citta"), ["a"]);
        assert_eq!(found("plan garden"), ["b"]);
        assert_eq!(found("plan b"), Vec::<String>::new());
        assert_eq!(names.containing("DEN PL"), ["b"]);
        assert_eq!(names.containing("  "), Vec::<String>::new());
    }
}
