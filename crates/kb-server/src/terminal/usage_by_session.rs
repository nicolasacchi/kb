//! `GET /api/usage-by-session?window=5h|7d[&provider=<id>]`: whose tokens the
//! last five hours or seven days were, by project and by session.
//! `?window=day&from=<unix>&until=<unix>` asks the same of one day, whose two
//! ends the caller knows: the daemon has no time zone.
//!
//! It stands beside [`super::usage_limits`], which says how full a plan is. The
//! two do not count alike: a plan weighs its tokens by rules of its own, so the
//! shares here are a guide and nothing converts one figure into the other.
//!
//! The figures come from what each capture stored about itself
//! (`sessions.usage_json`, `kb_core::sessions::usage_time`): the tokens of its
//! messages in steps of ten minutes, cut by the time of the message. A request
//! reads the rows of the newest captures active in the window, at most
//! [`ROWS_PER_CORPUS`] of each corpus, and never opens a transcript.
//!
//! A subagent, and every part of a session that was captured in parts, counts
//! to the session it belongs to, once. What a session copied of an older one is
//! of the older one, as long as that one is saved
//! ([`kb_core::sessions::shared`]). What is not in the figures is in the answer
//! (`not_covered`), never estimated.
//!
//! The route is terminal tier: [`gate_read`] is the first statement, so token
//! callers are refused and loopback does not bypass; there is no CLI verb. The
//! answer is `no-store` and its figures are in no log and on no event. SURFACED,
//! NEVER SCORED (invariant #11): the order of the rows is the answer's own, and
//! nothing else sorts, filters or ranks sessions by them.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, Response};
use axum::response::IntoResponse;
use axum::{Extension, Json};
use kb_core::sessions::live::{status_provider, LiveState};
use kb_core::sessions::shared::Shares;
use kb_core::sessions::usage_time::{
    usage_of_capture, usage_slot, ModelUsage, SessionUsage, UsageSlot, USAGE_KEEP_SECS,
};
use kb_core::sessions::ProjectRule;
use kb_core::storage::sqlite::SessionUsageRow;
use kb_core::storage::StorageHandle;
use serde::{Deserialize, Serialize};

use crate::middleware::{error_to_problem_json, Identity};
use crate::routes::sessions::{live_name_rungs, project_rule};
use crate::routes::terms::{bad_request, no_store};
use crate::routes::{buffered_join, CorpusFut};
use crate::state::KbHandles;
use crate::terminal::gate::gate_read;
use crate::terminal::pause;

/// Most captures one request reads in one corpus; the latest active are read.
const ROWS_PER_CORPUS: u32 = 3000;
/// Most projects, and most sessions, one answer lists.
const LISTED: usize = 100;
/// The name of the sessions whose directory nobody knows.
const NO_PROJECT: &str = "No project";

// The answer. Times are unix seconds; `from` is where the window really starts
// (the ten-minute step the asked time falls in). `provider` is the plan that
// was asked for, null for all of them; `providers` has the tokens of every plan
// whatever was asked. (Plain comments: ts-rs would copy doc comments into the
// generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UsageBySessionReply {
    #[cfg_attr(feature = "ts-export", ts(type = "\"5h\" | \"7d\" | \"day\""))]
    pub window: &'static str,
    pub from: i64,
    pub as_of: i64,
    pub provider: Option<String>,
    pub tokens: UsageTokens,
    pub cost_usd: Option<f64>,
    pub providers: Vec<UsageProviderRow>,
    pub projects: Vec<UsageProjectRow>,
    pub projects_total: u32,
    pub sessions: Vec<UsageSessionRow>,
    pub sessions_total: u32,
    pub not_covered: UsageNotCovered,
}

// `total` is the sum of the four.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct UsageTokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total: u64,
}

// One plan by omp's id for its provider; null: nobody said which one it was.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UsageProviderRow {
    pub provider: Option<String>,
    pub tokens: u64,
}

// `share_pct` is of the answer's `tokens.total`. `cost_usd` is the cost the
// harness itself reported, null when it reported none.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UsageProjectRow {
    pub project: String,
    pub label: String,
    pub sessions: u32,
    pub tokens: UsageTokens,
    pub share_pct: f64,
    pub cost_usd: Option<f64>,
}

// One session with its subagents and all its parts. `last_at` is the start of
// the last ten-minute step it used tokens in.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UsageSessionRow {
    pub session_id: String,
    pub name: String,
    pub project: String,
    pub harness: String,
    pub models: Vec<UsageModelRow>,
    pub tokens: UsageTokens,
    pub share_pct: f64,
    pub cost_usd: Option<f64>,
    pub last_at: i64,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UsageModelRow {
    pub model: Option<String>,
    pub provider: Option<String>,
    pub tokens: u64,
}

