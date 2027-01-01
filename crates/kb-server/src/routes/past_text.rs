//! What was said in past conversations: the one search behind the page Search,
//! `kb search` (both [`super::sessions_find`]) and the past conversations of the
//! page Terminals (`crate::terminal::search_past`, behind the gate of its tier).
//! The same words name the same conversations everywhere.
//!
//! Two steps. The word lane over the captures names the conversations that may
//! hold the words, each once: by its newest capture, a chain of parts as one, a
//! helper under the conversation it worked for (invariant #11). The lane holds
//! only a part of a long transcript; where the index of all that was said is kept
//! ([`crate::said`]), it names others, and those first. The captures themselves are
//! then read, best match first, until [`READ_TIME`] is over. No model has a part in
//! it.
//!
//! What was left behind when a conversation went back is found too, and says so
//! on its line; its place among the lines is that of any other. No lane of the
//! index holds that text, so the conversations that have some are read after
//! the ones the words named.
//!
//! Three ways to match, the best first: the whole phrase, all the words in one
//! message, all the words in one conversation. Within one of them the
//! operator's own words come first, then the agent's, then the brief of a run,
//! then those of helpers, then what kb handed over, then what tools were told and
//! answered; within those, the newest first. That is the order of the lines of a
//! conversation and, by their first line, the order of the conversations.
//!
//! A run that worked by itself (`claude -p`, `codex exec`, `omp -p`: nobody could
//! go on talking to it) is a list of its own, [`Found::runs`], and what it was
//! asked is a brief, never the operator's words. That is a recorded fact
//! ([`transcript_one_shot`]). Where an older capture does not say, one long
//! request that reads like a brief ([`looks_like_a_brief`]) puts a conversation
//! behind the others of its list and nothing more.
//!
//! The ways of one conversation (another way, a step back) repeat each other up to
//! where they part. They are one result, put together AFTER the order is made and
//! at the place of the best of them: a line both have is of the older one, and the
//! others are named under it with their own lines.
//!
//! What is read comes through the one interpreter (`kb_core::sessions::view`)
//! after the secrets scrub, so a secret is not found either. Text that only kb
//! or the program put into a prompt is not searched. Nothing is cached, kept or
//! logged: neither the question nor a line.

use std::cell::OnceCell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use kb_core::find_words::{fold, Asked, Folded};
use kb_core::invisible::is_format_char;
use kb_core::session_scrub::{scrub_transcript, ScrubOptions};
use kb_core::sessions::handoff::is_from_kb;
use kb_core::sessions::live::scrub_line_opt;
use kb_core::sessions::shared::Shares;
use kb_core::sessions::subagent_view::stored_subagents;
use kb_core::sessions::view::{
    rewound_turn_ids, turn_id_from_uuid, view_append, view_finish, Item, Role, ToolView, Turn,
    ViewCarry, ViewEvent,
};
use kb_core::sessions::{
    capture_begins_one_shot, capture_start_one_shot, is_short_run, looks_like_a_brief,
    recover_jsonl_from_capture, transcript_one_shot, ProjectRule, LEFT_INDEX_WORD,
};
use kb_core::storage::said::SaidHow;
use kb_core::storage::sqlite::SessionScope;
use kb_core::timeparse::parse_iso_utc;
use serde::Deserialize;
use serde_json::Value;

use crate::routes::context::{within_deadline, DegradedLane};
use crate::routes::sessions::{display_name_of, session_rows_until, word_hits, SessionOut};
use crate::routes::sessions_chain_view::{join_with_starts, place, SessionPlace};
use crate::routes::sessions_find::{FoundConversation, FoundHow, FoundLine, FoundRun, FoundWho};
use crate::routes::{buffered_join, CorpusFut};
use crate::said;
use crate::state::KbHandles;

/// How many conversations are read. The word lane compares single words, so
/// some of the best matches do not hold what was asked. As many short ones are
/// read besides ([`keep_best`]).
const LOOKED_AT: usize = 24;
/// How many conversations that went back are read besides, the newest first.
const LEFT_LOOKED_AT: usize = 24;
/// The rank of one of these: behind every match, and none before another.
const GUESS: usize = usize::MAX;
/// The rank of one that has the words, but here and there ([`SaidHow::Capture`]). Most
/// long conversations have most words: behind what the word lane names, which knows what
/// tools said.
const APART: usize = GUESS - 1;
/// The ranks of the word lane begin here; before it are [`SaidHow::Phrase`] and
/// [`SaidHow::Piece`].
const WORDS_FROM: usize = 2;
/// The most lines of a conversation, and the longest line in characters.
const MAX_LINES: usize = 3;
pub(super) const MAX_LINE_CHARS: usize = 240;
const MAX_TITLE_CHARS: usize = 160;
const MAX_HELPER_CHARS: usize = 80;

/// How long the word lane may take. A corpus that is slower is named.
const INDEX_TIME: Duration = Duration::from_millis(3500);
/// How long it may take after that to learn whose captures they are and where.
const PLACE_TIME: Duration = Duration::from_millis(1500);
/// How long the names of helpers are waited for, which are only nicer to have.
const NAMES_TIME: Duration = Duration::from_millis(500);
/// How long the captures of one request are read, all together.
const READ_TIME: Duration = Duration::from_secs(2);
/// How many conversations are read at the same time. Reading is the scrub and the
/// interpreter, so each takes a processor; the rest is left to the others.
const READ_TOGETHER: usize = 4;

/// What a search found.
#[derive(Default)]
pub(crate) struct Found {
    /// They hold the words. Best first.
    pub sessions: Vec<FoundConversation>,
    /// They may hold them, and were not read. No lines. Newest first.
    pub unread: Vec<FoundConversation>,
    /// Runs that worked by themselves. Best first; those that were not read have
    /// no lines and are last.
    pub runs: Vec<FoundConversation>,
    /// The names ([`Shares::conversation`]) of the conversations of all of these.
    pub named: HashSet<String>,
    /// Others may match too.
    pub more: bool,
    /// Something of a conversation was not read, or not in time.
    pub partial: bool,
    /// The corpora whose word lane did not answer.
    pub degraded: Vec<DegradedLane>,
    /// None of them did.
    pub silent: bool,
}

/// Look for `asked`, typed as `text`, in the conversations `scope` keeps. Its
/// period is about the time of a message here. `None`: the reading broke off.
pub(crate) async fn find(
    state: &Arc<KbHandles>,
    text: &str,
    asked: &Asked,
    scope: &SessionScope,
    rule: &ProjectRule,
) -> Option<Found> {
    // The index has words only: there is nothing to ask it for.
    if asked.words().is_empty() {
        return Some(Found::default());
    }
    let deadline = Some(Instant::now() + INDEX_TIME);
    // Which sessions are ways of one conversation. Late: each is its own.
    let known = within_deadline(deadline, crate::session_links::known(state));
    let known = known.await.unwrap_or_default();
    let ways = &known.shares;
    let (lane, went_back, heard) = tokio::join!(
        word_hits(state, text, scope, ways, deadline),
        word_hits(state, LEFT_INDEX_WORD, scope, ways, deadline),
        said::find(state, asked, scope),
    );
    let hits = lane.hits.iter().chain(&went_back.hits);
    let mut ids: Vec<String> = hits.map(|h| h.session_id.clone()).collect();
    ids.extend(heard.hits.iter().map(|(_, id)| id.clone()));
    ids.sort_unstable();
    ids.dedup();
    let by = Some(Instant::now() + PLACE_TIME);
    let (mut rows, mut silent) = session_rows_until(state, &ids, by, "words").await;
    let sure = heard
        .hits
        .iter()
        .map(|(how, id)| (rank_of(*how), id.as_str()));
    let maybe = lane.hits.iter();
    let maybe = maybe.map(|h| (WORDS_FROM + h.rank, h.session_id.as_str()));
    let guessed = went_back
        .hits
        .iter()
        .map(|h| (GUESS, h.session_id.as_str()));
    let ranked = sure.chain(maybe).chain(guessed).collect();
    let mut rest = conversations(ranked, &rows);
    let mut more = lane.more || went_back.more || heard.more;
    let mut groups: Vec<Group> = Vec::new();
    let mut named = 0;
    // Each has its own places: what tools said is in the word lane only.
    for end in [WORDS_FROM, APART, GUESS] {
        let others = rest.split_off(rest.partition_point(|g| g.rank < end));
        more |= keep_best(&mut rest, LOOKED_AT, &rows, ways);
        groups.append(&mut rest);
        named = groups.len();
        rest = others;
    }
    more |= keep_best(&mut rest, LEFT_LOOKED_AT, &rows, ways);
    groups.append(&mut rest);
    let unknown: Vec<String> = groups
        .iter()
        .filter(|g| !rows.contains_key(&g.key))
        .map(|g| g.key.clone())
        .collect();
    if !unknown.is_empty() {
        let (more_rows, more_silent) = session_rows_until(state, &unknown, by, "words").await;
        rows.extend(more_rows);
        silent.extend(more_silent);
    }

    let rows = &rows;
    let mut futs: Vec<CorpusFut<'_, Option<Candidate>>> = Vec::new();
    for group in groups {
        futs.push(Box::pin(async move {
            let found = within_deadline(by, candidate(state, group, rows, rule));
            found.await.ok().flatten()
        }));
    }
    let list = buffered_join(futs, state.fanout_cap).await;
    let lost = list.iter().take(named).any(Option::is_none);
    more |= list.iter().skip(named).any(Option::is_none);
    let mut list: Vec<Candidate> = list.into_iter().flatten().collect();
    for one in &mut list {
        let id = one.head.session_id.as_str();
        one.family = ways.conversation(&one.key);
        let older = ways.older(id);
        one.copied = older.map(|c| (c.with.clone(), c.until.clone())).collect();
        one.head.origin = known.origin_of(state, id);
    }

    let end = Instant::now() + READ_TIME;
    let gone = GoneFlag::default();
    let left = Arc::clone(&gone.0);
    let (asked, period) = (asked.clone(), (scope.from, scope.until));
    let read = tokio::task::spawn_blocking(move || {
        let late = || Instant::now() >= end || left.load(Ordering::Relaxed);
        read_captures(list, &asked, period, hands(), &late)
    });
    let mut found = read.await.ok()?;
    tokio::join!(
        name_captured_helpers(state, &mut found.sessions),
        name_captured_helpers(state, &mut found.runs),
    );
    found.more |= more;
    found.partial |= lost;
    found.degraded = lane.degraded;
    for lane in went_back.degraded.into_iter().chain(silent) {
        if found.degraded.iter().all(|d| d.kb != lane.kb) {
            found.degraded.push(lane);
        }
    }
    found.silent = lane.silent && heard.hits.is_empty();
    found.degraded.extend(heard.missing);
    Some(found)
}

/// Tells the reading thread that nobody waits for it any more.
#[derive(Default)]
struct GoneFlag(Arc<AtomicBool>);

impl Drop for GoneFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// One conversation the word lane named.
struct Group {
    /// Its id: of the main session, not of a helper or of a later part.
    key: String,
    /// The sessions that matched, best first, as `(whole session, the part of
    /// it that matched)`.
    members: Vec<(String, String)>,
    /// Of its best match. [`GUESS`]: the words are not in the index of it. It went
    /// back once, so they may be in what it left behind.
    rank: usize,
}

fn rank_of(how: SaidHow) -> usize {
    match how {
        SaidHow::Phrase => 0,
        SaidHow::Piece => 1,
        SaidHow::Capture => APART,
    }
}

/// The conversations of `ranked`, `(rank, session)` of every corpus: best match
/// first and newest first among equals, each once. Those with nothing but a
/// [`GUESS`] are last.
fn conversations(
    mut ranked: Vec<(usize, &str)>,
    rows: &BTreeMap<String, SessionOut>,
) -> Vec<Group> {
    ranked.sort_by_key(|&(rank, sid)| {
        let ended = rows.get(sid).map(|r| r.ended_at);
        (rank, Reverse(ended), sid)
    });
    let mut groups: Vec<Group> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for (rank, sid) in ranked {
        let Some(row) = rows.get(sid) else {
            continue;
        };
        let whole = row.logical_key().to_string();
        let key = row.conversation_key().to_string();
        let i = *at.entry(key.clone()).or_insert_with(|| {
            groups.push(Group {
                key,
                members: Vec::new(),
                rank,
            });
            groups.len() - 1
        });
        let members = &mut groups[i].members;
        if members.iter().all(|(there, _)| *there != whole) {
            members.push((whole, sid.to_string()));
        }
    }
    groups
}

/// Whether the row of the conversation says that it is a short one. The row of
/// the first part of a chain does not know that others follow: this decides
/// where to look and in which order, never what a conversation is.
fn is_short(group: &Group, rows: &BTreeMap<String, SessionOut>) -> bool {
    let whole = group.members.iter().all(|(whole, part)| whole == part);
    let own = rows.get(&group.key).filter(|_| whole);
    own.is_some_and(|r| is_short_run(u64::from(r.user_turns)))
}

