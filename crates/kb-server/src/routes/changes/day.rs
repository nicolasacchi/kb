//! The lanes of `GET /api/changes?detail=day`: one day, project by project.
//!
//! A conversation is ONE entry here however it was captured: its parts, its
//! subagents and a copy of it in a second corpus are folded into the session
//! that names it. Another way of a conversation is an entry of its own, with what
//! it did itself: what it copied is of the older one. Everything is counted or quoted from reads that exist:
//!
//! | lane | source |
//! |------|--------|
//! | conversations | the rows and commits the parent module read |
//! | checks | `sessions.evidence_json` of those rows (`checks::parse_evidence`) |
//! | open now, terminal | the live registry, as `live-status` reads it |
//! | written down | `memory_counts_by_session` + the gallery row-set (#15) |
//! | waiting | open asks to `you` on the slates + blocked live rows |
//!
//! SURFACED, NEVER SCORED (#10, #11): projects and conversations are ordered
//! by time, then by name, whatever their figures say.
//!
//! What the project used of its plan is not here: those figures are terminal
//! tier (#4) and this route is open to every bearer. The page asks for them
//! where they are served.

use super::*;
use crate::routes::docs::gallery_snapshot;
use crate::routes::sessions::{blocked_claim_live, live_name_rungs};
use crate::routes::{buffered_join, CorpusFut};
use crate::state::KbContext;
use kb_core::sessions::checks::{parse_evidence, Outcome};
use kb_core::sessions::live::{Holder, RunPlace};
use kb_core::sessions::MEMORY_SESSION_CATEGORY;
use kb_core::storage::lance::DocSummary;

/// Conversations listed per project.
const MAX_CONVERSATIONS: usize = 40;
/// Commits listed per project, over all its conversations.
const MAX_COMMITS: usize = 60;
/// Titles listed of what was written down.
const MAX_WRITTEN: usize = 5;
/// Open questions listed per project.
const MAX_ASKS: usize = 20;
const QUESTION_MAX_CHARS: usize = 240;

/// The seconds of the day: from `since` on, up to and without `until`.
#[derive(Debug, Clone, Copy)]
pub(super) struct Span {
    since: i64,
    until: i64,
    now: i64,
}

impl Span {
    pub(super) fn of(window: Window, now: i64) -> Self {
        Span {
            since: window.since,
            until: window.until.unwrap_or(i64::MAX),
            now,
        }
    }

    fn holds(self, at: i64) -> bool {
        at >= self.since && at < self.until
    }

    fn holds_all(self, row: &SessionRow) -> bool {
        self.holds(row.started_at) && self.holds(last_activity(row))
    }
}

fn last_activity(row: &SessionRow) -> i64 {
    row.ended_at.max(row.started_at)
}

/// What only a day has, beside the sessions and the slate of a group.
#[derive(Default)]
pub(super) struct Lanes {
    active_secs: i64,
    active_is_most: bool,
    checks: ChangesChecks,
    written: ChangesWritten,
    waiting: ChangesWaiting,
    /// As `Group::sessions`, the short ones when they are kept apart.
    short: Vec<(i64, ChangesSession)>,
}

fn add_checks(sum: &mut ChangesChecks, more: ChangesChecks) {
    sum.passed += more.passed;
    sum.failed += more.failed;
    sum.unknown += more.unknown;
}

// ---------------------------------------------------------------------------
// Live now
// ---------------------------------------------------------------------------

/// A session the registry knows to be open.
#[derive(Debug, Clone)]
pub(super) struct LiveNow {
    state: LiveState,
    blocked: bool,
    blocked_since: Option<i64>,
    question: Option<String>,
    term: Option<String>,
    /// A helper that something in one of kb's terminals started.
    inside: bool,
    harness: String,
    cwd: Option<String>,
    title: Option<String>,
    first_prompt: Option<String>,
}

pub(super) type LiveMap = BTreeMap<String, LiveNow>;

/// The open sessions by id. Long silence ends a session nobody can see, not
/// one whose terminal is still there.
pub(super) fn live_now(state: &KbHandles, terminals: bool, now: i64) -> LiveMap {
    let registry = &state.live_registry;
    let names = state.session_names.seen();
    let mut out = LiveMap::new();
    for (mut row, live_state, _) in registry.snapshot(now) {
        names.put_on_title(&row.session_id, None, &mut row.title);
        if row.holder == Holder::Ended {
            continue;
        }
        let term = if terminals && row.term.is_some() {
            registry.bound_term_ignoring_silence(&row.session_id)
        } else {
            None
        };
        if live_state == LiveState::PresumedEnded && term.is_none() {
            continue;
        }
        let inside =
            terminals && row.place(term.is_some(), live_state, now) == Some(RunPlace::Inside);
        let blocked = blocked_claim_live(row.blocked, live_state);
        let request = row.request.as_ref().filter(|_| blocked);
        // The strictest scrub floor, whoever asks.
        let request = request.and_then(|r| r.sanitized());
        out.insert(
            row.session_id,
            LiveNow {
                state: live_state,
                blocked,
                blocked_since: row.blocked_since_unix.filter(|_| blocked),
                question: request
                    .and_then(|r| r.question.or(r.summary))
                    .map(|q| one_line(&q, QUESTION_MAX_CHARS))
                    .filter(|q| !q.is_empty()),
                term,
                inside,
                harness: row.harness,
                cwd: row.cwd,
                title: row.title,
                first_prompt: row.first_prompt,
            },
        );
    }
    out
}

// ---------------------------------------------------------------------------
// Conversations
// ---------------------------------------------------------------------------

/// The project and the name a session id of the day belongs to.
pub(super) struct Known {
    project: ProjectIdentity,
    name: String,
}

pub(super) struct DayFold {
    fold: SessionsFold,
    /// By every id a conversation goes by, the hidden trivial ones included.
    pub(super) known: HashMap<String, Known>,
    /// The short conversations stand apart ([`is_short`]).
    fold_short: bool,
}

/// One capture of the day.
struct Member {
    kb: String,
    /// With the seconds at work that are its own.
    row: SessionRow,
    commits: Vec<SessionCommitRow>,
    /// The last second of what it copied of an older session.
    copied_until: Option<i64>,
}

fn is_of(row: &SessionRow, session: &str) -> bool {
    row.session_id == session
        || row.segment_of.as_deref() == Some(session)
        || row.root_session_id.as_deref() == Some(session)
}

/// The conversation a capture counts to: the root of its tree, else the first
/// part of its chain, else itself. A root that is itself a later part counts
/// to the first one.
fn conversation_of(row: &SessionRow, all: &BTreeMap<String, Member>) -> String {
    let own = row.root_session_id.as_ref().or(row.segment_of.as_ref());
    let own = own.unwrap_or(&row.session_id);
    let first = all.get(own).and_then(|m| m.row.segment_of.as_ref());
    first.unwrap_or(own).clone()
}

/// Seconds at work inside the span, and whether that is only the most it can
/// have been: a capture has one figure for the whole session, so one that
/// reaches out of the day is bounded by the time it was there.
fn active_in(m: &Member, span: Span) -> (i64, bool) {
    let row = &m.row;
    if span.holds_all(row) {
        return (row.active_secs, false);
    }
    let began = row.started_at.max(m.copied_until.unwrap_or(i64::MIN));
    let from = began.max(span.since);
    let to = last_activity(row).min(span.until).min(span.now);
    (row.active_secs.min((to - from).max(0)), true)
}

