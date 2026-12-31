//! The open questions of one session, as the live registry keeps them.
//!
//! A question begins by an event only (a `blocked` beat), has one number and
//! one start time for its whole life, and a later notification of the same one
//! only confirms it. It ends by the first of: an event that names it or the end
//! of its thread's turn, the daemon's own decision, or the screen of a verified
//! terminal ([`crate::terminal::asks`]). Silence never ends one.
//!
//! One exception to "an event only": after a restart of the daemon the event of a
//! question that still waits is lost, and the program itself is asked
//! ([`crate::terminal::after_start`]). A question known that way ([`Recorded`])
//! has no name and no words. It stands for as long as the program says so, or
//! until one of the three ends above.
//!
//! The row's `blocked`, `request`, `blocked_tool`, `detail_reason` and
//! `blocked_since_unix` are copies of the question that is SHOWN: the one the
//! prompt on the screen says, else the oldest. All of this lives in memory and
//! dies with its row; none of its text rides an event or a log.

use kb_core::sessions::live::{
    BackgroundCounts, BlockedRequest, Holder, REQUEST_SUMMARY_MAX_CHARS,
};

use crate::live_registry::{BlockEffect, LiveRow};

/// Most open questions kept for one session; the oldest gives way.
pub const OPEN_ASKS_CAP: usize = 8;
/// How long an answered question is remembered, so that a report which its own
/// answer overtook does not raise it again.
const CLOSED_KEEP_MS: i64 = 10_000;
const CLOSED_CAP: usize = 32;

/// The agent of a question that only the program's own record tells of: it does
/// not say which one asks. No hook sends this name.
const SOME_AGENT: &str = "?";
/// A report by its hook of a question already known from the record: the dialog
/// opens at most this long after the hook.
const SAME_ASK_MS: i64 = 5_000;
/// The record may be this much behind an answer.
const RECORD_LAG_MS: i64 = 2_000;

/// What a question known from the program's own record stands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recorded {
    /// Since when the program waits, as it says. Another time is another
    /// question.
    pub since_ms: i64,
    /// The last look at which it still said so.
    pub seen_ms: i64,
}

/// One question that waits for the person.
#[derive(Clone, PartialEq)]
pub struct OpenAsk {
    /// Numbered per session, never reused while its row lives.
    pub id: u64,
    /// The subagent that asks; empty for the main thread.
    pub agent: String,
    /// Names the call that asks, when the hook could.
    pub call: Option<String>,
    pub tool: Option<String>,
    pub request: Option<BlockedRequest>,
    pub reason: Option<String>,
    pub since_unix: i64,
    /// When its hook started.
    pub at_ms: i64,
    /// When the daemon heard of it: a look at the screen that began before
    /// proves nothing about it.
    pub heard_ms: i64,
    pub seen_on_screen: bool,
    /// Set when no event told of it, see [`Recorded`].
    pub recorded: Option<Recorded>,
}

impl std::fmt::Debug for OpenAsk {
    // Not its text.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAsk")
            .field("id", &self.id)
            .field("since_unix", &self.since_unix)
            .field("seen_on_screen", &self.seen_on_screen)
            .finish_non_exhaustive()
    }
}

/// A request the daemon itself holds, to find the question it is about.
#[derive(Clone, PartialEq, Default)]
pub struct AskKey {
    pub call: Option<String>,
    pub tool: String,
    /// What the call would do, as the card shows it. `None` compares the tool
    /// alone.
    pub args: Option<String>,
}

impl std::fmt::Debug for AskKey {
    // Not its text.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AskKey")
            .field("call", &self.call.is_some())
            .finish_non_exhaustive()
    }
}

/// `text` without its whitespace: hooks flatten a line in their own ways.
fn bare(text: &str) -> String {
    text.split_whitespace().collect()
}

impl AskKey {
    /// Whether `q` is the question of this request: by the call when both name
    /// one, else by the tool and what was reported of it. A report that says
    /// nothing can be about anything.
    pub fn is_of(&self, q: &OpenAsk) -> bool {
        // What the daemon decides has no dialog, and only of one that is open
        // does the record tell.
        if q.recorded.is_some() {
            return false;
        }
        if let (Some(a), Some(b)) = (&self.call, &q.call) {
            return a == b;
        }
        let request = q.request.as_ref();
        let tool = request.and_then(|r| r.tool.as_ref()).or(q.tool.as_ref());
        if tool.is_some_and(|t| *t != self.tool) {
            return false;
        }
        let (Some(said), Some(args)) = (request.and_then(|r| r.summary.as_deref()), &self.args)
        else {
            return true;
        };
        let head = said.strip_suffix('\u{2026}');
        let cut = head.is_some() || said.chars().count() >= REQUEST_SUMMARY_MAX_CHARS;
        let want = bare(head.unwrap_or(said));
        let all = bare(args);
        if matches!(self.tool.as_str(), "Bash" | "bash") {
            let first = args.lines().map(bare).find(|l| !l.is_empty());
            return first.as_ref() == Some(&want) || all == want || (cut && all.starts_with(&want));
        }
        // The card of any other tool words its input in its own way.
        let known = matches!(self.tool.as_str(), "Write" | "Edit" | "Read" | "MultiEdit");
        !known || all.contains(&want)
    }
}