/// Leave the first `most` conversations that are not short, each with all its
/// ways, and as many short ones: most of these are runs, and they must not take
/// the places of the others. `true`: some were cut off.
fn keep_best(
    groups: &mut Vec<Group>,
    most: usize,
    rows: &BTreeMap<String, SessionOut>,
    ways: &Shares,
) -> bool {
    let before = groups.len();
    let long = groups.iter().filter(|g| !is_short(g, rows));
    let long: HashSet<String> = long.map(|g| ways.conversation(&g.key)).collect();
    let mut kept: [HashSet<String>; 2] = Default::default();
    groups.retain(|g| {
        let one = ways.conversation(&g.key);
        let kept = &mut kept[usize::from(!long.contains(&one))];
        kept.contains(&one) || (kept.len() < most && kept.insert(one))
    });
    groups.len() < before
}

/// Who works for the conversation, when it is not the conversation itself.
#[derive(Clone)]
struct Helper {
    name: String,
    /// The session it has of its own.
    session: Option<String>,
    /// Its name in the capture of the conversation.
    agent: Option<String>,
}

/// One transcript of a conversation.
struct Source {
    /// Its parts, in order.
    paths: Vec<PathBuf>,
    /// The sessions of these parts, when there are several.
    parts: Vec<String>,
    ended: i64,
    helper: Option<Helper>,
}

/// A conversation that may hold the words, and where to read them.
struct Candidate {
    /// [`Group::key`].
    key: String,
    /// The main session first, then the helpers, newest first.
    sources: Vec<Source>,
    /// Not every one that matched is among them.
    cut: bool,
    /// See [`Group::rank`].
    guess: bool,
    /// The first capture of the conversation itself, when it is a short one: its
    /// start says whether it is a run, before anything is read whole.
    short: Option<PathBuf>,
    /// The conversation all its ways are of.
    family: String,
    /// The older sessions it is copied from, the one it has the most of first,
    /// and the time of the last message both have.
    copied: Vec<(String, String)>,
    head: FoundConversation,
}

/// Whether the page and the transcript of `at` go on into this part of its
/// chain. They end where a part is missing.
fn joins(at: &SessionPlace, part: &str) -> bool {
    let joined = at.chain.as_ref().map_or(0, |c| c.paths.len());
    let mut parts = at.parts.iter().take(joined);
    parts.any(|p| p.session_id == part)
}

/// Where the conversation of `group` is, and what its row says. `None` when it
/// went away meanwhile.
async fn candidate(
    state: &Arc<KbHandles>,
    group: Group,
    rows: &BTreeMap<String, SessionOut>,
    rule: &ProjectRule,
) -> Option<Candidate> {
    let short = is_short(&group, rows);
    let mut sources: Vec<Source> = Vec::new();
    let mut kb = None;
    let mut cut = group.members.len() > LOOKED_AT;
    // The sessions whose pages hold what is read: of the conversation itself,
    // and of the best match.
    let (mut main, mut best) = (None, None);
    for (whole, part) in group.members.iter().take(LOOKED_AT) {
        let first = place(state, whole).await;
        let first = first.filter(|at| whole == part || joins(at, part));
        let (opens, at) = match first {
            Some(at) => (whole, at),
            // The first part of the chain was never captured, or one between it
            // and this one. Then this part is a conversation by itself.
            None => match place(state, part).await {
                Some(at) => (part, at),
                None => {
                    cut = true;
                    continue;
                }
            },
        };
        let (at_kb, _, path, captured) = &at.capture;
        let row = rows.get(part);
        let worked_for_another = row.is_some_and(|r| r.root_session_id.is_some());
        let helper = worked_for_another.then(|| Helper {
            name: helper_name(row, whole),
            session: Some(opens.clone()),
            agent: None,
        });
        if helper.is_none() {
            main = Some(opens.clone());
        }
        best.get_or_insert_with(|| opens.clone());
        if helper.is_none() || kb.is_none() {
            kb = Some(at_kb.clone());
        }
        let (paths, ended) = match &at.chain {
            Some(chain) if joins(&at, opens) => (chain.paths.clone(), chain.mtime_unix),
            _ => (vec![path.clone()], *captured),
        };
        cut |= paths.len() < at.parts.len();
        let parts = if paths.len() > 1 {
            let read = at.parts.iter().take(paths.len());
            read.map(|p| p.session_id.clone()).collect()
        } else {
            Vec::new()
        };
        sources.push(Source {
            paths,
            parts,
            ended,
            helper,
        });
    }
    sources.sort_by_key(|s| (s.helper.is_some(), Reverse(s.ended)));
    let ended = sources.iter().map(|s| s.ended).max()?;
    let short = match sources.first() {
        Some(own) if short && own.helper.is_none() => own.paths.first().cloned(),
        // Only a helper of it matched.
        Some(_) if short => place(state, &group.key)
            .await
            .map(|at| at.capture.2.clone()),
        _ => None,
    };
    // Without a capture of the main session the best match stands for it.
    let own = rows.get(&group.key);
    let (_, part) = group.members.first()?;
    let session_id = main.or_else(|| own.map(|_| group.key.clone())).or(best)?;
    let row = rows.get(&session_id).or(own).or_else(|| rows.get(part))?;
    let head = FoundConversation {
        title: title_of(row, &session_id),
        project: project_of(row, rule),
        harness: row.harness.clone(),
        ended_unix: ended.max(row.ended_at),
        at_unix: ended.max(row.ended_at),
        helper_of: row.root_session_id.clone(),
        run: None,
        started_by: row.parent_session_id.clone(),
        kb: own.map(|r| r.kb.clone()).or(kb)?,
        session_id,
        how: None,
        lines: Vec::new(),
        ways: None,
        origin: None,
    };
    Some(Candidate {
        sources,
        cut,
        guess: group.rank == GUESS,
        short,
        // `find` knows.
        family: group.key.clone(),
        copied: Vec::new(),
        key: group.key,
        head,
    })
}

pub(super) fn title_of(row: &SessionOut, session_id: &str) -> String {
    let named = display_name_of(
        row.title.as_deref(),
        row.first_user_prompt.as_deref(),
        session_id,
    );
    scrub_line_opt(&named, MAX_TITLE_CHARS)
        .unwrap_or_else(|| display_name_of(None, None, session_id))
}

pub(super) fn project_of(row: &SessionOut, rule: &ProjectRule) -> Option<String> {
    let project = rule.project_of(row.project_facts());
    project.map(|p| p.label).filter(|p| !p.is_empty())
}

fn helper_name(row: Option<&SessionOut>, session_id: &str) -> String {
    row.and_then(|r| scrub_line_opt(&r.display_name, MAX_HELPER_CHARS))
        .unwrap_or_else(|| display_name_of(None, None, session_id))
}

/// Of the conversations in `rows`, the short ones that began as a run, as far as
/// the start of their captures says.
pub(super) async fn runs_among(
    state: &Arc<KbHandles>,
    rows: &BTreeMap<String, SessionOut>,
) -> HashSet<String> {
    let mut futs: Vec<CorpusFut<'_, Option<(String, PathBuf)>>> = Vec::new();
    for row in rows.values() {
        let whole = row.segment_of.is_none() && row.root_session_id.is_none();
        if !whole || !is_short_run(u64::from(row.user_turns)) {
            continue;
        }
        futs.push(Box::pin(async move {
            let at = place(state, &row.session_id).await?;
            Some((row.session_id.clone(), at.capture.2.clone()))
        }));
    }
    let short = buffered_join(futs, state.fanout_cap).await;
    let look = move || {
        let runs = short.into_iter().flatten();
        let runs = runs.filter(|(_, path)| capture_start_one_shot(path) == Some(true));
        runs.map(|(id, _)| id).collect()
    };
    tokio::task::spawn_blocking(look).await.unwrap_or_default()
}

/// The capture of a conversation can hold the text of a helper that has a
/// session of its own. Its line leads there when that session is captured, and
/// else into the capture it was read in.
async fn name_captured_helpers(state: &KbHandles, sessions: &mut [FoundConversation]) {
    let both = |l: &FoundLine| l.helper_agent.is_some() && l.helper_session.is_some();
    let mut ids: Vec<String> = sessions
        .iter()
        .flat_map(|s| std::iter::once(s).chain(s.ways.iter().flatten()))
        .flat_map(|s| &s.lines)
        .filter(|l| both(l))
        .filter_map(|l| l.helper_session.clone())
        .collect();
    if ids.is_empty() {
        return;
    }
    ids.sort_unstable();
    ids.dedup();
    let by = Some(Instant::now() + NAMES_TIME);
    let (rows, _) = session_rows_until(state, &ids, by, "words").await;
    let lines = sessions.iter_mut().flat_map(|s| {
        let of_ways = s.ways.iter_mut().flatten().flat_map(|w| &mut w.lines);
        s.lines.iter_mut().chain(of_ways)
    });
    for line in lines {
        if !both(line) {
            continue;
        }
        let id = line.helper_session.take().unwrap_or_default();
        if let Some(row) = rows.get(&id) {
            line.helper = Some(helper_name(Some(row), &id));
            line.helper_agent = None;
            line.part = None;
            line.helper_session = Some(id);
        }
    }
}

/// Unix seconds: the first included, the second not.
type Period = (Option<i64>, Option<i64>);

/// Whether the time is up, asked from every thread that reads.
type Late<'a> = &'a (dyn Fn() -> bool + Sync);

/// [`READ_TOGETHER`], and never more than half of a small machine.
fn hands() -> usize {
    let all = std::thread::available_parallelism().map_or(1, usize::from);
    READ_TOGETHER.min(all.div_ceil(2))
}

/// What one of them says about its conversation.
struct WasRead {
    /// It was read to its end.
    whole: bool,
    /// [`Reader::one_shot`].
    one_shot: Option<bool>,
    /// [`Reader::brief`].
    brief: bool,
    /// [`Reader::lines`].
    lines: Vec<Shown>,
}

/// Blocking: read the conversations of `list` with `hands` threads. They are begun
/// in the order of the list, so the best are read when the time is up. The answers
/// are in that order too, whichever was done first.
fn read_each(
    list: &[(bool, Candidate)],
    asked: &Asked,
    period: Period,
    hands: usize,
    late: Late<'_>,
) -> Vec<WasRead> {
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<(usize, WasRead)>> = Mutex::new(Vec::with_capacity(list.len()));
    let work = || loop {
        let at = next.fetch_add(1, Ordering::Relaxed);
        let Some((_, one)) = list.get(at) else {
            break;
        };
        let mut reader = Reader::new(asked, period, late, &one.copied);
        let whole = reader.read(&one.sources);
        let read = WasRead {
            whole,
            one_shot: reader.one_shot,
            brief: reader.brief,
            lines: reader.lines(),
        };
        let mut done = done.lock().unwrap_or_else(PoisonError::into_inner);
        done.push((at, read));
    };
    std::thread::scope(|threads| {
        for _ in 1..hands.min(list.len()) {
            threads.spawn(work);
        }
        work();
    });
    let mut done = done.into_inner().unwrap_or_else(PoisonError::into_inner);
    done.sort_unstable_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, read)| read).collect()
}

/// Blocking: look for `asked` in the captures of `list`, until `late` says that
/// the time is up. One that was read and does not hold it is left out, and so is
/// a guess that was not read: nothing but the answer's `more` tells of it. What
/// begins as a run is read last, so that the time goes to the others. `hands`: how
/// many are read at the same time, which changes nothing but how long it takes.
fn read_captures(
    list: Vec<Candidate>,
    asked: &Asked,
    period: Period,
    hands: usize,
    late: Late<'_>,
) -> Found {
    let begins_as_run = |c: &Candidate| {
        let start = c.short.as_deref().filter(|_| !late());
        start.and_then(capture_start_one_shot) == Some(true)
    };
    let mut list: Vec<(bool, Candidate)> =
        list.into_iter().map(|c| (begins_as_run(&c), c)).collect();
    list.sort_by_key(|(run, _)| *run);
    let mut found = Found::default();
    let mut ways: Vec<Way> = Vec::new();
    // Read to their end, and they hold the words; and those of them that are no
    // runs.
    let mut read: HashSet<String> = HashSet::new();
    let mut own_read: HashSet<String> = HashSet::new();
    let answers = read_each(&list, asked, period, hands, late);
    for ((began_as_run, candidate), answer) in list.into_iter().zip(answers) {
        let Candidate {
            key,
            sources,
            cut,
            guess,
            short: _,
            family,
            copied,
            mut head,
        } = candidate;
        found.more |= cut;
        let WasRead {
            whole,
            one_shot,
            brief,
            lines,
        } = answer;
        let run = one_shot.unwrap_or(began_as_run);
        head.run = if run {
            Some(FoundRun::Recorded)
        } else {
            brief.then_some(FoundRun::Guess)
        };
        head.started_by = head.started_by.filter(|_| run);
        let mut lines = lines.into_iter();
        let all = lines.next().flatten();
        if guess && !whole && all.is_none() {
            found.more = true;
            continue;
        }
        found.partial |= !whole;
        if whole && all.is_none() {
            continue;
        }
        // Of one known only by a helper the conversation itself was not read.
        if whole && sources.iter().any(|s| s.helper.is_none()) {
            for id in [head.session_id.clone(), key] {
                if !run {
                    own_read.insert(id.clone());
                }
                read.insert(id);
            }
        }
        found.named.insert(family.clone());
        set_lines(&mut head, all);
        let older = copied.into_iter().map(|(id, _)| id).zip(lines).collect();
        ways.push(Way {
            family,
            older,
            head,
        });
    }
    // A run stands under no conversation of the operator, and takes no line from
    // one: what both have is told by theirs.
    let (runs, own): (Vec<Way>, Vec<Way>) = ways
        .into_iter()
        .partition(|w| w.head.run == Some(FoundRun::Recorded));
    found.runs = one_for_each_family(runs, &read);
    let (sessions, unread): (Vec<_>, Vec<_>) = one_for_each_family(own, &own_read)
        .into_iter()
        .partition(|s| !s.lines.is_empty());
    found.sessions = sessions;
    found.unread = unread;
    found
}