/// The checks of the span, each once: how its last run with a clear end ended.
/// `None` when none ran. A capture keeps its newest runs only, and what it no
/// longer has is not here.
fn checks_of(members: &[&Member], span: Span) -> Option<ChangesChecks> {
    // A run with a clear end wins over one without, then the later one.
    let mut last: HashMap<String, ((bool, i64, u32), Outcome)> = HashMap::new();
    for m in members {
        let evidence = m.row.evidence_json.as_deref().and_then(parse_evidence);
        let Some(evidence) = evidence else {
            continue;
        };
        for check in evidence.checks {
            // A run without a time is of the day only if the whole session is.
            let in_span = match check.at {
                Some(at) => span.holds(at),
                None => span.holds_all(&m.row),
            };
            // It copied the run with its message: the older session ran it.
            let copied = check.at.is_some_and(|at| m.copied_until >= Some(at));
            if !in_span || copied {
                continue;
            }
            let rank = (
                check.outcome != Outcome::Unknown,
                check.at.unwrap_or(0),
                check.seq,
            );
            let known = last.entry(check.label).or_insert((rank, check.outcome));
            if rank > known.0 {
                *known = (rank, check.outcome);
            }
        }
    }
    if last.is_empty() {
        return None;
    }
    let mut out = ChangesChecks::default();
    for (_, outcome) in last.into_values() {
        match outcome {
            Outcome::Pass => out.passed += 1,
            Outcome::Fail => out.failed += 1,
            Outcome::Unknown => out.unknown += 1,
        }
    }
    Some(out)
}

/// The commits of a conversation, newest first, each once: a root and its
/// subagent can both have recorded one. Pushes and tags are not commits.
fn commits_of(members: &[&Member]) -> Vec<ChangesCommit> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out = Vec::new();
    for m in members.iter().rev() {
        for c in m.commits.iter().rev().filter(|c| c.kind == "commit") {
            let sha = c.sha.as_deref().filter(|s| !s.is_empty());
            if sha.is_none_or(|s| seen.insert(s)) {
                out.push(wire_commit(c));
            }
        }
    }
    out
}

/// One request at most, and not open now: often a run that an agent started. A
/// number that was recorded, never a guess at who asked. A helper inside a
/// terminal is short although it runs.
fn is_short(requests: u64, open: Option<&LiveNow>) -> bool {
    kb_core::sessions::is_short_run(requests) && open.is_none_or(|l| l.inside)
}

/// The name of a conversation: the title its latest part goes by, else one an
/// earlier part has, else what it was first asked.
fn name_of(head: &Member, own: &[&Member]) -> String {
    fn said(s: Option<&str>) -> Option<&str> {
        s.filter(|s| !s.trim().is_empty())
    }
    let mut titles = own.iter().filter_map(|m| said(m.row.title.as_deref()));
    let mut prompts = own
        .iter()
        .filter_map(|m| said(m.row.first_user_prompt.as_deref()));
    let title = said(head.row.title.as_deref()).or_else(|| titles.next());
    let name = display_name_of(title, prompts.next(), &head.row.session_id);
    one_line(&name, NAME_MAX_CHARS)
}

/// Fold the reads of every corpus into the conversations of the day. Pure: the
/// clock, the project rule and what is live are the caller's. `asked` is the
/// `?project=` of the request ([`group_project`]). `fold_short` keeps the short
/// conversations apart; every count stays of all.
#[allow(clippy::too_many_arguments)]
pub(super) fn fold(
    inputs: Vec<CorpusSessions>,
    span: Span,
    caller: Option<&str>,
    rule: &ProjectRule,
    asked: Option<&str>,
    live: &LiveMap,
    shares: &Shares,
    fold_short: bool,
) -> DayFold {
    let mut degraded: Vec<DegradedLane> = Vec::new();
    let mut scan_capped = false;
    // A session two corpora hold is one session: the later capture knows more.
    let mut all: BTreeMap<String, Member> = BTreeMap::new();
    for input in inputs {
        let CorpusSessions { kb, rows, commits } = input;
        let mut rows = match rows {
            Ok(r) => r,
            Err(class) => {
                degraded.push(degraded_of(&kb, "sessions", class));
                continue;
            }
        };
        if rows.len() > SESSIONS_SCAN_CAP {
            scan_capped = true;
            rows.truncate(SESSIONS_SCAN_CAP);
        }
        let mut commits = match commits {
            Ok(m) => m,
            Err(class) => {
                degraded.push(degraded_of(&kb, "commits", class));
                HashMap::new()
            }
        };
        for mut row in rows {
            if caller.is_some_and(|c| is_of(&row, c)) {
                continue;
            }
            let held = all.get(&row.session_id);
            if held.is_some_and(|m| last_activity(&m.row) >= last_activity(&row)) {
                continue;
            }
            let id = row.session_id.clone();
            let commits = commits.remove(&id).unwrap_or_default();
            let copied = shares.repeats(&id).map_or(0, |c| c.active_secs);
            row.active_secs -= copied.min(row.active_secs);
            let member = Member {
                kb: kb.clone(),
                commits: shares.own_commits(&id, commits, commit_name),
                copied_until: shares.repeats_until(&id),
                row,
            };
            all.insert(id, member);
        }
    }

    let owners: Vec<String> = all
        .values()
        .map(|m| conversation_of(&m.row, &all))
        .collect();
    let mut conversations: BTreeMap<String, Vec<Member>> = BTreeMap::new();
    for (owner, member) in owners.into_iter().zip(all.into_values()) {
        conversations.entry(owner).or_default().push(member);
    }

    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    let mut known: HashMap<String, Known> = HashMap::new();
    let mut trivial_hidden = 0u64;
    for (owner, mut members) in conversations {
        members.sort_by(|a, b| {
            a.row
                .started_at
                .cmp(&b.row.started_at)
                .then_with(|| a.row.session_id.cmp(&b.row.session_id))
        });
        let mut shown: Vec<&Member> = members
            .iter()
            .filter(|m| m.row.substance.as_deref() != Some("trivial"))
            .collect();
        let hidden = shown.is_empty();
        if hidden {
            shown = members.iter().collect();
        }
        // The conversation itself, without its subagents, unless they are all
        // that was captured of it.
        let mut own: Vec<&Member> = shown
            .iter()
            .copied()
            .filter(|m| m.row.root_session_id.is_none())
            .collect();
        if own.is_empty() {
            own = shown.clone();
        }
        let head = own
            .iter()
            .copied()
            .max_by(|a, b| {
                last_activity(&a.row)
                    .cmp(&last_activity(&b.row))
                    .then_with(|| a.row.session_id.cmp(&b.row.session_id))
            })
            .expect("a conversation has a capture");
        let facts = head.row.project_facts();
        let project = group_project(rule, facts, asked);
        let name = name_of(head, &own);
        let mut ids: HashSet<&String> = HashSet::from([&owner]);
        for m in &members {
            ids.insert(&m.row.session_id);
            ids.extend(m.row.segment_of.as_ref());
            ids.extend(m.row.root_session_id.as_ref());
        }
        for id in ids {
            known.insert(
                id.clone(),
                Known {
                    project: project.clone(),
                    name: name.clone(),
                },
            );
        }
        if hidden {
            trivial_hidden += 1;
            continue;
        }

        let started = own.iter().map(|m| m.row.started_at).min().unwrap_or(0);
        let last = last_activity(&head.row);
        let mut active_secs = 0;
        let mut active_is_most = false;
        for m in &own {
            let (secs, most) = active_in(m, span);
            active_secs += secs;
            active_is_most |= most;
        }
        let checks = checks_of(&shown, span);
        let commits = commits_of(&shown);
        let open = own
            .iter()
            .map(|m| &m.row.session_id)
            .chain([&owner])
            .filter_map(|id| live.get(id))
            .max_by_key(|l| (l.blocked, l.term.is_some()));

        let requests: u64 = own.iter().map(|m| u64::from(m.row.user_turns)).sum();
        // Later parts alone: what was asked before the window is not in the sum.
        let began_before = own.iter().all(|m| m.row.segment_of.is_some());
        let short = fold_short && !began_before && is_short(requests, open);

        let group = group_of(&mut groups, &project);
        // One that went on is in this day until its end, not later.
        let at = last.min(span.until - 1);
        group.latest_unix = group.latest_unix.max(at);
        group.commit_count += commits.len() as u64;
        group.day.active_secs += active_secs;
        group.day.active_is_most |= active_is_most;
        add_checks(&mut group.day.checks, checks.unwrap_or_default());
        let session = ChangesSession {
            kb: head.kb.clone(),
            session_id: head.row.session_id.clone(),
            display_name: name,
            harness: head.row.harness.clone(),
            substance: head.row.substance.clone(),
            started_at: started,
            ended_at: last,
            started_before_since: started < span.since,
            closing: wire_closing(&head.row),
            commits_total: commits.len() as u64,
            commits,
            active_secs: Some(active_secs),
            active_is_most: active_is_most.then_some(true),
            went_on: (last >= span.until).then_some(true),
            checks,
            live: open.map(|l| l.state),
            blocked: open.filter(|l| l.blocked).map(|_| true),
            term: open.and_then(|l| l.term.clone()),
            worktree: worktree_of(rule, facts, &project),
            requests: fold_short.then_some(requests),
            conversation: (fold_short && owner != head.row.session_id).then(|| owner.clone()),
            // `name_ways` knows.
            origin: None,
            way_count: None,
            family: None,
        };
        // What was done in it counts; it is no row of its own.
        if shares.is_aside(&owner) {
            continue;
        }
        if short {
            group.day.short.push((at, session));
        } else {
            group.sessions.push((at, session));
        }
    }

    DayFold {
        fold: SessionsFold {
            groups,
            trivial_hidden,
            scan_capped,
            degraded,
        },
        known,
        fold_short,
    }
}

