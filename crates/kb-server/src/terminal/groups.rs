//! Named groups of terminals (`kb-groups/1`, one daemon-owned file).
//!
//! A terminal stands under its project, or in one group with a name of its own
//! that crosses projects and folders. The one rule: **the operator can always
//! change a place; everything else may only fill an empty one.** A place is empty
//! when nobody ever chose. "By project" is a choice too and is stored as one
//! (`group: null`), so neither an agent nor inheritance fills it again.
//!
//! Two lanes, and the ROUTE says who did it, never a field of a body:
//!
//! - an agent ([`join`], [`make`]), with the daemon's ordinary login like
//!   [`super::tell`]: its own terminal, once, only into an empty place. The
//!   terminal's verified session is the caller; a session id that differs from it,
//!   or that nothing confirms, is refused. These routes start, type and read
//!   nothing in a terminal.
//! - the operator ([`add`], [`place`], [`patch`]): terminal-tier routes with
//!   [`gate`] as their first statement. This stops mistakes. It is no wall between
//!   programs on the same machine.
//!
//! A group an agent made gets a heading of its own only once two sessions or
//! terminals stand in it or the operator keeps it ([`Doc::has_heading`]), and it
//! is closed by itself when nothing in it runs or waits any more ([`tidy`]). One
//! the operator made or kept is never closed by kb.
//!
//! Inheritance is a copy made once: [`inherit`] at a launch, [`bound`] when a
//! session is bound to a terminal. Moving the parent later moves no child.
//!
//! The store follows [`super::ideas`]: one daemon-wide async lock around load,
//! change, write and event, the file IO on the blocking pool, the whole mutation in
//! one detached task. Names are never logged and never in an event or a problem
//! `detail`. Nothing here ranks, orders or filters a search or a recall.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Path as AxPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use kb_core::invisible::is_format_char;
use kb_core::paths::KbPaths;
use kb_core::sessions::live::{NotALine, ToldLine};
use kb_core::terminal_pause::ledger::{Folded, TermRecord};
use kb_core::terminal_pause::wire::TermEndReason;
use serde::{Deserialize, Serialize};
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

use super::binding::is_valid_term_id;
use super::prompts::{
    bad_request, is_minted_id, mint_id, no_store, parse_body, problem, write_private,
};
use super::wire::RunnerRequest;
use super::{open_terms, pause, rebind, tell};
use crate::middleware::Identity;
use crate::routes::terms::{parse_term_items, plain_token, TermItem};
use crate::state::KbHandles;
use crate::terminal::gate::gate;

/// The on-disk schema string.
pub const SCHEMA: &str = "kb-groups/1";
/// Longest name, in characters.
pub const MAX_NAME_CHARS: usize = 40;
/// Most groups that are open.
pub const MAX_OPEN: usize = 20;
/// With so many open an agent makes no more: the rest is the operator's.
pub const MAX_OPEN_FOR_AGENTS: usize = 12;
/// Most sessions whose place is kept.
const MAX_SESSIONS: usize = 10_000;
/// What was written this shortly before a list of the runner is not judged by it:
/// the list may be from before the terminal.
const FRESH_SECS: i64 = 60;
const ID_PREFIX: &str = "g_";

/// `urn:kb:errors:bad-group-name` — not a name (400).
const ERR_BAD_NAME: &str = "urn:kb:errors:bad-group-name";
/// `urn:kb:errors:group-secret` — the scrub found a secret in the name (422).
const ERR_SECRET: &str = "urn:kb:errors:group-secret";
/// `urn:kb:errors:group-not-found` — no such group, or none of that name is open;
/// `open` has the names that are (404).
const ERR_NOT_FOUND: &str = "urn:kb:errors:group-not-found";
/// `urn:kb:errors:group-closed` — it is closed (409).
const ERR_CLOSED: &str = "urn:kb:errors:group-closed";
/// `urn:kb:errors:group-placed` — the terminal has a place already; `place` says
/// which and by whom (409).
const ERR_PLACED: &str = "urn:kb:errors:group-placed";
/// `urn:kb:errors:group-not-confirmed` — kb cannot confirm that the command comes
/// from the session in that terminal (409).
const ERR_NOT_CONFIRMED: &str = "urn:kb:errors:group-not-confirmed";
/// `urn:kb:errors:group-made-already` — this session made one before (409).
const ERR_MADE_ALREADY: &str = "urn:kb:errors:group-made-already";
/// `urn:kb:errors:group-near` — `near` has open ones with almost that name (409).
const ERR_NEAR: &str = "urn:kb:errors:group-near";
/// `urn:kb:errors:groups-full` — too many are open (409).
const ERR_FULL: &str = "urn:kb:errors:groups-full";
/// `urn:kb:errors:group-exists` — another group has that name (409).
const ERR_EXISTS: &str = "urn:kb:errors:group-exists";
/// `urn:kb:errors:group-busy` — `busy` terminals in it run or wait (409).
const ERR_BUSY: &str = "urn:kb:errors:group-busy";
/// `urn:kb:errors:group-runner-unavailable` — which terminals run is not known, so
/// it was not closed (503).
const ERR_RUNNER: &str = "urn:kb:errors:group-runner-unavailable";
/// `urn:kb:errors:groups-corrupt` — the file is unreadable or has an unknown
/// schema; it is left untouched (500).
const ERR_CORRUPT: &str = "urn:kb:errors:groups-corrupt";
/// `urn:kb:errors:groups-io` — the file could not be read or written (500).
const ERR_IO: &str = "urn:kb:errors:groups-io";

// ---------------------------------------------------------------------------
// Wire types
// ---------------------------------------------------------------------------

// (Plain comments, not doc comments: ts-rs would copy a doc comment into the
// generated TS files.)

// Who put a terminal where it stands: the operator on the page, a `kb group`
// command, or the session it goes on from.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GroupBy {
    You,
    Command,
    Inherited,
}

// Who made a group that the operator did not make.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupMadeBy {
    pub by: GroupBy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub session: Option<String>,
}

// `used_unix`: when a terminal was put in it last. `made_by`: absent for one the
// operator made. `kept`: the operator took over one an agent made. `heading`: it
// is drawn as a heading; otherwise its rows stay under their project.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct NamedGroup {
    pub id: String,
    pub name: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub created_unix: i64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub used_unix: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub closed_unix: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub made_by: Option<GroupMadeBy>,
    pub kept: bool,
    pub heading: bool,
}

impl std::fmt::Debug for NamedGroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NamedGroup")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

// Where a terminal or a session stands. `group` null: by project, because somebody
// chose that. `from`: the session an inherited place is from.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct GroupPlace {
    pub group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub name: Option<String>,
    pub by: GroupBy,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub harness: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub at_unix: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub from: Option<String>,
}

impl std::fmt::Debug for GroupPlace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GroupPlace")
            .field("group", &self.group)
            .field("by", &self.by)
            .finish_non_exhaustive()
    }
}

// The terminal that was asked about. `place` is absent while its place is empty.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct GroupHere {
    pub term: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub place: Option<GroupPlace>,
}

// The open ones by name, then the closed ones, the last closed first. `here`: for
// `?term=`. `of_session`: for `?session=`, absent while its place is empty.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct GroupList {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub rev: u64,
    pub groups: Vec<NamedGroup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub here: Option<GroupHere>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub of_session: Option<GroupPlace>,
}

// `POST /api/groups/join` body: the terminal the command runs in and, when its
// environment has it, the session.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupJoin {
    pub term: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub session: Option<String>,
    pub name: String,
}

// `POST /api/groups/new` body. `anyway`: also when an open one has almost that name.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupNew {
    pub term: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub session: Option<String>,
    pub name: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub anyway: bool,
}

// `joined`: also when `new` was given the name of an open one.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GroupResult {
    Made,
    Joined,
    Already,
}

// The answer to `join` and `new`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct GroupJoined {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub rev: u64,
    pub result: GroupResult,
    pub group: NamedGroup,
}

