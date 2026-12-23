//! Which question of a terminal already got its answer from a list?
//!
//! An answer from the Terminals page or the hover card names the question it
//! is for (`expect` on `POST /api/terms/{id}/keys`). The harness takes a
//! moment to report that the question is gone, and until then a second
//! answer, from another device or a second press, would still match it and
//! land in whatever the program shows next. So each question takes ONE such
//! answer. The book holds the last answered question per terminal: the
//! session id and the second it was raised, never a key and never a word of
//! the question. In memory only (LF-7), and capped.

use std::collections::HashMap;
use std::sync::Mutex;

/// More terminals than this forget the question raised longest ago (a runner
/// caps live terminals far below it).
const CAP: usize = 256;

/// Terminal id -> the session and the unix second of the answered question.
#[derive(Debug, Default)]
pub struct AnsweredBook {
    last: Mutex<HashMap<String, (String, i64)>>,
}

impl AnsweredBook {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (String, i64)>> {
        self.last.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Whether the question `session` raised at `since` in `term` has its answer.
    pub fn taken(&self, term: &str, session: &str, since: i64) -> bool {
        self.lock()
            .get(term)
            .is_some_and(|(s, at)| s == session && *at == since)
    }

    /// Take the one answer of that question: `true` for the first caller only.
    pub fn claim(&self, term: &str, session: &str, since: i64) -> bool {
        let mut g = self.lock();
        if g.get(term)
            .is_some_and(|(s, at)| s == session && *at == since)
        {
            return false;
        }
        if g.len() >= CAP && !g.contains_key(term) {
            if let Some(oldest) = g
                .iter()
                .min_by_key(|(_, (_, at))| *at)
                .map(|(k, _)| k.clone())
            {
                g.remove(&oldest);
            }
        }
        g.insert(term.to_string(), (session.to_string(), since));
        true
    }

    /// Give the answer back: the runner refused the keys, so nothing was written.
    pub fn release(&self, term: &str, session: &str, since: i64) {
        let mut g = self.lock();
        if g.get(term)
            .is_some_and(|(s, at)| s == session && *at == since)
        {
            g.remove(term);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_takes_one_answer_and_the_next_question_takes_its_own() {
        let b = AnsweredBook::default();
        assert!(!b.taken("t1", "s1", 10));
        assert!(b.claim("t1", "s1", 10));
        assert!(b.taken("t1", "s1", 10));
        assert!(!b.claim("t1", "s1", 10), "a second answer");
        assert!(b.claim("t1", "s1", 11), "a new question");
        assert!(b.claim("t1", "s2", 11), "another session");
        assert!(b.claim("t2", "s1", 10), "another terminal");
    }

    #[test]
    fn a_released_answer_can_be_given_again_and_only_its_own_question_releases_it() {
        let b = AnsweredBook::default();
        assert!(b.claim("t1", "s1", 10));
        b.release("t1", "s1", 9);
        assert!(!b.claim("t1", "s1", 10));
        b.release("t1", "s1", 10);
        assert!(b.claim("t1", "s1", 10));
    }

    #[test]
    fn the_book_is_bounded() {
        let b = AnsweredBook::default();
        for i in 0..(CAP + 20) {
            assert!(b.claim(&format!("t{i}"), "s", i as i64));
        }
        assert_eq!(b.lock().len(), CAP);
        assert!(!b.taken("t0", "s", 0), "the oldest question went first");
        let newest = CAP + 19;
        assert!(b.taken(&format!("t{newest}"), "s", newest as i64));
    }
}