/// The name of the folder a conversation ran in, where the project it stands
/// under does not say it already.
fn worktree_of(
    rule: &ProjectRule,
    facts: ProjectFacts<'_>,
    project: &ProjectIdentity,
) -> Option<String> {
    let folder = rule.other_folder(facts)?;
    (folder != project.label).then(|| folder.to_string())
}

// ---------------------------------------------------------------------------
// Written down
// ---------------------------------------------------------------------------

/// Each with the session that wrote it.
type WrittenItems = Vec<(String, ChangesWrittenItem)>;

/// What the sessions of the day wrote.
#[derive(Default)]
pub(super) struct Written {
    items: WrittenItems,
    degraded: Vec<DegradedLane>,
}

/// Read what the known sessions wrote in the span, over every corpus (#28).
pub(super) async fn read_written(
    state: &KbHandles,
    known: &HashMap<String, Known>,
    span: Span,
) -> Written {
    let mut out = Written::default();
    if known.is_empty() {
        return out;
    }
    let mut futs: Vec<CorpusFut<'_, Result<WrittenItems, DegradedLane>>> = Vec::new();
    for (kb_name, ctx) in state.kbs.iter() {
        futs.push(Box::pin(async move {
            let kb = kb_name.as_str();
            written_in(ctx, kb, known, span).await.map_err(|e| {
                tracing::warn!(kb = %kb, error = %e, "written lane failed in changes");
                degraded_of(kb, "written", classify_query_error(&e.to_string()))
            })
        }));
    }
    for corpus in buffered_join(futs, state.fanout_cap).await {
        match corpus {
            Ok(items) => out.items.extend(items),
            Err(lane) => out.degraded.push(lane),
        }
    }
    out
}

async fn written_in(
    ctx: &KbContext,
    kb: &str,
    known: &HashMap<String, Known>,
    span: Span,
) -> kb_core::Result<WrittenItems> {
    // Most corpora hold nothing of these sessions. The counts are one column
    // and kept with the index, so only a corpus that has something is listed.
    let counts = ctx.storage.memory_counts_by_session().await?;
    if !known.keys().any(|sid| counts.contains_key(sid)) {
        return Ok(Vec::new());
    }
    let (rows, _) = gallery_snapshot(ctx).await?;
    let docs = rows.iter().map(|r| &r.doc);
    Ok(written_by(docs, kb, known, span, &ctx.source_path))
}

/// A memory is of the day it was made, a document of the day it last changed,
/// as on the since-you-left card of a corpus.
fn written_by<'a>(
    docs: impl Iterator<Item = &'a DocSummary>,
    kb: &str,
    known: &HashMap<String, Known>,
    span: Span,
    source_path: &std::path::Path,
) -> WrittenItems {
    docs.filter_map(|d| {
        let sid = d.kb_session.as_ref().filter(|s| known.contains_key(*s))?;
        let category = d.kb_category.as_deref().unwrap_or_default();
        if category == MEMORY_SESSION_CATEGORY || d.kb_status.as_deref() == Some("forgotten") {
            return None;
        }
        let memory = category.starts_with("memory");
        let at = d.created_unix.filter(|_| memory).or(d.mtime_unix)?;
        if !span.holds(at) {
            return None;
        }
        let item = ChangesWrittenItem {
            kb: kb.to_string(),
            id: d.id.clone(),
            title: one_line(&d.title, NAME_MAX_CHARS),
            source_relative: kb_core::paths::doc_rel_path(&d.path, source_path),
            memory,
            at,
        };
        Some((sid.clone(), item))
    })
    .collect()
}

pub(super) fn join_written(day: &mut DayFold, written: Written) {
    day.fold.degraded.extend(written.degraded);
    for (sid, item) in written.items {
        let Some(known) = day.known.get(&sid) else {
            continue;
        };
        let group = group_of(&mut day.fold.groups, &known.project);
        group.latest_unix = group.latest_unix.max(item.at);
        let lane = &mut group.day.written;
        if item.memory {
            lane.memories += 1;
        } else {
            lane.documents += 1;
        }
        lane.items.push(item);
    }
}

// ---------------------------------------------------------------------------
// Waiting
// ---------------------------------------------------------------------------

