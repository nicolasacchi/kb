//! The operator's own order of the terminals (`kb-term-order/1`, one
//! daemon-owned file).
//!
//! The pages order the terminals by themselves: who needs you, the pinned ones,
//! what works, the newest first; beside an open terminal, the oldest first. Once
//! the operator has moved a row, its block (a project, or a named group) stands
//! still: a row keeps its place whatever its terminal does, and a new terminal
//! goes to the END of the block. A block nobody touched keeps the order of the
//! pages.
//!
//! A place belongs to a [`Chain`]: the terminals that go on from one another. A
//! terminal is put into one by what kb knows for sure and never by a guess: the
//! session it was started to go on with, the session that is verified in it, or
//! the one that was in it before. So a terminal that is started again stands where
//! the one before it stood, in a block that nobody touched too: it counts from the
//! start of the first one. A chain has one running terminal. A second copy, a fork
//! or another way of a conversation gets a chain of its own, next to its origin. A
//! start that names no session says which terminal it is in place of ([`in_place`]).
//!
//! All blocks share ONE sequence, and a list on a page is a part of it. That is why
//! the column, the rail, the keys and the page agree, and why the mixed lists of
//! the column can be arranged as well. A move says "this one before (or after) that
//! one" and never sends a whole order, so of two devices that move at the same time
//! neither takes back what the other did.
//!
//! The blocks themselves can be moved too ([`TermOrderBlockMove`]), by the same rule:
//! "this block before that one". From the first such move on every block stands
//! where it is, a named group and a project alike; a new one goes to the end, and one
//! without a terminal keeps its place for the day it has one again.
//!
//! The store follows [`super::groups`]: one daemon-wide async lock around load,
//! change, write and event, the file IO on the blocking pool, the whole mutation in
//! one detached task. A project's name is in the file and in the body of a move,
//! and never in a log, an event or a problem `detail`; a path is in none of them.
//! Nothing here ranks, orders or filters a search or a recall.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use kb_core::paths::KbPaths;
use kb_core::terminal_pause::ledger::{Folded, TermRecord};
use kb_core::terminal_pause::open::OpenTerm;
use serde::{Deserialize, Serialize};

use super::binding::is_valid_term_id;
use super::groups::{is_group_id, raw_session};
use super::open_terms;
use super::prompts::{bad_request, no_store, parse_body, problem, write_private};
use crate::middleware::Identity;
use crate::routes::terms::TermItem;
use crate::state::KbHandles;
use crate::terminal::gate::gate;

/// The on-disk schema string.
pub const SCHEMA: &str = "kb-term-order/1";
/// Most sessions that are remembered. Over it, those whose place nobody made go
/// first, then the ones seen longest ago.
const MAX_SESSIONS: usize = 2_000;
/// Most rows, and most blocks, one request may name.
const MAX_ROWS: usize = 500;
/// Most blocks whose own place is remembered. Over it, those seen longest ago go.
const MAX_BLOCKS: usize = 1_000;
/// Longest name of a block, in bytes.
const MAX_BLOCK_BYTES: usize = 300;
/// What was written this shortly before a list of the runner is not judged by it:
/// the list may be from before the terminal.
const FRESH_SECS: i64 = 60;
/// How old the note "seen" of a session that runs, or of a block, may get.
const SEEN_SECS: i64 = 86_400;

const PROJECT: &str = "project:";
const GROUP: &str = "group:";

/// `urn:kb:errors:term-order-corrupt` — the file is unreadable or has an unknown
/// schema; it is left untouched (500).
const ERR_CORRUPT: &str = "urn:kb:errors:term-order-corrupt";
/// `urn:kb:errors:term-order-io` — the file could not be read or written (500).
const ERR_IO: &str = "urn:kb:errors:term-order-io";

// ---------------------------------------------------------------------------
// Wire types
// ---------------------------------------------------------------------------

// (Plain comments, not doc comments: ts-rs would copy a doc comment into the
// generated TS files.)

// A row of the list, and the block it stands in: `project:<name>` or
// `group:<id>`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermOrderRow {
    pub term: String,
    pub block: String,
}

// `POST /api/terms/order` body: `term` goes directly before, or directly after,
// another row; one of the two. `rows`: what the page showed, in its order, `term`
// and that other row among them. It places the rows that have no place yet.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermOrderMove {
    pub term: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub before: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub after: Option<String>,
    pub rows: Vec<TermOrderRow>,
}

// The other body of `POST /api/terms/order`: a whole block goes directly before, or
// directly after, another one; one of the two. `blocks`: what the page showed, in
// its order, both of them in it. It places the blocks that have no place yet.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermOrderBlockMove {
    pub block: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub before: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub after: Option<String>,
    pub blocks: Vec<String>,
}

/// What moves: a row, or a whole block.
#[derive(Deserialize)]
#[serde(untagged)]
enum OrderAsk {
    Row(TermOrderMove),
    Block(TermOrderBlockMove),
}

// `POST /api/terms/order/automatic` body: the blocks whose rows order themselves
// again. `by_name`: the blocks themselves stand by name again.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermOrderAutomatic {
    pub blocks: Vec<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub by_name: Option<bool>,
}

// The answer to both.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct TermOrderChanged {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub rev: u64,
}