/// How a conversation matches and the lines to show; `None` when it does not.
type Shown = Option<(FoundHow, Vec<FoundLine>)>;

/// One way of a conversation that is in the answer, before they are put together.
struct Way {
    family: String,
    /// The older sessions it is copied from, in the order of
    /// [`Candidate::copied`], and what is found after the part it copied.
    older: Vec<(String, Shown)>,
    head: FoundConversation,
}

fn set_lines(head: &mut FoundConversation, shown: Shown) {
    let (how, lines) = shown.unzip();
    head.how = how;
    head.lines = lines.unwrap_or_default();
    if let Some(best) = head.lines.first() {
        head.at_unix = best.at_unix;
    }
}

/// The best first, those without a line last. What may be a run is behind all
/// that is not.
fn order(s: &FoundConversation) -> impl Ord {
    let who = s.lines.first().map(|l| l.who);
    let id = s.session_id.clone();
    let maybe_run = s.run == Some(FoundRun::Guess);
    let match_of = (s.how.is_none(), s.how, who);
    (maybe_run, match_of, Reverse(s.at_unix), id)
}

/// One result for the ways of a conversation, at the place of the best of them.
/// `read`: those whose own lines are known; what they have in common with a copy
/// is theirs. One that was read and does not hold the words takes nothing from a
/// copy that does, so what was found is never told of nobody. A way that was read
/// and has no line of its own has nothing to add.
fn one_for_each_family(mut ways: Vec<Way>, read: &HashSet<String>) -> Vec<FoundConversation> {
    ways.sort_by_cached_key(|w| order(&w.head));
    let mut out: Vec<Vec<FoundConversation>> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    for way in ways {
        let Way {
            family,
            older,
            mut head,
        } = way;
        let at = *places.entry(family).or_insert_with(|| {
            out.push(Vec::new());
            out.len() - 1
        });
        let was_read = !head.lines.is_empty();
        if was_read {
            if let Some((_, own)) = older.into_iter().find(|(id, _)| read.contains(id)) {
                set_lines(&mut head, own);
            }
        }
        if !was_read || !head.lines.is_empty() {
            out[at].push(head);
        }
    }
    let one = |mut ways: Vec<FoundConversation>| {
        ways.sort_by_cached_key(order);
        let mut ways = ways.into_iter();
        let mut first = ways.next()?;
        let others: Vec<FoundConversation> = ways.collect();
        first.ways = (!others.is_empty()).then_some(others);
        if first.ways.is_none() {
            first.origin = None;
        }
        Some(first)
    };
    out.into_iter().filter_map(one).collect()
}

/// A line that has something of what was asked. The smallest is the best.
#[derive(Clone)]
struct Hit {
    how: FoundHow,
    line: FoundLine,
    /// Of the words, how many its message has.
    words: usize,
}

impl Hit {
    fn order(&self) -> (FoundHow, FoundWho, Reverse<i64>) {
        (self.how, self.line.who, Reverse(self.line.at_unix))
    }
}

/// Reads the transcripts of one conversation.
struct Reader<'a> {
    asked: &'a Asked,
    period: Period,
    late: Late<'a>,
    /// Of all of it, and of what comes after each part it copied.
    kept: Vec<Kept<'a>>,
    /// What the conversation itself says of how its runs were started
    /// ([`transcript_one_shot`]); `None` also when it was not read.
    one_shot: Option<bool>,
    /// It does not say, and the one request it has reads like a brief.
    brief: bool,
}

/// The best lines of a conversation, or of a part of it.
struct Kept<'a> {
    /// Only what was said after this time.
    after: Option<&'a str>,
    /// Best first, at most [`MAX_LINES`].
    hits: Vec<Hit>,
    /// For each word the best line of a message that has it, but not all.
    spread: Vec<Option<Hit>>,
}

impl<'a> Reader<'a> {
    /// `copied`: as [`Candidate::copied`].
    fn new(
        asked: &'a Asked,
        period: Period,
        late: Late<'a>,
        copied: &'a [(String, String)],
    ) -> Self {
        let untils = copied.iter().map(|(_, until)| Some(until.as_str()));
        let kept = std::iter::once(None).chain(untils).map(|after| Kept {
            after,
            hits: Vec::new(),
            spread: vec![None; asked.words().len()],
        });
        Self {
            asked,
            period,
            late,
            kept: kept.collect(),
            one_shot: None,
            brief: false,
        }
    }

    /// Of all of it first, then of what comes after each copied part.
    fn lines(self) -> Vec<Shown> {
        self.kept.into_iter().map(Kept::lines).collect()
    }

    /// `false` when it did not read everything there is: the time was up, or a
    /// file could not be read.
    fn read(&mut self, sources: &[Source]) -> bool {
        // Every word has to be somewhere. Looking at the files as they are
        // spares most conversations the scrub and the interpreter.
        let asked = self.asked;
        let words = asked.words();
        let mut whole = true;
        let mut there = vec![false; words.len()];
        let mut texts: Vec<Vec<String>> = Vec::new();
        for source in sources {
            if (self.late)() {
                return false;
            }
            let read: std::io::Result<Vec<String>> =
                source.paths.iter().map(std::fs::read_to_string).collect();
            let captures = read.unwrap_or_else(|_| {
                whole = false;
                Vec::new()
            });
            for html in &captures {
                look_for(html, words, &mut there);
            }
            texts.push(captures);
        }
        if !there.iter().all(|t| *t) {
            return whole;
        }
        let own_sessions: HashSet<&str> = sources
            .iter()
            .filter_map(|s| s.helper.as_ref()?.session.as_deref())
            .collect();
        for (source, captures) in sources.iter().zip(texts) {
            if captures.is_empty() {
                continue;
            }
            match self.read_source(source, &captures, &own_sessions) {
                Some(true) => {}
                Some(false) => return false,
                None => whole = false,
            }
        }
        whole
    }

    /// One transcript and the helpers that lie beside it in its captures.
    /// `None` when there is no transcript in them, `Some(false)` when the time
    /// was up.
    fn read_source(
        &mut self,
        source: &Source,
        captures: &[String],
        own_sessions: &HashSet<&str>,
    ) -> Option<bool> {
        if (self.late)() {
            return Some(false);
        }
        let (jsonl, _, starts) = join_with_starts(captures.iter().map(|c| Ok(c.as_str()))).ok()?;
        let parts = source.parts.iter().map(String::as_str);
        let parts: Vec<(usize, &str)> = starts.into_iter().zip(parts).skip(1).collect();
        if source.helper.is_none() {
            // The header of a later part is not in what was joined, and only
            // that says of omp that a person went on with a run.
            let later = captures.iter().skip(1);
            let mut later = later.map(|c| capture_begins_one_shot(c));
            self.one_shot = if later.any(|part| part == Some(false)) {
                Some(false)
            } else {
                transcript_one_shot(&jsonl)
            };
        }
        let mut names: Option<HashMap<String, String>> = None;
        if has_any(&jsonl, self.asked.words()) {
            let (jsonl, turns) = turns_of(&jsonl);
            names = Some(names_of_helpers(&turns));
            let helper = source.helper.as_ref();
            if helper.is_none() && self.one_shot.is_none() {
                self.brief = only_request(&turns).is_some_and(|r| looks_like_a_brief(&r));
            }
            if !self.read_turns(&jsonl, &turns, helper, &parts, source.ended) {
                return Some(false);
            }
        }
        // The last part of a chain has the newest text of a helper. One that a
        // helper started is in the capture of that helper, not in the
        // conversation's own, so its line names the session of the capture.
        let holder = source.helper.as_ref().and_then(|h| h.session.as_deref());
        let holder: Vec<(usize, &str)> = holder.map(|session| (0, session)).into_iter().collect();
        let mut seen = HashSet::new();
        for html in captures.iter().rev() {
            for (agent, text) in stored_subagents(html) {
                if !has_any(&text, self.asked.words()) || !seen.insert(agent.clone()) {
                    continue;
                }
                if self.full_of(FoundWho::Helper) {
                    return Some(true);
                }
                let session = own_session(&text);
                if session.as_deref().is_some_and(|s| own_sessions.contains(s)) {
                    continue;
                }
                if (self.late)() {
                    return Some(false);
                }
                let names = names.get_or_insert_with(|| names_of_helpers(&turns_of(&jsonl).1));
                let name = names.get(&agent);
                let helper = Helper {
                    name: name.unwrap_or(&agent).clone(),
                    session,
                    agent: Some(agent),
                };
                let (text, turns) = turns_of(&text);
                if !self.read_turns(&text, &turns, Some(&helper), &holder, source.ended) {
                    return Some(false);
                }
            }
        }
        Some(true)
    }

    /// Read the turns of one transcript, the newest first. `parts`: the later
    /// parts of its chain, as `(first line, session)`. `false` when the time was
    /// up before all that can matter was read.
    fn read_turns(
        &mut self,
        jsonl: &str,
        turns: &[Turn],
        helper: Option<&Helper>,
        parts: &[(usize, &str)],
        ended: i64,
    ) -> bool {
        let records: Vec<&str> = jsonl.lines().collect();
        let left = LeftBehind {
            jsonl,
            turns,
            ids: OnceCell::new(),
        };
        let later = Parts {
            jsonl,
            starts: parts,
            prompts: OnceCell::new(),
        };
        // A turn without a time of its own has that of the one before it.
        let mut at = turns.iter().find_map(time_of).unwrap_or(ended);
        let times: Vec<i64> = turns
            .iter()
            .map(|t| {
                at = time_of(t).unwrap_or(at);
                at
            })
            .collect();
        let best = match helper {
            Some(_) => FoundWho::Helper,
            None => FoundWho::You,
        };
        let asker = if helper.is_none() && self.one_shot == Some(true) {
            FoundWho::Brief
        } else {
            FoundWho::You
        };
        for (turn, at) in turns.iter().zip(times).rev() {
            if self.full_of(best) {
                return true;
            }
            if (self.late)() {
                return false;
            }
            let from = Place {
                turn,
                helper,
                parts: &later,
                left: &left,
                records: &records,
                end: OnceCell::new(),
            };
            for (who, texts) in said_in(turn, helper.is_some(), asker) {
                self.message(&from, who, at, &texts);
            }
            // The view shortens what a tool was told and writes its answer as
            // JSON; the turn's own records have both as they were.
            for n in &turn.raw_lines {
                if self.full_of(FoundWho::Tool) {
                    break;
                }
                let record = records.get(*n as usize);
                let Some(record) = record.filter(|r| has_any(r, self.asked.words())) else {
                    continue;
                };
                let Ok(record) = serde_json::from_str::<Value>(record) else {
                    continue;
                };
                let own = record["timestamp"].as_str().and_then(parse_iso_utc);
                let at = own.unwrap_or(at);
                for text in tool_texts(&record) {
                    self.message(&from, FoundWho::Tool, at, &[text]);
                }
            }
        }
        true
    }

    /// Whether nothing older of `who`, or of anybody after them, can be shown.
    fn full_of(&self, who: FoundWho) -> bool {
        self.kept.iter().all(|k| k.full_of(who))
    }