/// What a beat says of the open questions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskAct {
    /// Nothing: a sign of life.
    Keep,
    /// A question was asked.
    Raise,
    /// The notification that follows a question, which may have been heard of.
    Confirm,
    /// The question of one call is over.
    CloseCall,
    /// Every question of one agent is over.
    CloseAgent,
    /// A turn of the main thread ended or began.
    CloseMain,
    CloseAll,
}

/// [`AskAct`] with what it is about. Input of a beat only: the stored row has
/// none.
#[derive(Debug, Clone, PartialEq)]
pub struct AskBeat {
    pub act: AskAct,
    pub agent: String,
    pub call: Option<String>,
    pub at_ms: i64,
    /// `at_ms` came from the hook; without it, it is a whole second.
    pub exact: bool,
    pub heard_ms: i64,
    /// Whether a person stopped the turn: `None` says nothing of it.
    pub stopped: Option<bool>,
}

impl AskBeat {
    /// What a caller that names no act means by `effect`.
    fn of_effect(effect: BlockEffect, row: &LiveRow, now_unix: i64) -> Self {
        AskBeat {
            act: match effect {
                BlockEffect::Set if row.request.is_some() => AskAct::Raise,
                BlockEffect::Set => AskAct::Confirm,
                BlockEffect::Keep => AskAct::Keep,
                BlockEffect::Clear => AskAct::CloseAll,
            },
            agent: String::new(),
            call: None,
            at_ms: row.last_activity_unix.saturating_mul(1000),
            exact: false,
            heard_ms: now_unix.saturating_mul(1000),
            stopped: Some(false),
        }
    }
}

/// Which questions a proof or a decision of the daemon closes.
#[derive(Debug, Clone)]
pub enum AskWhich {
    All,
    Ids(Vec<u64>),
    /// The one a request of the daemon is about. Remembered even when no
    /// question is open yet: its report may still be on the way.
    Of(AskKey),
}

#[derive(Debug, Clone)]
enum ClosedBy {
    /// One call of one agent.
    Call {
        agent: String,
        call: String,
    },
    Key(AskKey),
    /// A question without a name: only a late notification can mean it.
    Unnamed,
}

#[derive(Debug, Clone)]
struct ClosedAsk {
    by: ClosedBy,
    at_ms: i64,
    kept_ms: i64,
}

/// How the main thread stood when a subagent's question took its row.
#[derive(Debug, Clone, PartialEq)]
struct Rest {
    background: Option<BackgroundCounts>,
    background_known: bool,
    since_unix: i64,
    /// A person had stopped its turn: the question of a background agent does
    /// not make that an ordinary end.
    stopped: bool,
}

/// What a page is told of the questions: a change of it is an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AsksMark {
    shown: Option<u64>,
    more: usize,
    unsure: bool,
    stopped: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Asks {
    open: Vec<OpenAsk>,
    closed: Vec<ClosedAsk>,
    last_id: u64,
    /// The one the prompt on the screen says.
    on_screen: Option<u64>,
    unsure: bool,
    stopped: bool,
    rest: Option<Rest>,
    /// On input: what this beat says. Always `None` on a stored row.
    pub beat: Option<AskBeat>,
}

impl Asks {
    /// The input of a beat.
    pub fn of_beat(beat: AskBeat) -> Self {
        Asks {
            beat: Some(beat),
            ..Asks::default()
        }
    }

    /// Oldest first.
    pub fn open(&self) -> &[OpenAsk] {
        &self.open
    }

    /// kb cannot see whether the shown question still waits.
    pub fn unsure(&self) -> bool {
        self.unsure
    }

    /// The person stopped the last turn, and nothing began since.
    pub fn stopped(&self) -> bool {
        self.stopped
    }

    pub fn shown(&self) -> Option<&OpenAsk> {
        let said = |q: &&OpenAsk| Some(q.id) == self.on_screen;
        self.open.iter().find(said).or(self.open.first())
    }

    /// The open questions besides the shown one.
    pub fn more(&self) -> usize {
        self.open.len().saturating_sub(1)
    }

    pub(crate) fn mark(&self) -> AsksMark {
        AsksMark {
            shown: self.shown().map(|q| q.id),
            more: self.more(),
            unsure: self.unsure,
            stopped: self.stopped,
        }
    }

    /// Put the shown question on `row`.
    fn show_on(&self, row: &mut LiveRow) {
        let shown = self.shown();
        row.blocked = shown.is_some();
        row.detail_reason = shown.and_then(|q| q.reason.clone());
        row.blocked_tool = shown.and_then(|q| q.tool.clone());
        row.blocked_since_unix = shown.map(|q| q.since_unix);
        row.request = shown.and_then(|q| q.request.clone());
    }

    fn remember(&mut self, by: ClosedBy, at_ms: i64, now_ms: i64) {
        self.closed.retain(|c| now_ms - c.kept_ms < CLOSED_KEEP_MS);
        if self.closed.len() >= CLOSED_CAP {
            self.closed.remove(0);
        }
        self.closed.push(ClosedAsk {
            by,
            at_ms,
            kept_ms: now_ms,
        });
    }

