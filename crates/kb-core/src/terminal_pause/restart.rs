//! `kb-term-restart/1`: one round of opening again what a restart of the machine
//! closed.
//!
//! [`super::open`] says which terminals went with the machine, and the pause
//! ledger keeps their ends. This file keeps what neither has: how each stood when
//! the machine stopped, how far it was opened again, whether its agent was told to
//! go on, and the operator's switch to begin by itself. It is one small file,
//! `<state>/term-restart.json`, synced to the disk before each step, because the
//! step after it may be the one that takes the machine down again.
//!
//! Ids, closed words, times and sizes only: no text of a session, no name and no
//! folder. It is about THIS machine, so it is not packed into a backup.
//!
//! Everything here is pure: what may start, what counts as left, and what a new
//! boot makes of a round that was not finished. The daemon does the starting.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::open::{Boot, OpenSet, OpenTerm};
use crate::paths::KbPaths;
use crate::Result;

/// The schema string; a file with another one is not read.
pub const SCHEMA: &str = "kb-term-restart/1";

/// A round in which nothing is left to do goes away by itself after so long.
const CLOSE_AFTER_SECS: i64 = 86_400;

// (Plain comments below, not doc comments: ts-rs would copy a doc comment into
// the generated TS files.)

// How a terminal stood when the machine stopped. No word: nobody can say.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TermRestartWas {
    Asked,
    Working,
    Command,
    Finished,
}

// How far a terminal came. `failed` has a `why`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TermRestartStep {
    Closed,
    Queued,
    Opening,
    Open,
    Failed,
}

// Why it is not open: its folder is gone, its session is not known, its program
// did not start, its session runs somewhere else, it was open again and ended, or
// something else.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TermRestartWhy {
    Folder,
    Session,
    Program,
    Elsewhere,
    Ended,
    Other,
}

// Whether its agent was told to go on. `unsure`: it was not, or nobody can say.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TermRestartTold {
    Queued,
    Sending,
    Sent,
    Unsure,
}

// Why nothing begins by itself this time, also with the switch on: a start was
// cut off by the last stop, or the machine stopped without a warning after the
// last round that began by itself.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TermRestartHold {
    Unfinished,
    Crashed,
}

/// One terminal of the round.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub step: TermRestartStep,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<TermRestartWhy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<TermRestartTold>,
    /// Its conversation went on since it is back, without kb.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub went_on: bool,
    /// When it was open again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back_unix: Option<i64>,
    /// `was` is the last word: its transcript was read, or cannot be.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub judged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<TermRestartWas>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    // What the note said of it (`OpenTerm`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks: Option<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub beside: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bound: bool,
    /// Its session, tool and folder are the ledger's; this is only whether what
    /// was read is of the same one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// Nothing its transcript got after this was there when the machine stopped.
    pub cut_unix: i64,
    /// `stopped_unix` of the note it is from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_unix: Option<i64>,
}

impl Item {
    fn new(id: &str, note: Option<&OpenTerm>, stopped_unix: Option<i64>, cut_unix: i64) -> Self {
        Self {
            id: id.to_string(),
            step: TermRestartStep::Closed,
            why: None,
            told: None,
            went_on: false,
            back_unix: None,
            judged: false,
            was: None,
            since: None,
            asks: note.and_then(|t| t.asks),
            beside: note.is_some_and(|t| t.beside),
            mem: note.and_then(|t| t.mem),
            bound: note.is_some_and(|t| t.bound),
            session: note.and_then(|t| t.session_id.clone()),
            cut_unix,
            stopped_unix,
        }
    }

    /// In line, or being started.
    pub fn is_under_way(&self) -> bool {
        matches!(
            self.step,
            TermRestartStep::Queued | TermRestartStep::Opening
        )
    }

    /// It can be opened by a press: closed, or a try before did not work.
    pub fn can_open(&self) -> bool {
        matches!(self.step, TermRestartStep::Closed | TermRestartStep::Failed)
    }

