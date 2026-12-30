//! What was said in past conversations: the one search behind the page Search,
//! `kb search` (both [`super::sessions_find`]) and the past conversations of the
//! page Terminals (`crate::terminal::search_past`, behind the gate of its tier).
//! The same words name the same conversations everywhere.
//!
//! Two steps. The word lane over the captures names the conversations that may
//! hold the words, each once: by its newest capture, a chain of parts as one, a
//! helper under the conversation it worked for (invariant #11). The lane holds
//! only a part of a long transcript, so the captures themselves are then read,
//! best match first, until [`READ_TIME`] is over. No model has a part in it.
//!
//! What was left behind when a conversation went back is found too, and says so
//! on its line; its place among the lines is that of any other. No lane of the
//! index holds that text, so the conversations that have some are read after
//! the ones the words named.
//!
//! Three ways to match, the best first: the whole phrase, all the words in one
//! message, all the words in one conversation. Within one of them the
//! operator's own words come first, then the agent's, then those of helpers,
//! then what kb handed over, then what tools were told and answered; within
//! those, the newest first. That is the order of the lines of a conversation
//! and, by their first line, the order of the conversations.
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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kb_core::find_words::{fold, Asked, Folded};
use kb_core::invisible::is_format_char;
use kb_core::session_scrub::{scrub_transcript, ScrubOptions};
use kb_core::sessions::handoff::is_from_kb;
use kb_core::sessions::live::scrub_line_opt;
use kb_core::sessions::subagent_view::stored_subagents;
use kb_core::sessions::view::{
    rewound_turn_ids, turn_id_from_uuid, view_append, view_finish, Item, Role, ToolView, Turn,
    ViewCarry, ViewEvent,
};
use kb_core::sessions::{ProjectRule, LEFT_INDEX_WORD};
use kb_core::storage::sqlite::SessionScope;
use kb_core::timeparse::parse_iso_utc;
use serde::Deserialize;
use serde_json::Value;

use crate::routes::context::{within_deadline, DegradedLane};
use crate::routes::sessions::{display_name_of, session_rows_until, word_hits, SessionOut};
use crate::routes::sessions_chain_view::{join_with_starts, place, SessionPlace};
use crate::routes::sessions_find::{FoundConversation, FoundHow, FoundLine, FoundWho};
use crate::routes::{buffered_join, CorpusFut};
use crate::state::KbHandles;

/// How many conversations are read. The word lane compares single words, so
/// some of the best matches do not hold what was asked.
const LOOKED_AT: usize = 24;
/// How many conversations that went back are read besides, the newest first.
const LEFT_LOOKED_AT: usize = 24;
/// The rank of one of these: behind every match, and none before another.
const GUESS: usize = usize::MAX;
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

/// What a search found.
#[derive(Default)]
pub(crate) struct Found {
    /// They hold the words. Best first.
    pub sessions: Vec<FoundConversation>,
    /// They may hold them, and were not read. No lines. Newest first.
    pub unread: Vec<FoundConversation>,
    /// The keys ([`SessionOut::conversation_key`]) of all of these.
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
    let (lane, went_back) = tokio::join!(
        word_hits(state, text, scope, deadline),
        word_hits(state, LEFT_INDEX_WORD, scope, deadline),
    );
    let hits = lane.hits.iter().chain(&went_back.hits);
    let mut ids: Vec<String> = hits.map(|h| h.session_id.clone()).collect();
    ids.sort_unstable();
    ids.dedup();
    let by = Some(Instant::now() + PLACE_TIME);
    let (mut rows, mut silent) = session_rows_until(state, &ids, by, "words").await;
    let ranked = lane.hits.iter().map(|h| (h.rank, h.session_id.as_str()));
    let guessed = went_back
        .hits
        .iter()
        .map(|h| (GUESS, h.session_id.as_str()));
    let mut groups = conversations(ranked.chain(guessed).collect(), &rows);
    let mut guesses = groups.split_off(groups.partition_point(|g| !g.guess));
    let mut more = lane.more || groups.len() > LOOKED_AT;
    more |= went_back.more || guesses.len() > LEFT_LOOKED_AT;
    groups.truncate(LOOKED_AT);
    guesses.truncate(LEFT_LOOKED_AT);
    let named = groups.len();
    groups.append(&mut guesses);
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
    let list: Vec<Candidate> = list.into_iter().flatten().collect();

