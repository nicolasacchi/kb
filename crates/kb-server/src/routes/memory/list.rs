//! Every memory recall may return, one page at a time: what
//! `GET /api/memory/recall` answers when the request carries `sort=`,
//! `cursor=` or `group=`. Without them nothing here runs.
//!
//! Recall's own answer to an empty query cannot be paged. It takes the newest
//! rows of each corpus and ranks them by their position there, so one new
//! memory moves the score of every other. Here the place of a row depends on
//! that row alone and on the instant of the first page, which the cursor
//! carries: a memory added while someone reads pushes nothing across a page
//! break.

use super::{
    apply_verdicts, check_scope, enrich_page, fetch_reading, fetch_recall_stats, in_scope,
    never_opened_by_human, own_project,
    pairs::reach_of,
    project_hits, recall_hit, recallable,
    verdicts::{asking_project, Verdicts},
    LinkFilter, Params, RecallResult, MAX_LIMIT,
};
use crate::middleware::{error_to_problem_json, Identity};
use crate::routes::context::{
    classify_query_error, deadline_at, degraded_of, within_deadline, DegradedLane, QueryErrorClass,
};
use crate::routes::{buffered_join, CorpusFut};
use crate::state::{KbContext, KbHandles};
use axum::{body::Body, http::Response};
use kb_core::docs_query::DocRow;
use kb_core::memory::{has_failed_outcome_tag, rerank_with_policy, DecayPolicy, DEFAULT_SALIENCE};
use kb_core::storage::lance::{DocSummary, RowFilter};
use kb_core::types::KbName;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

/// The two parameters that ask for a list. Not part of [`Params`]: only the
/// HTTP route can page.
#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    sort: Option<String>,
    /// `next_cursor` of the page before; absent or empty for the first page.
    #[serde(default)]
    cursor: Option<String>,
    /// Only the memories of one group of `GET /api/memory/groups`, by its
    /// name. Absent or empty = all of them.
    #[serde(default)]
    group: Option<String>,
}

impl ListQuery {
    pub(super) fn is_list(&self) -> bool {
        self.sort.is_some() || self.cursor.is_some() || self.group.is_some()
    }
}

/// One page of the list of every memory recall may return.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct MemoryListResponse {
    pub hits: Vec<RecallResult>,
    /// How many memories the whole list holds, not this page.
    pub total: u32,
    /// The `cursor` of the next page. Absent on the last one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub next_cursor: Option<String>,
    pub ms: u64,
    /// The corpora that did not answer: their memories are missing here.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<Vec<DegradedLane>>", optional))]
    pub degraded: Vec<DegradedLane>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sort {
    /// Salience times decay, the highest first.
    Strongest,
    Newest,
    /// The latest recall first; never recalled comes last.
    LastRecalled,
    /// The fewest recalls first.
    LeastRecalled,
    /// Recalled by agents and never opened by this reader first, as in
    /// `?sort=unverified` of the census.
    Unverified,
}

impl Sort {
    const ALL: [Self; 5] = [
        Self::Strongest,
        Self::Newest,
        Self::LastRecalled,
        Self::LeastRecalled,
        Self::Unverified,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Strongest => "strongest",
            Self::Newest => "newest",
            Self::LastRecalled => "last-recalled",
            Self::LeastRecalled => "least-recalled",
            Self::Unverified => "unverified",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }

    /// The sort a request names, `absent` when it names none.
    #[allow(clippy::result_large_err)]
    pub(super) fn asked(name: Option<&str>, absent: Self) -> Result<Self, Response<Body>> {
        let Some(name) = name.filter(|name| !name.is_empty()) else {
            return Ok(absent);
        };
        Self::parse(name).ok_or_else(|| {
            let known = Self::ALL.map(Self::name).join(", ");
            error_to_problem_json(&kb_core::Error::BadRequest(format!(
                "unsupported sort {name:?}; expected: {known}"
            )))
        })
    }

    /// Does the order need the recall ledger?
    fn reads_recalls(self) -> bool {
        matches!(
            self,
            Self::LastRecalled | Self::LeastRecalled | Self::Unverified
        )
    }
}

/// Where a row stands, ascending. The corpus and the id make it unique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Place<'a> {
    first: i64,
    second: i64,
    kb: &'a str,
    id: &'a str,
}

