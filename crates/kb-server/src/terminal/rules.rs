//! The operator's standing rules for new sessions (`kb-term-rules/1`, one
//! daemon-owned file): a text for every session, and one for each project.
//!
//! What they write at the start of every session is written once, here, and a
//! launch hands it to the runner, which adds it to the tool's system prompt
//! ([`for_launch`]). Nothing is typed into the terminal. It holds for every
//! launch of the operator: the form, a saved launch, one with a timer, a
//! duplicate, a restart, a resume. The `dispatch` of an agent starts its session
//! without them. Claude and omp take such a text; the others start as they are.
//! A project's rules are kept under the name of its folder. A copy of it that lies
//! elsewhere has them too: where the folder's own path has none, the main folder of
//! its repository is looked up ([`places::main_of`]).
//!
//! Routes (`/api/term-rules`, beside `/api/term-launches` and like it outside
//! `/api/terms/...`) are terminal-tier routes: every handler runs [`gate`] or
//! [`gate_read`] first. The store follows [`super::prompts`]: one daemon-wide
//! async lock held across the load-modify-write, the file IO on the blocking
//! pool, the whole mutation in one detached task. The texts are the operator's:
//! never logged, never in a problem `detail`.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use kb_core::paths::KbPaths;
use serde::{Deserialize, Serialize};

use super::places;
use super::prompts::{
    bad_request, no_store, parse_body, parse_if_match, problem, stale_problem, with_etag,
    write_private, IfMatch, ERR_PRECONDITION_REQUIRED,
};
use super::wire::{Harness, RunnerReply, RunnerRequest};
use crate::middleware::Identity;
use crate::state::KbHandles;
use crate::terminal::gate::{gate, gate_read};

/// The on-disk schema string.
pub const SCHEMA: &str = "kb-term-rules/1";
/// Longest text, in bytes. Two of them and what is put around them fit in what
/// the runner takes.
pub const MAX_TEXT_BYTES: usize = 4096;
/// Most projects with a text of their own.
pub const MAX_PROJECTS: usize = 100;
/// The runner's word that it takes `rules` (`kb_term::wire::RUNNER_CAPABILITIES`).
const CAPABILITY: &str = "launch_rules";

/// `urn:kb:errors:bad-rules` — a text or a project is not valid (400).
pub(crate) const ERR_BAD_RULES: &str = "urn:kb:errors:bad-rules";
/// `urn:kb:errors:rules-stale` — `If-Match` named an old revision (412).
pub(crate) const ERR_RULES_STALE: &str = "urn:kb:errors:rules-stale";
/// `urn:kb:errors:rules-corrupt` — the file is unreadable or has an unknown
/// schema; it is left untouched (500).
pub(crate) const ERR_RULES_CORRUPT: &str = "urn:kb:errors:rules-corrupt";
/// `urn:kb:errors:rules-io` — the file could not be read or written (500).
pub(crate) const ERR_RULES_IO: &str = "urn:kb:errors:rules-io";

// ---------------------------------------------------------------------------
// Wire + stored types
// ---------------------------------------------------------------------------

// (Plain comments, not doc comments: ts-rs would copy a doc comment into the
// generated TS files.)

// The rules of one project.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct TermProjectRules {
    pub project: String,
    pub text: String,
}

impl fmt::Debug for TermProjectRules {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermProjectRules")
            .field("project", &self.project)
            .finish_non_exhaustive()
    }
}

// All of them. `everywhere` is empty when there is none; `projects` by name.
// `runner_takes`: whether the terminal service hands them on; absent when it did
// not answer. `main`: the main folder of the repository `?cwd=` is in; absent
// when it is in none and when nobody can say.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct TermRules {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub rev: u64,
    pub everywhere: String,
    pub projects: Vec<TermProjectRules>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub runner_takes: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub main: Option<String>,
}