// One of the two: a terminal (with the session in it), or a session.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupTarget {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub term: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub session: Option<String>,
}

// `POST /api/groups` body. `place`: who goes into it at once.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupAdd {
    pub name: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub place: Option<GroupTarget>,
}

// `POST /api/groups/place` body: one of `term` and `session`, and where it goes;
// null: by project.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupMove {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub term: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub session: Option<String>,
    // Named, so that a body without it is no "by project".
    #[serde(deserialize_with = "nullable")]
    pub group: Option<String>,
}

// `PATCH /api/groups/{id}` body. `open: false` closes it, `keep: true` takes over
// one an agent made.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupPatch {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub name: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub open: Option<bool>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub keep: Option<bool>,
}

// The answer to a change on the page. `group`: the one it was about, absent when
// it is by project now or the group is gone. `ended`: after a close, the terminals
// in it that ended and are still in the list.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct GroupChanged {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub rev: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub group: Option<NamedGroup>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<Vec<String>>", optional))]
    pub ended: Vec<String>,
}

// A refusal: a problem body with what a sentence about it needs.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct GroupRefusal {
    #[serde(rename = "type")]
    pub urn: &'static str,
    pub title: &'static str,
    pub status: u16,
    pub detail: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub open: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub near: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub place: Option<GroupPlace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub busy: Option<u32>,
}

/// A field that may be `null` and must be there.
fn nullable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(d)
}

// ---------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------

/// Why a text is no name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotAName {
    Bad,
    Secret,
}

/// The one rule for a name. It goes into the start text of agents and, in double
/// quotes, into the commands they run, so the signs are an allow list: letters of
/// any script, digits, spaces and `- & . , / ' + ( )`.
fn check_name(raw: &str) -> Result<String, NotAName> {
    match ToldLine::parse(raw, 0) {
        Ok(_) => {}
        Err(NotALine::Secret) => return Err(NotAName::Secret),
        Err(_) => return Err(NotAName::Bad),
    }
    let name: String = raw.trim().nfc().collect();
    let sign = |c: char| " -&.,/'+()".contains(c);
    // Some marks and letters show nothing, the variation selectors among them.
    let shows = |c: char| (c.is_alphanumeric() || is_combining_mark(c)) && !is_format_char(c);
    let fits = |c: char| shows(c) || sign(c);
    if !name.chars().all(fits) {
        return Err(NotAName::Bad);
    }
    let parts: Vec<&str> = name.split(' ').filter(|w| !w.is_empty()).collect();
    let name = parts.join(" ");
    let long = name.chars().count() > MAX_NAME_CHARS;
    let first = name.chars().next();
    if long || first.is_none_or(|c| c == '-' || is_combining_mark(c)) || fold(&name).is_empty() {
        return Err(NotAName::Bad);
    }
    Ok(name)
}

/// The words of a name without case, accents and signs.
fn words(name: &str) -> Vec<String> {
    let plain: String = name
        .nfd()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .flat_map(char::to_lowercase)
        .map(|c| {
            if c.is_alphanumeric() || is_combining_mark(c) {
                c
            } else {
                ' '
            }
        })
        .collect();
    plain.split_whitespace().map(str::to_string).collect()
}

/// What two names are compared by: equal means the same group.
fn fold(name: &str) -> String {
    words(name).concat()
}

/// Words that say nothing about what a group is for, in the two languages the
/// names are mostly in.
const NO_MEANING: [&str; 38] = [
    "and", "for", "the", "with", "from", "into", "new", "old", "fix", "work", "works", "task",
    "tasks", "project", "projects", "group", "session", "sessions", "app", "site", "page", "pages",
    "test", "tests", "code", "things", "stuff", "per", "con", "della", "delle", "dei", "nuovo",
    "nuova", "lavoro", "progetto", "gruppo", "sito",
];

/// How many letters have to be added, taken off or changed.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let changed = corner + usize::from(ca != *cb);
            corner = row[j + 1];
            row[j + 1] = changed.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// Almost the same word: one other letter in four, two in eight. Of two that begin
/// with the same four, half may differ, up to three ("corpus" and "corpora").
fn alike(a: &str, b: &str) -> bool {
    let shorter = a.chars().count().min(b.chars().count());
    let begins = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    let slack = match shorter {
        0..=3 => 0,
        6.. if begins >= 4 => (shorter / 2).min(3),
        4..=7 => 1,
        _ => 2,
    };
    distance(a, b) <= slack
}

/// Whether somebody who types `a` may mean the group `b`: a word with a meaning in
/// both, or a small difference in spelling.
fn is_near(a: &str, b: &str) -> bool {
    let tells = |w: &String| w.chars().count() >= 3 && !NO_MEANING.contains(&w.as_str());
    let (wa, wb) = (words(a), words(b));
    let shared = (wa.iter().filter(|w| tells(w)))
        .any(|x| wb.iter().filter(|w| tells(w)).any(|y| alike(x, y)));
    shared || alike(&wa.concat(), &wb.concat())
}

// ---------------------------------------------------------------------------
// The store (sync; the caller holds the daemon-wide lock around a change)
// ---------------------------------------------------------------------------

#[derive(Clone, Serialize, Deserialize)]
struct Group {
    id: String,
    name: String,
    created_unix: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    closed_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    made_by: Option<GroupMadeBy>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    kept: bool,
}

impl Group {
    fn is_open(&self) -> bool {
        self.closed_unix.is_none()
    }

    /// The operator made it or took it over.
    fn is_the_operators(&self) -> bool {
        self.made_by.is_none() || self.kept
    }

    /// The operator took it over: from now on it is theirs.
    fn keep(&mut self) -> bool {
        let new = !self.is_the_operators();
        self.kept |= new;
        new
    }
}

/// A choice that was made. `group` none: by project.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Place {
    group: Option<String>,
    by: GroupBy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    harness: Option<String>,
    at_unix: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<String>,
}

impl Place {
    fn new(group: Option<String>, by: GroupBy, now: i64) -> Self {
        Self {
            group,
            by,
            harness: None,
            at_unix: now,
            from: None,
        }
    }

    fn is_in(&self, group: &str) -> bool {
        self.group.as_deref() == Some(group)
    }

    /// The copy a session or terminal gets that goes on from `from`.
    fn inherited(&self, from: &str, now: i64) -> Self {
        Self {
            from: Some(from.to_string()),
            ..Self::new(self.group.clone(), GroupBy::Inherited, now)
        }
    }
}

/// `term`: the terminal it was in last.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SessionPlace {
    #[serde(flatten)]
    place: Place,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    term: Option<String>,
}

/// `session`: the last one bound to it; none before the first, and for a plain
/// shell. `written_unix`: when this entry was, whatever the choice's own time.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct TermPlace {
    #[serde(flatten)]
    place: Place,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<String>,
    written_unix: i64,
}

/// The whole file. A session's own entry is the truth; the one of its terminal
/// covers the time before a session is known, plain shells, `/clear` and rows whose
/// session is over. An empty place is not written.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Doc {
    schema: String,
    rev: u64,
    #[serde(default)]
    groups: Vec<Group>,
    #[serde(default)]
    sessions: BTreeMap<String, SessionPlace>,
    #[serde(default)]
    terms: BTreeMap<String, TermPlace>,
}

#[derive(Debug, PartialEq, Eq)]
enum StoreError {
    BadName,
    Secret,
    /// The names that are open.
    NotFound(Vec<String>),
    Closed,
    Placed(GroupPlace),
    NotConfirmed,
    MadeAlready,
    Near(Vec<String>),
    /// `true`: only for an agent.
    Full(bool),
    Exists,
    Busy(u32),
    Runner,
    Corrupt,
    Io,
}

impl From<NotAName> for StoreError {
    fn from(why: NotAName) -> Self {
        match why {
            NotAName::Bad => StoreError::BadName,
            NotAName::Secret => StoreError::Secret,
        }
    }
}