// What the figures leave out. `no_figures`: sessions of the window whose
// harness reports no usage, or none with a time. `waiting`: captures nobody has
// counted yet. `running`: sessions at work now, whose turn is counted when it
// ends. `older_left_out`: more sessions than one request reads. `unread`:
// corpora that could not be read. `workflow_agents_since`: kb counts the agents
// of workflows from then on, set when the window began earlier (a session that
// was last stored before it lacks them); null when it did not, or nobody knows.
// `workflow_agents_waiting`: such agents that are not counted to their end yet.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct UsageNotCovered {
    pub no_figures: Vec<UsageNoFigures>,
    pub waiting: u32,
    pub running: u32,
    pub older_left_out: bool,
    pub unread: u32,
    pub workflow_agents_since: Option<i64>,
    pub workflow_agents_waiting: u32,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UsageNoFigures {
    pub harness: String,
    pub sessions: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageQuery {
    window: Option<String>,
    provider: Option<String>,
    from: Option<i64>,
    until: Option<i64>,
}

/// The longest day: one with a clock change has 25 hours.
const DAY_MOST_SECS: i64 = 26 * 3600;

/// The windows that can be asked for: those of the plans, and one day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Window {
    FiveHours,
    SevenDays,
    Day { from: i64, until: i64 },
}

impl Window {
    fn parse(q: &UsageQuery) -> Option<Self> {
        match (q.window.as_deref()?, q.from, q.until) {
            ("5h", None, None) => Some(Window::FiveHours),
            ("7d", None, None) => Some(Window::SevenDays),
            ("day", Some(from), Some(until)) => {
                let long = until.checked_sub(from)?;
                (long > 0 && long <= DAY_MOST_SECS).then_some(Window::Day { from, until })
            }
            _ => None,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Window::FiveHours => "5h",
            Window::SevenDays => "7d",
            Window::Day { .. } => "day",
        }
    }

    /// Where the window starts: the figures are kept in steps, so at a step.
    fn start(self, now: i64) -> i64 {
        usage_slot(match self {
            Window::FiveHours => now - 5 * 3600,
            Window::SevenDays => now - 7 * 86_400,
            Window::Day { from, .. } => from,
        })
    }

    /// The first step that is not in the window any more. The step a day ends
    /// in is the one the next day starts in, so none counts to both.
    fn end(self) -> i64 {
        match self {
            Window::FiveHours | Window::SevenDays => i64::MAX,
            Window::Day { until, .. } => usage_slot(until),
        }
    }
}

/// The plan a harness runs on when its answers do not name one, as omp calls
/// it. The same table as `PLAN_PROVIDERS` in the web app's `harnessCaps.ts`.
fn plan_of(harness: &str) -> Option<&'static str> {
    match harness {
        "claude" => Some("anthropic"),
        "codex" => Some("openai-codex"),
        _ => None,
    }
}

fn tokens_of(s: &UsageSlot) -> UsageTokens {
    UsageTokens {
        input: s.input,
        output: s.output,
        cache_read: s.cache_read,
        cache_write: s.cache_write,
        total: s.total(),
    }
}

fn dollars(s: &UsageSlot) -> Option<f64> {
    s.cost_micros.map(|c| c as f64 / 1e6)
}

/// `part` of `whole` in percent, to one decimal.
fn share_pct(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        return 0.0;
    }
    (part as f64 * 1000.0 / whole as f64).round() / 10.0
}

/// How many as the wire counts them.
fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// One session while its captures are put together.
#[derive(Default)]
struct Group {
    /// The capture that names it: its own if it was read, else the latest.
    head: SessionUsageRow,
    /// By `(provider, model)`.
    models: BTreeMap<(Option<String>, Option<String>), UsageSlot>,
    last_at: i64,
}

impl Group {
    fn sum(&self) -> UsageSlot {
        let mut sum = UsageSlot::default();
        self.models.values().for_each(|m| sum.add(m));
        sum
    }

    fn offer_head(&mut self, row: SessionUsageRow) {
        let rank = |r: &SessionUsageRow| (r.session_id == r.root_id, r.active_at);
        if self.head.session_id.is_empty() || rank(&row) > rank(&self.head) {
            self.head = row;
        }
    }
}

/// Take out of each session what it only copied, step by step: a step goes to the
/// older session that has it among its own figures here. One that is deleted, or
/// that keeps no steps so old, takes nothing away.
fn without_copies(read: &mut [(SessionUsageRow, Option<SessionUsage>)], shares: &Shares) {
    let mut holders: HashSet<&str> = HashSet::new();
    for (row, _) in read.iter() {
        holders.extend(shares.older(&row.session_id).map(|c| c.with.as_str()));
    }
    if holders.is_empty() {
        return;
    }
    /// `(session, model, provider, step)`.
    type Step = (String, Option<String>, Option<String>, i64);
    let mut held: HashSet<Step> = HashSet::new();
    for (row, usage) in read.iter() {
        let whole = shares.whole(&row.session_id);
        if !holders.contains(whole) {
            continue;
        }
        for m in usage.iter().flat_map(|u| &u.models) {
            for slot in &m.slots {
                let who = (m.model.clone(), m.provider.clone());
                held.insert((whole.to_string(), who.0, who.1, slot.at));
            }
        }
    }
    for (row, usage) in read.iter_mut() {
        let Some(usage) = usage else { continue };
        let older: Vec<_> = shares.older(&row.session_id).collect();
        for m in &mut usage.models {
            for slot in &mut m.slots {
                let copied = older.iter().find_map(|c| {
                    let theirs = c.usage.models.iter();
                    let mut theirs =
                        theirs.filter(|t| t.model == m.model && t.provider == m.provider);
                    let at = |t: &&ModelUsage| t.slots.iter().any(|s| s.at == slot.at);
                    let t = theirs.find(at)?;
                    let step = (c.with.clone(), m.model.clone(), m.provider.clone(), slot.at);
                    let s = t.slots.iter().find(|s| s.at == slot.at)?;
                    held.contains(&step).then_some(s)
                });
                if let Some(copied) = copied {
                    slot.take(copied);
                }
            }
        }
    }
}

