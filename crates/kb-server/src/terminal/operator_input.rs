//! DRAFTQ — when did an operator last type into a terminal?
//!
//! Every browser keystroke crosses the daemon's WebSocket relay as a
//! `{"t":"input"}` text frame, and the composer's paste, Enter and keys
//! routes are operator input too. The relay stamps this book on each of
//! them; `[dispatch] draft_guard = "hold"` reads it before touching a
//! terminal, and an answer to a question on the screen waits it out
//! ([`super::ask::JUST_TYPED`]). A text for a terminal nobody looks at asks it
//! whether the input line may hold something ([`OperatorInputBook::may_hold_text`]),
//! and one the daemon sends by itself asks for longer than a few seconds
//! ([`OperatorInputBook::holds_line`]).
//! The book holds a time per terminal id, whether that input was sent off with
//! an Enter, and whether something that prints came since ([`Typed`]), and
//! nothing else: never the frame's bytes, never pane text. In
//! memory only (LF-7); an entry goes when its terminal ends and the book is capped.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::state::KbHandles;

/// More terminals than this evict the stalest stamp (a runner caps live
/// terminals far below it; this only bounds a hostile id stream).
const CAP: usize = 256;

/// What an input leaves in the input line, as far as its keys tell. A key that
/// erases counts for nothing: how much it took is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Typed {
    /// Nothing that prints, and no Enter.
    Nothing,
    /// One character that prints: text, or the answer to a question.
    One,
    /// More than one.
    Text,
    /// An Enter, and nothing that prints behind it.
    Enter,
}

impl Typed {
    /// Sort the bytes of an input frame; nothing of them is kept. Arrow keys,
    /// mouse and focus reports and what the terminal answers by itself print
    /// nothing, and the line breaks of a paste are no Enter.
    pub fn of(data: &str) -> Self {
        Self::of_part(data, &mut false)
    }

    /// [`Self::of`] for one frame of several: a long paste comes in parts, and
    /// `pasting` says from one to the next whether it is still open.
    pub fn of_part(data: &str, pasting: &mut bool) -> Self {
        let mut chars = data.chars();
        let (mut prints, mut entered) = (0usize, false);
        while let Some(c) = chars.next() {
            match c {
                '\u{1b}' => {
                    if let Some(begins) = skip_escape(&mut chars) {
                        *pasting = begins;
                    }
                }
                '\r' if !*pasting => {
                    entered = true;
                    prints = 0;
                }
                c if c.is_control() => {}
                _ => prints += 1,
            }
        }
        match prints {
            0 if entered => Self::Enter,
            0 => Self::Nothing,
            1 => Self::One,
            _ => Self::Text,
        }
    }

    /// The same for keys that go by name.
    pub fn of_keys(names: &[String]) -> Self {
        let mut typed = Self::Nothing;
        for name in names {
            typed = match (name.as_str(), typed) {
                ("Enter", _) => Self::Enter,
                (key, Self::Nothing | Self::Enter) if key == "Slash" || key.len() == 1 => Self::One,
                (key, _) if key == "Slash" || key.len() == 1 => Self::Text,
                (_, before) => before,
            };
        }
        typed
    }
}

/// Take the rest of an escape sequence off `chars`. `Some(true)` when a paste
/// begins with it, `Some(false)` when one ends.
fn skip_escape(chars: &mut std::str::Chars<'_>) -> Option<bool> {
    match chars.next()? {
        '[' => {
            let rest = chars.as_str();
            let end = rest.find(|c: char| ('@'..='~').contains(&c));
            let (sequence, after) = rest.split_at(end.map_or(rest.len(), |at| at + 1));
            *chars = after.chars();
            match sequence {
                "200~" => return Some(true),
                "201~" => return Some(false),
                // The old mouse report: three more characters.
                "M" => {
                    chars.nth(2);
                }
                _ => {}
            }
        }
        'O' => {
            chars.next();
        }
        // A string, up to BEL or ESC and a backslash.
        ']' | 'P' | '_' | '^' | 'X' => {
            while let Some(c) = chars.next() {
                if c == '\u{1b}' {
                    chars.next();
                }
                if matches!(c, '\u{7}' | '\u{1b}') {
                    break;
                }
            }
        }
        _ => {}
    }
    None
}

/// The operator typed `what` into terminal `term`, through the relay or one of
/// the composer's routes.
pub(crate) fn note(state: &KbHandles, term: &str, what: Typed) {
    let now = chrono::Utc::now().timestamp();
    let asks = matches!(what, Typed::One | Typed::Enter)
        && state.live_registry.term_gate(term, now).blocked;
    let book = &state.terminals.operator_input;
    book.typed(term, now, what, asks);
    state.terminals.asks.typed(term);
    // An Enter that answers a question takes no text of dispatch with it.
    if what == Typed::Enter && !asks {
        if let Some(svc) = state.dispatch_start.current() {
            svc.line_entered(term);
        }
    }
}

/// What stands in an input line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    Empty,
    /// One character came while the session asked something: the answer.
    Answer,
    Text,
}