    let end = Instant::now() + READ_TIME;
    let gone = GoneFlag::default();
    let left = Arc::clone(&gone.0);
    let (asked, period) = (asked.clone(), (scope.from, scope.until));
    let read = tokio::task::spawn_blocking(move || {
        read_captures(list, &asked, period, &|| {
            Instant::now() >= end || left.load(Ordering::Relaxed)
        })
    });
    let mut found = read.await.ok()?;
    name_captured_helpers(state, &mut found.sessions).await;
    found.more |= more;
    found.partial |= lost;
    found.degraded = lane.degraded;
    for lane in went_back.degraded.into_iter().chain(silent) {
        if found.degraded.iter().all(|d| d.kb != lane.kb) {
            found.degraded.push(lane);
        }
    }
    found.silent = lane.silent;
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
    /// The words are not in the index of it. It went back once, so they may be
    /// in what it left behind.
    guess: bool,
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
                guess: rank == GUESS,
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
    /// See [`Group::guess`].
    guess: bool,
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
    let mut sources = Vec::new();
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
        kb: own.map(|r| r.kb.clone()).or(kb)?,
        session_id,
        how: None,
        lines: Vec::new(),
    };
    Some(Candidate {
        sources,
        cut,
        guess: group.guess,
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

/// The capture of a conversation can hold the text of a helper that has a
/// session of its own. Its line leads there when that session is captured, and
/// else into the capture it was read in.
async fn name_captured_helpers(state: &KbHandles, sessions: &mut [FoundConversation]) {
    let both = |l: &FoundLine| l.helper_agent.is_some() && l.helper_session.is_some();
    let mut ids: Vec<String> = sessions
        .iter()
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
    for line in sessions.iter_mut().flat_map(|s| &mut s.lines) {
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

/// Blocking: look for `asked` in the captures of `list`, until `late` says that
/// the time is up. One that was read and does not hold it is left out, and so is
/// a guess that was not read: nothing but the answer's `more` tells of it.
fn read_captures(
    list: Vec<Candidate>,
    asked: &Asked,
    period: Period,
    late: &dyn Fn() -> bool,
) -> Found {
    let mut found = Found::default();
    for candidate in list {
        let Candidate {
            key,
            sources,
            cut,
            guess,
            mut head,
        } = candidate;
        found.more |= cut;
        let mut reader = Reader::new(asked, period, late);
        let whole = reader.read(&sources);
        let lines = reader.lines();
        if guess && !whole && lines.is_none() {
            found.more = true;
            continue;
        }
        found.partial |= !whole;
        if let Some((how, lines)) = lines {
            head.how = Some(how);
            head.at_unix = lines[0].at_unix;
            head.lines = lines;
            found.named.insert(key);
            found.sessions.push(head);
        } else if !whole {
            found.named.insert(key);
            found.unread.push(head);
        }
    }
    found.sessions.sort_by_cached_key(|s| {
        let who = s.lines.first().map(|l| l.who);
        (s.how, who, Reverse(s.at_unix), s.session_id.clone())
    });
    found
        .unread
        .sort_by_cached_key(|s| (Reverse(s.ended_unix), s.session_id.clone()));
    found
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
    late: &'a dyn Fn() -> bool,
    /// The best lines, best first, at most [`MAX_LINES`].
    hits: Vec<Hit>,
    /// For each word the best line of a message that has it, but not all.
    spread: Vec<Option<Hit>>,
}

impl<'a> Reader<'a> {
    fn new(asked: &'a Asked, period: Period, late: &'a dyn Fn() -> bool) -> Self {
        Self {
            asked,
            period,
            late,
            hits: Vec::new(),
            spread: vec![None; asked.words().len()],
        }
    }

    /// The lines to show, and how they match.
    fn lines(self) -> Option<(FoundHow, Vec<FoundLine>)> {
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
        let mut names: Option<HashMap<String, String>> = None;
        if has_any(&jsonl, self.asked.words()) {
            let (jsonl, turns) = turns_of(&jsonl);
            names = Some(names_of_helpers(&turns));
            let helper = source.helper.as_ref();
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
            };
            for (who, texts) in said_in(turn, helper.is_some()) {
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
        self.hits.len() == MAX_LINES
            && self
                .hits
                .last()
                .is_some_and(|h| h.how == FoundHow::Phrase && h.line.who <= who)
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
                self.keep(Hit {
                    how: FoundHow::Phrase,
                    line,
                    words,
                });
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
            self.keep(Hit {
                how: FoundHow::Message,
                line,
                words,
            });
            return;
        }
        let hit = Hit {
            how: FoundHow::Conversation,
            line,
            words,
        };
        let order = |h: &Hit| (Reverse(h.words), h.order());
        for (kept, _) in self.spread.iter_mut().zip(has).filter(|(_, has)| *has) {
            if kept.as_ref().is_none_or(|k| order(&hit) < order(k)) {
                *kept = Some(hit.clone());
            }
        }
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

/// What was said in a turn, by whom, and what its commands answered. Without
/// what its tools were told and answered.
fn said_in<'t>(turn: &'t Turn, by_a_helper: bool) -> Vec<(FoundWho, Vec<&'t str>)> {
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
        Role::Human => You,
        Role::Assistant => Agent,
    });
    let mut texts: Vec<(FoundWho, Vec<&str>)> = Vec::new();
    let mut add = |who: FoundWho, text: &'t str| match texts.iter().position(|t| t.0 == who) {
        Some(i) => texts[i].1.push(text),
        None => texts.push((who, vec![text])),
    };
    for item in &turn.items {
        match item {
            Item::Prose { text } if said == You && put_in_by_kb(text) => add(Kb, text),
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
    use std::cell::Cell;
    use std::path::Path;
    use FoundHow::{Conversation, Message, Phrase};
    use FoundWho::{Agent, Helper as ByHelper, Kb, Tool, You};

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
            head: FoundConversation {
                session_id: id.to_string(),
                kb: "mem".to_string(),
                title: id.to_string(),
                project: None,
                harness: "claude".to_string(),
                helper_of: None,
                at_unix: ended_unix,
                ended_unix,
                how: None,
                lines: Vec::new(),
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
        read_captures(list, &asked(text), (None, None), &in_time)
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
            let found = read_captures(list, &asked("needle"), (from, until), &in_time);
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
        let none = read_captures(list(), &asked("needle"), (None, None), &|| true);
        assert!(none.sessions.is_empty() && none.partial);
        assert_eq!(unread(&none), ["c", "b", "a"]);

        // The time is up when the second one is to be read: the clock is asked
        // three times for the first.
        let clock = Cell::new(0);
        let first = read_captures(list(), &asked("needle"), (None, None), &|| {
            clock.set(clock.get() + 1);
            clock.get() > 3
        });
        assert_eq!(found_ids(&first), ["a"]);
        assert_eq!(unread(&first), ["c", "b"]);
        assert!(first.partial);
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
            let late = read_captures(guess(), &asked("teal needle"), (None, None), &|| true);
            assert!(late.sessions.is_empty() && late.unread.is_empty());
            assert!(late.named.is_empty());
            assert!(late.more && !late.partial);
        }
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
        SessionOut::from_row("mem", row)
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
            .map(|g| (g.key, g.members.len(), g.guess))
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
