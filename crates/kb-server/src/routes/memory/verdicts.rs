//! What the owner says about a memory: `useful` (a mark), `wrong` (no agent
//! gets it any more) and `not_here` (the agents of one project do not).
//!
//! * `PUT|DELETE /api/kb/{kb}/memories/{id}/verdict`: one press and its Undo.
//! * `GET` of the same address: what stands on one memory.
//! * `GET /api/memory/verdicts?project=`: what is set aside for a project.
//!
//! `wrong` and `not_here` are filters of recall, on the footing of forget and
//! of links: applied before scoring, undone without a trace. `useful` reaches
//! no filter, and none of the three reaches a score (invariant #10). Only the
//! routes here write them: a flag, a comment or a count never does.

use super::{
    about::{self, MemoryAbout},
    project_name, recall_corpora, Params,
};
use crate::middleware::{error_to_problem_json, Identity};
use crate::routes::context::{degraded_of, DegradedLane, QueryErrorClass};
use crate::routes::{buffered_join, resolve_kb, CorpusFut};
use crate::state::KbHandles;
use axum::{
    body::Body,
    extract::{Extension, Path, Query, State},
    http::Response,
    response::IntoResponse,
    Json,
};
use kb_core::storage::sqlite::{MemoryVerdictKind, MemoryVerdictRow};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

/// The longest `note`, in characters. His words are refused, never cut.
const NOTE_CHARS: usize = 280;
/// The longest name of a project.
const PROJECT_CHARS: usize = 128;
const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;

/// One thing the owner said about a memory.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemoryVerdict {
    pub verdict: MemoryVerdictKind,
    /// The project a `not_here` is about. Absent on the other two.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub project: Option<String>,
    /// His words. Agents may read them.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub note: Option<String>,
    pub by: String,
    /// Unix seconds.
    pub at: i64,
}

impl From<MemoryVerdictRow> for MemoryVerdict {
    fn from(row: MemoryVerdictRow) -> Self {
        Self {
            verdict: row.verdict,
            project: Some(row.project).filter(|p| !p.is_empty()),
            note: row.note,
            by: row.by_name,
            at: row.at,
        }
    }
}

impl MemoryVerdict {
    /// Whether it takes the memory from the agents of `here`.
    fn sets_aside(&self, here: Option<&str>) -> bool {
        match self.verdict {
            MemoryVerdictKind::Useful => false,
            MemoryVerdictKind::Wrong => true,
            MemoryVerdictKind::NotHere => here.is_some() && self.project.as_deref() == here,
        }
    }
}

/// The verdicts of one corpus, by the id of the memory.
#[derive(Debug, Default)]
pub(in crate::routes) struct Verdicts(HashMap<String, Vec<MemoryVerdict>>);

impl Verdicts {
    pub(in crate::routes) fn of(rows: Vec<MemoryVerdictRow>) -> Self {
        let mut by_id: HashMap<String, Vec<MemoryVerdict>> = HashMap::new();
        for row in rows {
            by_id
                .entry(row.artifact_id.clone())
                .or_default()
                .push(row.into());
        }
        Self(by_id)
    }

    pub(super) fn on(&self, id: &str) -> &[MemoryVerdict] {
        self.0.get(id).map_or(&[], Vec::as_slice)
    }

    /// Did the owner set `id` aside for the agents of `here`?
    pub(in crate::routes) fn sets_aside(&self, id: &str, here: Option<&str>) -> bool {
        self.on(id).iter().any(|v| v.sets_aside(here))
    }

    /// Did he set `id` aside at all, everywhere or in one project?
    pub(super) fn set_aside_somewhere(&self, id: &str) -> bool {
        self.on(id)
            .iter()
            .any(|v| v.verdict != MemoryVerdictKind::Useful)
    }

    /// Did he say `verdict` of `id`?
    pub(super) fn says(&self, id: &str, verdict: MemoryVerdictKind) -> bool {
        self.on(id).iter().any(|v| v.verdict == verdict)
    }