    /// Every list that a line of `from` belongs to.
    fn each_of(&mut self, from: &Place<'_>, mut put: impl FnMut(&mut Kept<'a>)) {
        for kept in &mut self.kept {
            if kept.after.is_none_or(|until| from.is_after(until)) {
                put(kept);
            }
        }
    }

    /// One message, which may be in several pieces.
    fn message(&mut self, from: &Place<'_>, who: FoundWho, at: i64, texts: &[&str]) {
        let (first, last) = self.period;
        if first.is_some_and(|t| at < t) || last.is_some_and(|t| at >= t) || self.full_of(who) {
            return;
        }
        let folded: Vec<Folded> = texts.iter().map(|t| Folded::new(t)).collect();
        for (text, folded) in texts.iter().zip(&folded) {
            if let Some(range) = self.asked.phrase_in(folded) {
                let line = from.line(who, at, cut_around(text, range));
                let words = self.asked.words().len();
                let hit = Hit {
                    how: FoundHow::Phrase,
                    line,
                    words,
                };
                self.each_of(from, |k| k.keep(hit.clone()));
                return;
            }
        }
        let mut has = vec![false; self.asked.words().len()];
        let mut fullest = (0, "");
        for (text, folded) in texts.iter().zip(&folded) {
            let places = self.asked.words_in(folded);
            let count = places.iter().flatten().count();
            for (has, place) in has.iter_mut().zip(&places) {
                *has |= place.is_some();
            }
            if count > fullest.0 {
                fullest = (count, *text);
            }
        }
        let words = has.iter().filter(|h| **h).count();
        if words == 0 {
            return;
        }
        let Some(text) = line_with_most(fullest.1, self.asked) else {
            return;
        };
        let line = from.line(who, at, text);
        if words == has.len() {
            let hit = Hit {
                how: FoundHow::Message,
                line,
                words,
            };
            self.each_of(from, |k| k.keep(hit.clone()));
            return;
        }
        let hit = Hit {
            how: FoundHow::Conversation,
            line,
            words,
        };
        let order = |h: &Hit| (Reverse(h.words), h.order());
        self.each_of(from, |list| {
            let words = list.spread.iter_mut().zip(&has);
            for (kept, _) in words.filter(|(_, has)| **has) {
                if kept.as_ref().is_none_or(|k| order(&hit) < order(k)) {
                    *kept = Some(hit.clone());
                }
            }
        });
    }
}

impl Kept<'_> {
    /// The lines to show, and how they match.
    fn lines(self) -> Shown {
        let mut hits = self.hits;
        if hits.is_empty() && !self.spread.is_empty() {
            for hit in self.spread {
                let hit = hit?;
                if hits.iter().all(|h| h.line.text != hit.line.text) {
                    hits.push(hit);
                }
            }
            hits.sort_by_key(Hit::order);
            hits.truncate(MAX_LINES);
        }
        let how = hits.first()?.how;
        Some((how, hits.into_iter().map(|h| h.line).collect()))
    }

    fn full_of(&self, who: FoundWho) -> bool {
        self.hits.len() == MAX_LINES
            && self
                .hits
                .last()
                .is_some_and(|h| h.how == FoundHow::Phrase && h.line.who <= who)
    }

    /// Keep `hit` when it is one of the best. The same text is one line: a
    /// question is what the agent said and also what a tool was told.
    fn keep(&mut self, hit: Hit) {
        let same = self.hits.iter().position(|h| h.line.text == hit.line.text);
        if let Some(i) = same {
            if hit.order() >= self.hits[i].order() {
                return;
            }
            self.hits.remove(i);
        }
        self.hits.push(hit);
        self.hits.sort_by_key(Hit::order);
        self.hits.truncate(MAX_LINES);
    }
}

/// Where a line stands.
struct Place<'a> {
    turn: &'a Turn,
    helper: Option<&'a Helper>,
    parts: &'a Parts<'a>,
    left: &'a LeftBehind<'a>,
    /// The lines of the transcript.
    records: &'a [&'a str],
    /// See [`Place::end_of_turn`].
    end: OnceCell<Option<String>>,
}

/// The sessions of the captures one transcript was put together from, where
/// they are not the conversation's or the helper's own: the later parts, or the
/// helper that started this one.
struct Parts<'a> {
    jsonl: &'a str,
    /// `(first line, session)`, in order.
    starts: &'a [(usize, &'a str)],
    /// The line of each prompt. A prompt names no line of its own; its id is
    /// that of its record.
    prompts: OnceCell<HashMap<String, usize>>,
}

impl Parts<'_> {
    /// A turn begins in one part and is on the page of that one.
    fn of(&self, turn: &Turn) -> Option<&str> {
        if self.starts.is_empty() {
            return None;
        }
        let line = match turn.raw_lines.first() {
            Some(n) => *n as usize,
            None => self.prompt(&turn.id),
        };
        let part = self.starts.iter().rfind(|(first, _)| *first <= line);
        part.map(|(_, session)| *session)
    }

    fn prompt(&self, id: &str) -> usize {
        #[derive(Deserialize)]
        struct Record {
            uuid: Option<String>,
        }
        let lines = self.prompts.get_or_init(|| {
            let lines = self.jsonl.lines().enumerate();
            let ids = lines.filter_map(|(n, line)| {
                let record: Record = serde_json::from_str(line).ok()?;
                Some((turn_id_from_uuid(&record.uuid?), n))
            });
            ids.collect()
        });
        lines.get(id).copied().unwrap_or(0)
    }
}

/// The turns of one transcript that the conversation went back from. Asked for
/// only when there is a line to show.
struct LeftBehind<'a> {
    jsonl: &'a str,
    turns: &'a [Turn],
    ids: OnceCell<HashSet<String>>,
}

impl LeftBehind<'_> {
    fn has(&self, turn: &Turn) -> bool {
        let ids = self.ids.get_or_init(|| {
            let ids = rewound_turn_ids(self.jsonl, self.turns);
            ids.into_iter().collect()
        });
        ids.contains(&turn.id)
    }
}

impl Place<'_> {
    /// Whether the turn is not in what was said until `until`. One without any
    /// time counts as after it.
    fn is_after(&self, until: &str) -> bool {
        let end = self.end.get_or_init(|| self.end_of_turn());
        end.as_deref().is_none_or(|at| at > until)
    }

    /// The time of the last message of the turn: a copy can part in the middle of
    /// one, and then the turn is its own. A prompt has no `raw_lines`, only its own
    /// time; and what a tool notes beside the messages, such as how long a turn
    /// took, comes after the last message two ways share and says nothing of either.
    fn end_of_turn(&self) -> Option<String> {
        let said_at = |line: &u32| {
            let record = self.records.get(*line as usize)?;
            let record: Value = serde_json::from_str(record).ok()?;
            record["message"]["role"].as_str()?;
            Some(record["timestamp"].as_str()?.trim().to_string())
        };
        let last = self.turn.raw_lines.iter().filter_map(said_at).max();
        last.or_else(|| self.turn.ts.clone())
    }

    fn line(&self, who: FoundWho, at_unix: i64, text: String) -> FoundLine {
        FoundLine {
            who,
            helper: self.helper.map(|h| h.name.clone()),
            helper_session: self.helper.and_then(|h| h.session.clone()),
            helper_agent: self.helper.and_then(|h| h.agent.clone()),
            part: self.parts.of(self.turn).map(str::to_string),
            turn: Some(self.turn.id.clone()),
            at_unix,
            text,
            left_behind: self.left.has(self.turn),
        }
    }
}

fn time_of(turn: &Turn) -> Option<i64> {
    turn.ts.as_deref().and_then(parse_iso_utc)
}

/// What the conversation was asked, when that is one message and nobody answered
/// a question in it: only then can it be a run.
fn only_request(turns: &[Turn]) -> Option<String> {
    let answered = |item: &Item| matches!(item, Item::Decision { answer, .. } if answer.is_some());
    if turns.iter().flat_map(|t| &t.items).any(answered) {
        return None;
    }
    let by_a_human = turns
        .iter()
        .filter(|t| t.role == Role::Human && !t.sidechain);
    let mut requests = by_a_human.filter_map(|t| {
        let texts = t.items.iter().filter_map(|item| match item {
            Item::Prose { text } if !put_in_by_kb(text) => Some(text.as_str()),
            _ => None,
        });
        let texts: Vec<&str> = texts.collect();
        (!texts.is_empty()).then(|| texts.join("\n"))
    });
    requests.next().filter(|_| requests.next().is_none())
}

/// What was said in a turn, by whom, and what its commands answered. Without
/// what its tools were told and answered. `asker`: whose words its prompts are,
/// [`FoundWho::You`] or [`FoundWho::Brief`].
fn said_in<'t>(
    turn: &'t Turn,
    by_a_helper: bool,
    asker: FoundWho,
) -> Vec<(FoundWho, Vec<&'t str>)> {
    use FoundWho::{Agent, Helper, Kb, Tool, You};
    // A helper works for the conversation, it is not a side of it. Who asks it
    // is the agent.
    let or_helper = |who| {
        if by_a_helper || turn.sidechain {
            Helper
        } else {
            who
        }
    };
    let said = or_helper(match turn.role {
        Role::Human => asker,
        Role::Assistant => Agent,
    });
    let mut texts: Vec<(FoundWho, Vec<&str>)> = Vec::new();
    let mut add = |who: FoundWho, text: &'t str| match texts.iter().position(|t| t.0 == who) {
        Some(i) => texts[i].1.push(text),
        None => texts.push((who, vec![text])),
    };
    for item in &turn.items {
        match item {
            Item::Prose { text } if said == asker && put_in_by_kb(text) => add(Kb, text),
            Item::Prose { text } => add(said, text),
            Item::Thinking {
                text: Some(text), ..
            } => add(said, text),
            Item::Command { args, stdout, .. } => {
                if let Some(args) = args {
                    add(said, args);
                }
                if let Some(stdout) = stdout {
                    add(Tool, stdout);
                }
            }
            Item::Decision { prompt, answer } => {
                add(or_helper(Agent), prompt);
                if let Some(answer) = answer {
                    add(or_helper(You), answer);
                }
            }
            _ => {}
        }
    }
    texts
}

/// All that was said in a capture, in pieces and folded, for the index of it
/// ([`crate::said`]): what the person and the agents wrote, to each other and to
/// helpers. Not what an agent thought, what tools were told and answered, or what kb
/// handed over. Empty when there is no transcript in it. After the secrets scrub, as
/// everything here.
///
/// A helper that has a session of its own is in its own capture.
pub(crate) fn spoken(html: &str) -> Vec<String> {
    let Some(jsonl) = recover_jsonl_from_capture(html) else {
        return Vec::new();
    };
    let mut all: Vec<String> = Vec::new();
    let mut add = |jsonl: &str| {
        for turn in turns_of(jsonl).1 {
            for item in &turn.items {
                match item {
                    Item::Prose { text } if !put_in_by_kb(text) => all.push(fold(text)),
                    Item::Command {
                        args: Some(args), ..
                    } => all.push(fold(args)),
                    Item::Decision { prompt, answer } => {
                        all.push(fold(prompt));
                        all.extend(answer.as_deref().map(fold));
                    }
                    _ => {}
                }
            }
        }
    };
    add(&jsonl);
    for (_, helper) in stored_subagents(html) {
        if own_session(&helper).is_none() {
            add(&helper);
        }
    }
    all
}

/// Whether kb put this prompt there: the brief of a conversation it goes on
/// from, what was dispatched to it, or its own word to go on.
fn put_in_by_kb(prompt: &str) -> bool {
    is_from_kb(prompt) || prompt.trim() == crate::terminal::go_on::TEXT
}

/// The turns of a transcript, oldest first, and the text they were read in.
///
/// Scrubbed first and then interpreted (invariant #4): a line is cut out of
/// text that has no secret left, so no cut can leave half of one.
fn turns_of(jsonl: &str) -> (String, Vec<Turn>) {
    let (jsonl, _) = scrub_transcript(jsonl, &ScrubOptions::secrets_only());
    let (mut events, mut carry) = view_append(ViewCarry::default(), &jsonl);
    events.extend(view_finish(&mut carry));
    let mut turns: Vec<Turn> = events
        .into_iter()
        .filter_map(|e| match e {
            ViewEvent::TurnClosed(turn) => Some(turn),
            ViewEvent::TaskUpdated(_) => None,
        })
        .collect();
    turns.sort_by_key(|t| t.ordinal);
    (jsonl, turns)
}

/// What the agent called each helper it started, by the helper's id.
fn names_of_helpers(turns: &[Turn]) -> HashMap<String, String> {
    let calls = turns.iter().flat_map(|t| &t.items);
    calls
        .filter_map(|item| match item {
            Item::ToolCall {
                headline,
                view:
                    Some(ToolView::Delegate {
                        agent_id: Some(id), ..
                    }),
                ..
            } => Some((id.clone(), scrub_line_opt(headline, MAX_HELPER_CHARS)?)),
            _ => None,
        })
        .collect()
}

/// The session a stored helper has of its own. Its first line says so when an
/// adapter wrote it (omp); Claude Code writes a helper under its parent's id.
fn own_session(jsonl: &str) -> Option<String> {
    let first: Value = serde_json::from_str(jsonl.lines().next()?).ok()?;
    if first["type"] != "adapter-meta" {
        return None;
    }
    first["sessionId"].as_str().map(str::to_string)
}

/// What the tools of one record were told and what they answered.
fn tool_texts(record: &Value) -> Vec<&str> {
    let mut texts = Vec::new();
    let blocks = record["message"]["content"].as_array();
    for block in blocks.into_iter().flatten() {
        if block["type"] == "tool_use" {
            strings_in(&block["input"], &mut texts);
        } else if block["type"] == "tool_result" {
            texts.extend(block["content"].as_str());
            let parts = block["content"].as_array().into_iter().flatten();
            texts.extend(parts.filter_map(|p| p["text"].as_str()));
        }
    }
    texts
}

