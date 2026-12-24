//! Which browser took a terminal's size last, and whether that browser still
//! has the terminal open.
//!
//! For the runner every web client is the one owner `kb-term`, and between two
//! of them the latest take wins. That is right for a press on Fit, and wrong
//! for a window that only follows its own size: a computer would take back what
//! a phone was just fitted to. So the daemon remembers whose take it was, the
//! list says it (`grid_browser`), and a window that follows leaves the size
//! alone while another browser has it and is there.
//!
//! A browser names itself with a random id in [`BROWSER_HEADER`], on the ticket
//! of its socket and on a take. The id is only compared with itself: it admits
//! nobody and nothing is refused because of it. In memory only: after a restart
//! of the daemon nobody is known to hold a size, as before this existed.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};

use super::events::emit_row_changed;
use crate::state::KbHandles;

pub(crate) const BROWSER_HEADER: &str = "x-kb-browser";

/// A browser is still there this long after its last socket closed: a phone
/// whose screen went dark for a moment, a page that was loaded again.
pub(crate) const GRACE: Duration = Duration::from_secs(60);

// What the list says of the browser that took the size last. `here`: it has the
// terminal open, or had a moment ago. (Plain comments: ts-rs would copy a doc
// comment into the generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct GridBrowser {
    pub id: String,
    pub here: bool,
}

/// The id a request names its browser with; `None` for none or a strange one.
pub(crate) fn browser_of(headers: &HeaderMap) -> Option<String> {
    let id = headers.get(BROWSER_HEADER)?.to_str().ok()?;
    let plain = |b: u8| b.is_ascii_digit() || b.is_ascii_lowercase();
    ((8..=32).contains(&id.len()) && id.bytes().all(plain)).then(|| id.to_string())
}

#[derive(Debug, Default)]
struct Presence {
    sockets: usize,
    /// When the last one closed.
    left: Option<Instant>,
}

impl Presence {
    fn here(&self, now: Instant) -> bool {
        self.sockets > 0 || self.left.is_some_and(|t| now.duration_since(t) < GRACE)
    }
}

#[derive(Debug, Default)]
struct Term {
    holder: Option<String>,
    browsers: HashMap<String, Presence>,
}

#[derive(Debug, Default)]
pub(crate) struct GridBrowsers {
    terms: Mutex<HashMap<String, Term>>,
}

/// One open socket; closing it is dropping this.
pub(crate) struct Joined {
    book: Arc<GridBrowsers>,
    term: String,
    browser: String,
}

impl Drop for Joined {
    fn drop(&mut self) {
        let mut terms = self.book.lock();
        let Some(p) = terms
            .get_mut(&self.term)
            .and_then(|t| t.browsers.get_mut(&self.browser))
        else {
            return;
        };
        p.sockets = p.sockets.saturating_sub(1);
        if p.sockets == 0 {
            p.left = Some(Instant::now());
        }
    }
}

impl GridBrowsers {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Term>> {
        self.terms.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn join(self: &Arc<Self>, term: &str, browser: &str) -> Joined {
        let now = Instant::now();
        let mut terms = self.lock();
        // Terminals nobody holds and nobody looks at are not worth remembering.
        terms.retain(|_, t| {
            t.browsers.retain(|_, p| p.here(now));
            t.holder.is_some() || !t.browsers.is_empty()
        });
        let entry = terms.entry(term.to_string()).or_default();
        entry
            .browsers
            .entry(browser.to_string())
            .or_default()
            .sockets += 1;
        drop(terms);
        Joined {
            book: Arc::clone(self),
            term: term.to_string(),
            browser: browser.to_string(),
        }
    }

    /// The runner accepted a take. `None`: by a client that does not name its
    /// browser. True when it is another one than before.
    pub(crate) fn took(&self, term: &str, browser: Option<String>) -> bool {
        let mut terms = self.lock();
        let entry = terms.entry(term.to_string()).or_default();
        let changed = entry.holder != browser;
        entry.holder = browser;
        changed
    }

    /// The size was given back, or the terminal is gone.
    pub(crate) fn forget_holder(&self, term: &str) {
        if let Some(t) = self.lock().get_mut(term) {
            t.holder = None;
        }
    }