// ---------------------------------------------------------------------------
// The store (sync; the caller holds the daemon-wide lock around a change)
// ---------------------------------------------------------------------------

/// The terminals that go on from one another. Its index in [`Doc::chains`] is its
/// place, which counts only while it has a `block`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Chain {
    id: u64,
    /// When its first terminal started.
    since_unix: i64,
    /// The block its place is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    block: Option<String>,
    /// The operator moved this very row.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    hand: bool,
}

/// `session`: the last one known to be in it; none for a plain shell.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct TermSeat {
    chain: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<String>,
    written_unix: i64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SessionSeat {
    chain: u64,
    seen_unix: i64,
}

/// A block that has a place among the blocks: its index in [`Doc::blocks`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct BlockSeat {
    block: String,
    seen_unix: i64,
}

/// The whole file. A terminal's own entry is the truth while something lists it;
/// the one of its session is what is left of it afterwards.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Doc {
    schema: String,
    rev: u64,
    #[serde(default)]
    next: u64,
    #[serde(default)]
    chains: Vec<Chain>,
    /// The order of the blocks; empty while nobody moved one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    blocks: Vec<BlockSeat>,
    #[serde(default)]
    terms: BTreeMap<String, TermSeat>,
    #[serde(default)]
    sessions: BTreeMap<String, SessionSeat>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoreError {
    Corrupt,
    Io,
}

/// Which way a new terminal comes from a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Start {
    /// It goes on with it.
    GoesOn,
    /// It takes nothing from its place: another way, or a session started from it.
    Beside,
}

/// A terminal of the runner's list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Listed {
    term: String,
    session: Option<String>,
    started_unix: Option<i64>,
}

/// What the lists say now.
struct Seen {
    /// Entries written later than this are not judged by it.
    sure_before: i64,
    /// Every id that something still lists.
    ids: HashSet<String>,
    running: Vec<Listed>,
    /// Paused, or ended and still on record: their sessions may go on.
    over: Vec<Listed>,
    /// Terminal to block, as the last list a page asked for had it.
    blocks: HashMap<String, String>,
}

/// One mutation. `running`: the terminals that run now.
enum Op {
    Move {
        ask: TermOrderMove,
        /// The rows that no list has brought here yet.
        known: Vec<Listed>,
    },
    MoveBlock(TermOrderBlockMove),
    Automatic(TermOrderAutomatic),
    Started {
        term: String,
        from: String,
        how: Start,
        running: HashSet<String>,
    },
    InPlace {
        term: String,
        of: String,
        /// The terminals that run. No list may have brought `of` here yet.
        known: Vec<Listed>,
    },
    Bound {
        session: String,
        term: String,
        running: HashSet<String>,
    },
    Settle(Seen),
}

/// What a mutation did. `changed` is false for a no-op: no write. `shows`: a page
/// has to read its list again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Applied {
    changed: bool,
    shows: bool,
}

impl Applied {
    const NOTHING: Self = Self {
        changed: false,
        shows: false,
    };
    const QUIET: Self = Self {
        changed: true,
        shows: false,
    };
    const SHOWS: Self = Self {
        changed: true,
        shows: true,
    };
}

impl Doc {
    fn empty() -> Self {
        Self {
            schema: SCHEMA.to_string(),
            rev: 0,
            next: 1,
            chains: Vec::new(),
            blocks: Vec::new(),
            terms: BTreeMap::new(),
            sessions: BTreeMap::new(),
        }
    }

    fn at(&self, chain: u64) -> Option<usize> {
        self.chains.iter().position(|c| c.id == chain)
    }

    fn chain(&self, id: u64) -> Option<&Chain> {
        self.chains.iter().find(|c| c.id == id)
    }

    fn mint(&mut self) -> u64 {
        // A file without the number, or with one that is taken, gives no id twice.
        let used = self.chains.iter().map(|c| c.id).max().unwrap_or(0);
        let id = self.next.max(used + 1);
        self.next = id + 1;
        id
    }

    /// A chain for a terminal that goes on from nobody.
    fn fresh(&mut self, since_unix: i64) -> u64 {
        let id = self.mint();
        self.chains.push(Chain {
            id,
            since_unix,
            block: None,
            hand: false,
        });
        id
    }

    /// A chain next to `origin`, with a place when that one has one.
    fn beside(&mut self, origin: u64, now: i64) -> u64 {
        let Some(at) = self.at(origin) else {
            return self.fresh(now);
        };
        let id = self.mint();
        let copy = Chain {
            id,
            hand: false,
            ..self.chains[at].clone()
        };
        self.chains.insert(at + 1, copy);
        id
    }

    /// The chain of a session, by its own entry or by a terminal that still shows it.
    fn of_session(&self, session: &str) -> Option<u64> {
        let own = self.sessions.get(session).map(|s| s.chain);
        own.or_else(|| {
            let mut terms = self.terms.values();
            let shows = terms.find(|t| t.session.as_deref() == Some(session));
            shows.map(|t| t.chain)
        })
    }

    /// Another terminal than `term` runs in this chain.
    fn in_use(&self, chain: u64, term: &str, running: &HashSet<String>) -> bool {
        let runs =
            |(id, t): (&String, &TermSeat)| t.chain == chain && id != term && running.contains(id);
        self.terms.iter().any(runs)
    }

    fn still(&self) -> HashSet<&str> {
        self.chains
            .iter()
            .filter_map(|c| c.block.as_deref())
            .collect()
    }