/// The operator's last input on one terminal.
#[derive(Debug)]
struct Seen {
    unix: i64,
    at: Instant,
    /// The daemon itself pressed Enter after it.
    entered: bool,
    line: Line,
    /// Text stood in the line when the session began to ask something. The
    /// Enter that answers the question leaves it there.
    under: bool,
}

/// Terminal id -> the operator's last input.
#[derive(Debug, Default)]
pub struct OperatorInputBook {
    seen: Mutex<HashMap<String, Seen>>,
}

impl OperatorInputBook {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Seen>> {
        self.seen.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Record operator input on `term` at `now`.
    pub fn stamp(&self, term: &str, now: i64) {
        let mut g = self.lock();
        if g.len() >= CAP && !g.contains_key(term) {
            if let Some(oldest) = g
                .iter()
                .min_by_key(|(_, seen)| seen.unix)
                .map(|(k, _)| k.clone())
            {
                g.remove(&oldest);
            }
        }
        let (line, under) = g
            .get(term)
            .map_or((Line::Empty, false), |seen| (seen.line, seen.under));
        let seen = Seen {
            unix: now,
            at: Instant::now(),
            entered: false,
            line,
            under,
        };
        g.insert(term.to_string(), seen);
    }

    /// [`Self::stamp`] for an input whose keys were looked at. `asks`: the
    /// session asked something then, so that one character is the answer.
    pub fn typed(&self, term: &str, now: i64, what: Typed, asks: bool) {
        self.stamp(term, now);
        if let Some(seen) = self.lock().get_mut(term) {
            seen.under &= asks || what != Typed::Enter;
            seen.line = match what {
                Typed::Nothing => seen.line,
                Typed::Enter if seen.under => Line::Text,
                Typed::Enter => Line::Empty,
                Typed::One if asks && seen.line == Line::Empty => Line::Answer,
                Typed::One | Typed::Text => Line::Text,
            };
        }
    }

    /// The session in `term` asks something new: the next character answers it,
    /// and what was typed before stands under the question.
    pub fn asked(&self, term: &str) {
        if let Some(seen) = self.lock().get_mut(term) {
            match seen.line {
                Line::Answer => seen.line = Line::Empty,
                Line::Text => seen.under = true,
                Line::Empty => {}
            }
        }
    }

    /// An Enter went to `term` for the input before `since`. What was typed
    /// after that may still stand in its input line.
    pub fn entered(&self, term: &str, since: Instant) {
        if let Some(seen) = self.lock().get_mut(term) {
            seen.entered = seen.at <= since;
            if seen.entered {
                seen.line = Line::Empty;
                seen.under = false;
            }
        }
    }

    /// The unix second of the newest operator input on `term`.
    pub fn last(&self, term: &str) -> Option<i64> {
        self.lock().get(term).map(|seen| seen.unix)
    }

    /// Whether the operator typed in `term` less than `span` ago.
    pub fn typed_within(&self, term: &str, span: Duration) -> bool {
        self.lock()
            .get(term)
            .is_some_and(|seen| seen.at.elapsed() < span)
    }

    /// Whether the input line of `term` may hold what the operator typed less
    /// than `span` ago. An older text is not known.
    pub fn may_hold_text(&self, term: &str, span: Duration) -> bool {
        self.lock()
            .get(term)
            .is_some_and(|seen| !seen.entered && seen.at.elapsed() < span)
    }

    /// Whether something that prints came to `term` after the last Enter,
    /// however long ago. Also true when it was erased again. What is typed in
    /// an attached terminal of the host does not pass the daemon.
    pub fn holds_line(&self, term: &str) -> bool {
        self.lock()
            .get(term)
            .is_some_and(|seen| seen.line == Line::Text)
    }

    /// Make the last input on `term` older.
    #[cfg(test)]
    pub(crate) fn age(&self, term: &str, by: Duration) {
        if let Some(seen) = self.lock().get_mut(term) {
            seen.at = seen.at.checked_sub(by).expect("a clock older than that");
        }
    }

