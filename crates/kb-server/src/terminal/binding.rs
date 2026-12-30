//! T13 — terminal <-> session binding rules. Beats only; nothing persisted (LF-7).
//
// Known limit: a `start` beat is the rebind signal, so a subagent beating
// `start` with the same term and pid steals the binding. A1 removes the only
// known source (omp subagents). Also: a stale non-released holder
// (waiting/cold) blocks the late-bind of a different session in the same
// terminal until it ends or presumes ended; a `start` beat is unaffected.
//
// A copy of the conversation is a new session that starts in the same process
// (`/branch` and the fork flag in Claude Code, `/fork` in omp), so its
// `start` beat takes the terminal. Claude Code's `/fork` runs in the background
// under another process and inherits KB_TERM_ID: only the pid tells it apart.
//
// This module is pure: no I/O, no async. The directory is in-memory only;
// a failed runner list must never replace the directory (keep the old map).

use std::collections::HashMap;
use std::sync::Mutex;

/// Maximum length of a terminal id (`^[a-z0-9]{1,32}$`). The runner mints
/// 8..=12 characters (`kb-term`'s `is_valid_term_id`); the hook, the beat
/// intake, the redaction floor, the SPA relay and this directory all accept
/// the wider 1..=32 shape so an id the runner never minted is a drop/404,
/// never a grammar rejection.
pub const TERM_ID_MAX: usize = 32;

/// `^[a-z0-9]{1,32}$` — the one grammar on every surface except the runner
/// mint (8..=12): the kb-beat hook, the beat intake, the redaction floor
/// and the SPA relay all accept 1..=32.
pub fn is_valid_term_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= TERM_ID_MAX
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// Verified iff the terminal is known to the runner AND the beat's pid is
/// exactly that pane's pid.
pub fn claim_verified(term: &str, beat_pid: Option<i64>, pane_pid: Option<i64>) -> bool {
    is_valid_term_id(term)
        && beat_pid.is_some()
        && beat_pid == pane_pid
        && pane_pid.is_some_and(|p| p > 0)
}

/// What a verified claim does to the row's `term_bound_unix` (None = the claim is dropped).
pub fn bound_at(
    event: &str,
    same_row_bound_at: Option<i64>,
    another_row_holds: bool,
    now: i64,
) -> Option<i64> {
    match event {
        "start" => Some(now),
        "end" => same_row_bound_at,
        _ => match same_row_bound_at {
            Some(t) => Some(t),
            None if !another_row_holds => Some(now),
            None => None,
        },
    }
}

/// A terminal missing from a runner list has ended only if it was bound at
/// least this long: a list the runner began before the launch cannot carry it,
/// and a list call may take most of a minute.
const ABSENT_MIN_BOUND_SECS: i64 = 60;

/// Which of the `(terminal, bound at)` pairs a runner `list` reply `data`
/// proves ended: listed with a dead pane (the program exited or was killed;
/// the pane stays), or no longer listed.
///
/// Not proof, so nothing is reported: a `stale` entry (its holder did not
/// answer in time, which a slow one does not either), a malformed reply, and
/// an empty list (what the runner also answers when it cannot read its
/// directory).
pub fn ended_in_list(data: &serde_json::Value, bound: &[(String, i64)], now: i64) -> Vec<String> {
    let Some(items) = data
        .as_array()
        .or_else(|| data.get("terms").and_then(|v| v.as_array()))
        .filter(|items| !items.is_empty())
    else {
        return Vec::new();
    };
    bound
        .iter()
        .filter(|(term, bound_at)| {
            let listed = items
                .iter()
                .find(|item| item.get("id").and_then(|v| v.as_str()) == Some(term.as_str()));
            match listed {
                Some(item) => item.get("pane_dead").and_then(|v| v.as_bool()) == Some(true),
                None => now - *bound_at >= ABSENT_MIN_BOUND_SECS,
            }
        })
        .map(|(term, _)| term.clone())
        .collect()
}