/// Who asks in the agent lane, as the daemon knows it.
#[derive(Clone)]
struct Caller {
    term: String,
    session: Option<String>,
    harness: Option<String>,
}

/// What the operator moves; at least one of the two is there.
#[derive(Clone)]
struct Target {
    term: Option<String>,
    session: Option<String>,
}

/// One terminal a list shows now.
struct RowNow {
    term: String,
    session: Option<String>,
    /// It runs, is paused, does not answer, or waits after a restart.
    stands: bool,
}

/// What the runner and the pause ledger list. An entry written at `sure_before` or
/// later is not judged by it.
struct Rows {
    sure_before: i64,
    rows: Vec<RowNow>,
}

/// One mutation.
enum Op {
    Join(Caller, String),
    Make {
        who: Caller,
        name: String,
        anyway: bool,
    },
    Add(String, Option<Target>),
    Move(Target, Option<String>),
    Patch {
        id: String,
        ask: GroupPatch,
        /// For a close.
        rows: Option<Rows>,
    },
    /// The operator started a terminal in a group; `session`: the one that runs
    /// again in it.
    StartedIn {
        term: String,
        session: Option<String>,
        group: String,
    },
    /// A terminal starts that goes on from a session.
    Inherit {
        from: String,
        term: String,
    },
    /// A paused or ended terminal runs again.
    RunsAgain(String),
    /// A session is bound to a terminal.
    Bound {
        session: String,
        term: String,
    },
    Tidy(Rows),
}

/// What a mutation did. `changed` is false for a no-op: no write, no event.
#[derive(Default)]
struct Applied {
    changed: bool,
    group: Option<String>,
    result: Option<GroupResult>,
    ended: Vec<String>,
}

impl Doc {
    fn empty() -> Self {
        Self {
            schema: SCHEMA.to_string(),
            rev: 0,
            groups: Vec::new(),
            sessions: BTreeMap::new(),
            terms: BTreeMap::new(),
        }
    }

    fn group(&self, id: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    fn group_mut(&mut self, id: &str) -> Result<&mut Group, StoreError> {
        let open = self.open_names();
        let found = self.groups.iter_mut().find(|g| g.id == id);
        found.ok_or(StoreError::NotFound(open))
    }

    /// The group whose name reads the same.
    fn named(&self, name: &str) -> Option<&Group> {
        let name = fold(name);
        let same = |g: &&Group| !name.is_empty() && fold(&g.name) == name;
        self.groups.iter().find(same)
    }

    fn open(&self) -> impl Iterator<Item = &Group> {
        self.groups.iter().filter(|g| g.is_open())
    }

    fn open_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.open().map(|g| g.name.clone()).collect();
        names.sort_by_key(|n| fold(n));
        names
    }

    /// Where a terminal stands: the session's own entry first, then the
    /// terminal's. `None`: nobody chose, so by project.
    fn place_of(&self, session: Option<&str>, term: Option<&str>) -> Option<&Place> {
        let own = session.and_then(|s| self.sessions.get(raw_session(s)));
        let own = own.map(|s| &s.place);
        own.or_else(|| Some(&self.terms.get(term?)?.place))
    }

    /// The sessions that stand in `group`, by their raw ids: those with a place
    /// of their own in it, and those that have none and whose terminal is in it.
    fn sessions_in(&self, group: &str) -> Vec<String> {
        let own = (self.sessions.iter())
            .filter(|(_, s)| s.place.is_in(group))
            .map(|(sid, _)| sid.clone());
        let by_term = (self.terms.values())
            .filter(|t| t.place.is_in(group))
            .filter_map(|t| t.session.clone())
            .filter(|sid| !self.sessions.contains_key(sid));
        let all: BTreeSet<String> = own.chain(by_term).collect();
        all.into_iter().collect()
    }

    /// How many sessions or terminals stand in it. One terminal counts once,
    /// however many sessions it had, and so does a session that changed terminals.
    fn members(&self, group: &str) -> usize {
        let in_it = |p: &Place| p.is_in(group);
        let of_session = |sid: &str| {
            let term = self.sessions.get(sid)?.term.clone();
            Some(term.unwrap_or_else(|| sid.to_string()))
        };
        let sessions = (self.sessions.iter())
            .filter(|(_, s)| in_it(&s.place))
            .filter_map(|(sid, _)| of_session(sid));
        let terms = (self.terms.iter())
            .filter(|(_, t)| in_it(&t.place))
            .map(|(id, t)| {
                let known = t.session.as_deref().and_then(of_session);
                known.unwrap_or_else(|| id.clone())
            });
        sessions.chain(terms).collect::<BTreeSet<String>>().len()
    }

    /// Whether it is drawn as a heading. One that an agent made and nobody kept is
    /// not while it holds a single terminal: the list would fill with groups of one.
    fn has_heading(&self, g: &Group) -> bool {
        g.is_the_operators() || self.members(&g.id) >= 2
    }

    fn view(&self, g: &Group) -> NamedGroup {
        let sessions = self.sessions.values().map(|s| &s.place);
        let places = sessions.chain(self.terms.values().map(|t| &t.place));
        let used = places.filter(|p| p.is_in(&g.id)).map(|p| p.at_unix).max();
        NamedGroup {
            id: g.id.clone(),
            name: g.name.clone(),
            created_unix: g.created_unix,
            used_unix: used.unwrap_or(0).max(g.created_unix),
            closed_unix: g.closed_unix,
            made_by: g.made_by.clone(),
            kept: g.kept,
            heading: self.has_heading(g),
        }
    }

    fn views(&self) -> Vec<NamedGroup> {
        let mut all: Vec<NamedGroup> = self.groups.iter().map(|g| self.view(g)).collect();
        all.sort_by_cached_key(|g| (g.closed_unix.map(|at| -at), fold(&g.name), g.id.clone()));
        all
    }

    fn place_view(&self, p: &Place) -> GroupPlace {
        let group = p.group.as_deref().and_then(|id| self.group(id));
        GroupPlace {
            group: p.group.clone(),
            name: group.map(|g| g.name.clone()),
            by: p.by,
            harness: p.harness.clone(),
            at_unix: p.at_unix,
            from: p.from.clone(),
        }
    }

    /// Write one choice for a session, its terminal and every other row that shows
    /// the session.
    fn put(&mut self, to: &Target, place: Place, now: i64) {
        // A terminal that ended still names its session.
        let session = to.session.clone().or_else(|| {
            let entry = self.terms.get(to.term.as_deref()?)?;
            entry.session.clone()
        });
        if let Some(sid) = &session {
            let was = self.sessions.get(sid).and_then(|s| s.term.clone());
            let shown = || {
                let mut terms = self.terms.iter();
                let it = terms.find(|(_, t)| t.session.as_ref() == Some(sid));
                it.map(|(id, _)| id.clone())
            };
            let term = to.term.clone().or(was).or_else(shown);
            let entry = SessionPlace {
                place: place.clone(),
                term,
            };
            self.sessions.insert(sid.clone(), entry);
            for t in self.terms.values_mut() {
                if t.session.as_ref() == Some(sid) {
                    t.place = place.clone();
                }
            }
        }
        if let Some(term) = &to.term {
            let entry = TermPlace {
                place,
                session,
                written_unix: now,
            };
            self.terms.insert(term.clone(), entry);
        }
    }

    /// A group with something in it that runs is open. Not held back by the most
    /// that may be open: the terminal runs already.
    fn reopen(&mut self, group: Option<&str>) -> bool {
        let shut = |g: &&mut Group| Some(g.id.as_str()) == group && !g.is_open();
        match self.groups.iter_mut().find(shut) {
            Some(g) => {
                g.closed_unix = None;
                true
            }
            None => false,
        }
    }

    /// Off the list, and nothing names it any more.
    fn remove(&mut self, id: &str) {
        self.groups.retain(|g| g.id != id);
        self.sessions.retain(|_, s| !s.place.is_in(id));
        self.terms.retain(|_, t| !t.place.is_in(id));
    }