    /// Give a terminal of a list its chain. Nothing for one that has one.
    fn enrol(&mut self, row: &Listed, running: &HashSet<String>, now: i64) -> bool {
        if let Some(seat) = self.terms.get(&row.term) {
            let (chain, none_yet) = (seat.chain, seat.session.is_none());
            let Some(session) = row.session.clone().filter(|_| none_yet) else {
                return false;
            };
            // Which chain it gets when another one has the session is said by `bind`,
            // which knows that the session is verified.
            if self.sessions.contains_key(&session) {
                return false;
            }
            self.seat(&row.term, chain, Some(session), now);
            return true;
        }
        let of = row.session.as_deref().and_then(|s| self.of_session(s));
        let chain = match of {
            Some(chain) if self.in_use(chain, &row.term, running) => {
                let copy = self.beside(chain, now);
                // The session keeps the place of its other terminal.
                let entry = TermSeat {
                    chain: copy,
                    session: row.session.clone(),
                    written_unix: now,
                };
                self.terms.insert(row.term.clone(), entry);
                return true;
            }
            Some(chain) => chain,
            None => self.fresh(row.started_unix.unwrap_or(now)),
        };
        self.seat(&row.term, chain, row.session.clone(), now);
        true
    }

    /// `term` is in `chain`, and so is the session in it.
    fn seat(&mut self, term: &str, chain: u64, session: Option<String>, now: i64) {
        if let Some(sid) = &session {
            let entry = SessionSeat {
                chain,
                seen_unix: now,
            };
            self.sessions.insert(sid.clone(), entry);
        }
        let entry = TermSeat {
            chain,
            session,
            written_unix: now,
        };
        self.terms.insert(term.to_string(), entry);
    }

    fn started(
        &mut self,
        term: &str,
        from: &str,
        how: Start,
        running: &HashSet<String>,
        now: i64,
    ) -> bool {
        let from = raw_session(from);
        let Some(origin) = self.of_session(from) else {
            return false;
        };
        let goes_on = how == Start::GoesOn && !self.in_use(origin, term, running);
        let session = goes_on.then(|| from.to_string());
        self.join(term, origin, goes_on, session, now)
    }

    /// `term` is started in place of the terminal `of`, or next to it while that runs.
    fn in_place(&mut self, term: &str, of: &str, known: &[Listed], now: i64) -> bool {
        let running: HashSet<String> = known.iter().map(|k| k.term.clone()).collect();
        if let Some(row) = known.iter().find(|k| k.term == of) {
            self.enrol(row, &running, now);
        }
        let Some(origin) = self.terms.get(of).map(|t| t.chain) else {
            return false;
        };
        let free = !self.in_use(origin, term, &running);
        self.join(term, origin, free, None, now)
    }

    /// One that runs again under its own id has its place. One that a list brought
    /// here a moment before this is known by nothing yet, so it goes too.
    fn has_seat(&self, term: &str) -> bool {
        self.terms.get(term).is_some_and(|t| {
            t.session.is_some() || self.chain(t.chain).is_some_and(|chain| chain.hand)
        })
    }

    /// Put a new terminal into the chain `origin`, or next to it.
    fn join(
        &mut self,
        term: &str,
        origin: u64,
        into: bool,
        session: Option<String>,
        now: i64,
    ) -> bool {
        if self.has_seat(term) {
            return false;
        }
        if into {
            self.seat(term, origin, session, now);
            return true;
        }
        let entry = TermSeat {
            chain: self.beside(origin, now),
            session: None,
            written_unix: now,
        };
        self.terms.insert(term.to_string(), entry);
        true
    }

    /// `session` is verified in `term`. A terminal never moves because something
    /// else was opened in it: only one that nobody placed, and that had no session
    /// before, goes to the place its session brings.
    fn bind(&mut self, session: &str, term: &str, running: &HashSet<String>, now: i64) -> Applied {
        let there = self.terms.get(term).cloned();
        let own = self.sessions.get(session).map(|s| s.chain);
        let Some(there) = there else {
            let Some(own) = own else {
                // The next list says when it started.
                return Applied::NOTHING;
            };
            if self.in_use(own, term, running) {
                let entry = TermSeat {
                    chain: self.beside(own, now),
                    session: Some(session.to_string()),
                    written_unix: now,
                };
                self.terms.insert(term.to_string(), entry);
            } else {
                self.seat(term, own, Some(session.to_string()), now);
            }
            return Applied::SHOWS;
        };
        let known = there.session.as_deref() == Some(session);
        match own {
            Some(own) if own == there.chain => {
                if known {
                    return Applied::NOTHING;
                }
                self.seat(term, own, Some(session.to_string()), now);
                Applied::QUIET
            }
            // The other terminal of this session keeps its place.
            Some(own) if self.in_use(own, term, running) => {
                if known {
                    return Applied::NOTHING;
                }
                if let Some(seat) = self.terms.get_mut(term) {
                    seat.session = Some(session.to_string());
                }
                Applied::QUIET
            }
            Some(own) => {
                let placed = self.chain(there.chain).is_some_and(|c| c.hand);
                let stays = placed || there.session.is_some_and(|other| other != session);
                let chain = if stays { there.chain } else { own };
                self.seat(term, chain, Some(session.to_string()), now);
                if stays {
                    Applied::QUIET
                } else {
                    Applied::SHOWS
                }
            }
            None => {
                self.seat(term, there.chain, Some(session.to_string()), now);
                Applied::QUIET
            }
        }
    }

