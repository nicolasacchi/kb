//! DRAFTQ — when did an operator last type into a terminal?
//!
//! Every browser keystroke crosses the daemon's WebSocket relay as a
//! `{"t":"input"}` text frame, and the composer's paste, Enter and keys
//! routes are operator input too. The relay stamps this book on each of
//! them; `[dispatch] draft_guard = "hold"` reads it before touching a
//! terminal. The book holds a unix second per terminal id and nothing else:
//! never the frame's bytes, never pane text. In memory only (LF-7); an
//! entry goes when its terminal ends and the book is capped.

use std::collections::HashMap;
use std::sync::Mutex;

/// More terminals than this evict the stalest stamp (a runner caps live
/// terminals far below it; this only bounds a hostile id stream).
const CAP: usize = 256;

/// Terminal id -> unix second of the operator's last input.
#[derive(Debug, Default)]
pub struct OperatorInputBook {
    seen: Mutex<HashMap<String, i64>>,
}

impl OperatorInputBook {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, i64>> {
        self.seen.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Record operator input on `term` at `now`.
    pub fn stamp(&self, term: &str, now: i64) {
        let mut g = self.lock();
        if g.len() >= CAP && !g.contains_key(term) {
            if let Some(oldest) = g.iter().min_by_key(|(_, at)| **at).map(|(k, _)| k.clone()) {
                g.remove(&oldest);
            }
        }
        g.insert(term.to_string(), now);
    }

    /// The unix second of the newest operator input on `term`.
    pub fn last(&self, term: &str) -> Option<i64> {
        self.lock().get(term).copied()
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