    /// Its agent stopped in the middle and nobody told it to go on. One that
    /// asked is never here: "continue" could be taken for a yes.
    pub fn can_go_on(&self) -> bool {
        let stopped = matches!(
            self.was,
            Some(TermRestartWas::Working | TermRestartWas::Command)
        );
        self.step == TermRestartStep::Open && stopped && self.told.is_none() && !self.went_on
    }

    /// It waits for its turn to be told.
    pub fn is_being_told(&self) -> bool {
        matches!(
            self.told,
            Some(TermRestartTold::Queued | TermRestartTold::Sending)
        )
    }

    /// It is open again, whoever did it.
    pub fn is_back(&mut self, now: i64) {
        self.step = TermRestartStep::Open;
        self.why = None;
        self.back_unix.get_or_insert(now);
    }

    /// It is not open after all.
    pub fn did_not_open(&mut self, why: TermRestartWhy) {
        self.step = TermRestartStep::Failed;
        self.why = Some(why);
        self.back_unix = None;
    }
}

/// What one restart closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Round {
    pub boot: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager: Option<String>,
    /// When this boot, or this login, began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_unix: Option<i64>,
    /// When the daemon stopped in order. Without it the machine went down
    /// without a warning, shortly after `seen_unix`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_unix: Option<i64>,
    /// The login ended and the machine ran on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub logout: bool,
    /// When the terminals were last seen.
    pub seen_unix: i64,
    pub items: Vec<Item>,
    /// It began by itself, once.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_done: bool,
    /// The switch went on while this round stood: it is for the next one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_hand: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<TermRestartHold>,
    /// A start was cut off by a stop of the machine.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut_off: bool,
    /// The operator put it away.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
    pub changed_unix: i64,
}

/// What a new round is made from.
pub struct Began<'a> {
    pub note: &'a OpenSet,
    pub boot: &'a Boot,
    pub manager: Option<&'a super::open::Manager>,
    /// The terminals that ended with the machine now.
    pub lost: &'a [String],
    /// Those of the last round that are still closed for the same reason.
    pub still_closed: &'a HashSet<String>,
    pub now: i64,
}

impl Round {
    fn is_of(&self, began: &Began<'_>) -> bool {
        self.boot == began.boot.id && self.manager.as_deref() == began.manager.map(|m| &*m.id)
    }

    fn began(&self) -> bool {
        self.items.iter().any(Item::is_under_way)
    }

    pub fn item(&self, id: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn item_mut(&mut self, id: &str) -> Option<&mut Item> {
        self.items.iter_mut().find(|i| i.id == id)
    }

    /// Whether anything can still be done with it.
    pub fn has_left(&self) -> bool {
        self.items
            .iter()
            .any(|i| i.can_open() || i.is_under_way() || i.can_go_on() || i.is_being_told())
    }

    /// The memory all of them held. `None` when one is not known.
    pub fn mem(&self) -> Option<u64> {
        let all: Option<Vec<u64>> = self.items.iter().map(|i| i.mem).collect();
        all.filter(|all| !all.is_empty())
            .map(|all| all.iter().sum())
    }
}

/// The file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Doc {
    pub schema: String,
    /// Grows with every change, so a page knows when to read again.
    pub rev: u64,
    /// The operator's switch: begin by itself. Off until he turns it on.
    #[serde(default)]
    pub auto: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<Round>,
}

impl Default for Doc {
    fn default() -> Self {
        Self {
            schema: SCHEMA.to_string(),
            rev: 0,
            auto: false,
            round: None,
        }
    }
}

impl Doc {
    /// The round he has not put away.
    pub fn open_round(&self) -> Option<&Round> {
        self.round.as_ref().filter(|r| !r.closed)
    }

    pub fn open_round_mut(&mut self) -> Option<&mut Round> {
        self.round.as_mut().filter(|r| !r.closed)
    }