fn strings_in<'v>(value: &'v Value, texts: &mut Vec<&'v str>) {
    match value {
        Value::String(text) => texts.push(text),
        Value::Array(items) => items.iter().for_each(|v| strings_in(v, texts)),
        Value::Object(fields) => fields.values().for_each(|v| strings_in(v, texts)),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// Marks in `there` the words that a capture or a transcript, as it is in its
/// file, may hold. A word that is not marked is not in it.
fn look_for(raw: &str, words: &[String], there: &mut [bool]) {
    scan(raw, words, there, false);
}

/// Whether a transcript as it is in its file may hold one of the words.
fn has_any(raw: &str, words: &[String]) -> bool {
    let mut there = vec![false; words.len()];
    scan(raw, words, &mut there, true);
    there.contains(&true)
}

fn scan(raw: &str, words: &[String], there: &mut [bool], one_is_enough: bool) {
    let mut lower = String::new();
    for line in raw.lines() {
        if there.iter().all(|t| *t) || (one_is_enough && there.contains(&true)) {
            return;
        }
        if hides_letters(line) {
            there.fill(true);
            return;
        }
        if line.is_ascii() {
            lower.clear();
            lower.push_str(line);
            lower.make_ascii_lowercase();
        } else {
            lower = fold(line);
        }
        for (word, there) in words.iter().zip(there.iter_mut()) {
            *there = *there || lower.contains(word.as_str());
        }
    }
}

/// Whether a line of JSON writes a letter that is not ASCII as its number.
fn hides_letters(line: &str) -> bool {
    line.match_indices("\\u").any(|(i, _)| {
        let digits = line.as_bytes().get(i + 2..i + 6);
        digits.is_some_and(|d| {
            d.iter().all(u8::is_ascii_hexdigit) && !(d.starts_with(b"00") && d[2] < b'8')
        })
    })
}

/// The line of `text` with the most of the words, cut around them.
pub(super) fn line_with_most(text: &str, asked: &Asked) -> Option<String> {
    let mut best: Option<(usize, &str, Range<usize>)> = None;
    for line in text.lines() {
        let places = asked.words_in(&Folded::new(line));
        let found: Vec<Range<usize>> = places.into_iter().flatten().collect();
        let Some(first) = found.iter().min_by_key(|r| r.start) else {
            continue;
        };
        if best.as_ref().is_some_and(|(n, ..)| *n >= found.len()) {
            continue;
        }
        // All of them when they stand close enough, else the first.
        let end = found.iter().map(|r| r.end).max().unwrap_or(first.end);
        let around = if line[first.start..end].chars().count() < MAX_LINE_CHARS {
            first.start..end
        } else {
            first.clone()
        };
        best = Some((found.len(), line, around));
    }
    best.map(|(_, line, around)| cut_around(line, around))
}

/// The line of `text` that `at` is on, at most [`MAX_LINE_CHARS`] characters of
/// it around `at`. Control and invisible characters are left out, a tab is one
/// blank, as in a line of a terminal. A match that goes over the end of a line
/// brings the next one with it.
fn cut_around(text: &str, at: Range<usize>) -> String {
    let start = text[..at.start].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at.end..].find('\n').map_or(text.len(), |i| at.end + i);
    let shown = |s: &str| -> Vec<char> {
        s.chars()
            .map(|c| if matches!(c, '\t' | '\n') { ' ' } else { c })
            .filter(|c| !c.is_control() && !is_format_char(*c))
            .collect()
    };
    let chars = shown(&text[start..end]);
    if chars.len() <= MAX_LINE_CHARS {
        return chars.into_iter().collect();
    }
    let before = shown(&text[start..at.start]).len();
    let lead = MAX_LINE_CHARS.saturating_sub(shown(&text[at]).len()) / 2;
    let from = before
        .saturating_sub(lead)
        .min(chars.len() - MAX_LINE_CHARS);
    let mut cut = chars[from..from + MAX_LINE_CHARS].to_vec();
    if from > 0 {
        cut[0] = '…';
    }
    if from + MAX_LINE_CHARS < chars.len() {
        cut[MAX_LINE_CHARS - 1] = '…';
    }
    cut.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::sessions::{
        parse_subagent_jsonl, render_sidecar_text_block, replace_sidecar_text_block,
        replace_subagents_block,
    };
    use serde_json::json;
    use std::path::Path;
    use FoundHow::{Conversation, Message, Phrase};
    use FoundWho::{Agent, Brief, Helper as ByHelper, Kb, Tool, You};

    const KEY: &str = concat!("AKIA", "ABCDEFGHIJKLMNOP");
    /// 10:00 of the day every fixture is of.
    const TEN: i64 = 1_780_308_000;

    fn uuid(n: u32) -> String {
        format!("{n:08x}-0000-4000-8000-000000000000")
    }

    fn turn_id(n: u32) -> String {
        kb_core::sessions::view::turn_id_from_uuid(&uuid(n))
    }

    /// Typed `n` minutes after ten.
    fn user(n: u32, text: &str) -> Value {
        json!({
            "type": "user", "sessionId": "s1", "promptSource": "typed", "uuid": uuid(n),
            "timestamp": format!("2026-06-01T10:{n:02}:00Z"),
            "message": {"role": "user", "content": text},
        })
    }

    fn assistant(n: u32, content: Value) -> Value {
        json!({
            "type": "assistant", "sessionId": "s1", "uuid": uuid(n),
            "timestamp": format!("2026-06-01T10:{n:02}:30Z"),
            "message": {"id": format!("m{n}"), "role": "assistant", "content": content},
        })
    }

    fn says(n: u32, text: &str) -> Value {
        assistant(n, json!([{"type": "text", "text": text}]))
    }

    fn tells(n: u32, name: &str, input: Value) -> Value {
        assistant(
            n,
            json!([{"type": "tool_use", "id": format!("t{n}"), "name": name, "input": input}]),
        )
    }

    /// What the tool of [`tells`] `n` answered.
    fn answers(n: u32, text: &str) -> Value {
        json!({
            "type": "user", "sessionId": "s1", "uuid": uuid(100 + n),
            "timestamp": format!("2026-06-01T10:{n:02}:45Z"),
            "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": format!("t{n}"), "content": [
                    {"type": "text", "text": text}]}]},
        })
    }

    fn jsonl(records: &[Value]) -> String {
        records.iter().map(|r| format!("{r}\n")).collect()
    }

    fn html(records: &[Value]) -> String {
        let text = jsonl(records)
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        format!("<html><body><pre>{text}</pre>\n</body></html>")
    }

    /// `html` with the transcripts of its helpers beside it, `(id, records)`.
    fn with_helpers(html: &str, helpers: &[(&str, &[Value])]) -> String {
        let texts: Vec<(String, String)> = helpers
            .iter()
            .map(|(id, records)| (id.to_string(), jsonl(records)))
            .collect();
        let rows: Vec<_> = texts
            .iter()
            .map(|(id, text)| parse_subagent_jsonl(text, id))
            .collect();
        let html = replace_subagents_block(html, &rows);
        replace_sidecar_text_block(&html, render_sidecar_text_block(&texts))
    }

    fn file(dir: &Path, name: &str, html: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, html).unwrap();
        path
    }

    fn main_of(paths: Vec<PathBuf>) -> Source {
        Source {
            paths,
            parts: Vec::new(),
            ended: TEN,
            helper: None,
        }
    }

    fn helper_of(session: &str, path: PathBuf) -> Source {
        Source {
            helper: Some(Helper {
                name: format!("name of {session}"),
                session: Some(session.to_string()),
                agent: None,
            }),
            ..main_of(vec![path])
        }
    }

    fn candidate_of(id: &str, ended_unix: i64, sources: Vec<Source>) -> Candidate {
        Candidate {
            key: id.to_string(),
            sources,
            cut: false,
            guess: false,
            short: None,
            family: id.to_string(),
            copied: Vec::new(),
            head: FoundConversation {
                session_id: id.to_string(),
                kb: "mem".to_string(),
                title: id.to_string(),
                project: None,
                harness: "claude".to_string(),
                helper_of: None,
                run: None,
                started_by: None,
                at_unix: ended_unix,
                ended_unix,
                how: None,
                lines: Vec::new(),
                ways: None,
                origin: None,
            },
        }
    }

    fn in_time() -> bool {
        false
    }

    fn asked(text: &str) -> Asked {
        Asked::new(text).unwrap()
    }

    fn read(list: Vec<Candidate>, text: &str) -> Found {
        read_captures(list, &asked(text), (None, None), 1, &in_time)
    }

    /// The lines of the one conversation made of `sources`, and how it matches.
    fn lines_of(sources: Vec<Source>, text: &str) -> (Option<FoundHow>, Vec<FoundLine>) {
        let mut found = read(vec![candidate_of("s1", TEN, sources)], text);
        assert!(!found.partial && found.unread.is_empty());
        match found.sessions.pop() {
            Some(s) => (s.how, s.lines),
            None => (None, Vec::new()),
        }
    }

    /// [`lines_of`] one capture, as `(who, turn, text)`.
    fn lines(html: &str, text: &str) -> (Option<FoundHow>, Vec<(FoundWho, String, String)>) {
        let tmp = tempfile::tempdir().unwrap();
        let path = file(tmp.path(), "s.html", html);
        let (how, lines) = lines_of(vec![main_of(vec![path])], text);
        let short = |l: FoundLine| (l.who, l.turn.unwrap(), l.text);
        (how, lines.into_iter().map(short).collect())
    }

    fn found_ids(found: &Found) -> Vec<&str> {
        found
            .sessions
            .iter()
            .map(|s| s.session_id.as_str())
            .collect()
    }

    #[test]
    fn a_line_is_found_with_its_turn_and_tools_come_after_what_was_said() {
        let filler = "x\n".repeat(3000);
        let long = format!("{filler}the Needle & <co>\n{filler}");
        let page = html(&[
            user(1, "start"),
            tells(
                2,
                "Write",
                json!({"file_path": "/w/a.txt", "content": long}),
            ),
            answers(2, "done\nwrote \"a NEEDLE\" & <co>\n"),
            user(4, "where is\n  the needle & <co>?\nlast line"),
            says(5, "It is here: needle & <co>."),
        ]);
        let (how, got) = lines(&page, "NEEDLE & <CO>");
        assert_eq!(how, Some(Phrase));
        assert_eq!(
            got,
            [
                (You, turn_id(4), "  the needle & <co>?".to_string()),
                (Agent, turn_id(5), "It is here: needle & <co>.".to_string()),
                // What a tool was told, although the view does not hold it whole.
                (Tool, turn_id(2), "the Needle & <co>".to_string()),
            ]
        );
        // What it answered, as it was and not as JSON.
        let line = "wrote \"a NEEDLE\" & <co>".to_string();
        let (_, answered) = lines(&page, "\"a needle\" &");
        assert_eq!(answered[0], (Tool, turn_id(2), line));
        assert_eq!(lines(&page, "needle & <com>"), (None, Vec::new()));
        assert_eq!(lines(&page, "needle nowhere"), (None, Vec::new()));
    }

    #[test]
    fn one_common_word_gives_your_own_words_first_and_the_newest_of_them() {
        let mut records: Vec<Value> = (1..=5).map(|n| user(n, &format!("needle {n}"))).collect();
        records.push(says(9, "a needle"));
        let (how, got) = lines(&html(&records), "needle");
        let texts: Vec<&str> = got.iter().map(|(_, _, t)| t.as_str()).collect();
        assert_eq!(
            (how, texts),
            (Some(Phrase), vec!["needle 5", "needle 4", "needle 3"])
        );

        let tmp = tempfile::tempdir().unwrap();
        let one = |id: &str, record: Value| {
            let path = file(tmp.path(), id, &html(&[record]));
            candidate_of(id, TEN, vec![main_of(vec![path])])
        };
        let list = vec![
            one("agent-new", says(9, "the needle")),
            one("tool", tells(8, "Bash", json!({"command": "find needle"}))),
            one("you-old", user(1, "a needle?")),
            one("none", user(7, "a pin")),
            one("you-new", user(5, "Needles!")),
        ];
        let found = read(list, "needle");
        assert_eq!(
            found_ids(&found),
            ["you-new", "you-old", "agent-new", "tool"]
        );
        assert_eq!(found.sessions[0].at_unix, TEN + 5 * 60);
        assert!(!found.more && !found.partial);
    }

    #[test]
    fn the_phrase_is_before_one_message_and_one_message_before_one_conversation() {
        let tmp = tempfile::tempdir().unwrap();
        let one = |id: &str, records: &[Value]| {
            let path = file(tmp.path(), id, &html(records));
            candidate_of(id, TEN, vec![main_of(vec![path])])
        };
        let list = vec![
            one(
                "apart",
                &[user(9, "a mirror"), says(10, "two disks, one tera")],
            ),
            one("some", &[user(9, "a mirror of disks")]),
            one("message", &[user(8, "mirror the tera\nof old disks")]),
            one("phrase", &[answers(1, "x"), says(1, "Mirror disks,  tera")]),
        ];
        let found = read(list, "mirror disks, tera");
        assert_eq!(found_ids(&found), ["phrase", "message", "apart"]);
        let hows: Vec<Option<FoundHow>> = found.sessions.iter().map(|s| s.how).collect();
        assert_eq!(hows, [Some(Phrase), Some(Message), Some(Conversation)]);
        // The line with most of the words is shown; the words of a conversation
        // are shown by the messages that have them.
        assert_eq!(found.sessions[1].lines[0].text, "mirror the tera");
        let apart: Vec<&str> = found.sessions[2]
            .lines
            .iter()
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(apart, ["a mirror", "two disks, one tera"]);
    }

    #[test]
    fn accents_make_no_difference_also_when_the_file_writes_them_as_numbers() {
        let page = html(&[user(1, "perché la città dorme")]);
        for text in ["perche la citta", "PERCHÉ", "dorme citta"] {
            assert_eq!(lines(&page, text).1.len(), 1, "{text}");
        }
        let numbers = page.replace('é', "\\u00e9").replace('à', "\\u00e0");
        assert!(numbers.is_ascii());
        assert_eq!(lines(&numbers, "perche la citta").1.len(), 1);
        assert_eq!(
            lines(&html(&[user(1, "say \"hi\"\tnow")]), "\"hi\" now")
                .1
                .len(),
            1
        );
        for (line, hidden) in [
            (r#"{"a": "caff\u00e8"}"#, true),
            (r#"{"a": "\u65e5"}"#, true),
            (r#"{"a": "\u001b[1m \u003cb"}"#, false),
            (r#"{"a": "C:\\users"}"#, false),
        ] {
            assert_eq!(hides_letters(line), hidden, "{line}");
        }
    }

    #[test]
    fn a_secret_leaves_in_no_line_and_is_not_found() {
        let page = html(&[user(1, &format!("use {KEY} for the bucket"))]);
        let (_, got) = lines(&page, "for the bucket");
        assert_eq!(got.len(), 1);
        assert!(!got[0].2.contains(KEY), "{}", got[0].2);
        assert!(got[0].2.starts_with("use ") && got[0].2.ends_with("for the bucket"));
        assert!(lines(&page, KEY).1.is_empty());
        assert!(lines(&page, &KEY[..12]).1.is_empty());
    }

    #[test]
    fn what_kb_put_there_is_not_yours() {
        let mut reminder = user(1, "<system-reminder>\nneedle\n</system-reminder>");
        // Nobody typed it.
        reminder.as_object_mut().unwrap().remove("promptSource");
        let page = html(&[reminder, says(2, "done")]);
        assert!(lines(&page, "needle").1.is_empty());

        let page = html(&[
            user(1, "[kb-handoff from omp session s-0]\n\nGoal: the needle"),
            user(2, "[kb-dispatch d-1 from operator]\nfind a needle"),
            user(3, crate::terminal::go_on::TEXT),
            says(4, "needle: found"),
        ]);
        let (_, got) = lines(&page, "needle");
        let who: Vec<FoundWho> = got.iter().map(|l| l.0).collect();
        assert_eq!(who, [Agent, Kb, Kb]);
        assert_eq!(lines(&page, "continue where").1[0].0, Kb);
    }

    /// Claude Code: the helper's text is only beside its parent's.
    #[test]
    fn a_helper_beside_its_conversation_is_named_and_is_never_you() {
        let mut started = answers(2, "it says: the needle is lost");
        started["toolUseResult"] = json!({"agentId": "a1", "status": "completed"});
        let kid = |n: u32, mut record: Value| {
            record["isSidechain"] = json!(true);
            record["agentId"] = json!("a1");
            record["uuid"] = json!(uuid(200 + n));
            record
        };
        let page = with_helpers(
            &html(&[
                user(1, "ask somebody"),
                tells(
                    2,
                    "Task",
                    json!({"description": "Look in the hay", "prompt": "find it"}),
                ),
                started,
            ]),
            &[(
                "a1",
                &[
                    kid(1, user(3, "search the haystack for a needle")),
                    kid(2, says(4, "the needle is lost")),
                ],
            )],
        );
        let tmp = tempfile::tempdir().unwrap();
        let path = file(tmp.path(), "s.html", &page);
        let (_, got) = lines_of(vec![main_of(vec![path.clone()])], "needle");
        let who: Vec<FoundWho> = got.iter().map(|l| l.who).collect();
        assert_eq!(who, [ByHelper, ByHelper, Tool]);
        assert_eq!(got[0].text, "the needle is lost");
        assert_eq!(got[0].turn, Some(turn_id(202)));
        for line in &got[..2] {
            assert_eq!(line.helper.as_deref(), Some("Look in the hay"));
            assert_eq!(line.helper_agent.as_deref(), Some("a1"));
            assert_eq!(line.helper_session, None);
        }
        assert_eq!(got[2].helper, None);
        // The name is known also when the conversation itself has no such word.
        let (_, got) = lines_of(vec![main_of(vec![path])], "haystack");
        assert_eq!(got[0].helper.as_deref(), Some("Look in the hay"));
    }

    #[test]
    fn what_was_said_is_what_people_and_agents_wrote_and_nothing_else() {
        let kid = [user(3, "the helper was asked"), says(4, "the helper said")];
        let own = [
            json!({"type": "adapter-meta", "sessionId": "kid", "harness": "omp"}),
            user(5, "in its own capture"),
        ];
        let page = html(&[
            user(1, &format!("Perché {KEY}?")),
            assistant(
                2,
                json!([{"type": "thinking", "thinking": "a thought"},
                       {"type": "text", "text": "An answer"}]),
            ),
            tells(6, "Bash", json!({"command": "told a tool"})),
            answers(6, "the tool answered"),
            user(7, "[kb-dispatch d-1 from operator]\nhanded over"),
            user(8, crate::terminal::go_on::TEXT),
        ]);
        let page = with_helpers(&page, &[("a1", &kid), ("Digger", &own)]);
        let all = spoken(&page);
        assert_eq!(all.len(), 4, "{all:?}");
        assert!(all[0].starts_with("perche ") && !all[0].contains(&fold(KEY)));
        assert_eq!(
            all[1..],
            ["an answer", "the helper was asked", "the helper said"]
        );
        assert!(spoken("<html><body>no transcript</body></html>").is_empty());
    }

    /// omp: a helper has a session of its own, and its parent's capture holds the
    /// same text again.
    #[test]
    fn a_helper_with_a_session_is_found_once_under_its_conversation() {
        let kid = [
            json!({"type": "adapter-meta", "sessionId": "kid", "harness": "omp"}),
            user(3, "search the haystack for a needle"),
        ];
        let page = with_helpers(&html(&[user(1, "ask somebody")]), &[("Explorer", &kid)]);
        let tmp = tempfile::tempdir().unwrap();
        let root = file(tmp.path(), "root.html", &page);
        let own = file(tmp.path(), "kid.html", &html(&kid));

        let sources = vec![main_of(vec![root.clone()]), helper_of("kid", own)];
        let (_, got) = lines_of(sources, "needle");
        assert_eq!(got.len(), 1, "one line, not two");
        assert_eq!(got[0].who, ByHelper);
        assert_eq!(got[0].helper.as_deref(), Some("name of kid"));
        assert_eq!(got[0].helper_session.as_deref(), Some("kid"));
        assert_eq!(got[0].helper_agent, None);

        // The word lane named only the parent: the text beside it is read, and
        // says which session it is of.
        let (_, got) = lines_of(vec![main_of(vec![root])], "needle");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].who, ByHelper);
        assert_eq!(got[0].helper_session.as_deref(), Some("kid"));
        assert_eq!(got[0].helper_agent.as_deref(), Some("Explorer"));
        assert_eq!(got[0].turn, Some(turn_id(3)));
        assert_eq!(got[0].part, None);
    }

    /// The conversation's own capture has no text of it, so its page cannot show
    /// the line: it leads to the page of the helper whose capture has.
    #[test]
    fn a_helper_of_a_helper_is_in_the_capture_of_the_one_that_started_it() {
        let kid = [
            json!({"type": "adapter-meta", "sessionId": "kid", "harness": "omp"}),
            user(3, "ask one more"),
        ];
        let below = [
            json!({"type": "adapter-meta", "sessionId": "below", "harness": "omp"}),
            user(4, "search the haystack for a needle"),
        ];
        let page = with_helpers(&html(&kid), &[("Digger", &below)]);
        let tmp = tempfile::tempdir().unwrap();
        let root = file(tmp.path(), "root.html", &html(&[user(1, "ask somebody")]));
        let own = file(tmp.path(), "kid.html", &page);
        let sources = vec![main_of(vec![root]), helper_of("kid", own)];
        let (_, got) = lines_of(sources, "needle");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].helper_agent.as_deref(), Some("Digger"));
        assert_eq!(got[0].part.as_deref(), Some("kid"));
        assert_eq!(got[0].turn, Some(turn_id(4)));
    }

    #[test]
    fn the_period_is_about_the_message_and_not_its_conversation() {
        let tmp = tempfile::tempdir().unwrap();
        let page = html(&[
            user(1, "needle one"),
            user(30, "needle two"),
            user(50, "a pin"),
        ]);
        let path = file(tmp.path(), "s.html", &page);
        let texts = |from: Option<i64>, until: Option<i64>| -> Vec<String> {
            let list = vec![candidate_of("s1", TEN, vec![main_of(vec![path.clone()])])];
            let found = read_captures(list, &asked("needle"), (from, until), 1, &in_time);
            let lines = found.sessions.into_iter().flat_map(|s| s.lines);
            lines.map(|l| l.text).collect()
        };
        let at = |minutes: i64| Some(TEN + minutes * 60);
        assert_eq!(texts(None, None), ["needle two", "needle one"]);
        assert_eq!(texts(at(30), None), ["needle two"]);
        assert_eq!(texts(None, at(30)), ["needle one"]);
        assert!(texts(at(31), None).is_empty());
    }

    #[test]
    fn the_parts_of_a_chain_are_one_conversation() {
        let tmp = tempfile::tempdir().unwrap();
        let header = json!({
            "sessionId": "s1-p02", "type": "adapter-meta", "harness": "claude",
            "segmentOf": "s1", "segmentIdx": 2, "rawSessionId": "s1",
        });
        let one = file(tmp.path(), "1.html", &html(&[user(1, "needle one")]));
        let two = file(
            tmp.path(),
            "2.html",
            &html(&[header, user(2, "needle two")]),
        );
        let chain = Source {
            parts: vec!["s1".to_string(), "s1-p02".to_string()],
            ..main_of(vec![one, two])
        };
        let (_, got) = lines_of(vec![chain], "needle");
        // Each line names the part whose page has its turn; the first part is
        // the conversation itself.
        let at: Vec<_> = got.into_iter().map(|l| (l.turn, l.part)).collect();
        let second = (Some(turn_id(2)), Some("s1-p02".to_string()));
        assert_eq!(at, [second, (Some(turn_id(1)), None)]);
    }

    #[test]
    fn what_is_not_read_in_time_is_named_and_the_answer_is_partial() {
        let tmp = tempfile::tempdir().unwrap();
        let one = |id: &str, ended: i64, text: &str| {
            let path = file(tmp.path(), id, &html(&[user(1, text)]));
            candidate_of(id, ended, vec![main_of(vec![path])])
        };
        let list = || {
            vec![
                one("a", 1, "a needle"),
                one("b", 2, "nothing"),
                one("c", 3, "needle"),
            ]
        };
        let unread = |found: &Found| -> Vec<String> {
            let unread = found.unread.iter();
            unread.map(|s| s.session_id.clone()).collect()
        };
        let none = read_captures(list(), &asked("needle"), (None, None), 1, &|| true);
        assert!(none.sessions.is_empty() && none.partial);
        assert_eq!(unread(&none), ["c", "b", "a"]);

        // The time is up when the second one is to be read: the clock is asked
        // three times for the first.
        let clock = AtomicUsize::new(0);
        let first = read_captures(list(), &asked("needle"), (None, None), 1, &|| {
            clock.fetch_add(1, Ordering::Relaxed) >= 3
        });
        assert_eq!(found_ids(&first), ["a"]);
        assert_eq!(unread(&first), ["c", "b"]);
        assert!(first.partial);
    }

    #[test]
    fn reading_several_at_a_time_changes_nothing_in_the_answer() {
        let tmp = tempfile::tempdir().unwrap();
        let list = || -> Vec<Candidate> {
            let one = |n: u32| {
                let id = format!("s{n:02}");
                let text = match n % 3 {
                    0 => "a needle".to_string(),
                    1 => "nothing".to_string(),
                    _ => format!("{} needle and pin", "hay ".repeat(2000)),
                };
                let path = file(tmp.path(), &id, &html(&[user(n, &text)]));
                candidate_of(&id, TEN + i64::from(n), vec![main_of(vec![path])])
            };
            (0..20).map(one).collect()
        };
        let all = |hands: usize| {
            let found = read_captures(list(), &asked("needle"), (None, None), hands, &in_time);
            assert!(!found.partial && !found.more);
            serde_json::to_value(&found.sessions).unwrap()
        };
        let one_by_one = all(1);
        assert_eq!(one_by_one.as_array().unwrap().len(), 13);
        for hands in [2, 4, 50] {
            assert_eq!(all(hands), one_by_one, "{hands}");
        }
        // And when the time is up none is lost: each is named as not read.
        let late = read_captures(list(), &asked("needle"), (None, None), 4, &|| true);
        assert!(late.sessions.is_empty() && late.partial);
        assert_eq!(late.unread.len(), 20);
    }

    /// A prompt, a branch that was left, and the prompt that took its place: as
    /// Claude Code writes it, and as an omp capture marks it.
    fn went_back() -> [String; 2] {
        let records = || {
            [
                (None, user(1, "start")),
                (Some(1), says(2, "ready")),
                (Some(2), user(3, "try the teal needle")),
                (Some(3), says(4, "teal it is")),
                (Some(2), user(5, "try the red needle")),
                (Some(5), says(6, "red it is")),
            ]
        };
        let claude = records().map(|(parent, mut record)| {
            record["parentUuid"] = parent.map(uuid).into();
            record
        });
        let mut omp = vec![json!({"type": "adapter-meta", "sessionId": "s1", "harness": "omp"})];
        omp.extend(records().into_iter().map(|(parent, mut record)| {
            if parent == Some(3) || record["uuid"] == uuid(3) {
                record["leftBehind"] = json!({"after": uuid(2)});
            }
            record
        }));
        [html(&claude), html(&omp)]
    }

    #[test]
    fn a_line_that_was_left_behind_is_found_and_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        for page in went_back() {
            let path = file(tmp.path(), "s.html", &page);
            let (_, got) = lines_of(vec![main_of(vec![path])], "needle");
            let got: Vec<(&str, bool)> = got
                .iter()
                .map(|l| (l.text.as_str(), l.left_behind))
                .collect();
            // The newest is first; that one was left changes no order.
            assert_eq!(
                got,
                [("try the red needle", false), ("try the teal needle", true)]
            );
        }
    }

    /// `old`, its way `new` that leaves it after the second record, and `other`,
    /// whose lines are said between those of the two.
    fn ways_and_another(dir: &Path) -> Vec<Candidate> {
        let base = [user(1, "the shared needle"), says(2, "a shared pin")];
        let old = [&base[..], &[user(3, "an old thread")]].concat();
        let new = [&base[..], &[user(5, "a new thread"), says(6, "a new hook")]].concat();
        let one = |id: &str, ended: i64, records: &[Value]| {
            let path = file(dir, &format!("{id}.html"), &html(records));
            candidate_of(id, ended, vec![main_of(vec![path])])
        };
        let other = one("other", 20, &[user(4, "needle pin thread hook of another")]);
        let mut way = one("new", 30, &new);
        way.family = "old".to_string();
        way.copied = vec![("old".to_string(), "2026-06-01T10:02:30Z".to_string())];
        vec![other, way, one("old", 10, &old)]
    }

    /// Each result with its lines, and those of its other ways.
    fn told(sessions: &[FoundConversation]) -> Vec<(String, Vec<String>)> {
        let line = |s: &FoundConversation| {
            let texts: Vec<&str> = s.lines.iter().map(|l| l.text.as_str()).collect();
            format!("{}: {}", s.session_id, texts.join(", "))
        };
        let sessions = sessions.iter();
        sessions
            .map(|s| (line(s), s.ways.iter().flatten().map(line).collect()))
            .collect()
    }

    #[test]
    fn ways_are_one_result_and_each_has_only_its_own_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let look = |text: &str| told(&read(ways_and_another(tmp.path()), text).sessions);
        let other = || {
            let line = "other: needle pin thread hook of another";
            (line.to_string(), Vec::new())
        };
        let alone = |line: &str| (line.to_string(), Vec::new());
        // In what both have: once, of the older one.
        assert_eq!(look("needle"), [other(), alone("old: the shared needle")]);
        // After the parting: the way it is in, and no line of the older one.
        assert_eq!(look("hook"), [other(), alone("new: a new hook")]);
        // Both have it for themselves: at the place of the best of them.
        let both = (
            "new: a new thread".to_string(),
            vec!["old: an old thread".to_string()],
        );
        assert_eq!(look("thread"), [both, other()]);
        let found = read(ways_and_another(tmp.path()), "thread");
        assert_eq!(found.named.len(), 2, "one name for all the ways");
        assert_eq!(found.sessions[0].at_unix, TEN + 5 * 60);
    }

    /// A run made out of a conversation of the operator stands among the runs, and
    /// what both have is of the conversation, whichever of them is the older one.
    #[test]
    fn a_run_is_no_way_under_a_conversation_and_takes_no_line_from_one() {
        let tmp = tempfile::tempdir().unwrap();
        let ways = |run: &str| {
            let mut list = ways_and_another(tmp.path());
            list.remove(0);
            for one in &mut list {
                let id = one.head.session_id.clone();
                let path = one.sources[0].paths[0].clone();
                let page = std::fs::read_to_string(&path).unwrap();
                let entry = if id == run { "sdk-cli" } else { "cli" };
                let page = page.replace("{\"", &format!("{{\"entrypoint\":\"{entry}\",\""));
                std::fs::write(&path, page).unwrap();
            }
            list
        };
        let alone = |line: &str| vec![(line.to_string(), Vec::<String>::new())];
        let found = read(ways("new"), "thread");
        assert_eq!(told(&found.sessions), alone("old: an old thread"));
        assert_eq!(told(&found.runs), alone("new: a new thread"));
        let found = read(ways("new"), "needle");
        assert_eq!(told(&found.sessions), alone("old: the shared needle"));
        assert!(found.runs.is_empty());
        let found = read(ways("old"), "needle");
        assert_eq!(told(&found.sessions), alone("new: the shared needle"));
        assert_eq!(told(&found.runs), alone("old: the shared needle"));
    }

    /// Both tools note things after an answer: a later time that is no message, or
    /// a row without a time.
    #[test]
    fn a_note_after_the_last_shared_answer_makes_it_nobodys_own() {
        let tmp = tempfile::tempdir().unwrap();
        let took = json!({
            "type": "system", "subtype": "turn_duration", "durationMs": 5, "uuid": uuid(40),
            "timestamp": "2026-06-01T10:02:31Z",
        });
        let snapshot = json!({"type": "file-history-snapshot", "snapshot": {}});
        let base = [user(1, "ask"), says(2, "a shared pin"), took, snapshot];
        let new = [&base[..], &[user(5, "a new thread")]].concat();
        let mut list = ways_and_another(tmp.path());
        list.remove(0);
        file(tmp.path(), "old.html", &html(&base));
        file(tmp.path(), "new.html", &html(&new));
        let got = told(&read(list, "pin").sessions);
        assert_eq!(got, [("old: a shared pin".to_string(), vec![])]);
    }

    #[test]
    fn what_was_shared_is_found_in_the_way_that_remains() {
        let tmp = tempfile::tempdir().unwrap();
        let new = || ("new: the shared needle".to_string(), Vec::new());
        // The older one is not among what matched.
        let mut list = ways_and_another(tmp.path());
        list.truncate(2);
        assert_eq!(told(&read(list, "shared needle").sessions), [new()]);
        // It was read and does not hold the words.
        let list = ways_and_another(tmp.path());
        file(tmp.path(), "old.html", &html(&[user(3, "an old thread")]));
        assert_eq!(told(&read(list, "shared needle").sessions), [new()]);
        // It could not be read: it takes nothing away and is named with the other.
        let list = ways_and_another(tmp.path());
        std::fs::remove_file(tmp.path().join("old.html")).unwrap();
        let found = read(list, "shared needle");
        assert_eq!(
            told(&found.sessions),
            [(new().0, vec!["old: ".to_string()])]
        );
        assert!(found.partial && found.unread.is_empty());
        // Only a helper of it was read.
        let mut list = ways_and_another(tmp.path());
        let kid = file(tmp.path(), "kid.html", &html(&[user(2, "a shared needle")]));
        list[2].sources = vec![helper_of("kid", kid)];
        let found = read(list, "shared needle");
        let ids: Vec<&str> = found.sessions[0]
            .ways
            .iter()
            .flatten()
            .map(|w| w.session_id.as_str())
            .collect();
        assert_eq!((found_ids(&found), ids), (vec!["new"], vec!["old"]));
    }

    #[test]
    fn a_line_of_a_way_says_its_part_and_that_it_was_left() {
        let tmp = tempfile::tempdir().unwrap();
        let mut list = ways_and_another(tmp.path());
        list.remove(0);
        let records = [
            (None, user(1, "the shared needle")),
            (Some(1), says(2, "a shared pin")),
            (Some(2), user(5, "thread 5")),
            (Some(5), says(6, "done")),
            (Some(2), user(7, "thread 7")),
            (Some(7), says(8, "done")),
        ];
        let after = |(parent, mut record): (Option<u32>, Value)| {
            record["parentUuid"] = parent.map(uuid).into();
            record
        };
        let records = records.map(after);
        let one = file(tmp.path(), "new.html", &html(&records));
        let header = json!({
            "sessionId": "new-p02", "type": "adapter-meta", "harness": "claude",
            "segmentOf": "new", "segmentIdx": 2, "rawSessionId": "new",
        });
        let last = after((Some(8), user(9, "thread 9")));
        let two = file(tmp.path(), "new-2.html", &html(&[header, last]));
        list[0].sources = vec![Source {
            parts: vec!["new".to_string(), "new-p02".to_string()],
            ..main_of(vec![one, two])
        }];
        let found = read(list, "thread");
        let lines = found.sessions[0].lines.iter();
        let got: Vec<_> = lines
            .map(|l| (l.text.as_str(), l.part.as_deref(), l.left_behind))
            .collect();
        assert_eq!(
            got,
            [
                ("thread 9", Some("new-p02"), false),
                ("thread 7", None, false),
                ("thread 5", None, true),
            ]
        );
        assert_eq!(found.sessions[0].ways.as_ref().map(Vec::len), Some(1));
    }

    #[test]
    fn a_guess_that_was_not_read_is_not_named() {
        let tmp = tempfile::tempdir().unwrap();
        for page in went_back() {
            let path = file(tmp.path(), "s.html", &page);
            let guess = || {
                let mut one = candidate_of("back", 1, vec![main_of(vec![path.clone()])]);
                one.guess = true;
                vec![one]
            };
            let found = read(guess(), "teal needle");
            assert_eq!(found_ids(&found), ["back"]);
            assert!(!found.more && !found.partial);
            let late = read_captures(guess(), &asked("teal needle"), (None, None), 1, &|| true);
            assert!(late.sessions.is_empty() && late.unread.is_empty());
            assert!(late.named.is_empty());
            assert!(late.more && !late.partial);
        }
    }

    /// `record` as Claude Code writes it when `entry` started the run.
    fn by(entry: &str, mut record: Value) -> Value {
        record["entrypoint"] = json!(entry);
        record
    }

    fn run_ids(found: &Found) -> Vec<&str> {
        found.runs.iter().map(|s| s.session_id.as_str()).collect()
    }

    /// The first line of a capture that an adapter wrote.
    fn adapter(tool: &str, more: Value) -> Value {
        let mut line = json!({"type": "adapter-meta", "sessionId": "s1", "harness": tool});
        let more = more.as_object().unwrap().clone();
        line.as_object_mut().unwrap().extend(more);
        line
    }

    #[test]
    fn a_run_is_apart_and_what_it_was_asked_is_its_brief_in_every_tool() {
        let tmp = tempfile::tempdir().unwrap();
        let one = |id: &str, records: &[Value]| {
            let path = file(tmp.path(), id, &html(records));
            let mut one = candidate_of(id, TEN, vec![main_of(vec![path])]);
            one.head.started_by = Some("boss".to_string());
            one
        };
        let asks = |n: u32| user(n, "find the needle");
        let list = vec![
            one(
                "print",
                &[by("sdk-cli", asks(9)), by("sdk-cli", says(9, "here"))],
            ),
            one(
                "exec",
                &[
                    adapter("codex", json!({"originator": "codex_exec"})),
                    asks(8),
                ],
            ),
            one(
                "omp-p",
                &[adapter("omp", json!({"one_shot": true})), asks(7)],
            ),
            one("own", &[by("cli", user(1, "a needle?"))]),
            one(
                "own-codex",
                &[
                    adapter("codex", json!({"originator": "codex-tui"})),
                    asks(2),
                ],
            ),
            one(
                "own-omp",
                &[adapter("omp", json!({"one_shot": false})), asks(3)],
            ),
            // Begun as a run, and a person went on with it.
            one(
                "taken-over",
                &[by("sdk-cli", asks(4)), by("cli", user(5, "good needle"))],
            ),
        ];
        let found = read(list, "needle");
        assert_eq!(
            found_ids(&found),
            ["taken-over", "own-omp", "own-codex", "own"]
        );
        assert_eq!(run_ids(&found), ["print", "exec", "omp-p"]);
        for run in &found.runs {
            assert_eq!(run.run, Some(FoundRun::Recorded));
            assert_eq!(run.started_by.as_deref(), Some("boss"));
            assert_eq!(run.lines[0].who, Brief, "{}", run.session_id);
        }
        for own in &found.sessions {
            assert_eq!((own.run, &own.started_by), (None, &None));
            assert_eq!(own.lines[0].who, You, "{}", own.session_id);
        }
        // Named, so that no other list has them again.
        assert_eq!(found.named.len(), 7);
    }

    /// The time goes to the person's own conversations, also when a run is the
    /// better match of the index.
    #[test]
    fn a_run_is_read_after_the_others_and_one_that_was_not_read_is_still_named() {
        let tmp = tempfile::tempdir().unwrap();
        let one = |id: &str, entry: &str| {
            let path = file(tmp.path(), id, &html(&[by(entry, user(1, "a needle"))]));
            let mut one = candidate_of(id, TEN, vec![main_of(vec![path.clone()])]);
            one.short = Some(path);
            one
        };
        let list = || vec![one("run", "sdk-cli"), one("own", "cli")];
        // Asked once for the start of each, then three times for the first read.
        let clock = AtomicUsize::new(0);
        let found = read_captures(list(), &asked("needle"), (None, None), 1, &|| {
            clock.fetch_add(1, Ordering::Relaxed) >= 5
        });
        assert_eq!(found_ids(&found), ["own"]);
        assert_eq!(run_ids(&found), ["run"]);
        assert!(found.runs[0].lines.is_empty() && found.unread.is_empty());
        assert!(found.partial);
    }

    /// A guess lowers the place of a conversation; it hides none and changes no
    /// name, for a person may have written it.
    #[test]
    fn a_text_that_reads_like_a_brief_is_last_only_when_nothing_is_recorded() {
        let tmp = tempfile::tempdir().unwrap();
        let brief = format!(
            "You are a careful builder.\n{}",
            "Do this part and only this part, then stop: the needle.\n".repeat(15)
        );
        let one = |id: &str, records: &[Value]| {
            let path = file(tmp.path(), id, &html(records));
            candidate_of(id, TEN, vec![main_of(vec![path])])
        };
        let list = vec![
            one("maybe", &[user(9, &brief), says(9, "done")]),
            one("typed", &[by("cli", user(3, &brief))]),
            one(
                "talked",
                &[
                    user(2, &brief),
                    says(2, "done"),
                    user(4, "the needle, again"),
                ],
            ),
            one("short", &[user(1, "You are a star. Where is the needle?")]),
            one(
                "tool",
                &[
                    answers(1, "x"),
                    tells(1, "Bash", json!({"command": "needle"})),
                ],
            ),
        ];
        let found = read(list, "needle");
        assert_eq!(
            found_ids(&found),
            ["talked", "typed", "short", "tool", "maybe"]
        );
        assert!(found.runs.is_empty());
        let marks: Vec<_> = found.sessions.iter().map(|s| s.run).collect();
        assert_eq!(marks, [None, None, None, None, Some(FoundRun::Guess)]);
        assert_eq!(found.sessions[4].lines[0].who, You);
    }

    #[test]
    fn a_run_in_parts_is_one_run_and_what_it_left_behind_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let header = json!({
            "sessionId": "s1-p02", "type": "adapter-meta", "harness": "claude",
            "segmentOf": "s1", "segmentIdx": 2, "rawSessionId": "s1",
        });
        let of = |parent: Option<u32>, record: Value| {
            let mut record = by("sdk-cli", record);
            record["parentUuid"] = parent.map(uuid).into();
            record
        };
        let first = [
            of(None, user(1, "start")),
            of(Some(1), user(2, "the teal needle")),
        ];
        let one = file(tmp.path(), "1.html", &html(&first));
        let second = [header, of(Some(1), user(3, "the red needle"))];
        let two = file(tmp.path(), "2.html", &html(&second));
        let chain = Source {
            parts: vec!["s1".to_string(), "s1-p02".to_string()],
            ..main_of(vec![one, two])
        };
        let found = read(vec![candidate_of("s1", TEN, vec![chain])], "needle");
        assert_eq!(run_ids(&found), ["s1"]);
        assert!(found.sessions.is_empty());
        let lines = &found.runs[0].lines;
        let got: Vec<_> = lines
            .iter()
            .map(|l| (l.who, l.text.as_str(), l.part.as_deref(), l.left_behind))
            .collect();
        assert_eq!(
            got,
            [
                (Brief, "the red needle", Some("s1-p02"), false),
                (Brief, "the teal needle", None, true),
            ]
        );
    }

    /// omp says it in the header of each part.
    #[test]
    fn a_run_that_a_person_went_on_with_in_a_later_part_is_theirs() {
        let tmp = tempfile::tempdir().unwrap();
        let later = json!({"one_shot": false, "segmentOf": "s1", "segmentIdx": 2});
        let parts = [
            [
                adapter("omp", json!({"one_shot": true})),
                user(1, "a needle"),
            ],
            [adapter("omp", later), user(2, "good needle")],
        ];
        let paths = [0, 1].map(|i| file(tmp.path(), &format!("{i}.html"), &html(&parts[i])));
        let chain = main_of(paths.to_vec());
        let found = read(vec![candidate_of("s1", TEN, vec![chain])], "needle");
        assert_eq!(found_ids(&found), ["s1"]);
        assert_eq!(found.sessions[0].run, None);
        assert_eq!(found.sessions[0].lines[0].who, You);
    }

    #[test]
    fn short_conversations_take_no_place_of_the_others() {
        let mut all: Vec<SessionOut> = (0..4)
            .map(|i| row(&format!("s{i}"), None, None, i))
            .collect();
        for (i, turns) in [(0, 1), (1, 0), (2, 1), (3, 2)] {
            all[i].user_turns = turns;
        }
        let rows: BTreeMap<String, SessionOut> =
            all.into_iter().map(|r| (r.session_id.clone(), r)).collect();
        let ranked = (0..4).map(|i| (i, ["s0", "s1", "s2", "s3"][i])).collect();
        let mut groups = conversations(ranked, &rows);
        assert!(keep_best(&mut groups, 2, &rows, &Shares::default()));
        let keys: Vec<&str> = groups.iter().map(|g| g.key.as_str()).collect();
        assert_eq!(keys, ["s0", "s1", "s3"]);
        assert!(!keep_best(&mut groups, 2, &rows, &Shares::default()));
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_taken_for_one_without_the_words() {
        let tmp = tempfile::tempdir().unwrap();
        let gone = || main_of(vec![tmp.path().join("gone.html")]);
        let found = read(vec![candidate_of("gone", 1, vec![gone()])], "needle");
        assert!(found.partial && found.sessions.is_empty());
        assert_eq!(found.unread.len(), 1);

        // What a helper of it said is found all the same.
        let kid = file(tmp.path(), "kid.html", &html(&[user(1, "a needle")]));
        let sources = vec![gone(), helper_of("kid", kid)];
        let found = read(vec![candidate_of("s1", 1, sources)], "needle");
        assert_eq!(found_ids(&found), ["s1"]);
        assert!(found.partial && found.unread.is_empty());
    }

    fn row(
        session: &str,
        segment_of: Option<&str>,
        root: Option<&str>,
        ended_at: i64,
    ) -> SessionOut {
        let row = kb_core::storage::sqlite::SessionRow {
            artifact_id: format!("c-{session}"),
            session_id: session.to_string(),
            segment_of: segment_of.map(str::to_string),
            root_session_id: root.map(str::to_string),
            ended_at,
            ..Default::default()
        };
        SessionOut::named("mem", row, &Default::default())
    }

    #[test]
    fn parts_and_helpers_are_one_conversation_and_the_best_match_is_first() {
        let rows: BTreeMap<String, SessionOut> = [
            row("old", None, None, 1),
            row("new", None, None, 9),
            row("chain-p02", Some("chain"), None, 4),
            row("kid-1", None, Some("old"), 5),
            row("kid-2", None, Some("root"), 6),
        ]
        .into_iter()
        .map(|r| (r.session_id.clone(), r))
        .collect();
        let ranked = vec![
            (3, "kid-2"),
            (0, "old"),
            (2, "kid-1"),
            (0, "new"),
            (1, "chain-p02"),
            (1, "new"),
            (1, "unknown"),
        ];
        let got: Vec<(String, Vec<String>)> = conversations(ranked, &rows)
            .into_iter()
            .map(|g| (g.key, g.members.into_iter().map(|m| m.0).collect()))
            .collect();
        let group = |key: &str, members: &[&str]| {
            let members = members.iter().map(|m| m.to_string()).collect();
            (key.to_string(), members)
        };
        assert_eq!(
            got,
            [
                group("new", &["new"]),
                group("old", &["old", "kid-1"]),
                group("chain", &["chain"]),
                group("root", &["kid-2"]),
            ]
        );
    }

    #[test]
    fn what_only_went_back_is_after_every_match_and_joins_a_conversation_that_is_named() {
        let rows: BTreeMap<String, SessionOut> = [
            row("old", None, None, 1),
            row("new", None, None, 9),
            row("root", None, None, 4),
            row("kid", None, Some("root"), 5),
        ]
        .into_iter()
        .map(|r| (r.session_id.clone(), r))
        .collect();
        let ranked = vec![
            (GUESS, "old"),
            (GUESS, "new"),
            (7, "kid"),
            (GUESS, "root"),
            (GUESS, "kid"),
        ];
        let got: Vec<(String, usize, bool)> = conversations(ranked, &rows)
            .into_iter()
            .map(|g| (g.key, g.members.len(), g.rank == GUESS))
            .collect();
        let group = |key: &str, members: usize, guess: bool| (key.to_string(), members, guess);
        assert_eq!(
            got,
            [
                group("root", 2, false),
                group("new", 1, true),
                group("old", 1, true),
            ]
        );
    }

    #[test]
    fn words_here_and_there_come_after_what_the_word_lane_names() {
        let order = [
            rank_of(SaidHow::Phrase),
            rank_of(SaidHow::Piece),
            WORDS_FROM,
            WORDS_FROM + 500,
            rank_of(SaidHow::Capture),
            GUESS,
        ];
        assert!(order.is_sorted_by(|a, b| a < b), "{order:?}");
    }

    #[test]
    fn many_ways_take_one_place_of_the_limit() {
        let ways = crate::session_links::copied(Default::default(), &["old", "new"]);
        let named = |keys: &[&str], most: usize| {
            let group = |key: &&str| Group {
                key: key.to_string(),
                members: Vec::new(),
                rank: 0,
            };
            let mut groups: Vec<Group> = keys.iter().map(group).collect();
            let more = keep_best(&mut groups, most, &BTreeMap::new(), &ways);
            let kept: Vec<String> = groups.into_iter().map(|g| g.key).collect();
            (kept.join(" "), more)
        };
        let all = ["new", "other", "old", "last"];
        assert_eq!(named(&all, 1), ("new old".to_string(), true));
        assert_eq!(named(&all, 2), ("new other old".to_string(), true));
        assert_eq!(named(&all, 3), ("new other old last".to_string(), false));
    }

    #[test]
    fn a_long_line_is_cut_around_the_match() {
        let cut = |text: &str, find: &str| {
            let at = asked(find).phrase_in(&Folded::new(text)).unwrap();
            cut_around(text, at)
        };
        let count = |s: &str| s.chars().count();
        let line = format!(
            "before\n{}needle{}\nafter",
            "é".repeat(400),
            "é".repeat(400)
        );
        let middle = cut(&line, "NEEDLE");
        assert_eq!(count(&middle), MAX_LINE_CHARS);
        assert!(middle.starts_with("…é") && middle.ends_with("é…"));
        let at = middle.chars().position(|c| c == 'n').unwrap();
        assert_eq!(at, (MAX_LINE_CHARS - 6) / 2);
        let end = cut(&format!("{}needle", "a".repeat(400)), "needle");
        assert!(end.starts_with("…a") && end.ends_with("aneedle"));
        let longest = "b".repeat(200);
        let line = format!("{}{longest}{}", "a".repeat(300), "a".repeat(300));
        assert!(cut(&line, &longest).contains(&longest));
        assert_eq!(
            cut("one\n\ta\u{1b}[1m\u{202e} needle\r\ntwo", "needle"),
            " a[1m needle"
        );
        // A phrase that goes on in the next line is shown with it.
        assert_eq!(cut("x\nthe old\nneedle\ny", "old needle"), "the old needle");
        // Words that stand far apart: the line begins at the first.
        let far = format!("mirror {} disks", "x ".repeat(300));
        let line = line_with_most(&far, &asked("disks mirror")).unwrap();
        assert!(line.starts_with("mirror x"), "{line}");
        assert_eq!(count(&line), MAX_LINE_CHARS);
    }
}
