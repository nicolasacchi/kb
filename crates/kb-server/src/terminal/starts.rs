//! `GET /api/term-starts`: the projects the operator works on, each with what a
//! new session there usually is, so that the launcher asks nothing kb knows.
//!
//! A terminal-tier route beside `/api/term-launches`: [`gate_read`] is the
//! FIRST statement of the handler, so token callers are refused and loopback
//! does not bypass. It answers names and folders: they are never logged, never
//! on an event and never indexed. It never dials the runner and has no CLI verb.
//!
//! What the answer is made of is in [`kb_core::sessions::starts`]. The rows of
//! a corpus are kept until a session is written there, so an opening of the
//! launcher normally reads nothing. The rest is made for each request: the
//! thirty days move, and a session starts or stops running without a capture.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Response};
use axum::response::IntoResponse;
use axum::{Extension, Json};
use kb_core::sessions::starts::{compose, StartRow, Starts};
use serde::Serialize;

use super::wire::Harness;
use crate::middleware::{error_to_problem_json, Identity};
use crate::routes::sessions::{live_name_rungs, project_rule};
use crate::routes::terms::no_store;
use crate::routes::{buffered_join, CorpusFut};
use crate::session_names::GivenNames;
use crate::state::KbHandles;
use crate::terminal::gate::gate_read;
use crate::terminal::pause;

// The wire types. No `Debug`: names and folders must not be formatted into a log
// line or a panic message by accident. (Plain comments: ts-rs would copy doc
// comments into the generated TS files.)

// `projects`: the one to offer first is first. `models`: for each tool the model
// it was used with last, to be shown only: a capture knows neither its provider
// nor its thinking level.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct TermStarts {
    pub projects: Vec<TermStartProject>,
    pub models: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub last_harness: Option<String>,
}

// Where a new session of a project starts. Times are unix seconds.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct TermStartProject {
    pub id: String,
    pub name: String,
    pub cwd: String,
    pub harness: String,
    pub starts_30d: u32,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub last_start_unix: i64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub active_unix: i64,
    pub last: TermStartLast,
}

// The session of the project that was active last. `running`: it has not ended,
// in a terminal of kb or elsewhere. `cwd` is where IT ran.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Serialize)]
pub struct TermStartLast {
    pub session_id: String,
    pub name: String,
    pub harness: String,
    pub cwd: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub active_unix: i64,
    pub running: bool,
}

/// `GET /api/term-starts`.
pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let mut futs: Vec<CorpusFut<'_, Option<Arc<Vec<StartRow>>>>> = Vec::new();
    for (kb, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            ctx.storage
                .session_starts()
                .await
                .inspect_err(|e| {
                    tracing::warn!(kb = %kb, error = %e, "term-starts: a corpus was not read");
                })
                .ok()
        }));
    }
    let Some(rows) = answered(buffered_join(futs, state.fanout_cap).await) else {
        return failed();
    };
    let rule = project_rule(&state).await;
    let now = pause::now_unix();
    let mut running = state.live_registry.known_session_ids();
    running.retain(|sid| !state.live_registry.has_ended(sid));
    // One that has been silent since kb started runs all the same.
    if let Some(look) = super::holders::recent(&state).await {
        running.extend(look.held_ids());
    }
    let names = state.session_names.seen();
    // Some thousand rows to group and two hundred names to scrub.
    let made = tokio::task::spawn_blocking(move || {
        let tools = Harness::ALL.map(Harness::as_str);
        let rows = rows.iter().flat_map(|corpus| corpus.iter());
        reply_of(compose(rows, now, &tools, &rule), &running, &names)
    });
    match made.await {
        Ok(reply) => no_store(Json(reply).into_response()),
        Err(_) => failed(),
    }
}

/// What the corpora that answered said. `None`: there are some, and none did.
fn answered<T>(answers: Vec<Option<T>>) -> Option<Vec<T>> {
    let asked = answers.len();
    let read: Vec<T> = answers.into_iter().flatten().collect();
    (asked == 0 || !read.is_empty()).then_some(read)
}