    /// The machine, or the login, took terminals with it. Said twice, it changes
    /// nothing: what the round has already stays as it is.
    pub fn begin(&mut self, began: &Began<'_>) {
        let last = self.round.take();
        if let Some(mut same) = last.clone().filter(|r| r.is_of(began)) {
            for id in began.lost {
                if same.item(id).is_none() {
                    same.items.push(began.item(id));
                    same.closed = false;
                }
            }
            self.round = Some(same);
            return;
        }
        let logout = began.note.boot == began.boot.id;
        let hold = last.as_ref().and_then(|r| {
            if r.began() || r.cut_off {
                Some(TermRestartHold::Unfinished)
            } else if r.auto_done && began.note.stopped_unix.is_none() && !logout {
                // (A daemon that runs on through a log out does not stop.)
                Some(TermRestartHold::Crashed)
            } else {
                None
            }
        });
        // Those he had not opened yet are still his to open, as they stood then.
        let left = last.iter().filter(|r| !r.closed).flat_map(|r| &r.items);
        let left =
            left.filter(|i| began.still_closed.contains(&i.id) && !began.lost.contains(&i.id));
        let mut items: Vec<Item> = left
            .map(|i| Item {
                step: TermRestartStep::Closed,
                why: None,
                told: None,
                went_on: false,
                back_unix: None,
                ..i.clone()
            })
            .collect();
        items.extend(began.lost.iter().map(|id| began.item(id)));
        if items.is_empty() {
            // Nothing to open: what the last round knew is over with its boot.
            return;
        }
        self.round = Some(Round {
            boot: began.boot.id.clone(),
            manager: began.manager.map(|m| m.id.clone()),
            started_unix: began.started_unix(),
            stopped_unix: began.note.stopped_unix,
            logout,
            seen_unix: began.note.at,
            items,
            auto_done: false,
            by_hand: false,
            hold,
            cut_off: false,
            closed: false,
            changed_unix: began.now,
        });
    }

    /// A daemon has just started: nothing is under way any more. What was being
    /// started is open if it runs, else it waits for a press. A text that was on
    /// its way may have arrived.
    pub fn settle(&mut self, boot: &str, runs: &HashSet<String>, now: i64) {
        let Some(round) = self.round.as_mut() else {
            return;
        };
        if round.boot != boot && round.began() {
            round.cut_off = true;
        }
        for item in &mut round.items {
            if item.is_under_way() {
                item.step = TermRestartStep::Closed;
            }
            if runs.contains(&item.id) && item.can_open() {
                item.is_back(now);
            }
            match item.told {
                Some(TermRestartTold::Queued) => item.told = None,
                Some(TermRestartTold::Sending) => item.told = Some(TermRestartTold::Unsure),
                _ => {}
            }
        }
    }

    /// Put those of `ids` that are closed in line, in that order. `None`: all of
    /// them. An id that is in line already, being opened or open is passed over.
    pub fn line_up(&mut self, ids: Option<&[String]>) -> Vec<String> {
        let Some(round) = self.open_round_mut() else {
            return Vec::new();
        };
        let known: Vec<String> = match ids {
            Some(ids) => ids.to_vec(),
            // What failed once is tried again only when he names it.
            None => {
                let closed = round
                    .items
                    .iter()
                    .filter(|i| i.step == TermRestartStep::Closed);
                closed.map(|i| i.id.clone()).collect()
            }
        };
        let mut new = Vec::new();
        for id in known {
            if let Some(item) = round.item_mut(&id).filter(|i| i.can_open()) {
                item.step = TermRestartStep::Queued;
                item.why = None;
                new.push(id);
            }
        }
        new
    }

    /// The same for being told to go on. `held` are the ones that go on by
    /// themselves.
    pub fn line_up_to_go_on(
        &mut self,
        ids: Option<&[String]>,
        held: &HashSet<String>,
    ) -> Vec<String> {
        let Some(round) = self.open_round_mut() else {
            return Vec::new();
        };
        let named = |id: &String| ids.is_none_or(|ids| ids.contains(id));
        let mut new = Vec::new();
        for item in &mut round.items {
            if named(&item.id) && item.can_go_on() && !held.contains(&item.id) {
                item.told = Some(TermRestartTold::Queued);
                new.push(item.id.clone());
            }
        }
        new
    }

    /// The operator's switch. Turned on, it starts nothing that stands there now.
    pub fn set_auto(&mut self, on: bool) {
        if on && !self.auto {
            if let Some(round) = self.open_round_mut() {
                round.by_hand = true;
            }
        }
        self.auto = on;
    }