    /// Whether the answer of what `beat` reports was heard before the report.
    fn overtaken(&self, beat: &AskBeat, q: &OpenAsk) -> bool {
        self.closed.iter().any(|c| {
            beat.heard_ms - c.kept_ms < CLOSED_KEEP_MS
                && beat.at_ms <= c.at_ms
                && match &c.by {
                    ClosedBy::Call { agent, call } => {
                        (*agent == q.agent && Some(call) == q.call.as_ref())
                            || (beat.act == AskAct::Confirm && beat.exact && q.call.is_none())
                    }
                    ClosedBy::Key(key) => match beat.act {
                        AskAct::Confirm if q.call.is_none() => beat.exact,
                        _ => key.is_of(q),
                    },
                    ClosedBy::Unnamed => beat.act == AskAct::Confirm && beat.exact,
                }
        })
    }

    /// Remember that `over` were answered at `at_ms`.
    fn answered(&mut self, over: &[OpenAsk], at_ms: i64, now_ms: i64) {
        // What no event told of has no late report to hold back.
        for q in over.iter().filter(|q| q.recorded.is_none()) {
            let by = match &q.call {
                Some(call) => ClosedBy::Call {
                    agent: q.agent.clone(),
                    call: call.clone(),
                },
                None => ClosedBy::Unnamed,
            };
            self.remember(by, at_ms, now_ms);
        }
    }

    /// Take every question `ends` says is over.
    fn take(&mut self, ends: impl Fn(&OpenAsk) -> bool) -> Vec<OpenAsk> {
        let (over, open) = std::mem::take(&mut self.open).into_iter().partition(ends);
        self.open = open;
        over
    }

    fn raise(&mut self, mut q: OpenAsk) {
        // One agent asks one thing at a time under one name. The same words are
        // the same question; other words are the one that came after it. A hook
        // that names no call reports only its newest question.
        let same = self
            .open
            .iter()
            .position(|o| o.agent == q.agent && o.call == q.call);
        if let Some(at) = same {
            let words = |r: &Option<BlockedRequest>| r.as_ref().map(BlockedRequest::fingerprint);
            let old = &mut self.open[at];
            if q.request.is_none() || words(&old.request) == words(&q.request) {
                // It may be the same call once more: what was seen or ended
                // before this report says nothing of it.
                old.heard_ms = old.heard_ms.max(q.heard_ms);
                old.at_ms = old.at_ms.max(q.at_ms);
                return;
            }
            // Never the start of the one it replaces, see below.
            let before = self.open.remove(at).since_unix;
            q.since_unix = q.since_unix.max(before + 1);
        }
        // The start is what tells two questions apart for a page and a device,
        // and two agents can ask in one second.
        while self.open.iter().any(|o| o.since_unix == q.since_unix) {
            q.since_unix += 1;
        }
        // The hook's own report of what the record told of: that one names it.
        if q.recorded.is_none() {
            let same = |r: Recorded| (r.since_ms - q.at_ms).abs() < SAME_ASK_MS;
            self.open.retain(|o| !o.recorded.is_some_and(same));
        }
        // A bare notification was about a question that names itself now.
        if q.request.is_some() {
            self.open
                .retain(|o| o.call.is_some() || o.request.is_some());
        }
        if self.open.len() >= OPEN_ASKS_CAP {
            self.open.remove(0);
        }
        self.last_id += 1;
        q.id = self.last_id;
        self.unsure = false;
        self.open.push(q);
    }

    /// One beat: `row` carries what the beat said, `old` is the row it
    /// replaces. `reads_screen`: the session is in a terminal whose screen can
    /// close a question, so a subagent's outlives the turn of the main thread.
    pub(crate) fn hear(
        old: Option<&LiveRow>,
        row: &mut LiveRow,
        effect: BlockEffect,
        now_unix: i64,
        reads_screen: bool,
    ) {
        let beat = row
            .asks
            .beat
            .take()
            .unwrap_or_else(|| AskBeat::of_effect(effect, row, now_unix));
        let mut asks = old.map(|o| o.asks.clone()).unwrap_or_default();
        let rested = old.filter(|o| o.holder == Holder::Human).map(|o| Rest {
            background: o.background,
            background_known: o.background_known,
            since_unix: o.last_activity_unix,
            stopped: o.asks.stopped,
        });
        // A subagent's beat about nothing that is open says nothing new of the
        // main thread either.
        let mut idle = false;
        let mut stopped = beat.stopped;
        match beat.act {
            AskAct::Keep => {}
            AskAct::Raise | AskAct::Confirm => {
                let q = OpenAsk {
                    id: 0,
                    agent: beat.agent.clone(),
                    call: beat.call.clone(),
                    tool: row.blocked_tool.take(),
                    request: row.request.take(),
                    reason: row.detail_reason.take(),
                    since_unix: row.last_activity_unix,
                    at_ms: beat.at_ms,
                    heard_ms: beat.heard_ms,
                    seen_on_screen: false,
                    recorded: None,
                };
                if asks.overtaken(&beat, &q) {
                    idle = !beat.agent.is_empty() || beat.act == AskAct::Confirm;
                    stopped = None;
                } else if beat.act == AskAct::Raise || asks.open.is_empty() {
                    if beat.agent.is_empty() {
                        asks.rest = None;
                    } else if rested.is_some() {
                        asks.rest = rested.clone();
                    }
                    asks.raise(q);
                }
            }
            AskAct::CloseCall | AskAct::CloseAgent => {
                let over = asks.take(|q| {
                    q.agent == beat.agent
                        && q.at_ms <= beat.at_ms
                        && (beat.act == AskAct::CloseAgent || q.call == beat.call)
                });
                idle = over.is_empty() && !beat.agent.is_empty();
                asks.answered(&over, beat.at_ms, beat.heard_ms);
                // Its question may still be on the way.
                if let (AskAct::CloseCall, Some(call)) = (beat.act, beat.call.clone()) {
                    let agent = beat.agent.clone();
                    let by = ClosedBy::Call { agent, call };
                    asks.remember(by, beat.at_ms, beat.heard_ms);
                }
            }
            AskAct::CloseMain | AskAct::CloseAll => {
                let main_alone = beat.act == AskAct::CloseMain && reads_screen;
                let over = asks.take(|q| !main_alone || q.agent.is_empty());
                asks.answered(&over, beat.at_ms, beat.heard_ms);
                asks.rest = None;
            }
        }
        if let Some(stopped) = stopped {
            asks.stopped = stopped;
        }
        let main_rests = row.holder == Holder::Human;
        if main_rests && !asks.open.is_empty() {
            // The main thread's turn is over and a subagent still asks: the row
            // stays the agent's until that is answered.
            asks.rest = Some(Rest {
                background: row.background.take(),
                background_known: std::mem::take(&mut row.background_known),
                since_unix: row.last_activity_unix,
                stopped: asks.stopped,
            });
            row.holder = Holder::Agent;
        } else if row.holder == Holder::Agent && asks.open.is_empty() {
            if let Some(rest) = asks.rest.take().or(rested.filter(|_| idle)) {
                asks.stopped = rest.stopped;
                rest.restore(row);
            }
        }
        asks.tidy();
        asks.show_on(row);
        row.asks = asks;
    }