/// What a row's order may read besides the row itself.
#[derive(Debug, Clone, Copy, Default)]
struct Attention {
    recall_count: u32,
    last_recalled_at: Option<i64>,
    never_opened: bool,
}

fn place_of<'a>(
    sort: Sort,
    kb: &'a str,
    doc: &'a DocSummary,
    as_of: i64,
    seen: Attention,
) -> Place<'a> {
    let written = doc.created_unix.or(doc.mtime_unix);
    let newest = written.unwrap_or(0).saturating_neg();
    let (first, second) = match sort {
        Sort::Strongest => {
            let strength =
                kb_core::memory::strength(doc.kb_salience, doc.kb_decay.as_deref(), written, as_of);
            // The bits of two floats that are not negative order as the floats.
            (-i64::from(strength.max(0.0).to_bits()), newest)
        }
        Sort::Newest => (newest, 0),
        Sort::LastRecalled => (seen.last_recalled_at.unwrap_or(0).saturating_neg(), newest),
        Sort::LeastRecalled => (i64::from(seen.recall_count), newest),
        Sort::Unverified => {
            let hot = seen.recall_count > 0 && seen.never_opened;
            (i64::from(!hot), -i64::from(seen.recall_count))
        }
    };
    Place {
        first,
        second,
        kb,
        id: &doc.id,
    }
}

/// `sort:as_of:first:second:kb:id`. Opaque to callers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cursor<'a> {
    sort: Sort,
    /// The instant of the first page: decay and recalls are read as they were
    /// then, or rows would change places between two pages.
    as_of: i64,
    after: Place<'a>,
}

impl<'a> Cursor<'a> {
    fn parse(raw: &'a str) -> Option<Self> {
        let mut parts = raw.split(':');
        let cursor = Self {
            sort: Sort::parse(parts.next()?)?,
            as_of: parts.next()?.parse().ok()?,
            after: Place {
                first: parts.next()?.parse().ok()?,
                second: parts.next()?.parse().ok()?,
                kb: parts.next()?,
                id: parts.next()?,
            },
        };
        // The bound keeps `as_of - written` from overflowing.
        let sane = (0..=i64::from(u32::MAX)).contains(&cursor.as_of);
        (sane && parts.next().is_none()).then_some(cursor)
    }

    fn render(&self) -> String {
        let (sort, as_of, at) = (self.sort.name(), self.as_of, self.after);
        format!(
            "{sort}:{as_of}:{}:{}:{}:{}",
            at.first, at.second, at.kb, at.id
        )
    }
}

/// The `limit` rows after `after` in the order of `rows`, and whether more
/// follow them.
fn page_after<'a, T>(
    mut rows: Vec<(Place<'a>, T)>,
    after: Option<Place<'a>>,
    limit: usize,
) -> (Vec<(Place<'a>, T)>, bool) {
    rows.sort_unstable_by_key(|(place, _)| *place);
    let start = after.map_or(0, |at| rows.partition_point(|(place, _)| *place <= at));
    let more = rows.len() > start + limit;
    (rows.into_iter().skip(start).take(limit).collect(), more)
}

/// One corpus as the list reads it.
pub(super) struct Arm<'a> {
    name: &'a KbName,
    /// The project whose own corpus this is; `None` = a global one.
    project: Option<&'a str>,
    source_path: &'a PathBuf,
    rows: Arc<Vec<DocRow>>,
    pinned: Option<HashSet<String>>,
    links: HashMap<String, HashSet<String>>,
    verdicts: Verdicts,
    /// Salience at or under it is out of recall, pinned memories excepted.
    floor: f32,
    degraded: Option<DegradedLane>,
}