    /// Drop `term` (it ended).
    pub fn forget(&self, term: &str) {
        self.lock().remove(term);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_last_forget() {
        let b = OperatorInputBook::default();
        assert_eq!(b.last("t1"), None);
        b.stamp("t1", 10);
        b.stamp("t1", 12);
        assert_eq!(b.last("t1"), Some(12));
        assert_eq!(b.last("t2"), None);
        assert!(b.typed_within("t1", Duration::from_secs(60)));
        assert!(!b.typed_within("t1", Duration::ZERO));
        assert!(!b.typed_within("t2", Duration::from_secs(60)));
        b.forget("t1");
        assert_eq!(b.last("t1"), None);
    }

    #[test]
    fn a_line_that_was_entered_holds_nothing_until_somebody_types_again() {
        let b = OperatorInputBook::default();
        let minute = Duration::from_secs(60);
        assert!(!b.may_hold_text("t1", minute));
        b.stamp("t1", 10);
        assert!(b.may_hold_text("t1", minute));
        assert!(!b.may_hold_text("t1", Duration::ZERO));
        b.entered("t1", Instant::now());
        assert!(!b.may_hold_text("t1", minute));
        // Only the line is empty: the terminal was still typed in.
        assert!(b.typed_within("t1", minute));
        let before = Instant::now();
        std::thread::sleep(Duration::from_millis(1));
        b.stamp("t1", 11);
        b.entered("t1", before);
        assert!(b.may_hold_text("t1", minute), "typed behind that Enter");
    }

    #[test]
    fn only_what_prints_and_an_enter_count() {
        for (data, want) in [
            ("a", Typed::One),
            ("\u{e4}", Typed::One),
            ("git st", Typed::Text),
            ("\r", Typed::Enter),
            ("1\r", Typed::Enter),
            ("ls\rcd", Typed::Text),
            // Ctrl-C, Backspace, Tab, Esc, arrows, Alt+b, Shift+Enter.
            ("\u{3}", Typed::Nothing),
            ("\u{7f}\t\u{1b}", Typed::Nothing),
            ("\u{1b}[A\u{1b}OB\u{1b}[1;5C\u{1b}b", Typed::Nothing),
            ("\u{1b}[13;2u", Typed::Nothing),
            // What a terminal sends by itself: focus, mouse, answers.
            ("\u{1b}[I", Typed::Nothing),
            ("\u{1b}[<0;12;7M\u{1b}[M !!", Typed::Nothing),
            ("\u{1b}[?1;2c\u{1b}]11;rgb:0/0/0\u{7}", Typed::Nothing),
            ("\u{1b}]11;rgb:0/0/0\u{1b}\\x", Typed::One),
            // A paste ends with no Enter of its own.
            ("\u{1b}[200~one\rtwo\r\u{1b}[201~", Typed::Text),
            ("\u{1b}[200~one\u{1b}[201~\r", Typed::Enter),
            ("", Typed::Nothing),
        ] {
            assert_eq!(Typed::of(data), want, "{data:?}");
        }
        let keys = |names: &[&str]| {
            Typed::of_keys(&names.iter().map(|n| n.to_string()).collect::<Vec<_>>())
        };
        assert_eq!(keys(&["Down", "C-u"]), Typed::Nothing);
        assert_eq!(keys(&["Down", "Enter"]), Typed::Enter);
        assert_eq!(keys(&["y"]), Typed::One);
        assert_eq!(keys(&["Slash", "y"]), Typed::Text);
    }

    #[test]
    fn a_paste_in_parts_has_no_enter_of_its_own() {
        let mut pasting = false;
        let mut part = |data: &str| Typed::of_part(data, &mut pasting);
        assert_eq!(part("\u{1b}[200~one\rtwo"), Typed::Text);
        assert_eq!(part("three\r"), Typed::Text);
        assert_eq!(part("\r\u{1b}[201~"), Typed::Nothing);
        assert_eq!(part("\r"), Typed::Enter);
    }

    #[test]
    fn half_a_line_stands_until_an_enter() {
        let b = OperatorInputBook::default();
        b.typed("t1", 10, Typed::One, false);
        assert!(b.holds_line("t1") && !b.holds_line("t2"));
        // Erased or not is not known.
        b.typed("t1", 11, Typed::Nothing, false);
        b.stamp("t1", 12);
        assert!(b.holds_line("t1"));
        b.typed("t1", 13, Typed::Enter, false);
        assert!(!b.holds_line("t1"));

        b.typed("t1", 30, Typed::Text, false);
        b.entered("t1", Instant::now());
        assert!(!b.holds_line("t1"), "the daemon pressed Enter");
    }

    #[test]
    fn the_key_that_answers_a_question_is_no_text() {
        let b = OperatorInputBook::default();
        b.typed("t1", 10, Typed::One, true);
        assert!(!b.holds_line("t1"));
        b.asked("t1");
        b.typed("t1", 11, Typed::One, true);
        assert!(!b.holds_line("t1"), "the answer to the next question");
        b.typed("t1", 12, Typed::One, true);
        assert!(b.holds_line("t1"), "nobody answers one question twice");
        b.asked("t1");
        assert!(b.holds_line("t1"));
    }

    #[test]
    fn half_a_line_under_a_question_outlives_its_answer() {
        let b = OperatorInputBook::default();
        b.typed("t1", 10, Typed::Text, false);
        b.asked("t1");
        b.typed("t1", 11, Typed::One, true);
        b.typed("t1", 12, Typed::Enter, true);
        assert!(b.holds_line("t1"), "that Enter went to the question");
        b.typed("t1", 13, Typed::Enter, false);
        assert!(!b.holds_line("t1"));

        // An answer in words, over an empty line, goes with its Enter.
        b.asked("t1");
        b.typed("t1", 20, Typed::Text, true);
        assert!(b.holds_line("t1"));
        b.typed("t1", 21, Typed::Enter, true);
        assert!(!b.holds_line("t1"));
    }

    #[test]
    fn the_book_is_bounded() {
        let b = OperatorInputBook::default();
        for i in 0..(CAP + 20) {
            b.stamp(&format!("t{i}"), i as i64);
        }
        assert_eq!(b.lock().len(), CAP);
        assert_eq!(b.last("t0"), None, "the stalest stamp went first");
        assert!(b.last(&format!("t{}", CAP + 19)).is_some());
    }
}