/// Name the sessions that are blocked on the operator now. One that was never
/// captured (it asks in its first turn) goes to the project of its directory.
pub(super) fn join_blocked(
    day: &mut DayFold,
    live: &LiveMap,
    caller: Option<&str>,
    rule: &ProjectRule,
    asked: Option<&str>,
) {
    for (sid, l) in live {
        if !l.blocked || caller == Some(sid.as_str()) {
            continue;
        }
        let (project, name) = match day.known.get(sid) {
            Some(k) => (k.project.clone(), k.name.clone()),
            None => {
                let project = project_of_cwd(l.cwd.as_deref(), rule, asked);
                let rungs = live_name_rungs(
                    l.title.as_deref(),
                    None,
                    l.first_prompt.as_deref(),
                    Some(&project.label),
                    sid,
                );
                let name = rungs.into_iter().next().map(|(_, name)| name);
                (project, name.unwrap_or_default())
            }
        };
        let group = group_of(&mut day.fold.groups, &project);
        let since = l.blocked_since;
        group.latest_unix = group.latest_unix.max(since.unwrap_or(0));
        group.day.waiting.sessions.push(ChangesBlocked {
            session_id: sid.clone(),
            name,
            harness: l.harness.clone(),
            question: l.question.clone(),
            since,
            term: l.term.clone(),
        });
    }
}

/// As a capture made there would be grouped.
fn project_of_cwd(cwd: Option<&str>, rule: &ProjectRule, asked: Option<&str>) -> ProjectIdentity {
    let (key, _) = kb_core::sessions::derive_project(cwd, &[]);
    let facts = ProjectFacts {
        key: key.as_deref(),
        cwd,
        ..Default::default()
    };
    group_project(rule, facts, asked)
}

// ---------------------------------------------------------------------------
// Composition
// ---------------------------------------------------------------------------

/// Latest first, then by name.
fn latest_first(sessions: &mut [(i64, ChangesSession)]) {
    sessions.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.display_name.cmp(&b.1.display_name))
            .then_with(|| a.1.session_id.cmp(&b.1.session_id))
    });
}

/// The counts are of all; the list is of the latest, without their commits.
fn short_runs(mut short: Vec<(i64, ChangesSession)>) -> Option<ChangesShortRuns> {
    if short.is_empty() {
        return None;
    }
    latest_first(&mut short);
    Some(ChangesShortRuns {
        total: short.len() as u64,
        commits: short.iter().map(|(_, s)| s.commits_total).sum(),
        sessions: short
            .into_iter()
            .take(MAX_CONVERSATIONS)
            .map(|(_, mut s)| {
                s.commits = Vec::new();
                s
            })
            .collect(),
    })
}