    /// Put the row `ask.term` where the operator put it. The rows of its list that
    /// have no place get the one they were shown at; those that have one keep it,
    /// whatever the page thought.
    fn arrange(&mut self, ask: &TermOrderMove, known: &[Listed], now: i64) {
        let running: HashSet<String> = known.iter().map(|k| k.term.clone()).collect();
        for row in known {
            self.enrol(row, &running, now);
        }
        let mut shown: Vec<u64> = Vec::with_capacity(ask.rows.len());
        for row in &ask.rows {
            let chain = match self.terms.get(&row.term) {
                Some(seat) => seat.chain,
                None => {
                    let chain = self.fresh(now);
                    self.seat(&row.term, chain, None, now);
                    chain
                }
            };
            shown.push(chain);
        }
        let mut placed: HashSet<u64> = HashSet::new();
        for (row, id) in ask.rows.iter().zip(&shown) {
            let has = self.chain(*id).and_then(|c| c.block.as_ref()) == Some(&row.block);
            if has {
                placed.insert(*id);
            }
        }
        for (i, (row, id)) in ask.rows.iter().zip(&shown).enumerate() {
            if placed.contains(id) {
                continue;
            }
            let before = shown[..i].iter().rev().find(|c| *c != id).copied();
            let next = || shown[i + 1..].iter().find(|c| placed.contains(c)).copied();
            if let Some(chain) = self.take(*id) {
                let chain = Chain {
                    block: Some(row.block.clone()),
                    hand: false,
                    ..chain
                };
                let at = match before {
                    Some(id) => self.at(id).map(|at| at + 1),
                    None => next().and_then(|id| self.at(id)),
                };
                self.insert(at, chain);
            }
            placed.insert(*id);
        }
        let of = |term: &String| {
            let mut rows = ask.rows.iter().zip(&shown);
            rows.find(|(r, _)| &r.term == term).map(|(_, id)| *id)
        };
        let Some(moved) = of(&ask.term) else { return };
        let (to, after) = match (&ask.before, &ask.after) {
            (Some(to), _) => (of(to), 0),
            (None, Some(to)) => (of(to), 1),
            (None, None) => (None, 0),
        };
        let Some(to) = to.filter(|to| *to != moved) else {
            return;
        };
        if let Some(chain) = self.take(moved) {
            let at = self.at(to).map(|at| at + after);
            self.insert(
                at,
                Chain {
                    hand: true,
                    ..chain
                },
            );
        }
    }

    fn take(&mut self, id: u64) -> Option<Chain> {
        self.at(id).map(|at| self.chains.remove(at))
    }

    fn insert(&mut self, at: Option<usize>, chain: Chain) {
        let at = at.unwrap_or(self.chains.len()).min(self.chains.len());
        self.chains.insert(at, chain);
    }

    fn automatic(&mut self, blocks: &[String]) -> bool {
        let mut changed = false;
        for chain in &mut self.chains {
            if chain.block.as_ref().is_some_and(|b| blocks.contains(b)) {
                chain.block = None;
                chain.hand = false;
                changed = true;
            }
        }
        changed
    }

    fn block_at(&self, block: &str) -> Option<usize> {
        self.blocks.iter().position(|b| b.block == block)
    }

    /// Put the block `ask.block` where the operator put it. As with the rows, those
    /// that have no place get the one they were shown at, the others keep theirs.
    fn arrange_blocks(&mut self, ask: &TermOrderBlockMove, now: i64) {
        for (i, block) in ask.blocks.iter().enumerate() {
            if let Some(at) = self.block_at(block) {
                self.blocks[at].seen_unix = now;
                continue;
            }
            let at = match i.checked_sub(1) {
                Some(before) => self.block_at(&ask.blocks[before]).map(|at| at + 1),
                None => ask.blocks.iter().find_map(|b| self.block_at(b)),
            };
            let seat = BlockSeat {
                block: block.clone(),
                seen_unix: now,
            };
            let at = at.unwrap_or(self.blocks.len());
            self.blocks.insert(at, seat);
        }
        let (to, after) = match (&ask.before, &ask.after) {
            (Some(to), _) => (to, 0),
            (None, Some(to)) => (to, 1),
            (None, None) => return,
        };
        if *to == ask.block || self.block_at(to).is_none() {
            return;
        }
        let Some(from) = self.block_at(&ask.block) else {
            return;
        };
        let moved = self.blocks.remove(from);
        let at = self.block_at(to).map(|at| at + after);
        self.blocks.insert(at.unwrap_or(self.blocks.len()), moved);
    }