fn failed() -> Response<Body> {
    no_store(error_to_problem_json(&kb_core::Error::Internal(
        anyhow::anyhow!("the projects could not be read"),
    )))
}

fn reply_of(starts: Starts, running: &HashSet<String>, names: &GivenNames) -> TermStarts {
    let projects = starts.projects.into_iter().map(|p| {
        let mut last = p.last;
        names.put_on_title(&last.session_id, None, &mut last.title);
        let rungs = live_name_rungs(
            None,
            last.title.as_deref(),
            last.first_user_prompt.as_deref(),
            Some(&p.name),
            &last.session_id,
        );
        TermStartProject {
            id: p.id,
            name: p.name,
            cwd: p.cwd,
            harness: p.harness,
            starts_30d: p.recent_starts,
            last_start_unix: p.last_start_at,
            active_unix: last.active_at,
            last: TermStartLast {
                name: rungs.into_iter().next().map(|r| r.1).unwrap_or_default(),
                running: running.contains(&last.session_id),
                session_id: last.session_id,
                harness: last.harness,
                cwd: last.cwd,
                active_unix: last.active_at,
            },
        }
    });
    TermStarts {
        projects: projects.collect(),
        models: starts.models,
        last_harness: starts.last_harness,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::sessions::ProjectRule;

    const NOW: i64 = 1_800_000_000;
    const KEY: &str = concat!("AKIA", "ABCDEFGHIJKLMNOP");

    fn row(id: &str, slug: &str, title: Option<&str>, prompt: &str) -> StartRow {
        StartRow {
            session_id: id.into(),
            started_at: NOW - 60,
            ended_at: NOW - 30,
            harness: "omp".into(),
            cwd: format!("/w/{slug}"),
            project_slug: Some(slug.into()),
            model: Some("luna".into()),
            title: title.map(str::to_string),
            first_user_prompt: Some(prompt.into()),
            ..StartRow::default()
        }
    }

    fn reply(rows: &[StartRow], running: &[&str]) -> TermStarts {
        let tools = Harness::ALL.map(Harness::as_str);
        let starts = compose(rows.iter(), NOW, &tools, &ProjectRule::default());
        let running = running.iter().map(|s| s.to_string()).collect();
        let names = GivenNames::test(&[("s-named-01", "Shed")]);
        reply_of(starts, &running, &names)
    }

    #[test]
    fn a_given_name_comes_before_the_title() {
        let got = reply(&[row("s-named-01", "yard", Some("a title"), "x")], &[]);
        assert_eq!(got.projects[0].last.name, "Shed");
    }

    #[test]
    fn the_name_of_the_last_session_comes_without_secrets() {
        let secret = format!("use {KEY} for it");
        let got = reply(
            &[
                row("s-one-0001", "garden", Some("Watering plan"), "x"),
                row("s-two-0001", "kitchen", Some(&secret), "Move the shelves"),
                row("s-three-01", "porch", Some(&secret), &secret),
            ],
            &["s-two-0001"],
        );
        let last: Vec<(&str, &str, bool)> = got
            .projects
            .iter()
            .map(|p| (p.name.as_str(), p.last.name.as_str(), p.last.running))
            .collect();
        let garden = ("garden", "Watering plan", false);
        assert_eq!(last[0], garden);
        let wire = serde_json::to_string(&got).unwrap_or_default();
        assert!(!wire.contains(KEY), "{wire}");
        assert_eq!((last[1].0, last[1].2), ("kitchen", true));
        assert_eq!(got.models["omp"], "luna");
        assert_eq!(got.last_harness.as_deref(), Some("omp"));
    }

    #[test]
    fn one_corpus_that_fails_is_left_out_and_all_of_them_are_an_error() {
        assert_eq!(answered(vec![Some(1), None, Some(3)]), Some(vec![1, 3]));
        assert_eq!(answered::<i32>(vec![None, None]), None);
        assert_eq!(answered::<i32>(Vec::new()), Some(Vec::new()));
    }
}