    /// The switch is on, and this round has not begun by itself yet.
    pub fn may_begin_alone(&self) -> bool {
        self.auto
            && self
                .open_round()
                .is_some_and(|r| !r.auto_done && !r.by_hand && r.hold.is_none())
    }

    /// Close a round that has had nothing left to do for a day.
    pub fn tidy(&mut self, now: i64) {
        if let Some(round) = self.open_round_mut() {
            if !round.has_left() && now - round.changed_unix >= CLOSE_AFTER_SECS {
                round.closed = true;
            }
        }
    }

    /// `Ok(None)`: there is none. `Err`: it cannot be read, so nothing begins by
    /// itself and what the ledger says is all there is.
    pub fn load(paths: &KbPaths) -> Result<Option<Self>> {
        let odd = |e: String| crate::Error::BadRequest(format!("term-restart-decode: {e}"));
        let bytes = match std::fs::read(paths.term_restart_file()) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let doc: Doc = serde_json::from_slice(&bytes).map_err(|e| odd(e.to_string()))?;
        if doc.schema != SCHEMA {
            return Err(odd(doc.schema));
        }
        Ok(Some(doc))
    }

    /// Replace the file whole, and wait until it is on the disk.
    pub fn store(&self, paths: &KbPaths) -> Result<()> {
        let bytes = serde_json::to_vec(self)
            .map_err(|e| crate::Error::BadRequest(format!("term-restart-encode: {e}")))?;
        crate::fsx::write_atomic_private_synced(&paths.term_restart_file(), &bytes)
    }
}

impl Began<'_> {
    fn started_unix(&self) -> Option<i64> {
        if self.note.boot == self.boot.id {
            self.manager.and_then(|m| m.since_unix)
        } else {
            self.boot.at_unix
        }
    }

    fn item(&self, id: &str) -> Item {
        let began = self.started_unix().unwrap_or(self.now);
        let cut = began.max(self.note.at);
        Item::new(id, self.note.get(id), self.note.stopped_unix, cut)
    }
}

#[cfg(test)]
mod tests {
    use super::super::open::Manager;
    use super::*;
    use TermRestartStep as Step;
    use TermRestartWas as Was;

    fn boot(id: &str) -> Boot {
        Boot {
            id: id.to_string(),
            at_unix: Some(2_000),
        }
    }

    fn note(boot: &str, stopped: Option<i64>, ids: &[&str]) -> OpenSet {
        let term = |id: &&str| OpenTerm {
            id: id.to_string(),
            session_id: Some(format!("s-{id}")),
            mem: Some(300),
            bound: true,
            ..OpenTerm::default()
        };
        let mut set = OpenSet::new(boot, 1_000, ids.iter().map(term).collect());
        set.stopped_unix = stopped;
        set
    }

    fn begin(doc: &mut Doc, note: &OpenSet, boot: &Boot, lost: &[&str], still: &[&str]) {
        let lost: Vec<String> = lost.iter().map(|s| s.to_string()).collect();
        doc.begin(&Began {
            note,
            boot,
            manager: None,
            lost: &lost,
            still_closed: &still.iter().map(|s| s.to_string()).collect(),
            now: 2_100,
        });
    }

    fn after_a_restart() -> Doc {
        let mut doc = Doc::default();
        let note = note("b1", Some(1_000), &["a", "b", "c"]);
        begin(&mut doc, &note, &boot("b2"), &["a", "b", "c"], &[]);
        doc
    }

    fn step(doc: &Doc, id: &str) -> Step {
        doc.round.as_ref().unwrap().item(id).unwrap().step
    }

    #[test]
    fn a_round_names_what_the_machine_closed_and_starts_nothing() {
        let doc = after_a_restart();
        let round = doc.open_round().unwrap();
        assert!(round
            .items
            .iter()
            .all(|i| i.step == Step::Closed && i.bound));
        assert_eq!(round.items[0].cut_unix, 2_000, "nothing after the boot");
        assert_eq!((round.stopped_unix, round.seen_unix), (Some(1_000), 1_000));
        assert_eq!(round.mem(), Some(900));
        assert!(!doc.auto && !doc.may_begin_alone(), "off at first");
        // The daemon could not write the ledger and says it again.
        let mut again = doc.clone();
        let note = note("b1", Some(1_000), &["a", "b", "c"]);
        begin(&mut again, &note, &boot("b2"), &["a", "b", "c"], &[]);
        assert_eq!(again, doc);
    }