    /// Every memory that is set aside for `here`.
    pub(super) fn set_aside<'a>(
        &'a self,
        here: Option<&'a str>,
    ) -> impl Iterator<Item = &'a String> + 'a {
        self.0
            .iter()
            .filter(move |(_, said)| said.iter().any(|v| v.sets_aside(here)))
            .map(|(id, _)| id)
    }
}

/// The project that asks for a recall: `here`, or the first name of
/// `visible_to`, where an older client puts its own. Never the whole list: with
/// a `project_slugs` alias it also holds the corpus of another project.
pub(super) fn asking_project(params: &Params) -> Option<String> {
    let first = |csv: &Option<String>| -> Option<String> {
        let name = csv.as_deref()?.split(',').map(str::trim).next()?;
        asking_name(name)
    };
    first(&params.here).or_else(|| first(&params.visible_to))
}

/// The one spelling of a project here: the slug an agent asks with, so that
/// `My_App`, `my-app` and `memory-my-app` are the same. `None` names nothing.
pub(in crate::routes) fn asking_name(name: &str) -> Option<String> {
    let slug = kb_core::sessions::folder_slug(name.trim());
    (!slug.is_empty()).then(|| project_name(&slug).to_string())
}

#[derive(Debug, Deserialize)]
pub struct VerdictBody {
    pub verdict: MemoryVerdictKind,
    /// The project a `not_here` is about, as the name of a kb or of a folder;
    /// `memory-x` is `x`. No kb has to exist for it.
    #[serde(default)]
    pub project: Option<String>,
    /// Absent keeps the words that are there, an empty one takes them away.
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct VerdictQuery {
    pub verdict: MemoryVerdictKind,
    #[serde(default)]
    pub project: Option<String>,
}

/// What the owner says about one memory now.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct MemoryVerdictsResponse {
    pub verdicts: Vec<MemoryVerdict>,
}

/// The project as it is stored: a name for `not_here`, empty for the others.
fn stored_project(verdict: MemoryVerdictKind, project: Option<&str>) -> kb_core::Result<String> {
    let name = project.map(str::trim).filter(|p| !p.is_empty());
    let refuse = |why: &str| Err(kb_core::Error::BadRequest(why.to_string()));
    match (verdict, name) {
        (MemoryVerdictKind::NotHere, None) => refuse("not_here needs a project"),
        (MemoryVerdictKind::NotHere, Some(name)) => {
            if name.chars().count() > PROJECT_CHARS
                || name.chars().any(|c| c.is_control() || c == ',')
            {
                return refuse("project is not a name");
            }
            asking_name(name)
                .ok_or_else(|| kb_core::Error::BadRequest("project is not a name".to_string()))
        }
        (_, None) => Ok(String::new()),
        (_, Some(_)) => refuse("only not_here takes a project"),
    }
}

/// `GET /api/kb/{kb}/memories/{id}/verdict`: what the owner says about one
/// memory now. A caller that is about to forget it asks right before.
pub async fn read(
    State(state): State<Arc<KbHandles>>,
    Path((kb, id)): Path<(String, String)>,
) -> Response<Body> {
    let (kb_name, ctx) = match resolve_kb(&state, &kb) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if ctx.memory_scope.is_none() {
        return error_to_problem_json(&not_memories(kb_name.as_str()));
    }
    // Nothing changed, so nothing is said on the bus.
    answer(ctx, kb_name.as_str(), id, Ok(false)).await
}

