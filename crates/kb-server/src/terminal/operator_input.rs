//! DRAFTQ — when did an operator last type into a terminal?
//!
//! Every browser keystroke crosses the daemon's WebSocket relay as a
//! `{"t":"input"}` text frame, and the composer's paste, Enter and keys
//! routes are operator input too. The relay stamps this book on each of
//! them; `[dispatch] draft_guard = "hold"` reads it before touching a
//! terminal, and an answer to a question on the screen waits it out
//! ([`super::ask::JUST_TYPED`]). The book holds a time per terminal id and nothing else:
//! never the frame's bytes, never pane text. In memory only (LF-7); an
//! entry goes when its terminal ends and the book is capped.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// More terminals than this evict the stalest stamp (a runner caps live
/// terminals far below it; this only bounds a hostile id stream).
const CAP: usize = 256;

/// Terminal id -> the operator's last input: its unix second, and the instant
/// it was stamped at.
#[derive(Debug, Default)]
pub struct OperatorInputBook {
    seen: Mutex<HashMap<String, (i64, Instant)>>,
}

impl OperatorInputBook {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (i64, Instant)>> {
        self.seen.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Record operator input on `term` at `now`.
    pub fn stamp(&self, term: &str, now: i64) {
        let mut g = self.lock();
        if g.len() >= CAP && !g.contains_key(term) {
            if let Some(oldest) = g
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(k, _)| k.clone())
            {
                g.remove(&oldest);
            }
        }
        g.insert(term.to_string(), (now, Instant::now()));
    }

    /// The unix second of the newest operator input on `term`.
    pub fn last(&self, term: &str) -> Option<i64> {
        self.lock().get(term).map(|(at, _)| *at)
    }

    /// Whether the operator typed in `term` less than `span` ago.
    pub fn typed_within(&self, term: &str, span: Duration) -> bool {
        self.lock()
            .get(term)
            .is_some_and(|(_, at)| at.elapsed() < span)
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