    #[test]
    fn one_line_for_all_and_nothing_twice() {
        let mut doc = after_a_restart();
        let one = |id: &str| vec![id.to_string()];
        assert_eq!(doc.line_up(Some(&one("b"))), ["b"]);
        assert_eq!(doc.line_up(None), ["a", "c"]);
        assert!(doc.line_up(None).is_empty(), "all are in line");
        assert!(doc.line_up(Some(&one("b"))).is_empty());
        let round = doc.open_round_mut().unwrap();
        round.item_mut("a").unwrap().is_back(3_000);
        round.item_mut("b").unwrap().step = Step::Opening;
        round
            .item_mut("c")
            .unwrap()
            .did_not_open(TermRestartWhy::Folder);
        assert!(doc.line_up(Some(&one("a"))).is_empty(), "it is open");
        assert!(doc.line_up(Some(&one("b"))).is_empty(), "it is starting");
        assert!(doc.line_up(None).is_empty(), "what failed is not in `all`");
        assert_eq!(doc.line_up(Some(&one("c"))), ["c"], "a press tries again");
        assert!(doc.line_up(Some(&one("nobody"))).is_empty());
    }

    #[test]
    fn only_what_stopped_in_the_middle_can_go_on_and_once() {
        let mut doc = after_a_restart();
        let round = doc.open_round_mut().unwrap();
        for (i, was) in [Was::Working, Was::Asked, Was::Command].iter().enumerate() {
            round.items[i].was = Some(*was);
            round.items[i].is_back(3_000);
        }
        round.items[2].went_on = true;
        let nobody = HashSet::new();
        let held = HashSet::from(["a".to_string()]);
        assert!(doc.line_up_to_go_on(None, &held).is_empty());
        assert_eq!(doc.line_up_to_go_on(None, &nobody), ["a"]);
        assert!(doc.line_up_to_go_on(None, &nobody).is_empty(), "once");
        // A closed one has nobody to tell.
        let mut doc = after_a_restart();
        doc.open_round_mut().unwrap().items[0].was = Some(Was::Working);
        assert!(doc.line_up_to_go_on(None, &nobody).is_empty());
    }

    #[test]
    fn a_daemon_that_starts_in_the_middle_waits_for_a_press() {
        let mut doc = after_a_restart();
        doc.line_up(None);
        let round = doc.open_round_mut().unwrap();
        round.item_mut("a").unwrap().step = Step::Opening;
        let c = round.item_mut("c").unwrap();
        c.is_back(3_000);
        c.told = Some(TermRestartTold::Sending);
        doc.settle("b2", &HashSet::from(["a".to_string()]), 3_100);
        assert_eq!(step(&doc, "a"), Step::Open, "it runs");
        assert_eq!(step(&doc, "b"), Step::Closed);
        let c = doc.round.as_ref().unwrap().item("c").unwrap().clone();
        assert_eq!(c.told, Some(TermRestartTold::Unsure), "never sent again");
        assert!(!doc.round.as_ref().unwrap().cut_off, "the machine ran on");
    }

    #[test]
    fn a_start_that_took_the_machine_down_is_not_repeated_by_itself() {
        let ids = ["a", "b", "c"];
        for settled in [false, true] {
            let mut doc = after_a_restart();
            doc.auto = true;
            assert!(doc.may_begin_alone());
            doc.line_up(None);
            let round = doc.open_round_mut().unwrap();
            round.auto_done = true;
            round.item_mut("a").unwrap().step = Step::Opening;
            assert!(!doc.may_begin_alone(), "once for each start");
            if settled {
                doc.settle("b3", &HashSet::new(), 4_000);
            }
            begin(&mut doc, &note("b2", None, &[]), &boot("b3"), &[], &ids);
            let round = doc.open_round().unwrap();
            assert_eq!(round.items.len(), 3, "they are still his to open");
            assert_eq!(round.hold, Some(TermRestartHold::Unfinished));
            assert!(!doc.may_begin_alone());
            assert_eq!(doc.line_up(None).len(), 3, "a press opens them");
        }
    }