/// Put the rows of every corpus together. Pure: the clock, the project rule and
/// what the sessions share are the caller's.
fn compose(
    rows: Vec<SessionUsageRow>,
    window: Window,
    provider: Option<String>,
    now: i64,
    rule: &ProjectRule,
    shares: &Shares,
) -> UsageBySessionReply {
    let from = window.start(now);
    let end = window.end();
    // A session two corpora hold is one session: the later capture knows more.
    let mut by_id: BTreeMap<String, SessionUsageRow> = BTreeMap::new();
    for row in rows {
        let known = by_id.get(&row.session_id);
        if known.is_none_or(|held| held.active_at < row.active_at) {
            by_id.insert(row.session_id.clone(), row);
        }
    }
    let mut read: Vec<(SessionUsageRow, Option<SessionUsage>)> = by_id
        .into_values()
        .map(|mut row| {
            let text = row.usage_json.take();
            let usage = text.and_then(|t| SessionUsage::from_column(&t));
            (row, usage)
        })
        .collect();
    without_copies(&mut read, shares);
    // Subagents their session's capture has counted: a capture of their own
    // tells the same tokens again.
    let told: HashSet<String> = read
        .iter()
        .filter_map(|(row, usage)| Some((row, usage.as_ref()?)))
        .flat_map(|(row, usage)| {
            let others = usage.includes.iter();
            others.filter(move |id| **id != row.session_id)
        })
        .cloned()
        .collect();

    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    let mut plans: BTreeMap<Option<String>, u64> = BTreeMap::new();
    let mut no_figures: BTreeMap<String, u32> = BTreeMap::new();
    let mut waiting = 0u32;
    let mut workflows_since: Option<i64> = None;
    let mut workflows_waiting = 0u32;
    for (row, usage) in read {
        if told.contains(&row.session_id) {
            continue;
        }
        // Without figures there is only the time it was last at work, and after
        // the end of the window that says nothing about the window.
        let of_window = row.active_at < end;
        let Some(usage) = usage else {
            waiting += u32::from(of_window);
            continue;
        };
        if let Some(w) = usage.workflows {
            // Hosts begin on different days: what is true of all of them is the
            // last of these.
            workflows_since = workflows_since.max(Some(w.since));
            if of_window {
                workflows_waiting = workflows_waiting.saturating_add(w.waiting);
            }
        }
        let plan = plan_of(&row.harness);
        if usage.models.is_empty() {
            let asked = provider.is_none() || plan.is_none() || plan == provider.as_deref();
            if usage.unplaced > 0 && asked && of_window {
                *no_figures.entry(row.harness).or_default() += 1;
            }
            continue;
        }
        let group = groups.entry(row.root_id.clone()).or_default();
        for model in usage.models {
            let mut sum = UsageSlot::default();
            let in_window = |s: &&UsageSlot| s.at >= from && s.at < end;
            for slot in model.slots.iter().filter(in_window) {
                sum.add(slot);
                if slot.total() > 0 {
                    sum.at = sum.at.max(slot.at);
                }
            }
            if sum.total() == 0 {
                continue;
            }
            let who = model.provider.or_else(|| plan.map(str::to_string));
            *plans.entry(who.clone()).or_default() += sum.total();
            if provider.is_some() && who != provider {
                continue;
            }
            group.last_at = group.last_at.max(sum.at);
            group
                .models
                .entry((who, model.model))
                .or_default()
                .add(&sum);
        }
        group.offer_head(row);
    }
    groups.retain(|_, g| !g.models.is_empty());

    let mut all = UsageSlot::default();
    groups.values().for_each(|g| all.add(&g.sum()));
    let whole = all.total();

    let mut projects: BTreeMap<String, (String, u32, UsageSlot)> = BTreeMap::new();
    let mut sessions: Vec<UsageSessionRow> = Vec::with_capacity(groups.len());
    for (root_id, group) in groups {
        let sum = group.sum();
        let head = group.head;
        let (project, label) = match rule.project_of(head.project_facts()) {
            Some(p) => (p.id, p.label),
            None => (String::new(), NO_PROJECT.to_string()),
        };
        let row = projects
            .entry(project)
            .or_insert_with(|| (label.clone(), 0, UsageSlot::default()));
        row.1 += 1;
        row.2.add(&sum);

        let rungs = live_name_rungs(
            None,
            head.title.as_deref(),
            head.first_user_prompt.as_deref(),
            Some(&label),
            &root_id,
        );
        let mut models: Vec<UsageModelRow> = group
            .models
            .into_iter()
            .map(|((provider, model), used)| UsageModelRow {
                model,
                provider,
                tokens: used.total(),
            })
            .collect();
        models.sort_by_key(|m| std::cmp::Reverse(m.tokens));
        sessions.push(UsageSessionRow {
            name: rungs.into_iter().next().map(|r| r.1).unwrap_or_default(),
            session_id: root_id,
            project: label,
            harness: head.harness,
            models,
            tokens: tokens_of(&sum),
            share_pct: share_pct(sum.total(), whole),
            cost_usd: dollars(&sum),
            last_at: group.last_at,
        });
    }
    // Stable sorts over id order: two alike keep one order from read to read.
    sessions.sort_by_key(|s| std::cmp::Reverse(s.tokens.total));
    let sessions_total = count(sessions.len());
    sessions.truncate(LISTED);
    let mut projects: Vec<UsageProjectRow> = projects
        .into_iter()
        .map(|(project, (label, sessions, sum))| UsageProjectRow {
            project,
            label,
            sessions,
            tokens: tokens_of(&sum),
            share_pct: share_pct(sum.total(), whole),
            cost_usd: dollars(&sum),
        })
        .collect();
    projects.sort_by_key(|p| std::cmp::Reverse(p.tokens.total));
    let projects_total = count(projects.len());
    projects.truncate(LISTED);
    let mut providers: Vec<UsageProviderRow> = plans
        .into_iter()
        .map(|(provider, tokens)| UsageProviderRow { provider, tokens })
        .collect();
    providers.sort_by_key(|p| std::cmp::Reverse(p.tokens));

    UsageBySessionReply {
        window: window.word(),
        from,
        as_of: now,
        provider,
        tokens: tokens_of(&all),
        cost_usd: dollars(&all),
        providers,
        projects,
        projects_total,
        sessions,
        sessions_total,
        not_covered: UsageNotCovered {
            no_figures: no_figures
                .into_iter()
                .map(|(harness, sessions)| UsageNoFigures { harness, sessions })
                .collect(),
            waiting,
            workflow_agents_since: workflows_since.filter(|since| *since > from),
            workflow_agents_waiting: workflows_waiting,
            ..UsageNotCovered::default()
        },
    }
}