pub(super) fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The rows come from the gallery snapshot of each corpus, which the daemon
/// holds in memory until the index changes: a page costs one sort of the light
/// keys and the display reads of its own rows.
#[allow(clippy::result_large_err)]
pub(super) async fn page(
    state: &KbHandles,
    identity: &Identity,
    params: &Params,
    asked: &ListQuery,
) -> Result<MemoryListResponse, Response<Body>> {
    let started = Instant::now();
    check_scope(&params.scope)?;
    let refuse = |why: String| Err(error_to_problem_json(&kb_core::Error::BadRequest(why)));
    if !params.q.trim().is_empty() {
        return refuse("a list of every memory takes no q".to_string());
    }
    let cursor = match asked.cursor.as_deref().filter(|raw| !raw.is_empty()) {
        None => None,
        Some(raw) => match Cursor::parse(raw) {
            Some(cursor) => Some(cursor),
            None => return refuse(format!("unreadable cursor {raw:?}")),
        },
    };
    let absent = cursor.map_or(Sort::Strongest, |c| c.sort);
    let sort = Sort::asked(asked.sort.as_deref(), absent)?;
    if cursor.is_some_and(|c| c.sort != sort) {
        return refuse("the cursor belongs to another sort".to_string());
    }
    let as_of = cursor.map_or_else(now_unix, |c| c.as_of);
    let limit = params.limit.unwrap_or(MAX_LIMIT).clamp(1, MAX_LIMIT);

    let mut arms = read_corpora(state, params).await;
    let shared = Shared::take(&mut arms);
    let mut kept = population(&arms, &shared, params);
    if let Some(group) = asked.group.as_deref().filter(|name| !name.is_empty()) {
        kept.retain(|m| m.groups.iter().any(|name| name == group));
    }
    let total = kept.len() as u32;

    let rows = placed(state, identity, kept, sort, as_of).await;
    let (rows, more) = page_after(rows, cursor.map(|c| c.after), limit);
    let next_cursor = rows.last().filter(|_| more).map(|(after, _)| {
        Cursor {
            sort,
            as_of,
            after: *after,
        }
        .render()
    });

    let hits = drawn(state, identity, params, rows, &shared, as_of).await;

    Ok(MemoryListResponse {
        hits,
        total,
        next_cursor,
        ms: started.elapsed().as_millis() as u64,
        degraded: shared.degraded,
    })
}

/// What the corpora hold beside their rows, by name or by id.
#[derive(Default)]
pub(super) struct Shared {
    pub(super) degraded: Vec<DegradedLane>,
    source_paths: HashMap<String, PathBuf>,
    pinned_by_kb: HashMap<String, HashSet<String>>,
    links_by_id: HashMap<String, HashSet<String>>,
    verdicts_by_kb: HashMap<String, Verdicts>,
}

impl Shared {
    pub(super) fn take(arms: &mut [Arm<'_>]) -> Self {
        let mut out = Self::default();
        for arm in arms {
            out.degraded.extend(arm.degraded.take());
            out.source_paths
                .insert(arm.name.to_string(), arm.source_path.clone());
            if let Some(pinned) = arm.pinned.take() {
                out.pinned_by_kb.insert(arm.name.to_string(), pinned);
            }
            out.verdicts_by_kb
                .insert(arm.name.to_string(), std::mem::take(&mut arm.verdicts));
            for (id, kbs) in std::mem::take(&mut arm.links) {
                out.links_by_id.entry(id).or_default().extend(kbs);
            }
        }
        out
    }
}

/// One memory of the list, before it has a place in it.
pub(super) struct Listed<'a> {
    pub(super) kb: &'a str,
    pub(super) doc: &'a DocSummary,
    /// The groups it stands in, never empty ([`groups_of`]).
    pub(super) groups: Vec<String>,
}

/// The name of the group of the memories that every project gets.
pub(super) const EVERY_PROJECT: &str = "*";

/// Where a memory stands when they are read by project: a project's own corpus
/// is that project's; one of a global corpus is everybody's, or stands with
/// each project it is linked to.
fn groups_of(project: Option<&str>, links: Option<&HashSet<String>>) -> Vec<String> {
    if let Some(project) = project {
        return vec![project.to_string()];
    }
    let reach = reach_of(None, links);
    if reach.every_project {
        return vec![EVERY_PROJECT.to_string()];
    }
    reach.projects
}