    /// Those of `blocks` that have no place yet, in the order they get one: at the
    /// end, the named groups first. None while nobody moved a block.
    fn new_blocks<'a>(&self, blocks: impl Iterator<Item = &'a String>) -> BTreeSet<&'a str> {
        if self.blocks.is_empty() {
            return BTreeSet::new();
        }
        let had: HashSet<&str> = self.blocks.iter().map(|b| b.block.as_str()).collect();
        let new = blocks.map(String::as_str).filter(|b| !had.contains(b));
        new.collect()
    }

    /// Learn from a list which blocks there are: a new one goes to the end, for good.
    fn meet_blocks(&mut self, listed: &HashMap<String, String>, now: i64) -> bool {
        let new = self.new_blocks(listed.values());
        let mut changed = !new.is_empty();
        let new: Vec<BlockSeat> = new
            .into_iter()
            .map(|block| BlockSeat {
                block: block.to_string(),
                seen_unix: now,
            })
            .collect();
        let here: HashSet<&str> = listed.values().map(String::as_str).collect();
        for seat in &mut self.blocks {
            if now - seat.seen_unix > SEEN_SECS && here.contains(seat.block.as_str()) {
                seat.seen_unix = now;
                changed = true;
            }
        }
        self.blocks.extend(new);
        changed
    }

    /// Learn from a list: the terminals that are new to it, and which are gone.
    fn settle(&mut self, seen: &Seen, now: i64) -> bool {
        let running: HashSet<String> = seen.running.iter().map(|r| r.term.clone()).collect();
        let mut rows: Vec<&Listed> = seen.running.iter().collect();
        rows.sort_by_key(|r| (r.started_unix.unwrap_or(now), r.term.clone()));
        let mut changed = false;
        for row in &seen.over {
            let session = row.session.as_ref();
            if session.is_some_and(|sid| !self.sessions.contains_key(sid)) {
                changed |= self.enrol(row, &running, now);
            }
        }
        for row in &rows {
            changed |= self.enrol(row, &running, now);
            let session = row.session.as_ref();
            if let Some(s) = session.and_then(|sid| self.sessions.get_mut(sid)) {
                if now - s.seen_unix > SEEN_SECS {
                    s.seen_unix = now;
                    changed = true;
                }
            }
        }
        changed |= self.part(&rows, &running, now);
        // A new terminal of a block that stands still goes to its end, for good.
        let still: HashSet<String> = self.still().into_iter().map(str::to_string).collect();
        for row in &rows {
            let Some(block) = seen.blocks.get(&row.term).filter(|b| still.contains(*b)) else {
                continue;
            };
            let Some(chain) = self.terms.get(&row.term).map(|t| t.chain) else {
                continue;
            };
            if self.chain(chain).and_then(|c| c.block.as_ref()) == Some(block) {
                continue;
            }
            if let Some(chain) = self.take(chain) {
                self.chains.push(Chain {
                    block: Some(block.clone()),
                    hand: false,
                    ..chain
                });
                changed = true;
            }
        }
        changed |= self.meet_blocks(&seen.blocks, now);
        let before = self.terms.len();
        self.terms
            .retain(|id, t| seen.ids.contains(id) || t.written_unix >= seen.sure_before);
        changed || self.terms.len() != before
    }

    /// Of two that run in one chain the later one gets a place next to the first. A
    /// session that runs only in a terminal elsewhere belongs to the place of that
    /// one, so it is found there when it goes on.
    fn part(&mut self, rows: &[&Listed], running: &HashSet<String>, now: i64) -> bool {
        let mut first: HashMap<u64, Option<String>> = HashMap::new();
        let mut changed = false;
        for row in rows {
            let Some(seat) = self.terms.get(&row.term).cloned() else {
                continue;
            };
            let mut chain = seat.chain;
            if let Some(other) = first.get(&chain) {
                let shared = *other == seat.session;
                let copy = self.beside(chain, now);
                if let Some(t) = self.terms.get_mut(&row.term) {
                    t.chain = copy;
                }
                let own = seat.session.as_ref().filter(|_| !shared);
                if let Some(s) = own.and_then(|sid| self.sessions.get_mut(sid)) {
                    s.chain = copy;
                }
                chain = copy;
                changed = true;
            }
            first.insert(chain, seat.session.clone());
            let Some(sid) = seat.session else { continue };
            let Some(at) = self.sessions.get(&sid).map(|s| s.chain) else {
                continue;
            };
            let there = |(id, t): (&String, &TermSeat)| {
                t.chain == at && t.session.as_ref() == Some(&sid) && running.contains(id)
            };
            if at == chain || self.terms.iter().any(there) {
                continue;
            }
            if let Some(s) = self.sessions.get_mut(&sid) {
                s.chain = chain;
                changed = true;
            }
        }
        changed
    }

    /// Forget what is over the limit, and the chains nothing names any more.
    fn trim(&mut self) {
        let over = self.sessions.len().saturating_sub(MAX_SESSIONS);
        if over > 0 {
            let placed: HashSet<u64> = (self.chains.iter())
                .filter(|c| c.block.is_some())
                .map(|c| c.id)
                .collect();
            let mut all: Vec<(bool, i64, String)> = (self.sessions.iter())
                .map(|(sid, s)| (placed.contains(&s.chain), s.seen_unix, sid.clone()))
                .collect();
            all.sort_unstable();
            for (_, _, sid) in all.into_iter().take(over) {
                self.sessions.remove(&sid);
            }
        }
        let over = self.blocks.len().saturating_sub(MAX_BLOCKS);
        if over > 0 {
            let mut all: Vec<(i64, String)> = (self.blocks.iter())
                .map(|b| (b.seen_unix, b.block.clone()))
                .collect();
            all.sort_unstable();
            let gone: HashSet<String> = all.into_iter().take(over).map(|(_, b)| b).collect();
            self.blocks.retain(|b| !gone.contains(&b.block));
        }
        let terms = self.terms.values().map(|t| t.chain);
        let named: BTreeSet<u64> = terms
            .chain(self.sessions.values().map(|s| s.chain))
            .collect();
        self.chains.retain(|c| named.contains(&c.id));
    }

    fn apply(&mut self, op: Op, now: i64) -> Applied {
        match op {
            Op::Move { ask, known } => {
                self.arrange(&ask, &known, now);
                Applied::SHOWS
            }
            Op::MoveBlock(ask) => {
                self.arrange_blocks(&ask, now);
                Applied::SHOWS
            }
            Op::Automatic(ask) => {
                let mut changed = self.automatic(&ask.blocks);
                if ask.by_name == Some(true) && !self.blocks.is_empty() {
                    self.blocks.clear();
                    changed = true;
                }
                match changed {
                    true => Applied::SHOWS,
                    false => Applied::NOTHING,
                }
            }
            Op::Started {
                term,
                from,
                how,
                running,
            } => match self.started(&term, &from, how, &running, now) {
                true => Applied::SHOWS,
                false => Applied::NOTHING,
            },
            Op::InPlace { term, of, known } => match self.in_place(&term, &of, &known, now) {
                true => Applied::SHOWS,
                false => Applied::NOTHING,
            },
            Op::Bound {
                session,
                term,
                running,
            } => self.bind(&session, &term, &running, now),
            Op::Settle(seen) => match self.settle(&seen, now) {
                true => Applied::QUIET,
                false => Applied::NOTHING,
            },
        }
    }
}