    fn tidy(&mut self) {
        if self.open.is_empty() {
            self.unsure = false;
            self.rest = None;
        }
        if !self.open.iter().any(|q| Some(q.id) == self.on_screen) {
            self.on_screen = None;
        }
    }

    /// The question that only the program's record tells of, if one is open.
    pub fn recorded(&self) -> Option<(u64, Recorded)> {
        let mut open = self.open.iter();
        open.find_map(|q| Some((q.id, q.recorded?)))
    }

    /// The program still says at `seen_ms` that it waits.
    pub(crate) fn confirm(row: &mut LiveRow, seen_ms: i64) {
        for r in row.asks.open.iter_mut().filter_map(|q| q.recorded.as_mut()) {
            r.seen_ms = r.seen_ms.max(seen_ms);
        }
        row.asks.unsure = false;
    }

    /// The program says that it waits for the person, and no event told of it.
    /// False, and nothing changes, when a question is open already, or when one
    /// was answered so late that this look may still have seen it.
    pub(crate) fn recall(
        row: &mut LiveRow,
        request: BlockedRequest,
        recorded: Recorded,
        now_ms: i64,
    ) -> bool {
        let late = |c: &ClosedAsk| c.kept_ms + RECORD_LAG_MS >= recorded.seen_ms;
        if !row.asks.open.is_empty() || row.asks.closed.iter().any(late) {
            return false;
        }
        let mut asks = std::mem::take(&mut row.asks);
        if row.holder == Holder::Human {
            asks.rest = Some(Rest {
                background: row.background.take(),
                background_known: std::mem::take(&mut row.background_known),
                since_unix: row.last_activity_unix,
                stopped: asks.stopped,
            });
            row.holder = Holder::Agent;
        }
        asks.raise(OpenAsk {
            id: 0,
            agent: SOME_AGENT.to_string(),
            call: None,
            tool: None,
            request: Some(request),
            reason: None,
            since_unix: recorded.since_ms / 1000,
            at_ms: recorded.since_ms,
            heard_ms: now_ms,
            seen_on_screen: false,
            recorded: Some(recorded),
        });
        asks.show_on(row);
        row.asks = asks;
        true
    }

    /// Close what `which` says of `row`, less what was raised at `before_ms` or
    /// later. Whether something was open.
    pub(crate) fn close(row: &mut LiveRow, which: &AskWhich, before_ms: i64, now_ms: i64) -> bool {
        let mut asks = std::mem::take(&mut row.asks);
        let ends = |q: &OpenAsk| {
            q.heard_ms < before_ms
                && match which {
                    AskWhich::All => true,
                    AskWhich::Ids(ids) => ids.contains(&q.id),
                    AskWhich::Of(key) => key.is_of(q),
                }
        };
        // A request is one question: of two with the same words, the older.
        let mut one = matches!(which, AskWhich::Of(_)).then_some(1);
        let mut over = Vec::new();
        asks.open.retain(|q| {
            if one == Some(0) || !ends(q) {
                return true;
            }
            one = one.map(|n| n - 1);
            over.push(q.clone());
            false
        });
        // A proof is as old as the look it began with: what was asked since is
        // not answered by it, however late its report comes.
        let at_ms = now_ms.min(before_ms);
        match which {
            // One that names its call is remembered by that name: another agent
            // may ask for the same command.
            AskWhich::Of(key) if over.iter().all(|q| q.call.is_none()) => {
                asks.remember(ClosedBy::Key(key.clone()), at_ms, now_ms);
            }
            _ => asks.answered(&over, at_ms, now_ms),
        }
        if !over.is_empty() && asks.open.is_empty() {
            if let Some(rest) = asks.rest.take() {
                asks.stopped = rest.stopped;
                rest.restore(row);
            }
        }
        asks.tidy();
        if !over.is_empty() {
            asks.show_on(row);
        }
        row.asks = asks;
        !over.is_empty()
    }

