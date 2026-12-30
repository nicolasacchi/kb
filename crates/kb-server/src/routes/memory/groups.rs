//! `GET /api/memory/groups`: every memory recall may return, by project: how
//! many each project has, and the first few of each. What the Memory page opens
//! with; "Show all" of one group is `?sort=&group=` on the recall route
//! (`list`), over the same population and in the same order.
//!
//! A listing for a person: nothing here reaches recall's scoring (#10).

use super::list::{
    drawn, now_unix, placed, population, read_corpora, Listed, Place, Shared, Sort, EVERY_PROJECT,
};
use super::{check_scope, Params, RecallResult};
use crate::middleware::Identity;
use crate::routes::context::DegradedLane;
use crate::state::KbHandles;
use axum::{
    body::Body,
    extract::{Extension, Query, State},
    http::Response,
    response::IntoResponse,
    Json,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

const DEFAULT_EACH: usize = 3;
const MAX_EACH: usize = 10;

#[derive(Debug, Default, Deserialize)]
pub struct GroupsQuery {
    /// One of the list's sorts; `newest` when absent.
    #[serde(default)]
    sort: Option<String>,
    /// How many memories of each group come along.
    #[serde(default)]
    each: Option<usize>,
}

/// The memories one project gets.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct MemoryGroup {
    /// The project, or `*` for the memories every project gets.
    pub name: String,
    /// How many memories stand in the group, not only in `hits`.
    pub total: u32,
    pub hits: Vec<RecallResult>,
}

/// Every memory recall may return, by project.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct MemoryGroupsResponse {
    /// `*` first, then the projects, the one with the newest memory first. A
    /// memory of two projects stands in both.
    pub groups: Vec<MemoryGroup>,
    /// How many memories there are, each counted once.
    pub total: u32,
    pub ms: u64,
    /// The corpora that did not answer: their memories are missing here.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<Vec<DegradedLane>>", optional))]
    pub degraded: Vec<DegradedLane>,
}

/// One group before its rows are read: the instant of its newest memory, how
/// many it holds, and where its first `each` stand among all rows.
#[derive(Debug, Default, PartialEq, Eq)]
struct Shelf {
    newest: i64,
    total: u32,
    first: Vec<usize>,
}

/// `rows` are in the list's order; each comes with the time it was written and
/// its groups.
fn shelves<'a>(
    rows: impl Iterator<Item = (i64, &'a [String])>,
    each: usize,
) -> Vec<(String, Shelf)> {
    let mut by_name: BTreeMap<String, Shelf> = BTreeMap::new();
    for (at, (written, groups)) in rows.enumerate() {
        for name in groups {
            let shelf = by_name.entry(name.clone()).or_default();
            shelf.newest = shelf.newest.max(written);
            shelf.total += 1;
            if shelf.first.len() < each {
                shelf.first.push(at);
            }
        }
    }
    let mut out: Vec<(String, Shelf)> = by_name.into_iter().collect();
    // Stable, so equal ones stay in name order.
    out.sort_by_key(|(name, shelf)| (name != EVERY_PROJECT, std::cmp::Reverse(shelf.newest)));
    out
}

/// `GET /api/memory/groups[?sort=ORDER&each=N&scope=…&project=…&for_kb=…]`.
pub async fn groups(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    Query(params): Query<Params>,
    Query(asked): Query<GroupsQuery>,
) -> Response<Body> {
    match compose(&state, &identity, &params, &asked).await {
        Ok(out) => Json(out).into_response(),
        Err(resp) => resp,
    }
}

#[allow(clippy::result_large_err)]
async fn compose(
    state: &KbHandles,
    identity: &Identity,
    params: &Params,
    asked: &GroupsQuery,
) -> Result<MemoryGroupsResponse, Response<Body>> {
    let started = Instant::now();
    check_scope(&params.scope)?;
    let sort = Sort::asked(asked.sort.as_deref(), Sort::Newest)?;
    let each = asked.each.unwrap_or(DEFAULT_EACH).clamp(1, MAX_EACH);
    let as_of = now_unix();

    let mut arms = read_corpora(state, params).await;
    let shared = Shared::take(&mut arms);
    let kept = population(&arms, &shared, params);
    let total = kept.len() as u32;
    let mut rows = placed(state, identity, kept, sort, as_of).await;
    rows.sort_unstable_by_key(|(place, _)| *place);
    let shelves = shelves(
        rows.iter().map(|(_, m)| {
            let written = m.doc.created_unix.or(m.doc.mtime_unix).unwrap_or(0);
            (written, m.groups.as_slice())
        }),
        each,
    );

    // One read for the rows of all groups, handed out again below.
    let first: Vec<(Place<'_>, Listed<'_>)> = shelves
        .iter()
        .flat_map(|(_, shelf)| &shelf.first)
        .map(|at| {
            let (place, m) = &rows[*at];
            let row = Listed {
                kb: m.kb,
                doc: m.doc,
                groups: Vec::new(),
            };
            (*place, row)
        })
        .collect();
    let mut hits = drawn(state, identity, params, first, &shared, as_of)
        .await
        .into_iter();
    let groups = shelves
        .into_iter()
        .map(|(name, shelf)| MemoryGroup {
            name,
            total: shelf.total,
            hits: hits.by_ref().take(shelf.first.len()).collect(),
        })
        .collect();

    Ok(MemoryGroupsResponse {
        groups,
        total,
        ms: started.elapsed().as_millis() as u64,
        degraded: shared.degraded,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everybodys_group_leads_then_the_project_written_last() {
        let names =
            |names: &[&str]| -> Vec<String> { names.iter().map(|n| n.to_string()).collect() };
        let rows = [
            (50, names(&["alpha"])),
            (40, names(&["beta", "gamma"])),
            (90, names(&["beta"])),
            (10, names(&["*"])),
            (30, names(&["beta"])),
        ];
        let got = shelves(rows.iter().map(|(at, g)| (*at, g.as_slice())), 2);
        let said: Vec<(&str, u32, &[usize])> = got
            .iter()
            .map(|(name, s)| (name.as_str(), s.total, s.first.as_slice()))
            .collect();
        assert_eq!(
            said,
            [
                ("*", 1, &[3][..]),
                ("beta", 3, &[1, 2][..]),
                ("alpha", 1, &[0][..]),
                ("gamma", 1, &[1][..]),
            ]
        );
    }
}