/// The population is recall's own: no transcript, nothing forgotten,
/// superseded or under the salience floor, nothing the link filters hide. What
/// the owner set aside is there, marked: a person reads this list, and it is
/// where he finds it again.
pub(super) fn population<'a>(
    arms: &'a [Arm<'_>],
    shared: &Shared,
    params: &Params,
) -> Vec<Listed<'a>> {
    let superseded: HashSet<&str> = arms
        .iter()
        .flat_map(|arm| recallable(&arm.rows))
        .filter_map(|doc| doc.kb_supersedes.as_deref())
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .collect();
    let link_filter = LinkFilter::of(params);
    let mut kept = Vec::new();
    for arm in arms {
        let kb = arm.name.as_str();
        let pinned = shared.pinned_by_kb.get(kb);
        kept.extend(
            recallable(&arm.rows)
                .filter(|doc| {
                    // A pinned set that could not be read hides nothing.
                    pinned.is_none_or(|set| set.contains(&doc.id))
                        || doc.kb_salience.unwrap_or(DEFAULT_SALIENCE) > arm.floor
                })
                .filter(|doc| doc.kb_status.as_deref() != Some("forgotten"))
                .filter(|doc| !superseded.contains(doc.id.as_str()))
                .filter(|doc| link_filter.admits(shared.links_by_id.get(&doc.id)))
                .map(|doc| Listed {
                    kb,
                    doc,
                    groups: groups_of(arm.project, shared.links_by_id.get(&doc.id)),
                }),
        );
    }
    kept
}

/// Each memory with its place in `sort`, in the order they came.
pub(super) async fn placed<'a>(
    state: &KbHandles,
    identity: &Identity,
    kept: Vec<Listed<'a>>,
    sort: Sort,
    as_of: i64,
) -> Vec<(Place<'a>, Listed<'a>)> {
    let mut ids_by_kb: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if sort.reads_recalls() {
        for m in &kept {
            ids_by_kb
                .entry(m.kb.to_string())
                .or_default()
                .push(m.doc.id.clone());
        }
    }
    let recalls = fetch_recall_stats(state, &ids_by_kb, Some(as_of)).await;
    let opened = if sort == Sort::Unverified {
        fetch_reading(state, &ids_by_kb, &identity.user).await
    } else {
        HashMap::new()
    };
    kept.into_iter()
        .map(|m| {
            let seen = if sort.reads_recalls() {
                let key = (m.kb.to_string(), m.doc.id.clone());
                let (recall_count, last_recalled_at, ..) =
                    recalls.get(&key).copied().unwrap_or((0, None, 0, 0));
                Attention {
                    recall_count,
                    last_recalled_at,
                    never_opened: never_opened_by_human(opened.get(&key)),
                }
            } else {
                Attention::default()
            };
            (place_of(sort, m.kb, m.doc, as_of, seen), m)
        })
        .collect()
}

/// The rows as recall's hits, in the order given.
pub(super) async fn drawn(
    state: &KbHandles,
    identity: &Identity,
    params: &Params,
    rows: Vec<(Place<'_>, Listed<'_>)>,
    shared: &Shared,
    as_of: i64,
) -> Vec<RecallResult> {
    let none = HashSet::new();
    let mut scored = Vec::with_capacity(rows.len());
    let mut failed: HashSet<(String, String)> = HashSet::new();
    for (place, Listed { doc, .. }) in rows {
        if has_failed_outcome_tag(&doc.tags) {
            failed.insert((place.kb.to_string(), doc.id.clone()));
        }
        let pinned = shared
            .pinned_by_kb
            .get(place.kb)
            .is_some_and(|set| set.contains(&doc.id));
        // One by one: the scorer orders its hits and keeps one per id, but the
        // order here is the list's, and two corpora may hold the same id. No
        // query ranked anything, so every row has rank 0.
        scored.extend(rerank_with_policy(
            vec![recall_hit(place.kb, doc.clone(), 0, pinned)],
            &none,
            as_of,
            1,
            DecayPolicy::Loose,
        ));
    }
    let mut hits = project_hits(
        scored,
        &shared.source_paths,
        &shared.pinned_by_kb,
        &shared.links_by_id,
    );
    apply_verdicts(
        &mut hits,
        &shared.verdicts_by_kb,
        asking_project(params).as_deref(),
    );
    enrich_page(
        state,
        &mut hits,
        &identity.user,
        params.with_weekly,
        as_of,
        &failed,
    )
    .await;
    hits
}