    /// Close it. One that never had a session cannot be found in Worklog, so
    /// nothing is left of it.
    fn shut(&mut self, id: &str, now: i64) {
        if self.sessions.values().any(|s| s.place.is_in(id)) {
            if let Ok(g) = self.group_mut(id) {
                g.closed_unix = Some(now);
            }
        } else {
            self.remove(id);
        }
    }

    /// One an agent made, that nobody kept and that has nothing in it, goes.
    fn drop_if_left(&mut self, id: Option<String>) {
        let Some(id) = id else { return };
        let of_an_agent = self.group(&id).is_some_and(|g| !g.is_the_operators());
        if of_an_agent && self.members(&id) == 0 {
            self.remove(&id);
        }
    }

    /// `(how many in it run or wait, the ones that ended)`.
    fn standing(&self, id: &str, now: &Rows) -> (u32, Vec<String>) {
        let mut busy = 0;
        let mut ended = Vec::new();
        for row in &now.rows {
            let place = self.place_of(row.session.as_deref(), Some(&row.term));
            if !place.is_some_and(|p| p.is_in(id)) {
                continue;
            }
            if row.stands {
                busy += 1;
            } else {
                ended.push(row.term.clone());
            }
        }
        let listed: BTreeSet<&str> = now.rows.iter().map(|r| r.term.as_str()).collect();
        let fresh = |(term, t): &(&String, &TermPlace)| {
            t.place.is_in(id)
                && t.written_unix >= now.sure_before
                && !listed.contains(term.as_str())
        };
        busy += self.terms.iter().filter(fresh).count() as u32;
        (busy, ended)
    }

    /// `(groups to close, entries of terminals that are gone)`.
    fn leftovers(&self, now: &Rows) -> (Vec<String>, Vec<String>) {
        let idle = |g: &&Group| {
            let old = g.created_unix < now.sure_before;
            old && !g.is_the_operators() && self.standing(&g.id, now).0 == 0
        };
        let groups = self.open().filter(idle).map(|g| g.id.clone()).collect();
        let listed: BTreeSet<&str> = now.rows.iter().map(|r| r.term.as_str()).collect();
        let gone = |(term, t): &(&String, &TermPlace)| {
            t.written_unix < now.sure_before && !listed.contains(term.as_str())
        };
        let gone = self.terms.iter().filter(gone);
        (groups, gone.map(|(term, _)| term.clone()).collect())
    }

    /// The most that are kept: those of closed groups go first, then those by
    /// project, the oldest first.
    fn trim(&mut self) {
        let over = self.sessions.len().saturating_sub(MAX_SESSIONS);
        if over == 0 {
            return;
        }
        let rank = |s: &SessionPlace| match s.place.group.as_deref().map(|id| self.group(id)) {
            Some(Some(g)) if g.is_open() => 2,
            None => 1,
            _ => 0,
        };
        let mut all: Vec<(u8, i64, String)> = (self.sessions.iter())
            .map(|(sid, s)| (rank(s), s.place.at_unix, sid.clone()))
            .collect();
        all.sort_unstable();
        for (_, _, sid) in all.into_iter().take(over) {
            self.sessions.remove(&sid);
        }
    }

    /// Put the caller into `id` when its place is empty.
    fn enter(&mut self, who: &Caller, id: &str, now: i64) -> Result<GroupResult, StoreError> {
        let place = self.place_of(who.session.as_deref(), Some(&who.term));
        match place {
            Some(p) if p.is_in(id) => return Ok(GroupResult::Already),
            Some(p) => return Err(StoreError::Placed(self.place_view(p))),
            None => {}
        }
        let place = Place {
            harness: who.harness.clone(),
            ..Place::new(Some(id.to_string()), GroupBy::Command, now)
        };
        let to = Target {
            term: Some(who.term.clone()),
            session: who.session.clone(),
        };
        self.put(&to, place, now);
        Ok(GroupResult::Joined)
    }

    /// The id of the open group of that name for an agent.
    fn joinable(&self, name: &str) -> Result<Option<String>, StoreError> {
        match self.named(name) {
            Some(g) if g.is_open() => Ok(Some(g.id.clone())),
            Some(_) => Err(StoreError::Closed),
            None => Ok(None),
        }
    }

    fn make(
        &mut self,
        who: &Caller,
        name: &str,
        anyway: bool,
        now: i64,
    ) -> Result<(GroupResult, String), StoreError> {
        let name = check_name(name)?;
        let Some(session) = who.session.clone() else {
            return Err(StoreError::NotConfirmed);
        };
        if let Some(id) = self.joinable(&name)? {
            return Ok((self.enter(who, &id, now)?, id));
        }
        if let Some(p) = self.place_of(Some(&session), Some(&who.term)) {
            return Err(StoreError::Placed(self.place_view(p)));
        }
        let by_it = |g: &Group| {
            let by = g.made_by.as_ref();
            by.is_some_and(|by| by.session.as_ref() == Some(&session))
        };
        if self.groups.iter().any(by_it) {
            return Err(StoreError::MadeAlready);
        }
        let near: Vec<String> = (self.open_names().into_iter())
            .filter(|open| !anyway && is_near(&name, open))
            .collect();
        if !near.is_empty() {
            return Err(StoreError::Near(near));
        }
        if self.open().count() >= MAX_OPEN_FOR_AGENTS {
            return Err(StoreError::Full(true));
        }
        let made_by = GroupMadeBy {
            by: GroupBy::Command,
            harness: who.harness.clone(),
            session: Some(session),
        };
        let id = self.push(name, Some(made_by), now)?;
        self.enter(who, &id, now)?;
        Ok((GroupResult::Made, id))
    }

    fn push(
        &mut self,
        name: String,
        made_by: Option<GroupMadeBy>,
        now: i64,
    ) -> Result<String, StoreError> {
        let id = mint_id(ID_PREFIX).map_err(|_| StoreError::Io)?;
        self.groups.push(Group {
            id: id.clone(),
            name,
            created_unix: now,
            closed_unix: None,
            made_by,
            kept: false,
        });
        Ok(id)
    }

    /// The operator puts `to` somewhere; what an agent made and is left empty goes.
    fn place(&mut self, to: Target, group: Option<String>, now: i64) -> Result<(), StoreError> {
        if let Some(id) = &group {
            let g = self.group_mut(id)?;
            if !g.is_open() {
                return Err(StoreError::Closed);
            }
            g.keep();
        }
        let session = to.session.clone().or_else(|| {
            let entry = self.terms.get(to.term.as_deref()?)?;
            entry.session.clone()
        });
        let before = self.place_of(session.as_deref(), to.term.as_deref());
        let before = before.and_then(|p| p.group.clone());
        let left = before.filter(|id| Some(id) != group.as_ref());
        let place = Place::new(group, GroupBy::You, now);
        self.put(&to, place.clone(), now);
        self.take_along(to.term.as_deref(), left.as_deref(), &place);
        self.drop_if_left(left);
        Ok(())
    }

    /// The terminal `term` was moved out of `left`. The sessions it had before
    /// `/clear` go with it when an agent made that group and nobody kept it: they
    /// would count as one more in it, and it would stay, or be a heading, for them.
    fn take_along(&mut self, term: Option<&str>, left: Option<&str>, place: &Place) {
        let (Some(term), Some(left)) = (term, left) else {
            return;
        };
        if self.group(left).is_none_or(Group::is_the_operators) {
            return;
        }
        for s in self.sessions.values_mut() {
            if s.term.as_deref() == Some(term) && s.place.is_in(left) {
                s.place = place.clone();
            }
        }
    }