fn load_doc(paths: &KbPaths) -> Result<Doc, StoreError> {
    let bytes = match std::fs::read(paths.term_order_file()) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Doc::empty()),
        Err(_) => {
            tracing::warn!("term-order: file unreadable");
            return Err(StoreError::Io);
        }
    };
    // The serde error is dropped on purpose: it could quote a name.
    match serde_json::from_slice::<Doc>(&bytes) {
        Ok(doc) if doc.schema == SCHEMA => Ok(doc),
        _ => {
            tracing::warn!("term-order: file refused (corrupt or unknown schema), left untouched");
            Err(StoreError::Corrupt)
        }
    }
}

fn store(paths: &KbPaths, op: Op, now: i64) -> Result<(Applied, Arc<Doc>), StoreError> {
    let mut doc = load_doc(paths)?;
    let applied = doc.apply(op, now);
    if applied.changed {
        doc.rev += 1;
        doc.trim();
        let bytes = serde_json::to_vec(&doc).map_err(|_| StoreError::Io)?;
        write_private(&paths.term_order_file(), &bytes).map_err(|_| {
            tracing::warn!("term-order: file write failed");
            StoreError::Io
        })?;
    }
    Ok((applied, Arc::new(doc)))
}

/// On [`TerminalState`](super::TerminalState): the daemon-wide lock around every
/// change, the file as it was read or written last, and the block of each terminal
/// as the last list had it.
#[derive(Default)]
pub(crate) struct OrderBook {
    lock: tokio::sync::Mutex<()>,
    /// Set only under `lock`; never held across an `.await`.
    last: std::sync::Mutex<Option<Arc<Doc>>>,
    blocks: std::sync::Mutex<HashMap<String, String>>,
}

impl std::fmt::Debug for OrderBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OrderBook")
    }
}