/// In-memory directory of terminal id -> pane pid, refreshed from the
/// runner's `list` reply. No `.await` inside the lock (#15).
/// `refreshed_at` records the `now` of the last successful `replace` and
/// is read only through [`TermDirectory::last_refresh`]; no freshness or
/// expiry check consumes it yet (refresh pacing lives in the caller's
/// minimum-interval gate, not here).
pub struct TermDirectory {
    inner: Mutex<HashMap<String, i64>>,
    refreshed_at: Mutex<Option<i64>>,
    /// DISPBIND2: when each `insert`ed (launch-seeded) entry was added, so a
    /// runner list that STARTED before the seed cannot drop it
    /// ([`TermDirectory::replace_since`]). Lock order: `inner`, then `seeded`.
    seeded: Mutex<HashMap<String, std::time::Instant>>,
}

impl Default for TermDirectory {
    fn default() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
            refreshed_at: Mutex::new(None),
            seeded: Mutex::new(HashMap::new()),
        }
    }
}

impl std::fmt::Debug for TermDirectory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TermDirectory").finish()
    }
}

impl TermDirectory {
    /// A new empty directory.
    pub fn new() -> Self {
        Self::default()
    }

    /// The pane pid known for `id`, if any.
    pub fn pane_pid(&self, id: &str) -> Option<i64> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .copied()
    }
    /// DISPCLEAN: the last applied runner list holds `id` WITH a pane pid.
    /// The directory only stores listed terminals that carry a pane pid
    /// (`parse_term_items` drops an entry without one), so a listed terminal
    /// with no pane pid reads as gone here: that is intended, since a binding
    /// is verified through the pane pid and nothing can be bound to such a
    /// terminal. Unknown ONLY when a list was ever applied (`last_refresh` is
    /// set) and `id` is absent from it; a directory that was never refreshed
    /// fails closed (every id counts as known, so a binding is never
    /// dismissed on a guess).
    pub fn knows(&self, id: &str) -> bool {
        self.last_refresh().is_none() || self.pane_pid(id).is_some()
    }

    /// The `now` of the last successful `replace`, if any.
    pub fn last_refresh(&self) -> Option<i64> {
        *self.refreshed_at.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Add (or update) ONE entry without touching the others. The dispatch
    /// launch path seeds the new terminal from the runner's launch reply so
    /// the child's first beat can verify before any list ran. A non-positive
    /// pid is ignored (nothing binds on a guess).
    pub fn insert(&self, id: &str, pid: i64) {
        if pid <= 0 || !is_valid_term_id(id) {
            return;
        }
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.insert(id.to_string(), pid);
        self.seeded
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_string(), std::time::Instant::now());
    }

    /// Replace the directory with one runner `list` result. Call only on
    /// success — a failed list must never call `replace` (keep the old map).
    pub fn replace(&self, items: impl IntoIterator<Item = (String, i64)>, now: i64) {
        let mut map = HashMap::new();
        for (id, pid) in items {
            map.insert(id, pid);
        }
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        *g = map;
        self.seeded
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        *self.refreshed_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
    }

    /// DISPBIND2: [`Self::replace`] for a list whose runner call STARTED at
    /// `started`. An entry `insert`ed AFTER `started` that the list does not
    /// carry is kept: the list was taken before the launch it would drop.
    /// Entries the list carries are authoritative; every other absent entry
    /// is dropped as before. Returns the ids kept this way.
    pub fn replace_since(
        &self,
        items: impl IntoIterator<Item = (String, i64)>,
        now: i64,
        started: std::time::Instant,
    ) -> Vec<String> {
        let mut map = HashMap::new();
        for (id, pid) in items {
            map.insert(id, pid);
        }
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut seeded = self.seeded.lock().unwrap_or_else(|e| e.into_inner());
        let mut kept = Vec::new();
        seeded.retain(|id, at| {
            if map.contains_key(id) {
                return false;
            }
            if *at > started {
                if let Some(pid) = g.get(id) {
                    map.insert(id.clone(), *pid);
                    kept.push(id.clone());
                    return true;
                }
            }
            false
        });
        *g = map;
        *self.refreshed_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
        kept
    }
}