fn finish(mut g: Group, fold_short: bool) -> ChangesProject {
    latest_first(&mut g.sessions);
    let talks_total = g.sessions.len() as u64;
    let sessions_total = talks_total + g.day.short.len() as u64;
    let sessions_truncated = g.sessions.len() > MAX_CONVERSATIONS;
    g.sessions.truncate(MAX_CONVERSATIONS);
    let mut commits_left = MAX_COMMITS;
    let mut sessions: Vec<ChangesSession> = Vec::with_capacity(g.sessions.len());
    for (_, mut s) in g.sessions {
        s.commits.truncate(commits_left);
        commits_left -= s.commits.len();
        sessions.push(s);
    }

    let mut written = g.day.written;
    written.items.sort_by(|a, b| {
        b.at.cmp(&a.at)
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.id.cmp(&b.id))
    });
    written.items.truncate(MAX_WRITTEN);

    let mut waiting = g.day.waiting;
    waiting.asks_total = waiting.asks.len() as u64;
    waiting.asks.sort_by_key(|a| (a.at, a.seq));
    waiting.asks.truncate(MAX_ASKS);
    waiting.sessions.sort_by(|a, b| {
        a.since
            .unwrap_or(i64::MAX)
            .cmp(&b.since.unwrap_or(i64::MAX))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    let waits = waiting.asks_total > 0 || !waiting.sessions.is_empty();

    ChangesProject {
        project: g.project,
        label: g.label,
        source: g.source.to_string(),
        latest_unix: g.latest_unix,
        sessions,
        sessions_total,
        sessions_truncated,
        commit_count: g.commit_count,
        slate: g.slate,
        active_secs: (sessions_total > 0).then_some(g.day.active_secs),
        active_is_most: g.day.active_is_most.then_some(true),
        checks: (g.day.checks != ChangesChecks::default()).then_some(g.day.checks),
        written: (written.memories + written.documents > 0).then_some(written),
        waiting: waits.then_some(waiting),
        talks_total: fold_short.then_some(talks_total),
        short_runs: short_runs(g.day.short),
    }
}

pub(super) fn compose(
    window: Window,
    now: i64,
    project_filter: Option<&str>,
    day: DayFold,
    walk: SlateWalk,
) -> ChangesResponse {
    let fold_short = day.fold_short;
    let mut fold = day.fold;
    // First the filter: a slate then joins the group that stays.
    fold.groups.retain(|_, g| g.is_named(project_filter));
    join_slates(&mut fold.groups, walk.lanes);
    for asks in walk.asks {
        let Some(slug) = asks.first().map(|a| a.slug.clone()) else {
            continue;
        };
        let newest = asks.iter().map(|a| a.at).max().unwrap_or(0);
        let group = slate_group(&mut fold.groups, &slug);
        group.latest_unix = group.latest_unix.max(newest);
        group.day.waiting.asks.extend(asks);
    }

    let mut totals = ChangesTotals::default();
    let mut projects = Vec::new();
    for g in std::mem::take(&mut fold.groups).into_values() {
        if !g.is_named(project_filter) {
            continue;
        }
        let p = finish(g, fold_short);
        // A week has more slates than projects: one that only holds posts must
        // not take the place of one with work.
        if fold_short && p.sessions_total == 0 && p.written.is_none() {
            continue;
        }
        totals.conversations += p.sessions_total;
        totals.commits += p.commit_count;
        add_checks(&mut totals.checks, p.checks.unwrap_or_default());
        totals.active_secs += p.active_secs.unwrap_or(0);
        totals.active_is_most |= p.active_is_most == Some(true);
        if let Some(w) = &p.waiting {
            totals.waiting += w.asks_total + w.sessions.len() as u64;
        }
        projects.push(p);
    }
    let listed = order_and_cap(projects, MAX_PROJECTS);
    totals.projects = listed.1;
    ChangesResponse {
        totals: Some(totals),
        ..respond(window, now, project_filter, fold, listed, walk.skipped)
    }
}

/// Say of every conversation listed what it came from. The names are not of the
/// day: the other one can be an older day's.
pub(super) fn name_ways(
    state: &KbHandles,
    known: &crate::session_links::Known,
    body: &mut ChangesResponse,
) {
    for project in &mut body.projects {
        let short = project.short_runs.iter_mut().flat_map(|s| &mut s.sessions);
        for session in project.sessions.iter_mut().chain(short) {
            let of = known.of_family(&session.session_id);
            session.origin = known.origin_of(state, &session.session_id);
            session.way_count = of.way_count;
            session.family = of.family;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::sessions::{CorpusProjects, ProjectDef, ProjectRow};
    use serde_json::json;

    /// A day of 24 hours, and an hour of the evening in it.
    const DAY: i64 = 1_000_000;
    const END: i64 = DAY + 86_400;
    const NOW: i64 = DAY + 70_000;

    fn window() -> Window {
        Window {
            since: DAY,
            until: Some(END),
            clamped: false,
        }
    }

    fn span() -> Span {
        Span::of(window(), NOW)
    }

    fn row(sid: &str, started: i64, ended: i64) -> SessionRow {
        SessionRow {
            artifact_id: format!("art-{sid}"),
            session_id: sid.into(),
            title: Some(format!("title {sid}")),
            started_at: started,
            ended_at: ended,
            active_secs: 60,
            harness: "claude".into(),
            project_key: Some("-w-alpha".into()),
            repo_root: Some("/w/alpha".into()),
            cwd: Some("/w/alpha".into()),
            ..Default::default()
        }
    }

    fn commit(sid: &str, seq: i64, kind: &str, sha: &str) -> SessionCommitRow {
        SessionCommitRow {
            artifact_id_session: format!("art-{sid}"),
            session_id: sid.into(),
            seq,
            kind: kind.into(),
            sha: Some(sha.into()),
            subject: Some(format!("subject {sha}")),
            ..Default::default()
        }
    }

    fn corpus(kb: &str, rows: Vec<SessionRow>, commits: Vec<SessionCommitRow>) -> CorpusSessions {
        let mut by_session: HashMap<String, Vec<SessionCommitRow>> = HashMap::new();
        for c in commits {
            by_session.entry(c.session_id.clone()).or_default().push(c);
        }
        CorpusSessions {
            kb: kb.into(),
            rows: Ok(rows),
            commits: Ok(by_session),
        }
    }

    fn folded(inputs: Vec<CorpusSessions>, live: &LiveMap) -> DayFold {
        folded_with(inputs, live, &Shares::default())
    }

    fn folded_with(inputs: Vec<CorpusSessions>, live: &LiveMap, shares: &Shares) -> DayFold {
        let rule = ProjectRule::default();
        fold(inputs, span(), None, &rule, None, live, shares, false)
    }

    fn answer(day: DayFold) -> ChangesResponse {
        compose(window(), NOW, None, day, SlateWalk::default())
    }

    fn day_of(rows: Vec<SessionRow>, commits: Vec<SessionCommitRow>) -> ChangesResponse {
        answer(folded(vec![corpus("k", rows, commits)], &LiveMap::new()))
    }

    fn check(seq: u32, at: i64, label: &str, outcome: &str) -> serde_json::Value {
        json!({"seq": seq, "at": at, "runners": [], "label": label, "cmd": label, "outcome": outcome})
    }

    fn evidence(checks: Vec<serde_json::Value>) -> Option<String> {
        let body = json!({
            "v": kb_core::sessions::checks::EVIDENCE_VERSION,
            "checks_total": checks.len(),
            "checks": checks,
            "edit_count": 0,
            "edits_ignored": 0,
        });
        Some(body.to_string())
    }

    fn open(blocked: bool, term: Option<&str>) -> LiveNow {
        LiveNow {
            state: LiveState::Working,
            blocked,
            blocked_since: blocked.then_some(DAY + 500),
            question: blocked.then(|| "Which branch?".to_string()),
            term: term.map(str::to_string),
            inside: false,
            harness: "omp".into(),
            cwd: Some("/w/beta".into()),
            title: None,
            first_prompt: Some("start it".into()),
        }
    }

    #[test]
    fn parts_and_subagents_are_one_conversation() {
        let first = row("chain", DAY + 100, DAY + 200);
        let mut second = row("chain-p02", DAY + 200, DAY + 300);
        second.segment_of = Some("chain".into());
        second.last_assistant_text = Some("all done".into());
        let mut child = row("child", DAY + 210, DAY + 400);
        child.root_session_id = Some("chain".into());
        let resp = day_of(
            vec![first, second, child],
            vec![
                commit("chain", 0, "commit", "a1"),
                commit("chain-p02", 0, "commit", "b2"),
                commit("chain-p02", 1, "push", "b2"),
                commit("child", 0, "commit", "b2"),
                commit("child", 1, "commit", "c3"),
            ],
        );
        let totals = resp.totals.unwrap();
        assert_eq!((totals.projects, totals.conversations), (1, 1));
        let p = &resp.projects[0];
        assert_eq!((p.sessions_total, p.sessions.len()), (1, 1));
        let s = &p.sessions[0];
        assert_eq!(s.session_id, "chain-p02", "the part it goes on in");
        assert_eq!(s.closing.as_deref(), Some("all done"));
        assert_eq!((s.started_at, s.ended_at), (DAY + 100, DAY + 300));
        // Its own time: a subagent works beside it, not after it.
        assert_eq!(s.active_secs, Some(120));
        let shas: Vec<&str> = s.commits.iter().filter_map(|c| c.sha.as_deref()).collect();
        assert_eq!(shas, ["c3", "b2", "a1"], "newest first, each once");
        assert_eq!((s.commits_total, totals.commits), (3, 3));
    }

    #[test]
    fn what_a_way_copied_is_of_the_older_one_alone() {
        use crate::session_links::copied;
        use kb_core::sessions::shared::Common;
        let sha = |s: &str| Some(s.to_string());
        // The two part at DAY + 200.
        let at = chrono::DateTime::from_timestamp(DAY + 200, 0).unwrap();
        let common = Common {
            until: at.format("%Y-%m-%dT%H:%M:%S.000Z").to_string(),
            since: Some("2099-01-01T00:00:00.000Z".into()),
            active_secs: 40,
            commits: vec![("commit".into(), sha("a1"), sha("subject a1"))],
            ..Common::default()
        };
        let mut old = row("old", DAY + 100, DAY + 300);
        old.evidence_json = evidence(vec![check(0, DAY + 150, "cargo test", "pass")]);
        let mut new = row("new", DAY + 100, DAY + 900);
        new.evidence_json = evidence(vec![
            check(0, DAY + 150, "cargo test", "pass"),
            check(1, DAY + 800, "cargo clippy", "fail"),
        ]);
        let inputs = || {
            let commits = vec![
                commit("old", 0, "commit", "a1"),
                commit("new", 0, "commit", "a1"),
                commit("new", 1, "commit", "b2"),
            ];
            vec![corpus("k", vec![new.clone(), old.clone()], commits)]
        };
        let shares = copied(common.clone(), &["old", "new"]);
        let resp = answer(folded_with(inputs(), &LiveMap::new(), &shares));
        let totals = resp.totals.unwrap();
        assert_eq!((totals.conversations, totals.commits), (2, 2));
        assert_eq!(totals.active_secs, 60 + 20);
        assert_eq!((totals.checks.passed, totals.checks.failed), (1, 1));
        let of = |id: &str| {
            let mut all = resp.projects[0].sessions.iter();
            let s = all.find(|s| s.session_id == id).unwrap();
            let shas = s.commits.iter().filter_map(|c| c.sha.clone());
            shas.collect::<Vec<_>>()
        };
        assert_eq!(
            (of("old"), of("new")),
            (vec!["a1".into()], vec!["b2".into()])
        );
        // With the older one deleted it is all of the one that remains.
        let shares = copied(common, &["new"]);
        let mut inputs = inputs();
        inputs[0].rows.as_mut().unwrap().truncate(1);
        let totals = answer(folded_with(inputs, &LiveMap::new(), &shares));
        let totals = totals.totals.unwrap();
        assert_eq!((totals.commits, totals.active_secs), (2, 60));
        assert_eq!((totals.checks.passed, totals.checks.failed), (1, 1));
    }

    #[test]
    fn a_way_with_nothing_said_in_it_is_no_row() {
        use crate::session_links::copied;
        use kb_core::sessions::shared::Common;
        let at = chrono::DateTime::from_timestamp(DAY + 200, 0).unwrap();
        let common = |since: Option<&str>| Common {
            until: at.format("%Y-%m-%dT%H:%M:%S.000Z").to_string(),
            since: since.map(str::to_string),
            ..Common::default()
        };
        let rows = |shares: &Shares| {
            let both = vec![
                row("old", DAY + 100, DAY + 300),
                row("new", DAY + 100, DAY + 900),
            ];
            let resp = answer(folded_with(
                vec![corpus("k", both, vec![])],
                &LiveMap::new(),
                shares,
            ));
            assert_eq!(
                resp.totals.unwrap().conversations as usize,
                resp.projects[0].sessions.len()
            );
            ids(&resp.projects[0].sessions).join(" ")
        };
        let empty = copied(common(None), &["old", "new"]);
        assert_eq!(rows(&empty), "old");
        let said = copied(common(Some("2099-01-01T00:00:00.000Z")), &["old", "new"]);
        assert_eq!(rows(&said), "new old");
    }

    #[test]
    fn a_session_in_two_corpora_is_one_and_the_later_capture_tells_it() {
        let mut older = row("s", DAY + 10, DAY + 20);
        older.last_assistant_text = Some("half".into());
        let mut later = row("s", DAY + 10, DAY + 90);
        later.last_assistant_text = Some("whole".into());
        for (a, b) in [(older.clone(), later.clone()), (later, older)] {
            let inputs = vec![
                corpus("one", vec![a], vec![]),
                corpus("two", vec![b], vec![]),
            ];
            let resp = answer(folded(inputs, &LiveMap::new()));
            assert_eq!(resp.totals.unwrap().conversations, 1);
            let s = &resp.projects[0].sessions[0];
            assert_eq!(s.closing.as_deref(), Some("whole"));
        }
    }

    #[test]
    fn a_session_that_reaches_out_of_the_day_is_bounded_and_says_so() {
        let mut over = row("over", DAY - 1_000, END + 500);
        over.active_secs = 90_000;
        let mut inside = row("inside", DAY, END - 1);
        inside.active_secs = 300;
        let resp = day_of(vec![over, inside], vec![]);
        let by_id = |sid: &str| {
            let mut all = resp.projects[0].sessions.iter();
            all.find(|s| s.session_id == sid).unwrap()
        };
        let over = by_id("over");
        // The day is not over: it can have been at work until now, no longer.
        assert_eq!(over.active_secs, Some(NOW - DAY));
        assert_eq!(over.active_is_most, Some(true));
        assert_eq!(over.went_on, Some(true));
        assert!(over.started_before_since);
        // The first second is in the day.
        let inside = by_id("inside");
        assert_eq!(inside.active_secs, Some(300));
        assert_eq!((inside.active_is_most, inside.went_on), (None, None));
        assert!(!inside.started_before_since);
        assert!(resp.totals.unwrap().active_is_most);
        assert_eq!(resp.projects[0].latest_unix, END - 1);
    }

    #[test]
    fn a_check_counts_once_by_how_it_ended_last_that_day() {
        let mut a = row("a", DAY - 500, DAY + 900);
        a.evidence_json = evidence(vec![
            check(1, DAY - 400, "cargo clippy", "fail"),
            check(2, DAY + 100, "cargo test", "fail"),
            check(3, DAY + 200, "cargo test", "pass"),
            check(4, DAY + 300, "cargo test", "unknown"),
            check(5, DAY + 400, "vitest", "pass"),
            check(6, DAY + 500, "vitest", "fail"),
            check(7, DAY + 600, "tsc", "unknown"),
        ]);
        let mut unread = row("b", DAY + 1, DAY + 2);
        unread.evidence_json = Some("not json".into());
        let resp = day_of(vec![a, unread], vec![]);
        let want = ChangesChecks {
            passed: 1,
            failed: 1,
            unknown: 1,
        };
        assert_eq!(resp.projects[0].sessions[0].checks, Some(want));
        assert_eq!(resp.projects[0].sessions[1].checks, None);
        assert_eq!(resp.projects[0].checks, Some(want));
        assert_eq!(resp.totals.unwrap().checks, want);
    }

    #[test]
    fn long_days_are_cut_and_the_counts_say_by_how_much() {
        let n = MAX_CONVERSATIONS + 3;
        let rows: Vec<SessionRow> = (0..n)
            .map(|i| row(&format!("s{i:03}"), DAY, DAY + 1_000 - i as i64))
            .collect();
        let commits: Vec<SessionCommitRow> = (0..n)
            .flat_map(|i| {
                let sid = format!("s{i:03}");
                [0, 1].map(|c| commit(&sid, c, "commit", &format!("{i}-{c}")))
            })
            .collect();
        let resp = day_of(rows, commits);
        let p = &resp.projects[0];
        assert_eq!(p.sessions.len(), MAX_CONVERSATIONS);
        assert_eq!((p.sessions_total, p.sessions_truncated), (n as u64, true));
        assert_eq!(p.sessions[0].session_id, "s000", "the latest are listed");
        let listed: usize = p.sessions.iter().map(|s| s.commits.len()).sum();
        assert_eq!(listed, MAX_COMMITS);
        assert_eq!(p.commit_count, 2 * n as u64);
        // A conversation whose commits did not fit still says how many it has.
        let last = p.sessions.last().unwrap();
        assert_eq!((last.commits.len(), last.commits_total), (0, 2));
    }

    #[test]
    fn one_failed_lane_leaves_the_others() {
        let mut no_commits = corpus("nocommits", vec![row("s1", DAY, DAY + 10)], vec![]);
        no_commits.commits = Err(QueryErrorClass::Timeout);
        let mut no_rows = corpus("norows", vec![], vec![]);
        no_rows.rows = Err(QueryErrorClass::Storage);
        let good = corpus(
            "good",
            vec![row("s2", DAY, DAY + 20)],
            vec![commit("s2", 0, "commit", "a1")],
        );
        let mut day = folded(vec![no_rows, no_commits, good], &LiveMap::new());
        let failed = Written {
            items: vec![],
            degraded: vec![degraded_of("good", "written", QueryErrorClass::Storage)],
        };
        join_written(&mut day, failed);
        let resp = answer(day);
        let lanes: Vec<(String, String)> = resp
            .degraded
            .unwrap()
            .into_iter()
            .map(|d| (d.kb, d.lane))
            .collect();
        let want = [
            ("norows", "sessions"),
            ("nocommits", "commits"),
            ("good", "written"),
        ]
        .map(|(kb, lane)| (kb.to_string(), lane.to_string()));
        assert_eq!(lanes, want);
        let totals = resp.totals.unwrap();
        assert_eq!((totals.conversations, totals.commits), (2, 1));
    }

    fn doc(id: &str, session: &str, category: Option<&str>, at: i64) -> DocSummary {
        DocSummary {
            id: id.into(),
            title: format!("doc {id}"),
            path: format!("/corpus/{id}.html"),
            kb_session: Some(session.into()),
            kb_category: category.map(str::to_string),
            mtime_unix: Some(at),
            ..Default::default()
        }
    }

    #[test]
    fn what_the_sessions_wrote_that_day_is_counted_and_five_are_named() {
        let mut part = row("chain-p02", DAY + 1, DAY + 50);
        part.segment_of = Some("chain".into());
        let mut day = folded(vec![corpus("k", vec![part], vec![])], &LiveMap::new());
        let mut made_before = doc("old-memory", "chain", Some("memory-user"), DAY + 5);
        made_before.created_unix = Some(DAY - 5);
        let mut forgotten = doc("gone", "chain", Some("memory-user"), DAY + 5);
        forgotten.kb_status = Some("forgotten".into());
        let mut docs = vec![
            made_before,
            forgotten,
            doc("transcript", "chain", Some("memory-session"), DAY + 5),
            doc("elsewhere", "other", None, DAY + 5),
            doc("tomorrow", "chain", None, END),
            doc("first-second", "chain", Some("memory-user"), DAY),
        ];
        docs.extend((0..6).map(|i| doc(&format!("d{i}"), "chain", None, DAY + 10 + i)));
        let root = std::path::Path::new("/corpus");
        let items = written_by(docs.iter(), "k", &day.known, span(), root);
        let wrote = Written {
            items,
            degraded: vec![],
        };
        join_written(&mut day, wrote);
        let resp = answer(day);
        let written = resp.projects[0].written.as_ref().unwrap();
        assert_eq!((written.memories, written.documents), (1, 6));
        let ids: Vec<&str> = written.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["d5", "d4", "d3", "d2", "d1"]);
        assert_eq!(written.items[0].source_relative, "d5.html");
    }

    #[test]
    fn what_waits_is_named_also_where_nothing_else_happened() {
        let live = LiveMap::from([
            ("s1".to_string(), open(true, Some("abc123"))),
            ("new".to_string(), open(true, None)),
            ("busy".to_string(), open(false, None)),
        ]);
        let inputs = vec![corpus("k", vec![row("s1", DAY, DAY + 900)], vec![])];
        let mut day = folded(inputs, &live);
        join_blocked(&mut day, &live, None, &ProjectRule::default(), None);
        let ask = |seq: u64, at: i64| ChangesAsk {
            slug: "gamma".into(),
            seq,
            line: "Which one?".into(),
            who: "omp/ab12".into(),
            at,
        };
        let walk = SlateWalk {
            asks: vec![vec![ask(7, DAY - 9_000), ask(9, DAY - 100)]],
            ..SlateWalk::default()
        };
        let resp = compose(window(), NOW, None, day, walk);
        let labels: Vec<&str> = resp.projects.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(labels, ["alpha", "beta", "gamma"], "by time, then by name");
        let alpha = &resp.projects[0];
        let s = &alpha.sessions[0];
        assert_eq!((s.live, s.blocked), (Some(LiveState::Working), Some(true)));
        assert_eq!(s.term.as_deref(), Some("abc123"));
        let blocked = &alpha.waiting.as_ref().unwrap().sessions[0];
        assert_eq!(blocked.name, "title s1");
        assert_eq!(blocked.question.as_deref(), Some("Which branch?"));
        // Never captured: the project is that of its directory.
        let beta = resp.projects[1].waiting.as_ref().unwrap();
        assert_eq!(beta.sessions[0].name, "start it");
        let gamma = resp.projects[2].waiting.as_ref().unwrap();
        assert_eq!((gamma.asks_total, gamma.asks[0].seq), (2, 7));
        assert_eq!(resp.totals.unwrap().waiting, 4);
        assert_eq!(resp.totals.unwrap().conversations, 1);
    }

    /// A session in a folder, with the slug its capture stored.
    fn ran_in(cwd: &str, slug: Option<&str>) -> SessionRow {
        let mut r = row(cwd.rsplit('/').next().unwrap(), DAY + 1, DAY + 50);
        r.project_key = Some(cwd.replace('/', "-"));
        r.repo_root = None;
        r.cwd = Some(cwd.into());
        r.project_slug = slug.map(str::to_string);
        r
    }

    #[test]
    fn a_day_in_three_working_copies_is_one_project() {
        let memory = |cwd: &str, slug: Option<&str>| ProjectRow {
            key: Some(cwd.replace('/', "-")),
            cwd: Some(cwd.into()),
            slug: slug.map(str::to_string),
            latest: DAY - 9,
            ..Default::default()
        };
        let known = vec![memory("/t/see", Some("kb")), memory("/t/see", None)];
        let known = vec![std::sync::Arc::new(CorpusProjects::from_rows(known))];
        let acme = ProjectDef {
            id: "acme".into(),
            label: "Acme shop".into(),
            roots: vec!["/w/acme".into()],
            kb: None,
            code_url: None,
            code_repo: None,
            corpora: Vec::new(),
            public: false,
        };
        let rule = ProjectRule::new(vec![acme], known);
        // The third copy has no slug of its own, and one session is in the
        // second corpus.
        let inputs = || {
            let one = vec![
                ran_in("/w/kb", Some("kb")),
                ran_in("/t/tell", Some("kb")),
                ran_in("/w/acme", Some("acme")),
            ];
            let two = vec![ran_in("/t/see", None), ran_in("/t/loose", None)];
            vec![corpus("k", one, vec![]), corpus("l", two, vec![])]
        };
        // One asks in the first copy, before its session was ever captured.
        let mut asks = open(true, None);
        asks.cwd = Some("/t/see".into());
        let live = LiveMap::from([("new".to_string(), asks)]);
        let ask = |asked: Option<&str>| {
            let mut day = fold(
                inputs(),
                span(),
                None,
                &rule,
                asked,
                &live,
                &Shares::default(),
                false,
            );
            join_blocked(&mut day, &live, None, &rule, asked);
            compose(window(), NOW, asked, day, SlateWalk::default())
        };

        let resp = ask(None);
        let mut groups: Vec<_> = resp
            .projects
            .iter()
            .map(|p| (p.project.as_str(), p.label.as_str(), p.sessions_total))
            .collect();
        groups.sort();
        let want = [
            ("-t-loose", "loose", 1),
            ("acme", "Acme shop", 1),
            ("kb", "kb", 3),
        ];
        assert_eq!(groups, want);
        assert_eq!(resp.totals.unwrap().projects, 3);

        let kb = ask(Some("kb"));
        assert_eq!(kb.projects.len(), 1);
        let copies = kb.projects[0].sessions.iter();
        let copies: Vec<_> = copies.map(|s| s.worktree.as_deref()).collect();
        assert_eq!(copies, [None, Some("see"), Some("tell")]);
        assert_eq!(kb.projects[0].waiting.as_ref().unwrap().sessions.len(), 1);

        // An address from before: the one folder, called as it was.
        let old = ask(Some("-t-tell"));
        assert_eq!(old.projects.len(), 1);
        let p = &old.projects[0];
        assert_eq!((p.label.as_str(), p.sessions_total), ("tell", 1));
        assert_eq!(p.sessions[0].worktree, None);
        assert_eq!(p.waiting, None);
    }

    /// As `row`, with the number of requests it holds.
    fn asked(sid: &str, ended: i64, requests: u32) -> SessionRow {
        let mut r = row(sid, DAY, ended);
        r.user_turns = requests;
        r
    }

    fn with_shorts_apart(
        rows: Vec<SessionRow>,
        commits: Vec<SessionCommitRow>,
        live: &LiveMap,
        walk: SlateWalk,
    ) -> ChangesResponse {
        let inputs = vec![corpus("k", rows, commits)];
        let rule = ProjectRule::default();
        let day = fold(
            inputs,
            span(),
            None,
            &rule,
            None,
            live,
            &Shares::default(),
            true,
        );
        compose(window(), NOW, None, day, walk)
    }

    fn ids(sessions: &[ChangesSession]) -> Vec<&str> {
        sessions.iter().map(|s| s.session_id.as_str()).collect()
    }

    #[test]
    fn a_conversation_of_one_request_stands_apart() {
        let mut part = asked("two-p02", DAY + 900, 1);
        part.segment_of = Some("two".into());
        // It asked nothing by itself, whatever its subagent was told.
        let mut child = asked("child", DAY + 400, 7);
        child.root_session_id = Some("one".into());
        let rows = vec![
            asked("two", DAY + 100, 1),
            part,
            asked("one", DAY + 500, 1),
            child,
            asked("open", DAY + 300, 1),
            asked("helper", DAY + 200, 1),
        ];
        let helper = LiveNow {
            inside: true,
            ..open(false, None)
        };
        let live = LiveMap::from([
            ("open".to_string(), open(false, None)),
            ("helper".to_string(), helper),
        ]);
        let commits = vec![
            commit("one", 0, "commit", "a1"),
            commit("child", 0, "commit", "b2"),
            commit("two", 0, "commit", "c3"),
        ];
        let resp = with_shorts_apart(rows, commits, &live, SlateWalk::default());
        let p = &resp.projects[0];
        assert_eq!(ids(&p.sessions), ["two-p02", "open"]);
        assert_eq!(p.sessions[0].requests, Some(2), "over its parts");
        assert_eq!(p.sessions[0].conversation.as_deref(), Some("two"));
        assert_eq!(p.sessions[1].conversation, None);
        let short = p.short_runs.as_ref().unwrap();
        assert_eq!(ids(&short.sessions), ["one", "helper"]);
        assert_eq!(short.sessions[0].requests, Some(1), "not the subagent's");
        assert_eq!((short.total, short.commits), (2, 2));
        assert_eq!(short.sessions[0].commits, vec![]);
        assert_eq!(short.sessions[0].commits_total, 2);
        // The sums are of all of them.
        assert_eq!((p.sessions_total, p.talks_total), (4, Some(2)));
        assert_eq!((p.commit_count, p.sessions_truncated), (3, false));
        assert_eq!(resp.totals.unwrap().conversations, 4);
    }

    #[test]
    fn the_later_part_of_a_conversation_is_no_short_run() {
        // The first part ended before the day, so only this one was read.
        let mut part = asked("long-p02", DAY + 900, 1);
        part.segment_of = Some("long".into());
        let live = LiveMap::new();
        let resp = with_shorts_apart(vec![part], vec![], &live, SlateWalk::default());
        let p = &resp.projects[0];
        assert_eq!(ids(&p.sessions), ["long-p02"]);
        assert_eq!(p.sessions[0].requests, Some(1));
        assert_eq!(p.short_runs, None);
    }

    #[test]
    fn many_short_runs_do_not_push_out_a_conversation() {
        let mut rows: Vec<SessionRow> = (0..60)
            .map(|i| asked(&format!("s{i:03}"), DAY + 1_000 + i, 1))
            .collect();
        rows.push(asked("talk", DAY + 10, 2));
        let resp = with_shorts_apart(rows, vec![], &LiveMap::new(), SlateWalk::default());
        let p = &resp.projects[0];
        assert_eq!(ids(&p.sessions), ["talk"]);
        let short = p.short_runs.as_ref().unwrap();
        assert_eq!((short.total, short.sessions.len()), (60, MAX_CONVERSATIONS));
        assert_eq!(short.sessions[0].session_id, "s059", "the latest");
    }

    #[test]
    fn a_project_with_only_posts_takes_no_place_from_one_with_work() {
        let lanes = (0..MAX_PROJECTS + 5).map(|i| SlateLane {
            slate: ChangesSlate {
                slug: format!("board-{i:02}"),
                head_seq: 1,
                closed: false,
                posts: vec![],
                posts_total: 0,
                posts_truncated: false,
                other_total: 1,
                retracted_total: 0,
                archived_in_window: false,
            },
            latest_at: DAY + 5_000,
        });
        let walk = SlateWalk {
            lanes: lanes.collect(),
            ..SlateWalk::default()
        };
        let rows = vec![asked("talk", DAY + 10, 2)];
        let resp = with_shorts_apart(rows, vec![], &LiveMap::new(), walk);
        assert_eq!(resp.projects.len(), 1);
        assert_eq!(resp.projects[0].label, "alpha");
        assert_eq!(resp.totals.unwrap().projects, 1);
        assert!(!resp.projects_truncated);
    }

    #[test]
    fn a_failed_corpus_leaves_the_short_runs_of_the_others() {
        let mut lost = corpus("lost", vec![], vec![]);
        lost.rows = Err(QueryErrorClass::Storage);
        let good = corpus("good", vec![asked("s", DAY + 10, 1)], vec![]);
        let live = LiveMap::new();
        let rule = ProjectRule::default();
        let day = fold(
            vec![lost, good],
            span(),
            None,
            &rule,
            None,
            &live,
            &Shares::default(),
            true,
        );
        let resp = answer(day);
        assert_eq!(resp.degraded.unwrap().len(), 1);
        assert_eq!(resp.projects[0].short_runs.as_ref().unwrap().total, 1);
    }

    #[test]
    fn without_the_fold_nothing_stands_apart_and_no_field_is_new() {
        let resp = day_of(vec![asked("one", DAY + 10, 1)], vec![]);
        let p = serde_json::to_value(&resp.projects[0]).unwrap();
        assert_eq!(p["sessions"][0]["session_id"], "one");
        assert!(p["sessions"][0].get("requests").is_none(), "{p}");
        assert!(p["sessions"][0].get("conversation").is_none(), "{p}");
        assert!(p.get("short_runs").is_none(), "{p}");
        assert!(p.get("talks_total").is_none(), "{p}");
    }

    #[test]
    fn the_caller_and_a_trivial_session_are_not_listed() {
        let mut child = row("child", DAY + 1, DAY + 2);
        child.root_session_id = Some("me".into());
        let mut husk = row("husk", DAY + 1, DAY + 2);
        husk.substance = Some("trivial".into());
        let me = row("me", DAY, DAY + 5);
        let rows = vec![me, child, husk, row("s", DAY, DAY + 3)];
        let inputs = vec![corpus("k", rows, vec![])];
        let live = LiveMap::new();
        let rule = ProjectRule::default();
        let day = fold(
            inputs,
            span(),
            Some("me"),
            &rule,
            None,
            &live,
            &Shares::default(),
            false,
        );
        let resp = answer(day);
        assert_eq!(resp.trivial_sessions_hidden, 1);
        assert_eq!(resp.totals.unwrap().conversations, 1);
        assert_eq!(resp.projects[0].sessions[0].session_id, "s");
    }
}