impl fmt::Debug for TermRules {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermRules")
            .field("rev", &self.rev)
            .field("projects", &self.projects)
            .finish_non_exhaustive()
    }
}

// `PUT` body: the whole text of `project`, or of every session when it is null.
// An empty one takes the rules away.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermRulesWrite {
    pub project: Option<String>,
    pub text: String,
}

// ---------------------------------------------------------------------------
// The store (sync; the handler holds the daemon-wide lock around it)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct Doc {
    schema: String,
    rev: u64,
    #[serde(default)]
    everywhere: String,
    #[serde(default)]
    projects: BTreeMap<String, String>,
}

impl Doc {
    fn into_rules(self) -> TermRules {
        TermRules {
            rev: self.rev,
            everywhere: self.everywhere,
            projects: self
                .projects
                .into_iter()
                .map(|(project, text)| TermProjectRules { project, text })
                .collect(),
            runner_takes: None,
            main: None,
        }
    }
}

/// Why a store operation refused. Carries no text of the rules.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StoreError {
    Bad(&'static str),
    Stale { current: u64 },
    Corrupt,
    Io,
}

fn load_doc(paths: &KbPaths) -> Result<Doc, StoreError> {
    let bytes = match std::fs::read(paths.term_rules_file()) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Doc {
                schema: SCHEMA.to_string(),
                rev: 0,
                everywhere: String::new(),
                projects: BTreeMap::new(),
            })
        }
        Err(_) => {
            tracing::warn!("term-rules: file unreadable");
            return Err(StoreError::Io);
        }
    };
    // The serde error is dropped on purpose: it could quote the text.
    match serde_json::from_slice::<Doc>(&bytes) {
        Ok(doc) if doc.schema == SCHEMA => Ok(doc),
        _ => {
            tracing::warn!("term-rules: file refused (corrupt or unknown schema), left untouched");
            Err(StoreError::Corrupt)
        }
    }
}

fn save_doc(paths: &KbPaths, doc: &Doc) -> Result<(), StoreError> {
    let bytes = serde_json::to_vec(doc).map_err(|_| StoreError::Io)?;
    write_private(&paths.term_rules_file(), &bytes).map_err(|_| {
        tracing::warn!("term-rules: file write failed");
        StoreError::Io
    })
}

pub(super) fn is_folder_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && !matches!(name, "." | "..")
        && !name.chars().any(|c| c == '/' || c.is_control())
}

fn check_text(raw: &str) -> Result<String, StoreError> {
    let text = raw.replace("\r\n", "\n").trim().to_string();
    if text.len() > MAX_TEXT_BYTES {
        return Err(StoreError::Bad("the rules are over 4096 bytes"));
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Err(StoreError::Bad(
            "the rules must not contain control characters",
        ));
    }
    Ok(text)
}

/// Write one text, of the revision the client saw. The CALLER holds the lock. A
/// write that changes nothing bumps nothing.
pub(crate) fn apply(
    paths: &KbPaths,
    seen: u64,
    write: TermRulesWrite,
) -> Result<TermRules, StoreError> {
    let mut doc = load_doc(paths)?;
    if seen != doc.rev {
        return Err(StoreError::Stale { current: doc.rev });
    }
    let text = check_text(&write.text)?;
    let changed = match write.project {
        None => std::mem::replace(&mut doc.everywhere, text.clone()) != text,
        Some(project) => {
            if !is_folder_name(&project) {
                return Err(StoreError::Bad("a project is named like its folder"));
            }
            let was = if text.is_empty() {
                doc.projects.remove(&project)
            } else {
                doc.projects.insert(project, text.clone())
            };
            was.unwrap_or_default() != text
        }
    };
    if doc.projects.len() > MAX_PROJECTS {
        return Err(StoreError::Bad("there are already rules for 100 projects"));
    }
    if changed {
        doc.rev += 1;
        save_doc(paths, &doc)?;
    }
    Ok(doc.into_rules())
}