/// `PUT /api/kb/{kb}/memories/{id}/verdict` `{verdict, project?, note?}`.
/// Idempotent. The three verdicts, and `not_here` of each project, stand beside
/// each other: one never replaces another.
pub async fn put(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    Path((kb, id)): Path<(String, String)>,
    Json(body): Json<VerdictBody>,
) -> Response<Body> {
    let (kb_name, ctx) = match resolve_kb(&state, &kb) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if ctx.memory_scope.is_none() {
        return error_to_problem_json(&not_memories(kb_name.as_str()));
    }
    let project = match stored_project(body.verdict, body.project.as_deref()) {
        Ok(project) => project,
        Err(e) => return error_to_problem_json(&e),
    };
    let note = body.note.map(|note| note.trim().to_string());
    if note
        .as_ref()
        .is_some_and(|n| n.chars().count() > NOTE_CHARS)
    {
        return error_to_problem_json(&kb_core::Error::BadRequest(format!(
            "note is longer than {NOTE_CHARS} characters"
        )));
    }
    match ctx.storage.get_by_id(id.clone()).await {
        Ok(Some(_)) => {}
        Ok(None) => {
            return error_to_problem_json(&kb_core::Error::NotFound(format!(
                "artifact {id} in kb {kb_name}"
            )))
        }
        Err(e) => return error_to_problem_json(&e),
    }
    let row = MemoryVerdictRow {
        artifact_id: id.clone(),
        project,
        verdict: body.verdict,
        note,
        by_name: identity.user,
        at: chrono::Utc::now().timestamp(),
    };
    let changed = ctx.storage.memory_verdict_set(row).await;
    answer(ctx, kb_name.as_str(), id, changed).await
}

/// `DELETE /api/kb/{kb}/memories/{id}/verdict?verdict=&project=`: the Undo of
/// one press. Idempotent, and a memory that is gone has nothing to take back.
pub async fn remove(
    State(state): State<Arc<KbHandles>>,
    Path((kb, id)): Path<(String, String)>,
    Query(asked): Query<VerdictQuery>,
) -> Response<Body> {
    let (kb_name, ctx) = match resolve_kb(&state, &kb) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if ctx.memory_scope.is_none() {
        return error_to_problem_json(&not_memories(kb_name.as_str()));
    }
    let project = match stored_project(asked.verdict, asked.project.as_deref()) {
        Ok(project) => project,
        Err(e) => return error_to_problem_json(&e),
    };
    let changed = ctx
        .storage
        .memory_verdict_remove(id.clone(), project, asked.verdict)
        .await;
    answer(ctx, kb_name.as_str(), id, changed).await
}

pub(super) fn not_memories(kb: &str) -> kb_core::Error {
    kb_core::Error::BadRequest(format!("kb {kb} is not a memory corpus"))
}