/// One session a terminal row might be linked to by folder. Built by the
/// route from the live registry and from landed captures; the picker below
/// never sees I/O types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HintCandidate {
    pub session_id: String,
    pub harness: String,
    /// The session's working folder; `None` never matches.
    pub cwd: Option<String>,
    /// Unix seconds of the session's latest activity.
    pub last_activity_unix: i64,
    /// A subagent child (its root differs from its own id).
    pub is_subagent_child: bool,
    /// The terminal id this session holds a VERIFIED binding to, if any. The
    /// picker excludes the session only when that id differs from the row
    /// being hinted; a binding to this very terminal never excludes.
    pub bound_term: Option<String>,
}

/// The derived, unverified folder-match guess for an unbound terminal row:
/// the newest candidate with the same harness and exactly the same cwd
/// (byte equality), active at or after the terminal's start (when known),
/// not a subagent child and not bound to another terminal. Two or more
/// distinct sessions tied on the newest activity are ambiguous: no hint.
/// Pure; never consulted by any gate.
pub fn pick_session_hint(
    term_id: &str,
    term_harness: &str,
    term_cwd: &str,
    term_started_unix: Option<i64>,
    candidates: &[HintCandidate],
) -> Option<String> {
    let mut best: Option<(i64, &str)> = None;
    let mut tied = false;
    for c in candidates {
        if c.harness != term_harness
            || c.cwd.as_deref() != Some(term_cwd)
            || c.is_subagent_child
            || c.bound_term.as_deref().is_some_and(|t| t != term_id)
            || term_started_unix.is_some_and(|t| c.last_activity_unix < t)
        {
            continue;
        }
        match best {
            None => best = Some((c.last_activity_unix, c.session_id.as_str())),
            Some((_, sid)) if sid == c.session_id => {
                if c.last_activity_unix > best.map_or(i64::MIN, |b| b.0) {
                    best = Some((c.last_activity_unix, sid));
                    tied = false;
                }
            }
            Some((at, _)) if c.last_activity_unix > at => {
                best = Some((c.last_activity_unix, c.session_id.as_str()));
                tied = false;
            }
            Some((at, _)) if c.last_activity_unix == at => tied = true,
            Some(_) => {}
        }
    }
    if tied {
        return None;
    }
    best.map(|(_, sid)| sid.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_is_false_only_for_an_absent_id_of_a_refreshed_directory() {
        let d = TermDirectory::new();
        // Never refreshed: fail closed, every id counts as known.
        assert!(d.knows("aaaa1111"));
        d.replace([("aaaa1111".to_string(), 10)], 1);
        assert!(d.knows("aaaa1111"));
        assert!(!d.knows("bbbb2222"));
        d.insert("bbbb2222", 20);
        assert!(d.knows("bbbb2222"));
    }

    #[test]
    fn a_listed_terminal_without_a_pane_pid_reads_as_gone() {
        let d = TermDirectory::new();
        let data = serde_json::json!([
            {"id": "aaaa1111", "pane_pid": 10},
            {"id": "bbbb2222"},
        ]);
        let items = crate::routes::sessions::parse_term_items(&data).unwrap();
        d.replace(items, 1);
        assert!(d.knows("aaaa1111"));
        assert!(!d.knows("bbbb2222"), "no pane pid: nothing can be bound");
    }

    #[test]
    fn a_list_proves_an_end_by_a_dead_pane_or_a_lasting_absence_only() {
        let now = 1_000;
        let old = |id: &str| (id.to_string(), now - 60);
        let bound = [
            old("dead0001"),
            old("live0001"),
            old("slow0001"),
            old("gone0001"),
            // Launched while the list was being read.
            ("new00001".to_string(), now - 59),
        ];
        let rows = serde_json::json!([
            // tmux reports no pid for a dead pane.
            {"id": "dead0001", "pane_pid": null, "pane_dead": true},
            {"id": "live0001", "pane_pid": 10, "pane_dead": false},
            {"id": "slow0001", "pane_pid": null, "pane_dead": false, "stale": true},
        ]);
        let want = ["dead0001", "gone0001"];
        assert_eq!(ended_in_list(&rows, &bound, now), want);
        let wrapped = serde_json::json!({ "terms": rows });
        assert_eq!(ended_in_list(&wrapped, &bound, now), want);
        for no_proof in [serde_json::json!([]), serde_json::json!({"oops": 1})] {
            assert!(ended_in_list(&no_proof, &bound, now).is_empty());
        }
    }

    #[test]
    fn insert_keeps_the_other_entries_and_ignores_a_bad_pid() {
        let d = TermDirectory::new();
        d.replace([("aaaa1111".to_string(), 10)], 1);
        d.insert("bbbb2222", 20);
        assert_eq!(d.pane_pid("aaaa1111"), Some(10));
        assert_eq!(d.pane_pid("bbbb2222"), Some(20));
        d.insert("cccc3333", 0);
        d.insert("BAD ID", 5);
        assert_eq!(d.pane_pid("cccc3333"), None);
        assert_eq!(d.pane_pid("BAD ID"), None);
        // A later list replaces the whole map as before.
        d.replace([("cccc3333".to_string(), 7)], 2);
        assert_eq!(d.pane_pid("bbbb2222"), None);
    }

    #[test]
    fn replace_since_keeps_a_newer_seed_and_drops_an_older_absent_entry() {
        let d = TermDirectory::new();
        d.insert("old00001", 10);
        std::thread::sleep(std::time::Duration::from_millis(5));
        let started = std::time::Instant::now();
        std::thread::sleep(std::time::Duration::from_millis(5));
        d.insert("new00002", 20);
        let kept = d.replace_since([("lst00003".to_string(), 30)], 7, started);
        assert_eq!(kept, vec!["new00002".to_string()]);
        assert_eq!(d.pane_pid("new00002"), Some(20), "the newer seed survives");
        assert_eq!(d.pane_pid("old00001"), None, "an older absent entry goes");
        assert_eq!(d.pane_pid("lst00003"), Some(30));
        assert_eq!(d.last_refresh(), Some(7));
        // A second list that started after the seed drops it (nothing newer).
        let later = std::time::Instant::now();
        d.replace_since([("lst00003".to_string(), 30)], 8, later);
        assert_eq!(d.pane_pid("new00002"), None);
    }

    #[test]
    fn replace_since_prefers_the_list_entry_and_plain_replace_drops_seeds() {
        let d = TermDirectory::new();
        let started = std::time::Instant::now();
        std::thread::sleep(std::time::Duration::from_millis(5));
        d.insert("same0001", 20);
        d.replace_since([("same0001".to_string(), 99)], 1, started);
        assert_eq!(
            d.pane_pid("same0001"),
            Some(99),
            "the list is authoritative"
        );
        d.insert("seed0002", 5);
        d.replace([], 2);
        assert_eq!(d.pane_pid("seed0002"), None, "plain replace is unchanged");
    }

    fn cand(sid: &str, at: i64) -> HintCandidate {
        HintCandidate {
            session_id: sid.into(),
            harness: "claude".into(),
            cwd: Some("/work/demo/repo".into()),
            last_activity_unix: at,
            is_subagent_child: false,
            bound_term: None,
        }
    }
    fn pick(c: &[HintCandidate]) -> Option<String> {
        pick_session_hint("t1", "claude", "/work/demo/repo", Some(100), c)
    }

    #[test]
    fn hint_matches_same_harness_and_exact_cwd() {
        assert_eq!(pick(&[cand("a", 200)]), Some("a".into()));
    }
    #[test]
    fn hint_wrong_harness_is_none() {
        let mut c = cand("a", 200);
        c.harness = "omp".into();
        assert_eq!(pick(&[c]), None);
    }
    #[test]
    fn hint_wrong_cwd_is_none() {
        for bad in [
            "/work/demo/repo/",
            "/Work/demo/repo",
            "/work/demo",
            "/work/demo/repo/sub",
            "/work/demo/rep",
        ] {
            let mut c = cand("a", 200);
            c.cwd = Some(bad.into());
            assert_eq!(pick(&[c]), None, "{bad}");
        }
    }
    #[test]
    fn hint_ambiguous_equal_recency_is_none() {
        assert_eq!(pick(&[cand("a", 200), cand("b", 200)]), None);
        // A tie on a LOWER recency does not make the newest ambiguous.
        assert_eq!(
            pick(&[cand("a", 300), cand("b", 200), cand("c", 200)]),
            Some("a".into())
        );
        // The same session listed twice is not a tie with itself.
        assert_eq!(pick(&[cand("a", 200), cand("a", 200)]), Some("a".into()));
    }
    #[test]
    fn hint_newest_wins_when_recency_differs() {
        assert_eq!(
            pick(&[cand("a", 200), cand("b", 300), cand("c", 250)]),
            Some("b".into())
        );
    }
    #[test]
    fn hint_older_than_term_start_is_none() {
        assert_eq!(pick(&[cand("a", 99)]), None);
        assert_eq!(pick(&[cand("a", 100)]), Some("a".into()));
        // Unknown start: the requirement is skipped, the hint kept.
        assert_eq!(
            pick_session_hint("t1", "claude", "/work/demo/repo", None, &[cand("a", 1)]),
            Some("a".into())
        );
    }
    #[test]
    fn hint_skips_subagent_children() {
        let mut c = cand("child", 300);
        c.is_subagent_child = true;
        assert_eq!(pick(&[c, cand("a", 200)]), Some("a".into()));
    }
    #[test]
    fn hint_skips_session_bound_to_another_term() {
        let mut c = cand("other", 300);
        c.bound_term = Some("t2".into());
        assert_eq!(pick(&[c]), None);
    }
    #[test]
    fn hint_keeps_session_bound_to_this_same_term() {
        let mut c = cand("mine", 300);
        c.bound_term = Some("t1".into());
        assert_eq!(pick(&[c]), Some("mine".into()));
    }
    #[test]
    fn hint_candidate_without_cwd_never_matches() {
        let mut c = cand("a", 200);
        c.cwd = None;
        assert_eq!(pick(&[c]), None);
    }

    #[test]
    fn term_id_grammar_is_the_one_grammar() {
        for ok in ["a", "abc123", &"a".repeat(32)] {
            assert!(is_valid_term_id(ok), "{ok:?} must be accepted");
        }
        for bad in ["", &"a".repeat(33)] {
            assert!(!is_valid_term_id(bad), "{bad:?} must be rejected");
        }
        for bad in ["A1", "a-b", "a b", "é", "-x", "a;b", "ABC"] {
            assert!(!is_valid_term_id(bad), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn claim_verified_requires_an_exact_pid_match() {
        assert!(claim_verified("abc123", Some(4242), Some(4242)));
        assert!(!claim_verified("abc123", None, Some(4242)));
        assert!(!claim_verified("abc123", Some(0), Some(0)));
        assert!(!claim_verified("abc123", Some(9999), Some(4242)));
        assert!(!claim_verified("abc123", Some(4242), None));
        assert!(!claim_verified("Bad", Some(4242), Some(4242)));
    }
    #[test]
    fn last_refresh_tracks_the_last_successful_replace() {
        let dir = TermDirectory::new();
        assert_eq!(dir.last_refresh(), None);
        dir.replace([("abc123".to_string(), 4242)], 1_000_000);
        assert_eq!(dir.last_refresh(), Some(1_000_000));
        dir.replace([("abc123".to_string(), 4242)], 1_000_005);
        assert_eq!(dir.last_refresh(), Some(1_000_005));
    }

    #[test]
    fn bound_at_truth_table() {
        let now = 1000;
        // start: always a fresh bind regardless of prior state.
        assert_eq!(bound_at("start", None, false, now), Some(now));
        assert_eq!(bound_at("start", Some(5), true, now), Some(now));
        assert_eq!(bound_at("start", None, true, now), Some(now));
        // end: keeps an existing bind, never creates one.
        assert_eq!(bound_at("end", Some(5), false, now), Some(5));
        assert_eq!(bound_at("end", Some(5), true, now), Some(5));
        assert_eq!(bound_at("end", None, false, now), None);
        assert_eq!(bound_at("end", None, true, now), None);
        // other: keeps an existing bind; late first bind only when no one holds.
        assert_eq!(bound_at("prompt", Some(5), false, now), Some(5));
        assert_eq!(bound_at("prompt", Some(5), true, now), Some(5));
        assert_eq!(bound_at("prompt", None, false, now), Some(now));
        assert_eq!(bound_at("prompt", None, true, now), None);
        assert_eq!(bound_at("tool", None, true, now), None);
        assert_eq!(bound_at("tool", None, false, now), Some(now));
    }
}