// ---------------------------------------------------------------------------
// A launch
// ---------------------------------------------------------------------------

/// The project of `cwd` that has rules: the nearest folder on its way up with a
/// name that has some. So a folder inside a project, and a worktree below it,
/// have the project's.
fn project_of<'a>(doc: &'a Doc, cwd: &str) -> Option<(&'a String, &'a String)> {
    cwd.rsplit('/')
        .filter(|name| !name.is_empty())
        .find_map(|name| doc.projects.get_key_value(name))
}

/// What a session in `cwd` gets to read, or `None` when no rule is for it. `main`
/// is the main folder of its repository, asked where its own path has no rules.
fn compose(doc: &Doc, cwd: &str, main: Option<&str>) -> Option<String> {
    let project = project_of(doc, cwd).or_else(|| project_of(doc, main?));
    if doc.everywhere.is_empty() && project.is_none() {
        return None;
    }
    let mut out = String::from(
        "The person who runs this terminal wrote these rules for every session they start. \
         Follow them from the first message on. What they say in the conversation wins.",
    );
    if !doc.everywhere.is_empty() {
        out.push_str("\n\n");
        out.push_str(&doc.everywhere);
    }
    if let Some((project, text)) = project {
        out.push_str(&format!("\n\nIn the project {project}:\n\n{text}"));
    }
    Some(out)
}

/// Whether the runner lists `capability`; `None` when it did not answer.
pub(super) async fn runner_takes(state: &Arc<KbHandles>, capability: &str) -> Option<bool> {
    let runner = crate::routes::terms::runner_for(state).await;
    let Ok(RunnerReply::Ok { data }) = runner.call(&RunnerRequest::Ping {}).await else {
        return None;
    };
    let listed = data["capabilities"].as_array();
    Some(listed.is_some_and(|names| names.iter().any(|n| n == capability)))
}

/// The `rules` of a launch of `harness` in `cwd`. A launch never fails for them:
/// with a file that cannot be read, or a runner from before them, the session
/// starts without, and the page says so where the rules are.
pub(crate) async fn for_launch(
    state: &Arc<KbHandles>,
    harness: Harness,
    cwd: &str,
) -> Option<String> {
    if !matches!(harness, Harness::Claude | Harness::Omp) {
        return None;
    }
    let paths = Arc::clone(&state.paths);
    let read = tokio::task::spawn_blocking(move || load_doc(&paths));
    let doc = read.await.ok()?.ok()?;
    let main = if doc.projects.is_empty() || project_of(&doc, cwd).is_some() {
        None
    } else {
        places::main_of(state, cwd, places::LAUNCH_WAIT).await
    };
    let rules = compose(&doc, cwd, main.as_deref())?;
    if runner_takes(state, CAPABILITY).await == Some(true) {
        return Some(rules);
    }
    tracing::warn!("term-rules: the runner takes no rules, launched without");
    None
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

fn answer(rules: &TermRules) -> Response<Body> {
    match serde_json::to_vec(rules) {
        Ok(bytes) => {
            let json = [(header::CONTENT_TYPE, "application/json")];
            with_etag(no_store((json, bytes).into_response()), rules.rev)
        }
        Err(_) => refused(StoreError::Io),
    }
}

fn refused(e: StoreError) -> Response<Body> {
    let internal = StatusCode::INTERNAL_SERVER_ERROR;
    match e {
        StoreError::Bad(why) => problem(ERR_BAD_RULES, StatusCode::BAD_REQUEST, "Bad Request", why),
        StoreError::Stale { current } => with_etag(
            stale_problem(ERR_RULES_STALE, "the rules", current),
            current,
        ),
        StoreError::Corrupt => problem(
            ERR_RULES_CORRUPT,
            internal,
            "Internal Server Error",
            "the rules are unreadable or have an unknown schema; the file was left untouched",
        ),
        StoreError::Io => problem(
            ERR_RULES_IO,
            internal,
            "Internal Server Error",
            "the rules could not be read or written",
        ),
    }
}

#[derive(Deserialize)]
pub struct RulesQuery {
    /// The folder a session is about to start in, absolute.
    cwd: Option<String>,
}

/// `GET /api/term-rules` — all of them, with their `ETag`. With `?cwd=` also the
/// main folder of the repository that folder is in, which says whose rules a
/// session there gets.
pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    query: Result<Query<RulesQuery>, QueryRejection>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let cwd = match query {
        Ok(Query(q)) => q.cwd,
        Err(_) => return bad_request("invalid query"),
    };
    let wanted = |cwd: &String| cwd.starts_with('/') && crate::routes::terms::free_text(cwd);
    if cwd.as_ref().is_some_and(|cwd| !wanted(cwd)) {
        return bad_request("`cwd` is an absolute path");
    }
    // A rename is atomic, so a reader never sees a torn file; no lock.
    let paths = Arc::clone(&state.paths);
    let read = tokio::task::spawn_blocking(move || load_doc(&paths).map(Doc::into_rules));
    match read.await.unwrap_or(Err(StoreError::Io)) {
        Ok(mut rules) => {
            rules.runner_takes = runner_takes(&state, CAPABILITY).await;
            if let Some(cwd) = cwd {
                rules.main = places::main_of(&state, &cwd, places::FORM_WAIT).await;
            }
            answer(&rules)
        }
        Err(e) => refused(e),
    }
}