    #[test]
    fn the_switch_is_for_the_next_restart_not_for_what_stands_there_now() {
        let mut doc = after_a_restart();
        doc.set_auto(true);
        assert!(doc.auto && !doc.may_begin_alone());
        // Said again, it is still not a press.
        doc.set_auto(true);
        assert!(!doc.may_begin_alone());
        let note = note("b2", None, &["d"]);
        begin(&mut doc, &note, &boot("b3"), &["d"], &[]);
        assert_eq!(doc.open_round().unwrap().hold, None, "it began nothing");
        assert!(doc.may_begin_alone());
        doc.set_auto(false);
        assert!(!doc.may_begin_alone());
    }

    #[test]
    fn a_hard_stop_after_a_round_that_began_alone_waits_for_a_press() {
        for (stopped, hold) in [(None, Some(TermRestartHold::Crashed)), (Some(1_000), None)] {
            let mut doc = after_a_restart();
            doc.auto = true;
            let round = doc.open_round_mut().unwrap();
            round.auto_done = true;
            round.items.iter_mut().for_each(|i| i.is_back(3_000));
            let note = note("b2", stopped, &["a", "b"]);
            begin(&mut doc, &note, &boot("b3"), &["a", "b"], &[]);
            let round = doc.open_round().unwrap();
            assert_eq!((round.hold, round.items.len()), (hold, 2));
            assert_eq!(doc.may_begin_alone(), hold.is_none());
        }
    }

    /// The machine ran on, so nothing was taken down by what began by itself.
    #[test]
    fn a_log_out_is_not_a_crash() {
        let mut doc = after_a_restart();
        doc.auto = true;
        let round = doc.open_round_mut().unwrap();
        assert!(!round.logout);
        round.auto_done = true;
        round.items.iter_mut().for_each(|i| i.is_back(3_000));
        let next_login = Manager {
            id: "912:9120".to_string(),
            since_unix: Some(5_000),
        };
        doc.begin(&Began {
            note: &note("b2", None, &["a"]),
            boot: &boot("b2"),
            manager: Some(&next_login),
            lost: &["a".to_string()],
            still_closed: &HashSet::new(),
            now: 5_100,
        });
        let round = doc.open_round().unwrap();
        assert_eq!((round.logout, round.hold), (true, None));
        assert_eq!(round.started_unix, Some(5_000));
        assert!(doc.may_begin_alone());
    }

    #[test]
    fn what_he_put_away_does_not_come_back_and_an_old_one_goes() {
        let mut doc = after_a_restart();
        doc.round.as_mut().unwrap().closed = true;
        assert!(doc.line_up(None).is_empty());
        let note = note("b2", Some(1), &["d"]);
        begin(&mut doc, &note, &boot("b3"), &["d"], &["a", "b", "c", "d"]);
        assert_eq!(doc.open_round().unwrap().items.len(), 1);
        doc.tidy(2_100 + CLOSE_AFTER_SECS);
        assert!(doc.open_round().is_some(), "one is still closed");
        doc.open_round_mut().unwrap().items[0].is_back(2_200);
        doc.tidy(2_100 + CLOSE_AFTER_SECS - 1);
        assert!(doc.open_round().is_some());
        doc.tidy(2_100 + CLOSE_AFTER_SECS);
        assert!(doc.open_round().is_none());
    }

    #[test]
    fn a_file_that_cannot_be_read_is_told_from_none() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke");
        assert!(Doc::load(&paths).unwrap().is_none());
        let doc = after_a_restart();
        doc.store(&paths).unwrap();
        assert_eq!(Doc::load(&paths).unwrap(), Some(doc));
        std::fs::write(
            paths.term_restart_file(),
            br#"{"schema":"other/9","rev":1}"#,
        )
        .unwrap();
        assert!(Doc::load(&paths).is_err());
    }
}