    pub(crate) fn holder(&self, term: &str, now: Instant) -> Option<GridBrowser> {
        let terms = self.lock();
        let entry = terms.get(term)?;
        let id = entry.holder.clone()?;
        let here = entry.browsers.get(&id).is_some_and(|p| p.here(now));
        Some(GridBrowser { id, here })
    }
}

/// A socket of `browser` closed. When that browser holds the size and does not
/// come back, every page reads the list again: a window that waited may follow
/// its own size now.
pub(crate) fn watch_leaving(state: &Arc<KbHandles>, term: String, browser: String) {
    let holds = move |state: &KbHandles| {
        let holder = state.terminals.grid_browsers.holder(&term, Instant::now());
        holder
            .filter(|h| h.id == browser)
            .map(|h| (h.here, term.clone()))
    };
    if holds(state).is_none() {
        return;
    }
    let owner = Arc::clone(state);
    let mut shutdown = state.shutdown.subscribe();
    tokio::spawn(async move {
        tokio::select! {
            _ = tokio::time::sleep(GRACE + Duration::from_secs(1)) => {}
            _ = shutdown.wait_for(|&d| d) => return,
        }
        if let Some((false, term)) = holds(&owner) {
            emit_row_changed(&owner, &term);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESK: &str = "desk0000desk0000";
    const PHONE: &str = "phone000phone000";

    fn who(book: &GridBrowsers, after: Duration) -> Option<(String, bool)> {
        let at = Instant::now() + after;
        book.holder("t1", at).map(|h| (h.id, h.here))
    }

    #[test]
    fn the_last_take_holds_the_size_while_its_browser_is_there() {
        let book = Arc::new(GridBrowsers::default());
        let _desk = book.join("t1", DESK);
        assert_eq!(who(&book, Duration::ZERO), None);
        let phone = book.join("t1", PHONE);
        assert!(book.took("t1", Some(DESK.into())));
        assert!(!book.took("t1", Some(DESK.into())));
        assert!(book.took("t1", Some(PHONE.into())));
        assert_eq!(who(&book, Duration::ZERO), Some((PHONE.into(), true)));
        assert_eq!(book.holder("t2", Instant::now()), None);
        drop(phone);
        assert_eq!(who(&book, GRACE / 2), Some((PHONE.into(), true)));
        assert_eq!(who(&book, GRACE * 2), Some((PHONE.into(), false)));
    }

    #[test]
    fn one_page_of_two_that_closes_is_not_the_browser_leaving() {
        let book = Arc::new(GridBrowsers::default());
        let first = book.join("t1", PHONE);
        let _second = book.join("t1", PHONE);
        book.took("t1", Some(PHONE.into()));
        drop(first);
        assert_eq!(who(&book, GRACE * 2), Some((PHONE.into(), true)));
    }

    #[test]
    fn a_size_given_back_or_taken_without_a_name_is_nobodys() {
        let book = Arc::new(GridBrowsers::default());
        let _desk = book.join("t1", DESK);
        book.took("t1", Some(DESK.into()));
        book.forget_holder("t1");
        assert_eq!(who(&book, Duration::ZERO), None);
        book.took("t1", Some(DESK.into()));
        assert!(book.took("t1", None));
        assert_eq!(who(&book, Duration::ZERO), None);
        // A terminal nobody has open is no reason to fail.
        book.forget_holder("t9");
    }

    #[test]
    fn terminals_left_long_ago_are_forgotten_and_a_holder_is_not() {
        let book = Arc::new(GridBrowsers::default());
        for term in ["old", "held"] {
            drop(book.join(term, DESK));
        }
        book.took("held", Some(DESK.into()));
        let long_ago = Instant::now().checked_sub(GRACE * 2);
        for t in book.lock().values_mut() {
            for p in t.browsers.values_mut() {
                p.left = long_ago;
            }
        }
        let _now = book.join("t1", PHONE);
        let mut left: Vec<String> = book.lock().keys().cloned().collect();
        left.sort();
        assert_eq!(left, ["held", "t1"]);
    }

    #[test]
    fn a_browser_is_named_by_a_plain_token() {
        let named = |v: &str| {
            let mut h = HeaderMap::new();
            h.insert(BROWSER_HEADER, v.parse().unwrap());
            browser_of(&h)
        };
        assert_eq!(named(DESK).as_deref(), Some(DESK));
        let long = "a".repeat(33);
        for odd in [
            "",
            "short",
            "UPPERCASE00",
            "with space00",
            "dash-dash-00",
            &long,
        ] {
            assert_eq!(named(odd), None, "{odd}");
        }
        assert_eq!(browser_of(&HeaderMap::new()), None);
    }
}