    fn patch(
        &mut self,
        id: &str,
        ask: GroupPatch,
        rows: Option<Rows>,
        now: i64,
    ) -> Result<Applied, StoreError> {
        let mut changed = false;
        if let Some(name) = &ask.name {
            let name = check_name(name)?;
            if self.named(&name).is_some_and(|g| g.id != id) {
                return Err(StoreError::Exists);
            }
            let g = self.group_mut(id)?;
            changed |= g.name != name;
            g.name = name;
            changed |= g.keep();
        }
        if ask.keep == Some(true) {
            changed |= self.group_mut(id)?.keep();
        }
        let is_open = self.group_mut(id)?.is_open();
        let mut ended = Vec::new();
        match ask.open {
            Some(true) if !is_open => {
                if self.open().count() >= MAX_OPEN {
                    return Err(StoreError::Full(false));
                }
                let g = self.group_mut(id)?;
                g.closed_unix = None;
                g.keep();
                changed = true;
            }
            Some(false) if is_open => {
                let (busy, over) = self.standing(id, &rows.ok_or(StoreError::Runner)?);
                if busy > 0 {
                    return Err(StoreError::Busy(busy));
                }
                self.shut(id, now);
                ended = over;
                changed = true;
            }
            _ => {}
        }
        Ok(Applied {
            changed,
            group: Some(id.to_string()),
            ended,
            ..Default::default()
        })
    }

    fn inherit(&mut self, from: &str, term: &str, now: i64) -> bool {
        let from = raw_session(from);
        if let Some(there) = self.terms.get(term) {
            let group = there.place.group.clone();
            return self.reopen(group.as_deref());
        }
        let shown = |t: &&TermPlace| t.session.as_deref() == Some(from);
        let own = self.sessions.get(from).map(|s| &s.place);
        let Some(place) = own.or_else(|| self.terms.values().find(shown).map(|t| &t.place)) else {
            return false;
        };
        let place = place.inherited(from, now);
        self.reopen(place.group.as_deref());
        let entry = TermPlace {
            place,
            session: None,
            written_unix: now,
        };
        self.terms.insert(term.to_string(), entry);
        true
    }

    fn bind(&mut self, session: &str, term: &str, now: i64) -> bool {
        let there = self.terms.get(term);
        let own = self.sessions.get(session).map(|s| s.place.clone());
        let place = match (own, there) {
            // It came with its own: that wins, for its terminal too.
            (Some(own), _) => own,
            (None, Some(t)) => match t.session.as_deref() {
                Some(other) if other != session => t.place.inherited(other, now),
                // Chosen before the session was known.
                _ => t.place.clone(),
            },
            (None, None) => return false,
        };
        let for_session = SessionPlace {
            place: place.clone(),
            term: Some(term.to_string()),
        };
        let same = |t: &TermPlace| t.place == place && t.session.as_deref() == Some(session);
        let known = self.terms.get(term).is_some_and(same)
            && self.sessions.get(session) == Some(&for_session);
        let reopened = self.reopen(place.group.as_deref());
        if known {
            return reopened;
        }
        let for_term = TermPlace {
            place,
            session: Some(session.to_string()),
            written_unix: now,
        };
        self.sessions.insert(session.to_string(), for_session);
        self.terms.insert(term.to_string(), for_term);
        true
    }

    /// Apply one mutation. After an error the document is thrown away.
    fn apply(&mut self, op: Op, now: i64) -> Result<Applied, StoreError> {
        let only = |changed: bool| Applied {
            changed,
            ..Default::default()
        };
        let agent = |(result, id): (GroupResult, String)| Applied {
            changed: result != GroupResult::Already,
            group: Some(id),
            result: Some(result),
            ended: Vec::new(),
        };
        Ok(match op {
            Op::Join(who, name) => {
                let id = self.joinable(&name)?;
                let id = id.ok_or_else(|| StoreError::NotFound(self.open_names()))?;
                agent((self.enter(&who, &id, now)?, id))
            }
            Op::Make { who, name, anyway } => agent(self.make(&who, &name, anyway, now)?),
            Op::Add(name, to) => {
                let name = check_name(&name)?;
                let known = self.named(&name).map(|g| (g.id.clone(), g.is_open()));
                let open = known.as_ref().is_some_and(|(_, open)| *open);
                if !open && self.open().count() >= MAX_OPEN {
                    return Err(StoreError::Full(false));
                }
                let mut changed = !open;
                let id = match known {
                    Some((id, _)) => id,
                    None => self.push(name, None, now)?,
                };
                let g = self.group_mut(&id)?;
                g.closed_unix = None;
                changed |= g.keep();
                if let Some(to) = to {
                    self.place(to, Some(id.clone()), now)?;
                    changed = true;
                }
                Applied {
                    changed,
                    group: Some(id),
                    result: (!open).then_some(GroupResult::Made),
                    ended: Vec::new(),
                }
            }
            Op::Move(to, group) => {
                self.place(to, group.clone(), now)?;
                Applied {
                    group,
                    ..only(true)
                }
            }
            Op::Patch { id, ask, rows } => self.patch(&id, ask, rows, now)?,
            Op::StartedIn {
                term,
                session,
                group,
            } => {
                self.group_mut(&group)?;
                self.reopen(Some(&group));
                let to = Target {
                    term: Some(term),
                    session,
                };
                self.place(to, Some(group), now)?;
                only(true)
            }
            Op::Inherit { from, term } => only(self.inherit(&from, &term, now)),
            Op::RunsAgain(term) => {
                let place = self.terms.get(&term).and_then(|t| t.place.group.clone());
                only(self.reopen(place.as_deref()))
            }
            Op::Bound { session, term } => only(self.bind(&session, &term, now)),
            Op::Tidy(rows) => {
                let (groups, gone) = self.leftovers(&rows);
                for id in &groups {
                    self.shut(id, now);
                }
                for term in &gone {
                    self.terms.remove(term);
                }
                only(!groups.is_empty() || !gone.is_empty())
            }
        })
    }
}

/// The session a part of a long one belongs to: `<id>-p02` is `<id>`.
pub(crate) fn raw_session(id: &str) -> &str {
    match id.rsplit_once("-p") {
        Some((whole, n))
            if !whole.is_empty() && n.len() >= 2 && n.bytes().all(|b| b.is_ascii_digit()) =>
        {
            whole
        }
        _ => id,
    }
}

fn load_doc(paths: &KbPaths) -> Result<Doc, StoreError> {
    let bytes = match std::fs::read(paths.groups_file()) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Doc::empty()),
        Err(_) => {
            tracing::warn!("groups: file unreadable");
            return Err(StoreError::Io);
        }
    };
    // The serde error is dropped on purpose: it could quote a name.
    match serde_json::from_slice::<Doc>(&bytes) {
        Ok(doc) if doc.schema == SCHEMA => Ok(doc),
        _ => {
            tracing::warn!("groups: file refused (corrupt or unknown schema), left untouched");
            Err(StoreError::Corrupt)
        }
    }
}

fn store(paths: &KbPaths, op: Op, now: i64) -> Result<(Applied, Arc<Doc>), StoreError> {
    let mut doc = load_doc(paths)?;
    let applied = doc.apply(op, now)?;
    if applied.changed {
        doc.rev += 1;
        doc.trim();
        let bytes = serde_json::to_vec(&doc).map_err(|_| StoreError::Io)?;
        write_private(&paths.groups_file(), &bytes).map_err(|_| {
            tracing::warn!("groups: file write failed");
            StoreError::Io
        })?;
    }
    Ok((applied, Arc::new(doc)))
}

/// On [`TerminalState`](super::TerminalState): the daemon-wide lock around every
/// change, and the file as it was read or written last, so that a list read does
/// not go to the disk.
#[derive(Default)]
pub(crate) struct GroupsBook {
    lock: tokio::sync::Mutex<()>,
    /// Set only under `lock`; never held across an `.await`.
    last: std::sync::Mutex<Option<Arc<Doc>>>,
}

impl std::fmt::Debug for GroupsBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GroupsBook")
    }
}