/// The in-scope corpora in name order. One that fails or misses the deadline
/// is there without rows and named in `degraded`.
pub(super) async fn read_corpora<'a>(state: &'a KbHandles, params: &'a Params) -> Vec<Arm<'a>> {
    let deadline = deadline_at(params.deadline_ms);
    let corpora: Vec<(&KbName, &KbContext)> = state
        .kbs
        .iter()
        .filter(|(name, ctx)| in_scope(&params.scope, params.project.as_deref(), name, ctx))
        .collect();
    let corpora = state
        .corpora_holding(corpora, RowFilter::Documents, deadline)
        .await;
    let daemon_policy = *state.memory_policy.read().await;
    let mut futs: Vec<CorpusFut<'a, Arm<'a>>> = Vec::new();
    for (name, ctx, _) in corpora {
        let policy = if params.no_floor {
            DecayPolicy::Loose
        } else {
            ctx.memory_decay_policy.unwrap_or(daemon_policy)
        };
        futs.push(Box::pin(async move {
            let read = async {
                tokio::join!(
                    crate::routes::docs::gallery_snapshot(ctx),
                    ctx.storage.pinned_memories_set(),
                    ctx.storage.memory_links_all(),
                    ctx.storage.memory_verdicts_all(),
                )
            };
            let mut arm = Arm {
                name,
                project: own_project(name, ctx),
                source_path: &ctx.source_path,
                rows: Arc::default(),
                pinned: None,
                links: HashMap::new(),
                verdicts: Verdicts::default(),
                floor: policy.drop_threshold(),
                degraded: None,
            };
            let failure = match within_deadline(deadline, read).await {
                Ok((Ok((rows, _edge_counts)), pinned, links, verdicts)) => {
                    arm.rows = rows;
                    arm.pinned = pinned.ok();
                    arm.links = links.unwrap_or_default();
                    match verdicts {
                        Ok(rows) => arm.verdicts = Verdicts::of(rows),
                        // The rows are all there, but none says it is set aside.
                        Err(e) => {
                            tracing::warn!(kb = %name, error = %e, "memory list: verdicts unreadable");
                            arm.degraded = Some(degraded_of(
                                name.as_str(),
                                "recall.verdicts",
                                QueryErrorClass::Storage,
                            ));
                        }
                    }
                    return arm;
                }
                Ok((Err(e), ..)) => {
                    tracing::warn!(kb = %name, error = %e, "memory list: corpus unreadable");
                    classify_query_error(&e.to_string())
                }
                Err(()) => QueryErrorClass::Timeout,
            };
            arm.degraded = Some(degraded_of(name.as_str(), "recall", failure));
            arm
        }));
    }
    buffered_join(futs, state.fanout_cap).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_memory_stands_with_everybody_or_with_each_project_that_gets_it() {
        let links = |names: &[&str]| -> HashSet<String> {
            names.iter().map(|name| name.to_string()).collect()
        };
        assert_eq!(groups_of(None, None), ["*"]);
        assert_eq!(groups_of(None, Some(&links(&["*", "alpha"]))), ["*"]);
        assert_eq!(
            groups_of(None, Some(&links(&["memory-beta", "alpha"]))),
            ["alpha", "beta"]
        );
        assert_eq!(groups_of(Some("alpha"), None), ["alpha"]);
        // Linked elsewhere, nobody gets it: it is still shown where it lies.
        assert_eq!(groups_of(Some("alpha"), Some(&links(&["beta"]))), ["alpha"]);
    }

    const DAY: i64 = 86_400;
    const NOW: i64 = 1_800_000_000;

    /// Eleven memories with repeated values in every key, so ties must hold too.
    fn memories() -> Vec<(&'static str, DocSummary)> {
        (0..11_i64)
            .map(|i| {
                let doc = DocSummary {
                    id: format!("{i:012x}"),
                    kb_salience: Some([0.9, 0.5, 0.7][(i % 3) as usize]),
                    kb_decay: (i % 4 == 0).then(|| "fast".to_string()),
                    created_unix: Some(NOW - (i / 2) * 9 * DAY),
                    ..Default::default()
                };
                (if i % 2 == 0 { "facts" } else { "project" }, doc)
            })
            .collect()
    }

    fn seen(doc: &DocSummary) -> Attention {
        let n = i64::from_str_radix(&doc.id, 16).unwrap();
        Attention {
            recall_count: (n % 4) as u32,
            last_recalled_at: (n % 4 > 0).then_some(NOW - (n / 3) * DAY),
            never_opened: n % 3 == 0,
        }
    }

    /// One request: the page after `cursor`, as `kb/id`, and the next cursor.
    fn read(
        memories: &[(&'static str, DocSummary)],
        sort: Sort,
        cursor: Option<&str>,
        now: i64,
    ) -> (Vec<String>, Option<String>) {
        let cursor = cursor.map(|raw| Cursor::parse(raw).expect("own cursor"));
        let as_of = cursor.map_or(now, |c| c.as_of);
        let rows = memories
            .iter()
            .map(|(kb, doc)| (place_of(sort, kb, doc, as_of, seen(doc)), ()))
            .collect();
        let (rows, more) = page_after(rows, cursor.map(|c| c.after), 4);
        let next = rows.last().filter(|_| more).map(|(after, _)| {
            Cursor {
                sort,
                as_of,
                after: *after,
            }
            .render()
        });
        let ids = rows
            .iter()
            .map(|(p, _)| format!("{}/{}", p.kb, p.id))
            .collect();
        (ids, next)
    }

    /// The property the cursor exists for. The added memories land at the top,
    /// in the middle and at the end, and the clock moves on by 30 days.
    #[test]
    fn pages_hold_every_row_once_when_memories_are_added_in_between() {
        for sort in Sort::ALL {
            let mut memories = memories();
            let before: HashSet<String> = memories
                .iter()
                .map(|(kb, doc)| format!("{kb}/{}", doc.id))
                .collect();
            let (mut got, mut next) = read(&memories, sort, None, NOW);
            assert_eq!(got.len(), 4);
            for (n, salience, age) in [(0x100, 1.0, 0), (0x101, 0.6, 20), (0x102, 0.01, 900)] {
                let doc = DocSummary {
                    id: format!("{n:012x}"),
                    kb_salience: Some(salience),
                    created_unix: Some(NOW + 60 - age * DAY),
                    ..Default::default()
                };
                memories.insert(0, ("facts", doc));
            }
            while let Some(cursor) = next {
                let (ids, after) = read(&memories, sort, Some(&cursor), NOW + 30 * DAY);
                got.extend(ids);
                next = after;
            }
            let once: HashSet<String> = got.iter().cloned().collect();
            assert_eq!(once.len(), got.len(), "{sort:?}: twice: {got:?}");
            assert!(once.is_superset(&before), "{sort:?}: missing: {got:?}");
        }
    }

    #[test]
    fn each_sort_leads_with_what_its_name_says() {
        let memories = memories();
        let first = |sort: Sort| {
            let (ids, _) = read(&memories, sort, None, NOW);
            let id = ids[0].split('/').nth(1).unwrap().to_string();
            memories
                .iter()
                .map(|(_, doc)| doc)
                .find(|doc| doc.id == id)
                .unwrap()
        };
        assert_eq!(first(Sort::Strongest).kb_salience, Some(0.9));
        assert_eq!(first(Sort::Newest).created_unix, Some(NOW));
        assert_eq!(seen(first(Sort::LastRecalled)).last_recalled_at, Some(NOW));
        assert_eq!(seen(first(Sort::LeastRecalled)).recall_count, 0);
        let top = seen(first(Sort::Unverified));
        assert!(top.never_opened && top.recall_count == 3, "{top:?}");
    }

    #[test]
    fn a_cursor_reads_back_and_a_foreign_one_is_refused() {
        let cursor = Cursor {
            sort: Sort::LastRecalled,
            as_of: NOW,
            after: Place {
                first: -5,
                second: 7,
                kb: "memory-kb",
                id: "0123456789ab",
            },
        };
        let raw = cursor.render();
        assert_eq!(Cursor::parse(&raw), Some(cursor));
        for bad in [
            "",
            "strongest",
            "loudest:1:2:3:kb:id",
            "strongest:-1:2:3:kb:id",
            "strongest:9999999999999:2:3:kb:id",
            "strongest:1:x:3:kb:id",
            "strongest:1:2:3:kb:id:more",
        ] {
            assert_eq!(Cursor::parse(bad), None, "{bad:?}");
        }
    }
}