impl OrderBook {
    fn last(&self) -> Option<Arc<Doc>> {
        self.last.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set(&self, doc: Option<Arc<Doc>>) {
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = doc;
    }

    fn blocks(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.blocks.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Run one mutation to completion in ONE detached task (see [`super::prompts`]).
async fn change(state: &Arc<KbHandles>, op: Op) -> Result<Arc<Doc>, StoreError> {
    let owner = Arc::clone(state);
    let task = tokio::spawn(async move {
        let book = &owner.terminals.order;
        let guard = book.lock.lock().await;
        let paths = Arc::clone(&owner.paths);
        let now = now_unix();
        let joined = tokio::task::spawn_blocking(move || store(&paths, op, now)).await;
        let out = joined.unwrap_or(Err(StoreError::Io));
        match &out {
            Ok((applied, doc)) => {
                book.set(Some(Arc::clone(doc)));
                if applied.shows {
                    let rev = serde_json::json!({ "rev": doc.rev });
                    owner.bus.emit("term.order", rev);
                }
            }
            // What the file says is not known any more.
            Err(_) => book.set(None),
        }
        drop(guard);
        out.map(|(_, doc)| doc)
    });
    task.await.unwrap_or(Err(StoreError::Io))
}

async fn read(state: &KbHandles) -> Result<Arc<Doc>, StoreError> {
    let book = &state.terminals.order;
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

/// The block a row stands in, by the rule of the page (`blockOf` in
/// `web/src/terminal/hub/ownOrder.ts`): its named group when that has a heading,
/// else its project, else the name of its folder. `None`: its folder is not known.
fn block_of(item: &TermItem) -> Option<String> {
    if let Some(id) = item.group.as_deref() {
        if item.group_alone != Some(true) {
            return Some(format!("{GROUP}{id}"));
        }
    }
    let folder = |cwd: &str| {
        let name = cwd.rsplit('/').find(|part| !part.is_empty());
        name.unwrap_or("/").to_string()
    };
    let project = item.project.clone();
    let project = project.or_else(|| item.cwd.as_deref().map(folder))?;
    Some(format!("{PROJECT}{project}"))
}

/// Say of each row of the terminals list where it stands. After the projects and
/// the groups are named: they are what the blocks are made of. An unreadable file
/// says nothing, and the pages order the rows as they did before there was one.
pub(crate) async fn name_rows(state: &KbHandles, items: &mut [TermItem]) {
    let blocks: Vec<Option<String>> = items.iter().map(block_of).collect();
    let noted = items.iter().zip(&blocks);
    let noted = noted.filter_map(|(i, b)| Some((i.id.clone(), b.clone()?)));
    *state.terminals.order.blocks() = noted.collect();
    let doc = read(state).await.ok();
    let still = doc.as_ref().map(|d| d.still()).unwrap_or_default();
    // A block that is new to the file stands at the end already, where the next tick
    // puts it for good.
    let seats = doc.as_ref().map(|d| {
        let new = d.new_blocks(blocks.iter().flatten());
        let had = d.blocks.iter().map(|b| b.block.as_str());
        let all = had.chain(new).zip(0u64..);
        all.map(|(block, at)| (block.to_string(), at)).collect()
    });
    let seats: HashMap<String, u64> = seats.unwrap_or_default();
    // A row whose terminal is not in the file yet is found by the session in it,
    // unless another row has that place.
    let own = |i: &TermItem| doc.as_ref()?.terms.get(&i.id).map(|t| t.chain);
    let mut taken: HashSet<u64> = items.iter().filter_map(own).collect();
    for (item, block) in items.iter_mut().zip(blocks) {
        let mut found = own(item);
        if let (None, Some(doc)) = (found, doc.as_ref()) {
            let ended = item.ended.as_ref();
            let ended = ended.and_then(|e| e.resume.resume_sid.as_deref());
            let session = item.session_id.as_deref().or(ended);
            let session = session.or(item.resume_sid.as_deref());
            let by_session = session.and_then(|s| doc.of_session(raw_session(s)));
            found = by_session.filter(|chain| taken.insert(*chain));
        }
        let at = found.and_then(|id| doc.as_ref()?.at(id));
        let chain = at.and_then(|at| doc.as_ref()?.chains.get(at));
        let has_place = chain.is_some_and(|c| c.block.is_some() && c.block == block);
        // Never what the runner's reply had under these names.
        item.order_fixed = doc
            .as_ref()
            .map(|_| block.as_deref().is_some_and(|b| still.contains(b)));
        item.order_block = block.as_ref().and_then(|b| seats.get(b)).copied();
        item.order_id = chain.map(|c| c.id);
        item.order_since_unix = chain.map(|c| c.since_unix);
        item.order_at = at.filter(|_| has_place).map(|at| at as u64);
    }
}

/// The terminal `term` was started from `session`: it stands where that one did
/// when it goes on with it and nothing else runs there, else next to it. Before
/// the pages hear of the terminal, so its row never jumps. When it cannot be
/// written down the terminal runs all the same, as a new one.
pub(crate) async fn started(state: &Arc<KbHandles>, term: &str, session: &str, how: Start) {
    if !is_valid_term_id(term) {
        return;
    }
    let Ok(doc) = read(state).await else { return };
    if doc.has_seat(term) || doc.of_session(raw_session(session)).is_none() {
        return;
    }
    let op = Op::Started {
        term: term.to_string(),
        from: session.to_string(),
        how,
        running: open_terms::running_ids(state),
    };
    let _ = change(state, op).await;
}

/// The operator started `term` in place of the terminal `of`, or as a copy of it:
/// one without a session has nothing else to be known by. It stands where that one
/// stood, or next to it while it runs.
pub(crate) async fn in_place(state: &Arc<KbHandles>, term: &str, of: &str) {
    if !is_valid_term_id(term) || term == of {
        return;
    }
    let runs = open_terms::running_now(state);
    let op = Op::InPlace {
        term: term.to_string(),
        of: of.to_string(),
        known: runs.iter().map(listed).collect(),
    };
    let _ = change(state, op).await;
}

/// `session` holds `term` now. [`super::groups::bound`] calls this, and every way a
/// session comes to a terminal leads there.
pub(crate) async fn bound(state: &Arc<KbHandles>, session: &str, term: &str) {
    let session = raw_session(session);
    let Ok(doc) = read(state).await else { return };
    let seat = doc.terms.get(term);
    if seat.is_none() && !doc.sessions.contains_key(session) {
        return;
    }
    if seat.is_some_and(|t| t.session.as_deref() == Some(session))
        && doc.sessions.contains_key(session)
    {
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
        running: open_terms::running_ids(state),
    };
    let _ = change(state, op).await;
}

fn listed(term: &OpenTerm) -> Listed {
    let session = term.session_id.as_deref().map(raw_session);
    Listed {
        term: term.id.clone(),
        session: session.map(str::to_string),
        started_unix: term.started_unix,
    }
}

fn recorded(rec: &TermRecord) -> Listed {
    let session = rec.session_id.as_deref().map(raw_session);
    Listed {
        term: rec.term.clone(),
        session: session.map(str::to_string),
        started_unix: rec.started_unix,
    }
}

/// Learn the terminals of the runner's newest list, of `at`, and forget the ones
/// that neither it nor the ledger has. The pause tick brings it.
pub(super) async fn settle(
    state: &Arc<KbHandles>,
    at: i64,
    ids: &HashSet<String>,
    terms: &[OpenTerm],
    fold: &Folded,
) {
    let Ok(doc) = read(state).await else { return };
    let ended = fold.records().filter(|rec: &&TermRecord| rec.is_ended());
    let over: Vec<Listed> = ended.map(recorded).collect();
    let on_record = over.iter().map(|row| row.term.clone());
    let seen = Seen {
        sure_before: at - FRESH_SECS,
        ids: ids.iter().cloned().chain(on_record).collect(),
        running: terms.iter().filter(|t| !t.over).map(listed).collect(),
        over,
        blocks: state.terminals.order.blocks().clone(),
    };
    // Mostly nothing is new: then the file is not touched.
    if Doc::clone(&doc).settle(&seen, now_unix()) {
        let _ = change(state, Op::Settle(seen)).await;
    }
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

fn answered(done: Result<Arc<Doc>, StoreError>) -> Response<Body> {
    let internal = |urn, what| {
        problem(
            urn,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal Server Error",
            what,
        )
    };
    match done {
        Ok(doc) => {
            let answer = TermOrderChanged { rev: doc.rev };
            no_store((StatusCode::OK, axum::Json(answer)).into_response())
        }
        Err(StoreError::Corrupt) => internal(
            ERR_CORRUPT,
            "the file with the order cannot be read; it was left as it is",
        ),
        Err(StoreError::Io) => internal(ERR_IO, "the order could not be read or written"),
    }
}

/// A project is the name of a folder, so it has no `/` but the root's own.
fn is_block(block: &str) -> bool {
    if block.len() > MAX_BLOCK_BYTES || block.chars().any(char::is_control) {
        return false;
    }
    if let Some(id) = block.strip_prefix(GROUP) {
        return is_group_id(id);
    }
    let name = block.strip_prefix(PROJECT);
    name.is_some_and(|n| n == "/" || (!n.is_empty() && !n.contains('/')))
}

/// Why the move of a block cannot be read, or nothing.
fn block_issue(ask: &TermOrderBlockMove) -> Option<&'static str> {
    if ask.blocks.len() < 2 || ask.blocks.len() > MAX_ROWS {
        return Some("name 2 to 500 blocks");
    }
    let mut blocks = HashSet::new();
    for block in &ask.blocks {
        if !is_block(block) {
            return Some("a block is a project or a group");
        }
        if !blocks.insert(block.as_str()) {
            return Some("a block is named twice");
        }
    }
    let to = match (&ask.before, &ask.after) {
        (Some(to), None) | (None, Some(to)) => to,
        _ => return Some("name one of `before` and `after`"),
    };
    if to == &ask.block || !blocks.contains(to.as_str()) || !blocks.contains(ask.block.as_str()) {
        return Some("`block` and the one it goes to must be two of the blocks");
    }
    None
}

/// Why a move cannot be read, or nothing.
fn issue(ask: &TermOrderMove) -> Option<&'static str> {
    if ask.rows.is_empty() || ask.rows.len() > MAX_ROWS {
        return Some("name 1 to 500 rows");
    }
    let mut terms = HashSet::new();
    for row in &ask.rows {
        if !is_valid_term_id(&row.term) || !is_block(&row.block) {
            return Some("a row needs a terminal id and its block");
        }
        if !terms.insert(row.term.as_str()) {
            return Some("a terminal is named twice");
        }
    }
    let to = match (&ask.before, &ask.after) {
        (Some(to), None) | (None, Some(to)) => to,
        _ => return Some("name one of `before` and `after`"),
    };
    if to == &ask.term || !terms.contains(to.as_str()) || !terms.contains(ask.term.as_str()) {
        return Some("`term` and the row it goes to must be two of the rows");
    }
    None
}

/// `POST /api/terms/order` — the operator moves a terminal in its list, or a whole
/// block among the blocks.
pub async fn place(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let ask = match parse_body(&body) {
        Ok(OrderAsk::Row(ask)) => ask,
        Ok(OrderAsk::Block(ask)) => {
            return match block_issue(&ask) {
                Some(why) => bad_request(why),
                None => answered(change(&state, Op::MoveBlock(ask)).await),
            };
        }
        Err(e) => return e,
    };
    if let Some(why) = issue(&ask) {
        return bad_request(why);
    }
    // One that started a moment ago: what the runner's last list said of it.
    let runs = open_terms::running_now(&state);
    let known = runs.iter().map(listed);
    let known = known.filter(|k| ask.rows.iter().any(|r| r.term == k.term));
    let known: Vec<Listed> = known.collect();
    answered(change(&state, Op::Move { ask, known }).await)
}

/// `POST /api/terms/order/automatic` — the rows of these blocks order themselves
/// again, or the blocks stand by name again.
pub async fn automatic(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    let ask: TermOrderAutomatic = match parse_body(&body) {
        Ok(ask) => ask,
        Err(e) => return e,
    };
    let least = usize::from(ask.by_name != Some(true));
    let n = ask.blocks.len();
    if n < least || n > MAX_ROWS || !ask.blocks.iter().all(|b| is_block(b)) {
        return bad_request("name 1 to 500 blocks");
    }
    answered(change(&state, Op::Automatic(ask)).await)
}

#[cfg(test)]
mod tests;