/// Says that something changed, by id only, and what stands now.
async fn answer(
    ctx: &crate::state::KbContext,
    kb: &str,
    id: String,
    changed: kb_core::Result<bool>,
) -> Response<Body> {
    match changed {
        Ok(false) => {}
        Ok(true) => {
            ctx.bus
                .emit("memory.verdict", serde_json::json!({ "kb": kb, "id": id }));
        }
        Err(e) => return error_to_problem_json(&e),
    }
    match ctx.storage.memory_verdicts_all().await {
        Ok(rows) => Json(MemoryVerdictsResponse {
            verdicts: Verdicts::of(rows).on(&id).to_vec(),
        })
        .into_response(),
        Err(e) => error_to_problem_json(&e),
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct SetAsideQuery {
    /// Only what is set aside for this project. Absent = in any of them.
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub cursor: Option<String>,
}

/// One memory that is set aside, and the press that did it.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SetAsideMemory {
    pub kb: String,
    pub id: String,
    pub title: String,
    pub source_relative: String,
    pub verdict: MemoryVerdict,
    pub about: MemoryAbout,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct SetAsideResponse {
    /// The newest press first.
    pub memories: Vec<SetAsideMemory>,
    /// How many there are in all, not on this page.
    pub total: u32,
    /// The `cursor` of the next page. Absent on the last one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub next_cursor: Option<String>,
    /// The corpora that did not answer: what they hold is missing here.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<Vec<DegradedLane>>", optional))]
    pub degraded: Vec<DegradedLane>,
}

/// Where a press stands in the list, ascending.
type Place = (i64, String, String, &'static str, String);

fn place_of(kb: &str, id: &str, said: &MemoryVerdict) -> Place {
    (
        said.at.saturating_neg(),
        kb.to_string(),
        id.to_string(),
        said.verdict.as_str(),
        said.project.clone().unwrap_or_default(),
    )
}

/// `at:kb:id:verdict:project`. The project is last: it may hold a colon.
fn read_cursor(raw: &str) -> Option<Place> {
    let mut parts = raw.splitn(5, ':');
    let at: i64 = parts.next()?.parse().ok()?;
    let (kb, id) = (parts.next()?.to_string(), parts.next()?.to_string());
    let verdict = MemoryVerdictKind::parse(parts.next()?)?.as_str();
    Some((
        at.saturating_neg(),
        kb,
        id,
        verdict,
        parts.next()?.to_string(),
    ))
}

fn write_cursor((at, kb, id, verdict, project): &Place) -> String {
    format!("{}:{kb}:{id}:{verdict}:{project}", at.saturating_neg())
}

/// Do the agents of `here` read the corpus `kb` by its `project_slugs`?
fn reads_by_alias(state: &KbHandles, kb: &str, here: &str) -> bool {
    let of_kb = state.kbs.iter().find(|(name, _)| name.as_str() == kb);
    of_kb.is_some_and(|(_, ctx)| {
        let mut slugs = ctx.project_slugs.iter();
        slugs.any(|slug| asking_name(slug).as_deref() == Some(here))
    })
}

/// `GET /api/memory/verdicts?project=&limit=&cursor=`: what the owner set
/// aside. For a project those are its `not_here` ones, and the `wrong` ones its
/// agents would have got: its own and the shared ones.
pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Query(asked): Query<SetAsideQuery>,
) -> Response<Body> {
    let project = asked
        .project
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let project = match project.map(asking_name) {
        Some(None) => {
            return error_to_problem_json(&kb_core::Error::BadRequest(
                "project is not a name".to_string(),
            ))
        }
        named => named.flatten(),
    };
    let project = project.as_deref();
    let after = match asked.cursor.as_deref().filter(|raw| !raw.is_empty()) {
        None => None,
        Some(raw) => match read_cursor(raw) {
            Some(place) => Some(place),
            None => {
                return error_to_problem_json(&kb_core::Error::BadRequest(format!(
                    "unreadable cursor {raw:?}"
                )))
            }
        },
    };
    let limit = asked.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);

    let mut futs: Vec<CorpusFut<'_, (&str, kb_core::Result<Verdicts>)>> = Vec::new();
    for (name, ctx) in recall_corpora(&state, "all", None) {
        futs.push(Box::pin(async move {
            let rows = ctx.storage.memory_verdicts_all().await;
            (name.as_str(), rows.map(Verdicts::of))
        }));
    }
    let mut degraded = Vec::new();
    let mut said: Vec<(Place, MemoryVerdict)> = Vec::new();
    let mut keys = Vec::new();
    for (kb, verdicts) in buffered_join(futs, state.fanout_cap).await {
        let verdicts = match verdicts {
            Ok(verdicts) => verdicts,
            Err(e) => {
                tracing::warn!(kb, error = %e, "set-aside memories: verdicts unreadable");
                degraded.push(degraded_of(kb, "memory.verdicts", QueryErrorClass::Storage));
                continue;
            }
        };
        for (id, rows) in verdicts.0 {
            let before = said.len();
            said.extend(
                rows.into_iter()
                    .filter(|v| match project {
                        None => v.verdict != MemoryVerdictKind::Useful,
                        here => v.sets_aside(here),
                    })
                    .map(|v| (place_of(kb, &id, &v), v)),
            );
            if said.len() > before {
                keys.push((kb.to_string(), id));
            }
        }
    }
    let mut known = about::of(&state, &keys).await;
    degraded.append(&mut known.degraded);
    said.retain(|((_, kb, id, ..), v)| {
        // Gone, or in a corpus whose rows could not be read.
        let Some(row) = known.rows.get(&(kb.clone(), id.clone())) else {
            return false;
        };
        let reaches = match (v.verdict, project) {
            (MemoryVerdictKind::Wrong, Some(here)) => {
                let reach = &row.about.reach;
                reach.reaches(here)
                    || (reads_by_alias(&state, kb, here) && reach.reaches(project_name(kb)))
            }
            _ => true,
        };
        reaches && !row.about.forgotten
    });
    said.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let total = said.len() as u32;
    let start = after.map_or(0, |at| said.partition_point(|(place, _)| *place <= at));
    let more = said.len() > start + limit;
    let page: Vec<_> = said.into_iter().skip(start).take(limit).collect();
    let next_cursor = page
        .last()
        .filter(|_| more)
        .map(|(place, _)| write_cursor(place));
    let memories = page
        .into_iter()
        .filter_map(|((_, kb, id, ..), verdict)| {
            let row = known.rows.get(&(kb.clone(), id.clone()))?.clone();
            Some(SetAsideMemory {
                kb,
                id,
                title: row.title,
                source_relative: row.source_relative,
                verdict,
                about: row.about,
            })
        })
        .collect();
    Json(SetAsideResponse {
        memories,
        total,
        next_cursor,
        degraded,
    })
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(verdict: MemoryVerdictKind, project: &str) -> MemoryVerdictRow {
        MemoryVerdictRow {
            artifact_id: "m".into(),
            project: project.into(),
            verdict,
            note: None,
            by_name: "operator".into(),
            at: 100,
        }
    }

    #[test]
    fn useful_never_sets_aside_and_not_here_only_in_its_project() {
        use MemoryVerdictKind::{NotHere, Useful, Wrong};
        let useful = Verdicts::of(vec![said(Useful, "")]);
        assert!(!useful.sets_aside("m", None));
        assert!(!useful.sets_aside("m", Some("alpha")));
        let here = Verdicts::of(vec![said(Useful, ""), said(NotHere, "alpha")]);
        assert!(here.sets_aside("m", Some("alpha")));
        assert!(!here.sets_aside("m", Some("beta")));
        assert!(
            !here.sets_aside("m", None),
            "nobody asks: nothing to filter"
        );
        let wrong = Verdicts::of(vec![said(Wrong, "")]);
        for project in [None, Some("alpha")] {
            assert!(wrong.sets_aside("m", project));
        }
        assert!(!wrong.sets_aside("other", None));
    }

    #[test]
    fn the_first_name_asks_and_here_goes_before_it() {
        let params = |here: Option<&str>, visible_to: Option<&str>| Params {
            here: here.map(str::to_string),
            visible_to: visible_to.map(str::to_string),
            ..Params::default()
        };
        let asks = |here, visible_to| asking_project(&params(here, visible_to));
        assert_eq!(asks(None, None), None);
        assert_eq!(asks(Some(" "), None), None);
        assert_eq!(
            asks(None, Some("alpha,memory-beta")).as_deref(),
            Some("alpha")
        );
        assert_eq!(
            asks(Some("memory-gamma"), Some("alpha")).as_deref(),
            Some("gamma")
        );
        assert_eq!(asks(Some("My_App"), None).as_deref(), Some("my-app"));
    }

    #[test]
    fn a_project_is_stored_under_one_name() {
        use MemoryVerdictKind::{NotHere, Useful, Wrong};
        for name in ["alpha", " memory-alpha "] {
            assert_eq!(stored_project(NotHere, Some(name)).unwrap(), "alpha");
        }
        // The slug an agent of that folder asks with.
        assert_eq!(stored_project(NotHere, Some("My_App")).unwrap(), "my-app");
        assert!(stored_project(NotHere, Some("---")).is_err());
        assert_eq!(stored_project(Wrong, Some("")).unwrap(), "");
        assert!(stored_project(NotHere, None).is_err());
        assert!(stored_project(NotHere, Some("a,b")).is_err());
        assert!(stored_project(Useful, Some("alpha")).is_err());
    }

    #[test]
    fn a_cursor_reads_back() {
        let place = place_of(
            "facts",
            "m",
            &said(MemoryVerdictKind::NotHere, "a:b").into(),
        );
        assert_eq!(read_cursor(&write_cursor(&place)), Some(place));
        for raw in ["", "x", "1:facts:m:loud:", "1:facts:m"] {
            assert_eq!(read_cursor(raw), None, "{raw}");
        }
    }
}