    /// What one look at the screen found: the questions its prompt says, and
    /// whether it could not be read for sure.
    pub(crate) fn looked(row: &mut LiveRow, said: Option<&[u64]>, unsure: Option<bool>) {
        let mut asks = std::mem::take(&mut row.asks);
        if let Some(said) = said {
            for q in &mut asks.open {
                q.seen_on_screen |= said.contains(&q.id);
            }
            if let Some(first) = said.first() {
                asks.on_screen = Some(*first);
            }
        }
        if let Some(unsure) = unsure {
            asks.unsure = unsure;
        }
        asks.tidy();
        if !asks.open.is_empty() {
            asks.show_on(row);
        }
        row.asks = asks;
    }

    /// The row ended with its terminal: every question is over, as with an `end`
    /// beat, and a report of one that is still on its way opens none.
    pub(crate) fn end(row: &mut LiveRow, now_unix: i64) {
        let mut asks = std::mem::take(&mut row.asks);
        let over = asks.take(|_| true);
        let now_ms = now_unix * 1000;
        asks.answered(&over, now_ms, now_ms);
        asks.tidy();
        asks.show_on(row);
        row.asks = asks;
    }
}

impl Rest {
    fn restore(self, row: &mut LiveRow) {
        row.holder = Holder::Human;
        row.background = self.background;
        row.background_known = self.background_known;
        row.last_activity_unix = self.since_unix;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_registry::{LiveRegistry, RecordOutcome, ToolUpdate};
    use kb_core::sessions::live::LiveState;

    const T0: i64 = 1_000_000;
    const TERM: &str = "term0001";

    /// One session as its hooks and its daemon tell of it.
    struct Session {
        reg: LiveRegistry,
        /// Its terminal is verified.
        term: Option<&'static str>,
    }

    /// One beat, `ms` after the start.
    struct Says<'a> {
        act: AskAct,
        agent: &'a str,
        call: Option<&'a str>,
        /// The command it asks about.
        cmd: Option<&'a str>,
        holder: Holder,
        ms: i64,
        stopped: Option<bool>,
    }