impl GroupsBook {
    fn last(&self) -> Option<Arc<Doc>> {
        self.last.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set(&self, doc: Option<Arc<Doc>>) {
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = doc;
    }
}

/// Run one mutation to completion in ONE detached task (see [`super::prompts`]).
async fn change(state: &Arc<KbHandles>, op: Op) -> Result<(Applied, Arc<Doc>), StoreError> {
    let owner = Arc::clone(state);
    let task = tokio::spawn(async move {
        let book = &owner.terminals.groups;
        let guard = book.lock.lock().await;
        let paths = Arc::clone(&owner.paths);
        let now = now_unix();
        let joined = tokio::task::spawn_blocking(move || store(&paths, op, now)).await;
        let out = joined.unwrap_or(Err(StoreError::Io));
        match &out {
            Ok((applied, doc)) => {
                book.set(Some(Arc::clone(doc)));
                if applied.changed {
                    let rev = serde_json::json!({ "rev": doc.rev });
                    owner.bus.emit("groups.changed", rev);
                }
            }
            // What the file says is not known any more.
            Err(StoreError::Corrupt | StoreError::Io) => book.set(None),
            Err(_) => {}
        }
        drop(guard);
        out
    });
    task.await.unwrap_or(Err(StoreError::Io))
}

async fn read(state: &KbHandles) -> Result<Arc<Doc>, StoreError> {
    let book = &state.terminals.groups;
    if let Some(doc) = book.last() {
        return Ok(doc);
    }
    let _guard = book.lock.lock().await;
    if let Some(doc) = book.last() {
        return Ok(doc);
    }
    let paths = Arc::clone(&state.paths);
    let read = tokio::task::spawn_blocking(move || load_doc(&paths)).await;
    let doc = Arc::new(read.unwrap_or(Err(StoreError::Io))?);
    book.set(Some(Arc::clone(&doc)));
    Ok(doc)
}

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

// ---------------------------------------------------------------------------
// For the rest of the daemon
// ---------------------------------------------------------------------------

/// The name of a group, also of a closed one; `None` when there is none with this
/// id. `Err`: the answer when the file cannot be read.
pub(crate) async fn name_of(state: &KbHandles, id: &str) -> Result<Option<String>, Response<Body>> {
    let doc = read(state).await.map_err(refused)?;
    Ok(doc.group(id).map(|g| g.name.clone()))
}

/// The group of each row of the terminals list, only when it is known and open: a
/// row of any other stands under its project, so none is lost.
pub(crate) async fn name_rows(state: &KbHandles, items: &mut [TermItem]) {
    let doc = read(state).await.ok();
    for item in items {
        let ended = item.ended.as_ref();
        let ended = ended.and_then(|e| e.resume.resume_sid.as_deref());
        let session = item.session_id.as_deref();
        let found = doc.as_ref().and_then(|doc| {
            let place = doc
                .place_of(session, Some(&item.id))
                .or_else(|| doc.place_of(ended, None))?;
            let group = doc.group(place.group.as_deref()?).filter(|g| g.is_open())?;
            Some((place.clone(), group, doc.has_heading(group)))
        });
        // Never what the runner's reply had under these names.
        item.group = found.as_ref().map(|(_, g, _)| g.id.clone());
        item.group_name = found.as_ref().map(|(_, g, _)| g.name.clone());
        item.group_alone = found.as_ref().and_then(|(_, _, h)| (!h).then_some(true));
        item.group_by = found.as_ref().map(|(p, _, _)| p.by);
        item.group_at_unix = found.as_ref().map(|(p, _, _)| p.at_unix);
        item.group_harness = found.and_then(|(p, _, _)| p.harness);
    }
}

/// The open group a terminal stands in, as the list says it ([`name_rows`]).
pub(crate) async fn group_of(
    state: &KbHandles,
    session: Option<&str>,
    term: &str,
) -> Option<String> {
    let doc = read(state).await.ok()?;
    let place = doc.place_of(session, Some(term))?;
    let group = doc.group(place.group.as_deref()?).filter(|g| g.is_open())?;
    Some(group.id.clone())
}

/// For `GET /api/sessions?group=`: the raw ids of the sessions in the group `id`,
/// open or closed. An id that names no group is a 404 of its own, never an empty
/// list.
#[allow(clippy::result_large_err)]
pub(crate) async fn sessions_of(
    state: &KbHandles,
    id: &str,
) -> Result<Vec<String>, Response<Body>> {
    let doc = read(state).await.map_err(refused)?;
    if doc.group(id).is_none() {
        return Err(refused(StoreError::NotFound(doc.open_names())));
    }
    Ok(doc.sessions_in(id))
}

/// True for the shape of a group id.
pub(crate) fn is_group_id(id: &str) -> bool {
    is_minted_id(ID_PREFIX, id)
}

/// Its place was not saved; the terminal runs, under its project.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NotSaved;

/// The place of a terminal that has just started, before the pages hear of it:
/// the group the operator chose for it, else that of the session it goes on from
/// (`resumed` runs again in it, `handed` gave its work to a new one).
pub(crate) async fn at_launch(
    state: &Arc<KbHandles>,
    term: &str,
    chosen: Option<&str>,
    resumed: Option<&str>,
    handed: Option<&str>,
) -> Result<(), NotSaved> {
    if !is_valid_term_id(term) {
        return Ok(());
    }
    match (chosen, resumed, handed) {
        (Some(group), ..) => {
            let op = Op::StartedIn {
                term: term.to_string(),
                session: resumed.map(|s| raw_session(s).to_string()),
                group: group.to_string(),
            };
            change(state, op).await.map_err(|_| NotSaved)?;
            bind_what_runs(state, term).await;
            Ok(())
        }
        (None, Some(session), _) => resumes(state, session, term).await,
        (None, None, Some(from)) => inherit(state, from, term).await,
        (None, None, None) => Ok(()),
    }
}

/// The terminal `to_term` goes on from `from_session`: it gets a copy of that
/// session's place when its own is empty. The caller knows the session for sure; an
/// id that somebody only claims is not enough.
pub(crate) async fn inherit(
    state: &Arc<KbHandles>,
    from_session: &str,
    to_term: &str,
) -> Result<(), NotSaved> {
    let doc = read(state).await.map_err(|_| NotSaved)?;
    let from = raw_session(from_session);
    let shown = |t: &TermPlace| t.session.as_deref() == Some(from);
    let known = doc.sessions.contains_key(from) || doc.terms.values().any(shown);
    if !known && !doc.terms.contains_key(to_term) {
        return Ok(());
    }
    let op = Op::Inherit {
        from: from.to_string(),
        term: to_term.to_string(),
    };
    change(state, op).await.map_err(|_| NotSaved)?;
    bind_what_runs(state, to_term).await;
    Ok(())
}

/// The session `session` itself runs again, in the new terminal `term`: they stand
/// where it does. No copy, or the two would count as two until its first beat.
pub(crate) async fn resumes(
    state: &Arc<KbHandles>,
    session: &str,
    term: &str,
) -> Result<(), NotSaved> {
    let session = raw_session(session);
    let doc = read(state).await.map_err(|_| NotSaved)?;
    if !doc.sessions.contains_key(session) {
        return Ok(());
    }
    let op = Op::Bound {
        session: session.to_string(),
        term: term.to_string(),
    };
    change(state, op).await.map_err(|_| NotSaved)?;
    bind_what_runs(state, term).await;
    Ok(())
}

/// Its session may have been bound before its place was written.
async fn bind_what_runs(state: &Arc<KbHandles>, term: &str) {
    let live = state.live_registry.session_for_term(term, now_unix());
    if let Some((row, _, _)) = live {
        bound(state, &row.session_id, term).await;
    }
}

/// The paused or ended terminal `term` runs again.
pub(crate) async fn runs_again(state: &Arc<KbHandles>, term: &str) {
    let Ok(doc) = read(state).await else { return };
    let group = doc.terms.get(term).and_then(|t| t.place.group.as_deref());
    if group
        .and_then(|id| doc.group(id))
        .is_some_and(|g| !g.is_open())
    {
        let _ = change(state, Op::RunsAgain(term.to_string())).await;
    }
}

/// `session` holds `term` now: it gets the terminal's place, or brings its own.
/// EVERY path that binds one calls this or [`follow`]; a session whose first beat
/// came before the terminal was known would lose its group otherwise.
pub(crate) async fn bound(state: &Arc<KbHandles>, session: &str, term: &str) {
    // Every way a session comes to a terminal leads here, so this is also the one
    // point where the act that opened the terminal learns its session.
    crate::session_links::bound(state, session, term).await;
    super::way::bound(state, session, term).await;
    super::order::bound(state, session, term).await;
    let session = raw_session(session);
    let Ok(doc) = read(state).await else { return };
    if !doc.sessions.contains_key(session) && !doc.terms.contains_key(term) {
        return;
    }
    // Another one may have taken the terminal since.
    let holder = state.live_registry.session_for_term(term, now_unix());
    if holder.is_none_or(|(row, _, _)| raw_session(&row.session_id) != session) {
        return;
    }
    let op = Op::Bound {
        session: session.to_string(),
        term: term.to_string(),
    };
    let _ = change(state, op).await;
}

/// [`bound`], for a caller that does not wait for the disk.
pub(crate) fn follow(state: &Arc<KbHandles>, session: &str, term: &str) {
    let owner = Arc::clone(state);
    let (session, term) = (session.to_string(), term.to_string());
    tokio::spawn(async move { bound(&owner, &session, &term).await });
}

/// [`follow`] for the sessions `LiveRegistry::reevaluate_claims` has just bound.
pub(crate) fn follow_all(state: &Arc<KbHandles>, bound: &[String], now: i64) {
    for sid in bound {
        if let Some(term) = state.live_registry.term_for_session(sid, now) {
            follow(state, sid, &term);
        }
    }
}

/// It is not over for good: paused, or ended with the machine and able to go on.
fn waits(rec: &TermRecord) -> bool {
    rec.is_ended()
        && rec.reason.is_some_and(|why| {
            why.is_pause() || (why == TermEndReason::HostRestart && rec.resume().available)
        })
}

/// What the runner's list says of a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Listed {
    /// Or it does not answer: then it may.
    Runs,
    Over,
    /// Over, and so is its holder. After a restart of the machine all of them are
    /// listed so, until the ledger has written down which can go on.
    HolderGone,
}