/// The rows of one corpus, at most `most` of them, and whether there were
/// more. One more than `most` is asked for to know.
async fn corpus_rows(
    storage: &StorageHandle,
    from: i64,
    most: u32,
) -> kb_core::Result<(Vec<SessionUsageRow>, bool)> {
    let mut rows = storage.sessions_usage_since(from, most + 1).await?;
    let more = rows.len() > most as usize;
    rows.truncate(most as usize);
    Ok((rows, more))
}

/// `GET /api/usage-by-session`.
pub async fn get(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    query: Result<Query<UsageQuery>, QueryRejection>,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let Ok(Query(q)) = query else {
        return bad_request("invalid query");
    };
    let Some(window) = Window::parse(&q) else {
        return bad_request("window is `5h` or `7d`, or `day` with `from` and `until`");
    };
    let provider = match q.provider.as_deref() {
        None => None,
        Some(p) => match status_provider(p) {
            Some(p) => Some(p),
            None => return bad_request("invalid provider"),
        },
    };
    let now = pause::now_unix();
    let from = window.start(now);
    let mut futs: Vec<CorpusFut<'_, _>> = Vec::new();
    for (kb_name, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let read = corpus_rows(&ctx.storage, from, ROWS_PER_CORPUS).await;
            read.map_err(|e| {
                tracing::warn!(kb = %kb_name, error = %e, "usage by session: corpus unread");
            })
        }));
    }
    let mut rows = Vec::new();
    let mut older_left_out = false;
    let mut unread = 0u32;
    for corpus in buffered_join(futs, state.fanout_cap).await {
        match corpus {
            Ok((got, more)) => {
                rows.extend(got);
                older_left_out |= more;
            }
            Err(()) => unread += 1,
        }
    }
    let running = state.live_registry.snapshot(now);
    let running = running
        .iter()
        .filter(|(_, s, _)| matches!(s, LiveState::Working | LiveState::Stalled));
    // What runs now counts to no day that is over.
    let running = if window.end() > now {
        count(running.count())
    } else {
        0
    };
    let rule = project_rule(&state).await;
    let known = crate::session_links::known(&state).await;
    // A busy week is thousands of small texts to parse.
    let composed = tokio::task::spawn_blocking(move || {
        compose(rows, window, provider, now, &rule, &known.shares)
    });
    let composed = composed.await;
    match composed {
        Ok(mut reply) => {
            let names = state.session_names.seen();
            for row in &mut reply.sessions {
                if let Some(name) = names.of_live(&row.session_id) {
                    row.name = name.to_string();
                }
            }
            reply.not_covered.running = running;
            reply.not_covered.older_left_out = older_left_out;
            reply.not_covered.unread = unread;
            no_store(Json(reply).into_response())
        }
        Err(e) => {
            let e = kb_core::Error::Storage(format!("usage by session: {e}"));
            no_store(error_to_problem_json(&e))
        }
    }
}