/// `PUT /api/term-rules` — the text of one project, or of every session.
/// `If-Match` REQUIRED (428 without, 412 when stale).
pub async fn write(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let seen = match parse_if_match(&headers) {
        IfMatch::Rev(r) => r,
        IfMatch::Absent => {
            return problem(
                ERR_PRECONDITION_REQUIRED,
                StatusCode::PRECONDITION_REQUIRED,
                "Precondition Required",
                "PUT requires an `If-Match` header carrying the rules' ETag",
            )
        }
        IfMatch::Malformed => return bad_request("malformed If-Match header"),
    };
    let parsed: TermRulesWrite = match parse_body(&body) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let owner = Arc::clone(&state);
    let task = tokio::spawn(async move {
        let guard = owner.terminals.rules_lock.lock().await;
        let paths = Arc::clone(&owner.paths);
        let joined = tokio::task::spawn_blocking(move || apply(&paths, seen, parsed)).await;
        drop(guard);
        joined.unwrap_or(Err(StoreError::Io))
    });
    match task.await.unwrap_or(Err(StoreError::Io)) {
        Ok(mut rules) => {
            rules.runner_takes = runner_takes(&state, CAPABILITY).await;
            answer(&rules)
        }
        Err(e) => refused(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (tempfile::TempDir, KbPaths) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke");
        (tmp, paths)
    }

    fn put(project: Option<&str>, text: &str) -> TermRulesWrite {
        TermRulesWrite {
            project: project.map(str::to_string),
            text: text.to_string(),
        }
    }

    #[test]
    fn a_session_reads_the_rules_of_everywhere_and_of_the_nearest_project() {
        let (_tmp, paths) = paths();
        let read = |cwd: &str| compose(&load_doc(&paths).unwrap(), cwd, None);
        assert_eq!(read("/work/demo"), None);

        apply(&paths, 0, put(Some("demo"), "Tests run in CI only.")).unwrap();
        for cwd in [
            "/work/demo",
            "/work/demo/",
            "/work/demo/web",
            "/work/demo/.trees/x",
        ] {
            let text = read(cwd).unwrap();
            assert!(text.ends_with("In the project demo:\n\nTests run in CI only."));
        }
        for cwd in ["/", "/work", "/work/demo-2"] {
            assert_eq!(read(cwd), None, "{cwd}");
        }

        apply(&paths, 1, put(None, "Answer in Italian.")).unwrap();
        apply(&paths, 2, put(Some("web"), "Use the design tokens.")).unwrap();
        assert!(read("/other").unwrap().ends_with("\n\nAnswer in Italian."));
        let nested = read("/work/demo/web").unwrap();
        assert!(nested.contains("Answer in Italian.") && nested.contains("design tokens"));
        assert!(!nested.contains("CI only"));
    }

    /// A copy may lie anywhere: its own path is asked first, then the main folder.
    #[test]
    fn a_copy_reads_the_rules_of_its_main_folder() {
        let (_tmp, paths) = paths();
        // Rules keep the name as the folder spells it.
        apply(&paths, 0, put(Some("My_App"), "Tests run in CI only.")).unwrap();
        apply(&paths, 1, put(Some("copies"), "These are copies.")).unwrap();
        let doc = load_doc(&paths).unwrap();
        let read = |cwd: &str, main: &str| compose(&doc, cwd, Some(main)).unwrap_or_default();
        let own = "In the project My_App:\n\nTests run in CI only.";
        assert!(read("/tmp/login/web", "/work/My_App").ends_with(own));
        assert!(read("/copies/login", "/work/My_App").ends_with("These are copies."));
        assert_eq!(read("/tmp/login", "/work/my-app"), "");
        assert_eq!(compose(&doc, "/tmp/login", None), None);
    }

    #[test]
    fn a_write_needs_the_revision_it_saw_and_an_empty_text_takes_the_rules_away() {
        let (_tmp, paths) = paths();
        let first = apply(&paths, 0, put(Some("demo"), " One.\r\nTwo. \n")).unwrap();
        assert_eq!(
            (first.rev, first.projects[0].text.as_str()),
            (1, "One.\nTwo.")
        );
        assert_eq!(
            apply(&paths, 0, put(None, "x")),
            Err(StoreError::Stale { current: 1 })
        );
        // The same again changes nothing.
        assert_eq!(
            apply(&paths, 1, put(Some("demo"), "One.\nTwo."))
                .unwrap()
                .rev,
            1
        );
        let gone = apply(&paths, 1, put(Some("demo"), "  ")).unwrap();
        assert_eq!((gone.rev, gone.projects.len()), (2, 0));

        let long = "x".repeat(MAX_TEXT_BYTES + 1);
        for bad in [
            put(None, &long),
            put(None, "a\u{1b}[31m"),
            put(Some("work/demo"), "x"),
            put(Some(""), "x"),
        ] {
            assert!(matches!(apply(&paths, 2, bad), Err(StoreError::Bad(_))));
        }
        assert_eq!(load_doc(&paths).unwrap().rev, 2);
    }

    #[test]
    fn a_file_of_another_schema_is_left_as_it_is() {
        let (_tmp, paths) = paths();
        let theirs = br#"{"schema":"kb-term-rules/9","rev":4}"#;
        std::fs::create_dir_all(paths.term_rules_file().parent().unwrap()).unwrap();
        std::fs::write(paths.term_rules_file(), theirs).unwrap();
        assert_eq!(apply(&paths, 4, put(None, "x")), Err(StoreError::Corrupt));
        assert_eq!(std::fs::read(paths.term_rules_file()).unwrap(), theirs);
    }

    /// Two texts at their longest, and what is put around them.
    #[test]
    fn the_longest_rules_fit_in_what_the_runner_takes() {
        let (_tmp, paths) = paths();
        let long = "x".repeat(MAX_TEXT_BYTES);
        apply(&paths, 0, put(None, &long)).unwrap();
        apply(&paths, 1, put(Some("demo"), &long)).unwrap();
        let text = compose(&load_doc(&paths).unwrap(), "/work/demo", None).unwrap();
        assert!(text.len() < kb_term::wire::MAX_RULES_BYTES);
        assert!(kb_term::wire::RUNNER_CAPABILITIES.contains(&CAPABILITY));
    }
}