/// The runner's rows, with what the pause ledger knows of them and of those the
/// runner lost.
fn rows_now(
    state: &KbHandles,
    listed: Vec<(String, Listed)>,
    fold: &Folded,
    sure_before: i64,
) -> Rows {
    let now = now_unix();
    let mut rows: Vec<RowNow> = Vec::with_capacity(listed.len());
    for (term, is) in listed {
        let live = state.live_registry.session_for_term(&term, now);
        let live = live.map(|(row, _, _)| row.session_id);
        let rec = fold
            .get(&term)
            .filter(|r| is != Listed::Runs && r.is_ended());
        let unsettled = is == Listed::HolderGone
            && rec.is_none()
            && fold.removed_at(&term).is_none()
            && (fold.get(&term).is_some() || open_terms::last_known(state, &term).is_some());
        rows.push(RowNow {
            stands: is == Listed::Runs || unsettled || rec.is_some_and(waits),
            session: live.or_else(|| rec?.session_id.clone()),
            term,
        });
    }
    let known: BTreeSet<String> = rows.iter().map(|r| r.term.clone()).collect();
    let lost = fold.records().filter(|rec| rec.is_ended());
    let lost = lost.filter(|rec| !known.contains(&rec.term));
    rows.extend(lost.map(|rec| RowNow {
        term: rec.term.clone(),
        session: rec.session_id.clone(),
        stands: waits(rec),
    }));
    Rows { sure_before, rows }
}

/// Close what an agent made, nobody kept and nothing stands in any more, and forget
/// the terminals nothing lists. `listed` is the runner's newest list, of `at`; the
/// pause tick brings it.
pub(super) async fn tidy(
    state: &Arc<KbHandles>,
    at: i64,
    listed: Vec<(String, Listed)>,
    fold: &Folded,
) {
    let Ok(doc) = read(state).await else { return };
    let rows = rows_now(state, listed, fold, at - FRESH_SECS);
    let (groups, gone) = doc.leftovers(&rows);
    if !groups.is_empty() || !gone.is_empty() {
        let _ = change(state, Op::Tidy(rows)).await;
    }
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

fn json<T: Serialize>(status: StatusCode, value: &T) -> Response<Body> {
    no_store((status, axum::Json(value)).into_response())
}

fn refused(e: StoreError) -> Response<Body> {
    let internal = |urn, what| {
        problem(
            urn,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal Server Error",
            what,
        )
    };
    let says = |urn, status: StatusCode, detail| GroupRefusal {
        urn,
        title: status.canonical_reason().unwrap_or("Refused"),
        status: status.as_u16(),
        detail,
        open: None,
        near: None,
        place: None,
        busy: None,
    };
    let conflict = |urn, detail| says(urn, StatusCode::CONFLICT, detail);
    let body = match e {
        StoreError::BadName => says(
            ERR_BAD_NAME,
            StatusCode::BAD_REQUEST,
            "Use letters, numbers, spaces and simple signs, at most 40.",
        ),
        StoreError::Secret => says(
            ERR_SECRET,
            StatusCode::UNPROCESSABLE_ENTITY,
            "the name looks like it holds a secret, so it was not saved",
        ),
        StoreError::NotFound(open) => GroupRefusal {
            open: Some(open),
            ..says(
                ERR_NOT_FOUND,
                StatusCode::NOT_FOUND,
                "there is no such open group",
            )
        },
        StoreError::Closed => conflict(ERR_CLOSED, "that group is closed"),
        StoreError::Placed(place) => GroupRefusal {
            place: Some(place),
            ..conflict(
                ERR_PLACED,
                "this terminal is already placed; only the operator can move it",
            )
        },
        StoreError::NotConfirmed => conflict(
            ERR_NOT_CONFIRMED,
            "kb cannot confirm that this command comes from the session in this terminal",
        ),
        StoreError::MadeAlready => conflict(
            ERR_MADE_ALREADY,
            "this session has made a group already, and one is the most",
        ),
        StoreError::Near(near) => GroupRefusal {
            near: Some(near),
            ..conflict(ERR_NEAR, "there is an open group with almost that name")
        },
        StoreError::Full(false) => conflict(ERR_FULL, "20 groups are open. Close one first."),
        StoreError::Full(true) => conflict(
            ERR_FULL,
            "12 groups are open, so only the operator can make another one",
        ),
        StoreError::Exists => conflict(ERR_EXISTS, "another group has that name"),
        StoreError::Busy(busy) => GroupRefusal {
            busy: Some(busy),
            ..conflict(
                ERR_BUSY,
                "terminals still run or wait here; end or move them first",
            )
        },
        StoreError::Runner => says(
            ERR_RUNNER,
            StatusCode::SERVICE_UNAVAILABLE,
            "which terminals run is not known right now, so the group was not closed",
        ),
        StoreError::Corrupt => {
            return internal(
                ERR_CORRUPT,
                "the groups file cannot be read; it was left as it is",
            )
        }
        StoreError::Io => return internal(ERR_IO, "the groups could not be read or written"),
    };
    let status = StatusCode::from_u16(body.status).unwrap_or(StatusCode::CONFLICT);
    let kind = [(header::CONTENT_TYPE, "application/problem+json")];
    let payload = serde_json::to_string(&body).unwrap_or_else(|_| "{}".to_string());
    no_store((status, kind, payload).into_response())
}

#[derive(Deserialize)]
pub struct ListQuery {
    term: Option<String>,
    session: Option<String>,
}

/// `GET /api/groups[?term=][&session=]` — the groups, and where the terminal or the
/// session stands. From the file and the live registry: the runner is never asked.
pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Query(query): Query<ListQuery>,
) -> Response<Body> {
    let doc = match read(&state).await {
        Ok(doc) => doc,
        Err(e) => return refused(e),
    };
    let here = query.term.filter(|t| is_valid_term_id(t)).map(|term| {
        let live = state.live_registry.session_for_term(&term, now_unix());
        let session = live.map(|(row, _, _)| row.session_id);
        let place = doc.place_of(session.as_deref(), Some(&term));
        GroupHere {
            place: place.map(|p| doc.place_view(p)),
            term,
        }
    });
    let of_session = query.session.filter(|s| plain_token(s)).and_then(|sid| {
        let term = state.live_registry.term_for_session(&sid, now_unix());
        let place = doc.place_of(Some(&sid), term.as_deref());
        place.map(|p| doc.place_view(p))
    });
    let list = GroupList {
        rev: doc.rev,
        groups: doc.views(),
        here,
        of_session,
    };
    json(StatusCode::OK, &list)
}