/// When the background count starts after a boot, which has better things to
/// do first.
const COUNT_AFTER: Duration = Duration::from_secs(30);
/// The pause between two captures it reads.
const COUNT_PAUSE: Duration = Duration::from_millis(250);
/// Most captures it reads in one corpus. What is over stays "waiting".
const COUNT_MOST: u32 = 5000;

/// Count, once after a boot and slowly, the captures of the last eight days
/// that were stored before captures counted themselves. Does nothing when
/// there are none, or when the terminal tier, the only reader, is off. Ends
/// with the daemon and is joined in `teardown_tasks` (#13); the next boot goes
/// on where it stopped, because a counted capture is no longer missing.
pub(crate) fn spawn_count_missing(state: Arc<KbHandles>) -> tokio::task::JoinHandle<()> {
    let mut shutdown = state.shutdown.subscribe();
    tokio::spawn(async move {
        tokio::select! {
            _ = shutdown.wait_for(|&down| down) => {}
            _ = async {
                tokio::time::sleep(COUNT_AFTER).await;
                if state.config.read().await.terminal.enabled() {
                    count_missing(&state).await;
                }
            } => {}
        }
    })
}

async fn count_missing(state: &KbHandles) {
    let since = pause::now_unix() - USAGE_KEEP_SECS;
    for (kb_name, ctx) in state.session_kbs() {
        let missing = match ctx.storage.sessions_usage_missing(since, COUNT_MOST).await {
            Ok(missing) => missing,
            Err(e) => {
                tracing::warn!(kb = %kb_name, error = %e, "usage by session: cannot list captures");
                continue;
            }
        };
        let mut counted = 0u32;
        for (artifact_id, source_relative) in missing {
            tokio::time::sleep(COUNT_PAUSE).await;
            let path = ctx.source_path.join(source_relative);
            let read = tokio::task::spawn_blocking(move || {
                let html = std::fs::read_to_string(path).ok()?;
                usage_of_capture(&html)?.to_column()
            });
            // A capture that is gone or holds no transcript stays uncounted.
            let Ok(Some(column)) = read.await else {
                continue;
            };
            let stored = ctx.storage.sessions_set_usage(artifact_id, column, true);
            match stored.await {
                Ok(_) => counted += 1,
                Err(e) => tracing::warn!(kb = %kb_name, error = %e, "usage by session: not stored"),
            }
        }
        if counted > 0 {
            tracing::info!(kb = %kb_name, captures = counted, "usage by session: captures counted");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_links::copied;
    use kb_core::sessions::shared::Common;
    use kb_core::sessions::usage_time::USAGE_SLOT_SECS;

    /// A step boundary, so `NOW - 5 h` is one too.
    const NOW: i64 = 1_800_000_000;

    fn slot(at: i64, output: u64) -> UsageSlot {
        UsageSlot {
            at,
            output,
            ..UsageSlot::default()
        }
    }

    fn usage(provider: Option<&str>, slots: Vec<UsageSlot>) -> SessionUsage {
        SessionUsage {
            models: vec![ModelUsage {
                model: Some("m".into()),
                provider: provider.map(str::to_string),
                slots,
            }],
            ..SessionUsage::default()
        }
    }

    fn row(sid: &str, harness: &str, usage: &SessionUsage) -> SessionUsageRow {
        SessionUsageRow {
            session_id: sid.into(),
            root_id: sid.into(),
            title: Some(format!("title {sid}")),
            harness: harness.into(),
            project_key: Some("-w-alpha".into()),
            cwd: Some("/w/alpha".into()),
            active_at: NOW,
            usage_json: usage.to_column(),
            ..SessionUsageRow::default()
        }
    }

    fn reply(
        rows: Vec<SessionUsageRow>,
        window: Window,
        plan: Option<&str>,
    ) -> UsageBySessionReply {
        reply_with(rows, window, plan, &Shares::default())
    }

    fn reply_with(
        rows: Vec<SessionUsageRow>,
        window: Window,
        plan: Option<&str>,
        shares: &Shares,
    ) -> UsageBySessionReply {
        let rule = ProjectRule::default();
        compose(rows, window, plan.map(str::to_string), NOW, &rule, shares)
    }

    /// `new` is another way of `old` and copied `used` of it.
    fn two_ways(used: &SessionUsage, saved: &[&str]) -> Shares {
        let common = Common {
            until: "2026-12-01T10:00:00.000Z".into(),
            answers: 2,
            usage: used.clone(),
            ..Common::default()
        };
        copied(common, saved)
    }

    fn sessions(r: &UsageBySessionReply) -> Vec<(&str, u64, f64)> {
        r.sessions
            .iter()
            .map(|s| (s.session_id.as_str(), s.tokens.total, s.share_pct))
            .collect()
    }

    fn no_figures(r: &UsageBySessionReply) -> Vec<(&str, u32)> {
        let rows = r.not_covered.no_figures.iter();
        rows.map(|n| (n.harness.as_str(), n.sessions)).collect()
    }

    #[test]
    fn a_session_longer_than_the_window_counts_what_is_in_it() {
        let start = NOW - 5 * 3600;
        let long = usage(
            None,
            vec![
                slot(start - 86_400, 1000),
                slot(start - USAGE_SLOT_SECS, 100),
                slot(start, 20),
                slot(NOW - 600, 10),
            ],
        );
        let short = usage(None, vec![slot(NOW - 600, 70)]);
        let rows = vec![row("long", "claude", &long), row("short", "claude", &short)];
        let got = reply(rows.clone(), Window::FiveHours, None);
        assert_eq!((got.window, got.from, got.as_of), ("5h", start, NOW));
        assert_eq!(sessions(&got), [("short", 70, 70.0), ("long", 30, 30.0)]);
        assert_eq!(got.tokens.output, 100);
        assert_eq!(got.sessions[1].last_at, NOW - 600);
        assert_eq!(got.cost_usd, None);
        let week = reply(rows, Window::SevenDays, None);
        assert_eq!(sessions(&week), [("long", 1130, 94.2), ("short", 70, 5.8)]);
    }

    #[test]
    fn hours_two_ways_share_are_in_the_window_once() {
        let both = usage(None, vec![slot(NOW - 7200, 40), slot(NOW - 3600, 5)]);
        let mut old = usage(None, vec![slot(NOW - 7200, 40), slot(NOW - 3600, 25)]);
        let new = usage(
            None,
            vec![slot(NOW - 7200, 40), slot(NOW - 3600, 8), slot(NOW, 100)],
        );
        let rows = |old: &SessionUsage| vec![row("new", "claude", &new), row("old", "claude", old)];
        let shares = two_ways(&both, &["old", "new"]);
        let got = reply_with(rows(&old), Window::FiveHours, None, &shares);
        // 65 of the one, and of the other its own 3 and 100.
        assert_eq!(got.tokens.total, 168);
        assert_eq!(sessions(&got), [("new", 103, 61.3), ("old", 65, 38.7)]);
        assert_eq!(got.projects[0].tokens.total, 168);
        assert_eq!(got.providers[0].tokens, 168);
        // Not compared, both have it.
        let twice = reply(rows(&old), Window::FiveHours, None);
        assert_eq!(twice.tokens.total, 213);
        // The older one keeps no steps so old: what was used is not lost.
        old.models[0].slots.remove(0);
        let got = reply_with(rows(&old), Window::FiveHours, None, &shares);
        assert_eq!(got.tokens.total, 168);
        assert_eq!(sessions(&got), [("new", 143, 85.1), ("old", 25, 14.9)]);
    }

    #[test]
    fn without_the_older_session_the_shared_hours_are_of_the_one_that_remains() {
        let both = usage(None, vec![slot(NOW - 7200, 40)]);
        let new = usage(None, vec![slot(NOW - 7200, 40), slot(NOW, 100)]);
        let rows = vec![row("new", "claude", &new)];
        let shares = two_ways(&both, &["new"]);
        let got = reply_with(rows, Window::FiveHours, None, &shares);
        assert_eq!(sessions(&got), [("new", 140, 100.0)]);
    }

    #[test]
    fn a_way_with_no_hours_of_its_own_is_no_session_of_the_window() {
        let both = usage(None, vec![slot(NOW - 7200, 40)]);
        let rows = vec![row("new", "claude", &both), row("old", "claude", &both)];
        let shares = two_ways(&both, &["old", "new"]);
        let got = reply_with(rows, Window::FiveHours, None, &shares);
        assert_eq!(sessions(&got), [("old", 40, 100.0)]);
        assert_eq!((got.sessions_total, got.projects[0].sessions), (1, 1));
    }

    #[test]
    fn a_day_counts_its_own_steps_and_two_days_share_none() {
        let midnight = NOW - 86_400;
        let used = usage(
            None,
            vec![
                slot(midnight - USAGE_SLOT_SECS, 1),
                slot(midnight, 10),
                slot(NOW - USAGE_SLOT_SECS, 100),
                slot(NOW, 1000),
            ],
        );
        let mut later = row("later", "claude", &SessionUsage::default());
        later.usage_json = None;
        let rows = vec![row("s", "claude", &used), later];
        let day = |from: i64, until: i64| {
            let got = reply(rows.clone(), Window::Day { from, until }, None);
            assert_eq!((got.window, got.from), ("day", from));
            (got.tokens.total, got.not_covered.waiting)
        };
        // The uncounted one was last at work after the first two days.
        assert_eq!(day(midnight - 86_400, midnight), (1, 0));
        assert_eq!(day(midnight, NOW), (110, 0));
        assert_eq!(day(NOW, NOW + 86_400), (1000, 1));
    }

    #[test]
    fn a_day_needs_its_two_ends_and_the_other_windows_take_none() {
        let ask = |window: &str, from: Option<i64>, until: Option<i64>| {
            Window::parse(&UsageQuery {
                window: Some(window.into()),
                provider: None,
                from,
                until,
            })
        };
        assert_eq!(ask("7d", None, None), Some(Window::SevenDays));
        // The day the clocks go back is an hour longer.
        let long = 25 * 3600;
        let day = Window::Day {
            from: 0,
            until: long,
        };
        assert_eq!(ask("day", Some(0), Some(long)), Some(day));
        for (window, from, until) in [
            ("day", None, None),
            ("day", Some(0), None),
            ("day", Some(5), Some(5)),
            ("day", Some(0), Some(7 * 86_400)),
            ("day", Some(i64::MIN), Some(i64::MAX)),
            ("5h", Some(0), Some(long)),
        ] {
            assert_eq!(ask(window, from, until), None, "{window} {from:?}");
        }
    }

    #[test]
    fn a_subagent_counts_to_its_session_once() {
        let mut root = usage(Some("p"), vec![slot(NOW, 50)]);
        root.includes = vec!["told".into(), "root".into()];
        let mut told = row("told", "omp", &usage(Some("p"), vec![slot(NOW, 40)]));
        told.root_id = "root".into();
        // A child of a child: in no capture but its own.
        let mut deeper = row("deeper", "omp", &usage(Some("p"), vec![slot(NOW, 7)]));
        deeper.root_id = "root".into();
        deeper.active_at = NOW + 60;
        deeper.project_key = Some("-w-other".into());
        let got = reply(
            vec![told, deeper, row("root", "omp", &root)],
            Window::FiveHours,
            None,
        );
        assert_eq!(sessions(&got), [("root", 57, 100.0)]);
        assert_eq!(got.sessions[0].name, "title root");
        assert_eq!(got.projects.len(), 1);
        assert_eq!(
            (got.projects[0].label.as_str(), got.projects[0].sessions),
            ("alpha", 1)
        );
    }

    #[test]
    fn a_plan_shows_its_own_tokens_and_what_nobody_can_place() {
        let mut mixed = usage(Some("openai-codex"), vec![slot(NOW, 30)]);
        mixed.models[0].slots[0].cost_micros = Some(1_500_000);
        mixed.absorb(usage(Some("anthropic"), vec![slot(NOW, 10)]));
        let rows = vec![
            row("mixed", "omp", &mixed),
            row("claude", "claude", &usage(None, vec![slot(NOW, 40)])),
            row("unknown", "omp", &usage(None, vec![slot(NOW, 20)])),
        ];
        let all = reply(rows.clone(), Window::FiveHours, None);
        assert_eq!(all.tokens.total, 100);
        let plan = reply(rows, Window::FiveHours, Some("anthropic"));
        assert_eq!(sessions(&plan), [("claude", 40, 80.0), ("mixed", 10, 20.0)]);
        assert_eq!(plan.cost_usd, None, "the cost was another plan's");
        assert_eq!(all.cost_usd, Some(1.5));
        let by_plan: Vec<_> = plan
            .providers
            .iter()
            .map(|p| (p.provider.as_deref(), p.tokens))
            .collect();
        assert_eq!(
            by_plan,
            [
                (Some("anthropic"), 50),
                (Some("openai-codex"), 30),
                (None, 20),
            ]
        );
    }

    #[test]
    fn what_has_no_figures_is_named_and_never_guessed() {
        let silent = SessionUsage {
            unplaced: 3,
            ..SessionUsage::default()
        };
        let mut waiting = row("waiting", "claude", &silent);
        waiting.usage_json = None;
        let mut newer = row("newer", "claude", &silent);
        newer.usage_json = Some("[99,{}]".into());
        let rows = vec![
            row("c1", "codex", &silent),
            row("g1", "grok", &silent),
            row("g2", "grok", &silent),
            // A session nobody answered yet has nothing to miss.
            row("husk", "claude", &SessionUsage::default()),
            waiting,
            newer,
        ];
        let all = reply(rows.clone(), Window::SevenDays, None);
        assert_eq!(no_figures(&all), [("codex", 1), ("grok", 2)]);
        assert_eq!(all.not_covered.waiting, 2);
        assert_eq!((all.tokens.total, all.sessions_total), (0, 0));
        // Codex runs on a plan of its own; nobody knows grok's.
        let claude = reply(rows, Window::SevenDays, Some("anthropic"));
        assert_eq!(no_figures(&claude), [("grok", 2)]);
    }

    #[test]
    fn workflow_agents_say_since_when_they_are_counted() {
        use kb_core::sessions::usage_time::WorkflowsCounted;
        let start = NOW - 5 * 3600;
        let counted = |since: i64, waiting: u32| {
            let mut u = usage(None, vec![slot(NOW - 600, 10)]);
            u.workflows = Some(WorkflowsCounted { since, waiting });
            u
        };
        let said = |rows: Vec<SessionUsageRow>| {
            let gaps = reply(rows, Window::FiveHours, None).not_covered;
            (gaps.workflow_agents_since, gaps.workflow_agents_waiting)
        };
        let plain = row("p", "claude", &usage(None, vec![slot(NOW - 600, 10)]));
        assert_eq!(said(vec![plain.clone()]), (None, 0));
        // Counted for the whole window: nothing to say.
        let before = row("a", "claude", &counted(start - 1, 0));
        assert_eq!(said(vec![before.clone(), plain]), (None, 0));
        // Another host began later, and is not through yet.
        let later = row("b", "claude", &counted(start + 60, 3));
        assert_eq!(said(vec![later, before]), (Some(start + 60), 3));
    }

    #[test]
    fn a_session_in_two_corpora_is_read_from_the_later_capture() {
        let mut older = row("s", "claude", &usage(None, vec![slot(NOW, 5)]));
        older.active_at = NOW - 60;
        let later = row("s", "claude", &usage(None, vec![slot(NOW, 9)]));
        for rows in [vec![older.clone(), later.clone()], vec![later, older]] {
            assert_eq!(
                sessions(&reply(rows, Window::FiveHours, None)),
                [("s", 9, 100.0)]
            );
        }
    }

    #[test]
    fn working_copies_of_one_repository_are_one_project() {
        let used = usage(None, vec![slot(NOW, 10)]);
        let copy = |sid: &str, slug: Option<&str>| {
            let mut r = row(sid, "claude", &used);
            r.project_key = Some(format!("-t-{sid}"));
            r.cwd = Some(format!("/t/{sid}"));
            r.project_slug = slug.map(str::to_string);
            r
        };
        let rows = vec![
            copy("one", Some("kb")),
            copy("two", Some("kb")),
            copy("old", None),
        ];
        let got = reply(rows, Window::FiveHours, None);
        let projects: Vec<_> = got
            .projects
            .iter()
            .map(|p| (p.project.as_str(), p.label.as_str(), p.sessions))
            .collect();
        assert_eq!(projects, [("kb", "kb", 2), ("-t-old", "old", 1)]);
        assert!(got.sessions.iter().any(|s| s.project == "old"));
    }

    #[test]
    fn the_answer_lists_a_bounded_number_and_counts_the_rest() {
        let used = usage(None, vec![slot(NOW, 1)]);
        let rows: Vec<_> = (0..LISTED + 5)
            .map(|i| {
                let mut r = row(&format!("s{i:03}"), "claude", &used);
                r.project_key = Some(format!("-w-{i:03}"));
                r
            })
            .collect();
        let got = reply(rows, Window::FiveHours, None);
        assert_eq!((got.sessions.len(), got.projects.len()), (LISTED, LISTED));
        assert_eq!((got.sessions_total, got.projects_total), (105, 105));
        assert_eq!(got.tokens.total, 105);
        assert_eq!(got.sessions[0].session_id, "s000");
    }

    #[tokio::test]
    async fn one_request_reads_a_bounded_number_and_says_when_there_are_more() {
        let tmp = tempfile::tempdir().unwrap();
        let storage = kb_core::storage::StorageActor::spawn(
            tmp.path().join("lance"),
            tmp.path().join("index.db"),
            None,
        )
        .await
        .unwrap();
        for i in 0..3 {
            let row = kb_core::storage::sqlite::SessionRow {
                artifact_id: format!("a{i}"),
                session_id: format!("s{i}"),
                started_at: NOW + i,
                ended_at: NOW + i,
                harness: "claude".into(),
                ..Default::default()
            };
            storage.sessions_upsert(row).await.unwrap();
        }
        let (rows, more) = corpus_rows(&storage, NOW, 2).await.unwrap();
        let ids: Vec<&str> = rows.iter().map(|r| r.session_id.as_str()).collect();
        assert_eq!((ids, more), (vec!["s2", "s1"], true), "the latest are read");
        let (rows, more) = corpus_rows(&storage, NOW, 3).await.unwrap();
        assert_eq!((rows.len(), more), (3, false));
    }

    // invariant:11 who used the plan is surfaced, never scored
    #[test]
    fn no_ranking_route_reads_usage_by_session() {
        const RANKERS: &[(&str, &str)] = &[
            ("routes/search.rs", include_str!("../routes/search.rs")),
            ("routes/inbox.rs", include_str!("../routes/inbox.rs")),
            (
                "routes/resurface.rs",
                include_str!("../routes/resurface.rs"),
            ),
            ("routes/desk.rs", include_str!("../routes/desk.rs")),
            ("routes/context.rs", include_str!("../routes/context.rs")),
            ("routes/memory.rs", include_str!("../routes/memory.rs")),
            ("routes/changes.rs", include_str!("../routes/changes.rs")),
            (
                "routes/changes/day.rs",
                include_str!("../routes/changes/day.rs"),
            ),
            ("routes/sessions.rs", include_str!("../routes/sessions.rs")),
        ];
        for (name, src) in RANKERS {
            for needle in ["usage_by_session", "usage_json", "usage_time"] {
                assert!(
                    !src.contains(needle),
                    "{name} names `{needle}` -- who used the plan is SURFACED, NEVER SCORED \
                     (invariant #11)"
                );
            }
        }
    }
}