    fn says(act: AskAct, ms: i64) -> Says<'static> {
        Says {
            act,
            agent: "",
            call: None,
            cmd: None,
            holder: match act {
                AskAct::CloseMain => Holder::Human,
                _ => Holder::Agent,
            },
            ms,
            stopped: Some(false),
        }
    }

    fn asks<'a>(agent: &'a str, call: &'a str, cmd: &'a str, ms: i64) -> Says<'a> {
        Says {
            agent,
            call: Some(call),
            cmd: Some(cmd),
            ..says(AskAct::Raise, ms)
        }
    }

    fn ends<'a>(agent: &'a str, call: &'a str, ms: i64) -> Says<'a> {
        Says {
            agent,
            call: Some(call),
            stopped: None,
            ..says(AskAct::CloseCall, ms)
        }
    }

    fn bash(cmd: &str) -> AskKey {
        AskKey {
            call: None,
            tool: "Bash".to_string(),
            args: Some(cmd.to_string()),
        }
    }

    impl Session {
        fn in_terminal() -> Self {
            Session {
                reg: LiveRegistry::new(),
                term: Some(TERM),
            }
        }

        fn hears(&self, b: Says<'_>) -> RecordOutcome {
            self.hears_late(b, 0)
        }

        /// The beat needed `late_ms` to arrive.
        fn hears_late(&self, b: Says<'_>, late_ms: i64) -> RecordOutcome {
            let at_ms = T0 * 1000 + b.ms;
            let at = at_ms / 1000;
            let asking = matches!(b.act, AskAct::Raise | AskAct::Confirm);
            let row = LiveRow {
                session_id: "s".to_string(),
                harness: "claude".to_string(),
                holder: b.holder,
                last_activity_unix: at,
                lease_secs: 900,
                host: None,
                pid: None,
                cwd: None,
                model: None,
                title: None,
                last_line: None,
                blocked: asking,
                detail_reason: None,
                blocked_tool: b.cmd.map(|_| "Bash".to_string()),
                blocked_since_unix: None,
                touched_unix: at,
                touches: Default::default(),
                tool_update: ToolUpdate::Keep,
                last_tool: None,
                background: None,
                background_known: false,
                term: self.term.map(str::to_string),
                term_bound_unix: None,
                claimed_since_unix: None,
                status: None,
                request: b.cmd.and_then(|cmd| {
                    BlockedRequest::from_wire(&serde_json::json!({
                        "kind": "permission", "tool": "Bash", "summary": cmd,
                    }))
                }),
                first_prompt: None,
                told: None,
                asks: Asks::of_beat(AskBeat {
                    act: b.act,
                    agent: b.agent.to_string(),
                    call: b.call.map(str::to_string),
                    at_ms,
                    exact: true,
                    heard_ms: at_ms + late_ms,
                    stopped: b.stopped,
                }),
            };
            self.reg
                .record_beat_term(row, at, BlockEffect::Keep, self.term.is_some())
        }

        fn row(&self) -> LiveRow {
            self.reg.row_of("s").expect("a row")
        }

        /// The commands that are asked about, oldest first.
        fn open(&self) -> Vec<String> {
            let words = |q: &OpenAsk| q.request.as_ref().and_then(|r| r.summary.clone());
            self.row().asks.open().iter().filter_map(words).collect()
        }

        fn close(&self, which: AskWhich, before_ms: i64) -> Option<RecordOutcome> {
            let (before, now) = (T0 * 1000 + before_ms, T0 * 1000 + before_ms);
            self.reg.close_questions("s", &which, before, now)
        }
    }

    #[test]
    fn the_end_of_one_call_closes_its_own_question_only() {
        let s = Session::in_terminal();
        s.hears(asks("", "c1", "cargo build", 0));
        s.hears(asks("", "c2", "cargo test", 1_500));
        assert_eq!(s.open(), ["cargo build", "cargo test"]);
        let row = s.row();
        assert_eq!(row.request.unwrap().summary.unwrap(), "cargo build");
        assert_eq!((row.asks.more(), row.blocked_since_unix), (1, Some(T0)));
        // Another call, the same call of another agent: neither is one of these.
        s.hears(ends("", "c9", 2_000));
        s.hears(ends("sub", "c1", 2_100));
        assert_eq!(s.open().len(), 2);
        let out = s.hears(ends("", "c1", 3_000));
        assert_eq!(s.open(), ["cargo test"]);
        assert!(out.row.blocked, "one is still open");
        assert_eq!(out.row.blocked_since_unix, Some(T0 + 1));
        assert_ne!(out.previous_asks, Some(out.row.asks.mark()), "told");
        assert!(!s.hears(ends("", "c2", 4_000)).row.blocked);
    }

    #[test]
    fn a_later_notification_confirms_a_question_and_keeps_its_start() {
        let s = Session::in_terminal();
        s.hears(asks("", "c1", "cargo test", 0));
        let out = s.hears(says(AskAct::Confirm, 9_000));
        assert_eq!(out.row.blocked_since_unix, Some(T0));
        assert_eq!(out.previous_asks, Some(out.row.asks.mark()));
        assert_eq!(s.open(), ["cargo test"]);
        // The same report twice is one question.
        s.hears(asks("", "c1", "cargo test", 9_500));
        assert_eq!(s.row().blocked_since_unix, Some(T0));
        assert_eq!(s.row().asks.open().len(), 1);
        // A notification of a question nobody told of raises it.
        let s = Session::in_terminal();
        assert!(s.hears(says(AskAct::Confirm, 0)).row.blocked);
    }

    #[test]
    fn a_report_that_arrives_after_its_own_answer_is_ignored() {
        let s = Session::in_terminal();
        s.hears(says(AskAct::Keep, 0));
        s.hears(ends("", "c1", 5_000));
        let late = s.hears_late(asks("", "c1", "cargo test", 4_990), 40);
        assert!(!late.row.blocked);
        // Its notification too, and one of another agent's same call is not it.
        let confirm = s.hears_late(says(AskAct::Confirm, 4_995), 60);
        assert!(!confirm.row.blocked);
        s.hears_late(asks("sub", "c1", "cargo test", 4_990), 70);
        assert!(s.row().blocked);
        // The same call asks again later: that is a question.
        let s = Session::in_terminal();
        s.hears(ends("", "c1", 5_000));
        s.hears(asks("", "c1", "cargo test", 5_001));
        assert!(s.row().blocked);
        // Remembered for ten seconds only.
        let s = Session::in_terminal();
        s.hears(ends("", "c1", 5_000));
        s.hears_late(asks("", "c1", "cargo test", 4_990), 11_000);
        assert!(s.row().blocked);
    }

    #[test]
    fn an_older_proof_leaves_a_newer_question() {
        let s = Session::in_terminal();
        s.hears(asks("", "c1", "cargo build", 0));
        s.hears(asks("", "c2", "cargo test", 5_000));
        let out = s.close(AskWhich::All, 4_000).expect("one was open");
        assert_eq!(s.open(), ["cargo test"]);
        assert!(out.row.blocked);
        assert!(s.close(AskWhich::All, 5_000).is_none(), "not one before it");
        assert!(s.close(AskWhich::All, 5_001).is_some());
        assert!(!s.row().blocked);
    }

    #[test]
    fn a_decision_closes_its_question_once_also_before_its_report() {
        let s = Session::in_terminal();
        s.hears(asks("a", "c1", "cargo test", 0));
        s.hears(asks("b", "c2", "cargo test", 100));
        s.hears(asks("", "c3", "ls", 200));
        // By name: that one.
        let named = AskKey {
            call: Some("c2".to_string()),
            ..bash("cargo test")
        };
        assert!(s.close(AskWhich::Of(named), 1_000).is_some());
        assert_eq!(s.open(), ["cargo test", "ls"]);
        assert!(s.close(AskWhich::Of(bash("cargo test")), 1_000).is_some());
        assert!(s.close(AskWhich::Of(bash("cargo test")), 1_000).is_none());
        assert_eq!(s.open(), ["ls"]);

        // A standing rule was faster than the hook that reports.
        let s = Session::in_terminal();
        s.hears(says(AskAct::Keep, 0));
        assert!(s.close(AskWhich::Of(bash("cargo test")), 1_000).is_none());
        let late = Says {
            call: None,
            ..asks("", "", "cargo test", 950)
        };
        assert!(!s.hears_late(late, 100).row.blocked);
        s.hears_late(asks("", "c5", "rm -rf build", 950), 120);
        assert_eq!(s.open(), ["rm -rf build"]);
    }

    #[test]
    fn a_background_agents_question_gives_the_row_back() {
        let s = Session::in_terminal();
        s.hears(says(AskAct::CloseMain, 0));
        assert_eq!(s.row().holder, Holder::Human);
        let out = s.hears(asks("sub", "c1", "cargo test", 60_000));
        assert_eq!(out.row.holder, Holder::Agent);
        assert!(out.row.blocked);
        let out = s.hears(ends("sub", "c1", 90_000));
        assert_eq!(out.row.holder, Holder::Human);
        assert_eq!(out.row.last_activity_unix, T0, "it rests since then");
        // Closed by the screen it is the same.
        s.hears(asks("sub", "c2", "cargo test", 100_000));
        let out = s.close(AskWhich::All, 110_000).expect("it was open");
        assert_eq!(out.row.holder, Holder::Human);
        // An end that closes nothing does not wake the row either.
        let out = s.hears(ends("sub", "c7", 120_000));
        assert_eq!(out.row.holder, Holder::Human);
    }

    /// He stopped the turn, then a background agent asked and has its answer:
    /// the turn is still one that he stopped.
    #[test]
    fn a_background_question_does_not_forget_that_the_turn_was_stopped() {
        let s = Session::in_terminal();
        s.hears(Says {
            stopped: Some(true),
            ..says(AskAct::CloseMain, 0)
        });
        assert!(!s.hears(asks("sub", "c1", "ls", 60_000)).row.asks.stopped());
        assert!(s.hears(ends("sub", "c1", 70_000)).row.asks.stopped());
        s.hears(asks("sub", "c2", "ls", 80_000));
        let out = s.close(AskWhich::All, 90_000).expect("it was open");
        assert!(out.row.asks.stopped());
        // It asked before he stopped the turn.
        let s = Session::in_terminal();
        s.hears(asks("sub", "c1", "ls", 0));
        s.hears(Says {
            stopped: Some(true),
            ..says(AskAct::CloseMain, 1_000)
        });
        s.hears(says(AskAct::Keep, 2_000));
        assert!(s.hears(ends("sub", "c1", 3_000)).row.asks.stopped());
    }

    #[test]
    fn two_questions_of_one_second_have_two_starts() {
        let s = Session::in_terminal();
        s.hears(asks("a", "c1", "cargo build", 0));
        s.hears(asks("b", "c2", "cargo test", 10));
        let first = s.row().blocked_since_unix;
        let next = s.hears(ends("a", "c1", 500)).row.blocked_since_unix;
        assert!(next.is_some() && next != first, "a device hears of it");
    }

    /// The report was still on its way when the screen was looked at.
    #[test]
    fn a_proof_does_not_answer_what_was_asked_after_it_began() {
        let s = Session::in_terminal();
        s.hears(asks("", "c1", "cargo test", 0));
        let (began, now) = (T0 * 1000 + 5_000, T0 * 1000 + 5_400);
        let which = AskWhich::All;
        assert!(s.reg.close_questions("s", &which, began, now).is_some());
        // The same call again, asked during the proof and heard after it.
        s.hears_late(asks("", "c1", "cargo test", 5_200), 300);
        assert!(s.row().blocked);
        // Asked again before the end of the first was found out.
        s.hears(asks("", "c1", "cargo test", 9_000));
        assert!(s.close(AskWhich::All, 8_000).is_none());
        s.hears(ends("", "c1", 8_500));
        assert!(s.row().blocked, "that end is of the one before");
    }

    #[test]
    fn a_decision_for_one_agent_leaves_the_same_command_of_another() {
        let s = Session::in_terminal();
        s.hears(asks("a", "c1", "cargo test", 0));
        let which = AskWhich::Of(bash("cargo test"));
        assert!(s.close(which, 1_000).is_some());
        // Asked before the first was decided, and heard after.
        s.hears_late(asks("b", "c2", "cargo test", 950), 100);
        assert_eq!(s.open(), ["cargo test"]);
    }

    #[test]
    fn the_end_of_the_turn_leaves_a_background_question_only_where_the_screen_tells() {
        let s = Session::in_terminal();
        s.hears(asks("sub", "c1", "cargo test", 0));
        s.hears(asks("", "c2", "ls", 100));
        let out = s.hears(says(AskAct::CloseMain, 5_000));
        assert_eq!(s.open(), ["cargo test"]);
        assert!(out.row.blocked);
        let out = s.hears(ends("sub", "c1", 9_000));
        assert_eq!(out.row.holder, Holder::Human, "the turn is over");
        assert_eq!(out.row.last_activity_unix, T0 + 5);

        let s = Session {
            reg: LiveRegistry::new(),
            term: None,
        };
        s.hears(asks("sub", "c1", "cargo test", 0));
        assert!(!s.hears(says(AskAct::CloseMain, 5_000)).row.blocked);
    }

    #[test]
    fn a_hook_that_names_no_call_reports_its_newest_question() {
        let s = Session::in_terminal();
        let unnamed = |cmd, ms| Says {
            call: None,
            ..asks("", "", cmd, ms)
        };
        s.hears(unnamed("cargo build", 0));
        s.hears(unnamed("cargo test", 2_000));
        assert_eq!(s.open(), ["cargo test"]);
        assert_eq!(s.row().blocked_since_unix, Some(T0 + 2));
        assert!(!s.hears(says(AskAct::CloseAll, 3_000)).row.blocked);
    }

    #[test]
    fn the_row_shows_the_question_that_is_on_the_screen() {
        let s = Session::in_terminal();
        s.hears(asks("a", "c1", "cargo build", 0));
        s.hears(asks("b", "c2", "cargo test", 2_000));
        let second = s.row().asks.open()[1].id;
        let out = s.reg.screen_said("s", Some(&[second]), Some(false), T0 + 3);
        let row = out.expect("another one is shown").row;
        assert_eq!(row.request.unwrap().summary.unwrap(), "cargo test");
        assert_eq!(row.blocked_since_unix, Some(T0 + 2));
        let again = s.reg.screen_said("s", Some(&[second]), Some(false), T0 + 4);
        assert!(again.is_none(), "no change is no event");
        let unsure = s.reg.screen_said("s", None, Some(true), T0 + 5);
        assert!(unsure.expect("told").row.asks.unsure());
        // The next question is sure.
        s.hears(asks("c", "c3", "ls", 6_000));
        assert!(!s.row().asks.unsure());
    }

    #[test]
    fn a_look_never_raises_a_question_nor_moves_the_holder() {
        let s = Session::in_terminal();
        s.hears(says(AskAct::CloseMain, 0));
        let before = s.row();
        assert!(s.reg.screen_said("s", Some(&[1]), None, T0 + 1).is_none());
        let after = s.row();
        assert_eq!((after.blocked, after.holder), (false, before.holder));
        assert_eq!(after.last_activity_unix, before.last_activity_unix);
    }

    #[test]
    fn the_list_of_open_questions_is_short() {
        let s = Session::in_terminal();
        for n in 0..12 {
            let (call, cmd) = (format!("c{n}"), format!("run {n}"));
            s.hears(asks("", &call, &cmd, n * 10));
        }
        assert_eq!(s.open().len(), OPEN_ASKS_CAP);
        assert_eq!(s.open()[0], "run 4");
    }

    #[test]
    fn a_stopped_turn_is_told_until_something_begins() {
        for next in [AskAct::Keep, AskAct::Raise] {
            let s = Session::in_terminal();
            let end = Says {
                stopped: Some(true),
                ..says(AskAct::CloseMain, 0)
            };
            let out = s.hears(end);
            assert!(out.row.asks.stopped());
            // An end of a call says nothing of it.
            s.hears(ends("sub", "c1", 500));
            assert!(s.row().asks.stopped());
            s.hears(says(next, 1_000));
            assert!(!s.row().asks.stopped());
        }
    }

    /// Every page agrees: the list of sessions, the one of terminals and what
    /// may be typed.
    #[test]
    fn after_eight_silent_hours_no_reader_says_that_it_asks() {
        let s = Session::in_terminal();
        s.hears(asks("", "c1", "cargo test", 0));
        let later = T0 + 8 * 3600 + 1;
        let (row, state, _) = s.reg.snapshot(later).remove(0);
        assert_eq!(state, LiveState::PresumedEnded);
        assert!(!row.blocked && row.request.is_none());
        assert_eq!(row.blocked_since_unix, None);
        assert!(!s.reg.term_gate(TERM, later).blocked);
        let held = s.reg.session_for_term(TERM, later);
        assert!(!held.is_some_and(|(row, _, _)| row.blocked));
        // It was only slow: a sign of life brings the question back.
        s.hears(says(AskAct::Keep, 8 * 3_600_000 + 2_000));
        assert!(s.reg.snapshot(later + 1).remove(0).0.blocked);
    }

    #[test]
    fn a_request_finds_its_question_by_what_was_reported_of_it() {
        let q = |tool: &str, words: &str| OpenAsk {
            id: 1,
            agent: String::new(),
            call: None,
            tool: Some(tool.to_string()),
            request: BlockedRequest::from_wire(&serde_json::json!({
                "kind": "permission", "tool": tool, "summary": words,
            })),
            reason: None,
            since_unix: T0,
            at_ms: 0,
            heard_ms: 0,
            seen_on_screen: false,
            recorded: None,
        };
        let is = |key: &AskKey, tool, words| key.is_of(&q(tool, words));
        assert!(is(&bash("cargo  test"), "Bash", "cargo test"));
        // The hook reports the first line of a command.
        assert!(is(&bash("cd web\nnpm test"), "Bash", "cd web"));
        assert!(!is(&bash("cd web\nnpm test"), "Bash", "npm test"));
        assert!(!is(&bash("cargo test --all"), "Bash", "cargo test"));
        assert!(is(&bash("cargo test --all"), "Bash", "cargo test\u{2026}"));
        assert!(!is(&bash("cargo test"), "Edit", "cargo test"));
        let write = AskKey {
            tool: "Write".to_string(),
            args: Some("/w/a.rs\nfn main() {}".to_string()),
            call: None,
        };
        assert!(is(&write, "Write", "/w/a.rs"));
        assert!(!is(&write, "Write", "/w/b.rs"));
        // Two that name their call are compared by it alone.
        let mut named = q("Bash", "cargo test");
        named.call = Some("c1".to_string());
        let mut key = bash("ls");
        key.call = Some("c1".to_string());
        assert!(key.is_of(&named));
        key.call = Some("c2".to_string());
        assert!(!key.is_of(&named));
    }

    #[test]
    fn no_debug_output_carries_what_is_asked() {
        let s = Session::in_terminal();
        s.hears(asks("", "c1", "cargo secret", 0));
        let row = s.row();
        let text = format!("{:?}{:?}", row.asks, bash("cargo secret"));
        assert!(!text.contains("secret"), "{text}");
    }
}