/// The caller of the agent lane: the session the daemon has verified in `term`. A
/// session id that is sent must be that one. Without an id and without a session, a
/// terminal kb knows is a plain shell.
async fn caller(
    state: &Arc<KbHandles>,
    term: String,
    session: Option<String>,
) -> Result<Caller, StoreError> {
    let sent = session.as_deref().map(raw_session);
    if let Some((row, _)) = tell::session_in(state, &term).await {
        let bound = raw_session(&row.session_id);
        if sent.is_some_and(|sent| sent != bound) {
            return Err(StoreError::NotConfirmed);
        }
        return Ok(Caller {
            session: Some(bound.to_string()),
            harness: Some(row.harness),
            term,
        });
    }
    let on = state.config.read().await.terminal.enabled();
    if sent.is_some() || !on || !is_valid_term_id(&term) {
        return Err(StoreError::NotConfirmed);
    }
    let known = state.terminals.term_dir.pane_pid(&term).is_some()
        || matches!(rebind::attested(state, &term).await, Ok(Some(_)));
    if !known {
        return Err(StoreError::NotConfirmed);
    }
    Ok(Caller {
        term,
        session: None,
        harness: None,
    })
}

/// The answer to the agent lane.
fn joined(done: Result<(Applied, Arc<Doc>), StoreError>) -> Response<Body> {
    let (applied, doc) = match done {
        Ok(done) => done,
        Err(e) => return refused(e),
    };
    let group = applied.group.as_deref().and_then(|id| doc.group(id));
    let (Some(group), Some(result)) = (group, applied.result) else {
        return refused(StoreError::Io);
    };
    let status = match result {
        GroupResult::Made => StatusCode::CREATED,
        _ => StatusCode::OK,
    };
    let answer = GroupJoined {
        rev: doc.rev,
        result,
        group: doc.view(group),
    };
    json(status, &answer)
}

/// `POST /api/groups/join` — an agent puts its own terminal into an open group.
pub async fn join(State(state): State<Arc<KbHandles>>, body: Bytes) -> Response<Body> {
    let ask: GroupJoin = match parse_body(&body) {
        Ok(ask) => ask,
        Err(e) => return e,
    };
    match caller(&state, ask.term, ask.session).await {
        Ok(who) => joined(change(&state, Op::Join(who, ask.name)).await),
        Err(e) => refused(e),
    }
}

/// `POST /api/groups/new` — an agent makes a group and puts its own terminal into
/// it, in one step.
pub async fn make(State(state): State<Arc<KbHandles>>, body: Bytes) -> Response<Body> {
    let ask: GroupNew = match parse_body(&body) {
        Ok(ask) => ask,
        Err(e) => return e,
    };
    let who = match caller(&state, ask.term, ask.session).await {
        Ok(who) => who,
        Err(e) => return refused(e),
    };
    let op = Op::Make {
        who,
        name: ask.name,
        anyway: ask.anyway,
    };
    joined(change(&state, op).await)
}

/// What the operator names, with what the daemon knows of it: the session in a
/// terminal, or the terminal a session is in.
#[allow(clippy::result_large_err)]
async fn target(state: &Arc<KbHandles>, ask: GroupTarget) -> Result<Target, Response<Body>> {
    let now = now_unix();
    match (ask.term, ask.session) {
        (Some(term), None) if is_valid_term_id(&term) => {
            let live = state.live_registry.session_for_term(&term, now);
            let session = match live {
                Some((row, _, _)) => Some(row.session_id),
                // A terminal that ended or is paused: the ledger has its session.
                None => {
                    let fold = pause::opened_view(state).await;
                    let rec = fold.get(&term).filter(|rec| rec.is_ended());
                    rec.and_then(|rec| rec.session_id.clone())
                }
            };
            Ok(Target {
                session: session.map(|s| raw_session(&s).to_string()),
                term: Some(term),
            })
        }
        (None, Some(session)) if plain_token(&session) => {
            let session = raw_session(&session).to_string();
            Ok(Target {
                term: state.live_registry.term_for_session(&session, now),
                session: Some(session),
            })
        }
        _ => Err(bad_request("name one of `term` and `session`")),
    }
}

/// The answer to a change on the page.
fn answered(done: Result<(Applied, Arc<Doc>), StoreError>) -> Response<Body> {
    let (applied, doc) = match done {
        Ok(done) => done,
        Err(e) => return refused(e),
    };
    let status = match applied.result {
        Some(GroupResult::Made) => StatusCode::CREATED,
        _ => StatusCode::OK,
    };
    let group = applied.group.as_deref().and_then(|id| doc.group(id));
    let answer = GroupChanged {
        rev: doc.rev,
        group: group.map(|g| doc.view(g)),
        ended: applied.ended,
    };
    json(status, &answer)
}

/// `POST /api/groups` — the operator makes a group: 201, or 200 and the open one of
/// that name. A closed one of that name is opened again (201).
pub async fn add(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let ask: GroupAdd = match parse_body(&body) {
        Ok(ask) => ask,
        Err(e) => return e,
    };
    let to = match ask.place {
        None => None,
        Some(place) => match target(&state, place).await {
            Ok(to) => Some(to),
            Err(e) => return e,
        },
    };
    answered(change(&state, Op::Add(ask.name, to)).await)
}

/// `POST /api/groups/place` — the operator moves a terminal or a session.
pub async fn place(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let ask: GroupMove = match parse_body(&body) {
        Ok(ask) => ask,
        Err(e) => return e,
    };
    if ask.group.as_deref().is_some_and(|id| !is_group_id(id)) {
        return bad_request("invalid group id");
    }
    let named = GroupTarget {
        term: ask.term,
        session: ask.session,
    };
    match target(&state, named).await {
        Ok(to) => answered(change(&state, Op::Move(to, ask.group)).await),
        Err(e) => e,
    }
}

/// Which terminals run or wait now. The runner has to answer: a group is not closed
/// on a guess.
async fn asked_rows(state: &Arc<KbHandles>) -> Option<Rows> {
    let at = now_unix();
    let mut data = pause::run(state, &RunnerRequest::List {}).await.ok()?;
    let facts = pause::split_pause_facts(&mut data);
    let items = parse_term_items(&data)?;
    let is = |i: &TermItem| match open_terms::is_over(i, &facts) {
        false => Listed::Runs,
        true if i.stale => Listed::HolderGone,
        true => Listed::Over,
    };
    let listed = items.iter().map(|i| (i.id.clone(), is(i))).collect();
    let fold = pause::opened_view(state).await;
    Some(rows_now(state, listed, &fold, at))
}

/// `PATCH /api/groups/{id}` — the operator renames, keeps, closes or reopens it.
pub async fn patch(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    AxPath(id): AxPath<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !is_group_id(&id) {
        return bad_request("invalid group id");
    }
    let ask: GroupPatch = match parse_body(&body) {
        Ok(ask) => ask,
        Err(e) => return e,
    };
    let rows = if ask.open == Some(false) {
        asked_rows(&state).await
    } else {
        None
    };
    answered(change(&state, Op::Patch { id, ask, rows }).await)
}

#[cfg(test)]
mod tests;
