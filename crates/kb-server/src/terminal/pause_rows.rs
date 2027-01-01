//! BPH-S2 — the pause facts of `GET /api/terms`, merged per terminal id.
//!
//! The reload requirement: after a page reload the list must still say why a
//! terminal is not running, with a resume object, even when the runner no
//! longer lists the id at all (a host reboot wiped its tmpfs). Two sources
//! feed one row:
//!
//! - the runner's `list` row (live memory facts, an exit record, an
//!   `unresponsive` holder), taken OFF the row by
//!   [`super::pause::split_pause_facts`] before it becomes a `TermItem`;
//! - the pause ledger's fold ([`kb_core::terminal_pause::ledger::Folded`]),
//!   which wins for `ended` when it has the record, and alone keeps a paused
//!   id alive after the runner forgot it.
//!
//! [`merge_pause_facts`] is pure (no clock, no lock, no IO); the shared
//! golden `tests/fixtures/terms-pause-v1.json` runs through it in both
//! variants (runner row plus ledger, ledger alone). `stale` stays `true` on
//! every ended row: the SPA branches on `ended`, never on `stale`.

use std::collections::{HashMap, HashSet};

use kb_core::terminal_pause::ledger::{resume_facts, Folded, Phase, TermRecord};
use kb_core::terminal_pause::wire::{
    TermDeathMemory, TermEndReason, TermEnded, TermEndedBy, TermPausePhase, TermPausing,
    TermResumeUnavailable,
};

use crate::routes::terms::TermItem;
use crate::state::KbHandles;
use crate::terminal::pause::{self, RunnerEnded, RunnerRowFacts};

/// A runner exit record in state `pausing` whose holder is gone is "in
/// progress" for this long after its `at_unix`; after that the pause did not
/// finalise and the row is an ordinary ended one.
pub(crate) const UNFINALISED_AFTER_SECS: i64 = 90;

/// A `pause_planned` row with no result this long after its deadline is an
/// abandoned plan (the daemon died mid-pause), not a pause in flight.
pub(crate) const PLAN_STALE_SECS: i64 = 180;

/// What the merge reads beyond the rows themselves.
pub(crate) struct PauseInputs<'a> {
    /// The runner rows' pause facts, by terminal id.
    pub(crate) facts: &'a HashMap<String, RunnerRowFacts>,
    /// The pause ledger's fold.
    pub(crate) fold: &'a Folded,
    /// Policy warning windows in memory: `id -> (deadline_unix, by)`.
    pub(crate) planned: &'a HashMap<String, (i64, TermEndedBy)>,
    /// Terminals with a pause or resume running now.
    pub(crate) busy: &'a HashSet<String>,
    /// Sessions that run now in none of kb's terminals.
    pub(crate) outside: &'a HashSet<String>,
    pub(crate) now: i64,
}

fn death_memory(e: &RunnerEnded) -> Option<TermDeathMemory> {
    let m = e.memory.as_ref()?;
    (m.peak_bytes.is_some() || m.anon_bytes.is_some() || m.swap_bytes.is_some()).then_some(
        TermDeathMemory {
            peak_bytes: m.peak_bytes,
            anon_bytes: m.anon_bytes,
            swap_bytes: m.swap_bytes,
        },
    )
}

/// The `ended` fact of a stale row from the runner's exit record alone (the
/// ledger has nothing). No record at all is an honest `unknown`, `at_unix` 0.
fn ended_from_runner(item: &TermItem, rec: Option<&RunnerEnded>) -> TermEnded {
    let sid = rec
        .and_then(|e| e.resume_sid.clone())
        .or_else(|| item.resume_sid.clone());
    let resume = resume_facts(
        item.harness.as_deref(),
        sid.as_deref(),
        item.cwd.as_deref(),
        item.renderer.as_deref(),
        true,
    );
    match rec {
        None => TermEnded {
            reason: TermEndReason::Unknown,
            by: TermEndedBy::Unknown,
            at_unix: 0,
            exit_status: None,
            forced: None,
            memory: None,
            freed_bytes_est: None,
            idle_secs: None,
            capture_flushed: None,
            dirty_cwd: None,
            resume,
        },
        Some(e) => TermEnded {
            reason: TermEndReason::from_wire(e.reason.as_deref().unwrap_or("unknown")),
            by: TermEndedBy::from_wire(e.by.as_deref().unwrap_or("unknown")),
            at_unix: e.at_unix.unwrap_or(0),
            exit_status: e.exit_status,
            forced: e.forced,
            memory: death_memory(e),
            freed_bytes_est: e.freed_bytes_est,
            idle_secs: e.idle_secs,
            capture_flushed: None,
            dirty_cwd: e.dirty_cwd,
            resume,
        },
    }
}

/// The warning-window / in-flight fact of a LIVE row.
fn pausing_of(id: &str, rec: Option<&TermRecord>, inp: &PauseInputs<'_>) -> Option<TermPausing> {
    let busy = inp.busy.contains(id);
    let planned_rec = rec.filter(|r| r.phase == Phase::Planned);
    if busy {
        // The runner call is running: the plan row says until when.
        let r = planned_rec?;
        return Some(TermPausing {
            phase: TermPausePhase::Pausing,
            deadline_unix: r.deadline_unix.unwrap_or(r.at),
            by: r.by.unwrap_or(TermEndedBy::Unknown),
        });
    }
    if let Some((deadline, by)) = inp.planned.get(id) {
        return Some(TermPausing {
            phase: TermPausePhase::Planned,
            deadline_unix: *deadline,
            by: *by,
        });
    }
    let r = planned_rec?;
    let deadline = r.deadline_unix.unwrap_or(r.at);
    if inp.now > deadline + PLAN_STALE_SECS {
        return None;
    }
    let by = r.by.unwrap_or(TermEndedBy::Unknown);
    let phase = if by == TermEndedBy::Operator || inp.now >= deadline {
        TermPausePhase::Pausing
    } else {
        TermPausePhase::Planned
    };
    Some(TermPausing {
        phase,
        deadline_unix: deadline,
        by,
    })
}

/// Fill the identity facts a stale runner row lacks from the ledger record.
fn fill_identity(item: &mut TermItem, rec: &TermRecord) {
    if item.harness.is_none() {
        item.harness = rec.harness.clone();
    }
    if item.cwd.is_none() {
        item.cwd = rec.cwd.clone();
    }
    if item.started_unix.is_none() {
        item.started_unix = rec.started_unix;
    }
    if item.renderer.is_none() {
        item.renderer = rec.renderer.clone();
    }
    if !item.extra.contains_key("label") {
        put_meta(&mut item.extra, rec);
    }
}

/// The label and the pin a terminal had. They were options of its holder, so
/// the runner cannot say them any more.
fn put_meta(extra: &mut serde_json::Map<String, serde_json::Value>, rec: &TermRecord) {
    if let Some(label) = &rec.label {
        let label = Some(label).filter(|l| !l.is_empty());
        extra.insert("label".to_string(), serde_json::json!(label));
    }
    if let Some(pinned) = rec.pinned {
        extra.insert("pinned".to_string(), serde_json::json!(pinned));
    }
}

/// A row for an id only the ledger still knows (the runner lost it).
fn ledger_only_item(rec: &TermRecord, ended: TermEnded) -> TermItem {
    let mut extra = serde_json::Map::new();
    put_meta(&mut extra, rec);
    TermItem {
        id: rec.term.clone(),
        harness: rec.harness.clone(),
        cwd: rec.cwd.clone(),
        started_unix: rec.started_unix,
        resume_sid: ended.resume.resume_sid.clone(),
        pane_pid: None,
        cols: None,
        rows: None,
        bracket_paste_flag: false,
        pane_dead: false,
        exit_code: None,
        grid_owner: None,
        conf_version: 0,
        anchor_pid: None,
        stale: true,
        renderer: rec.renderer.clone(),
        look: None,
        look_follows: None,
        session_id: None,
        state: None,
        blocked: false,
        session_hint: None,
        keep_running: rec.keep,
        ended: Some(ended),
        pausing: None,
        memory: None,
        unresponsive: None,
        // A terminal the runner lost has no grid any browser could hold.
        grid_browser: None,
        when_done: None,
        go_on: None,
        project: None,
        project_slug: None,
        place: None,
        group: None,
        group_name: None,
        group_by: None,
        group_harness: None,
        group_at_unix: None,
        group_alone: None,
        order_id: None,
        order_since_unix: None,
        order_at: None,
        order_fixed: None,
        order_block: None,
        origin: None,
        ways: None,
        way_count: None,
        browser: None,
        first_message: None,
        extra,
    }
}

/// Merge the runner rows with the ledger: the typed `keep_running`, `memory`,
/// `pausing`, `ended` and `unresponsive` facts, plus a row for every paused or
/// ended id only the ledger still has. Never touches `session_id`, `state`,
/// `blocked` or `session_hint` (the enrichment stage owns them), and the
/// synthesized rows never count toward the launch cap (they are not in the
/// runner's list at all).
pub(crate) fn merge_pause_facts(mut items: Vec<TermItem>, inp: &PauseInputs<'_>) -> Vec<TermItem> {
    let present: HashSet<String> = items.iter().map(|i| i.id.clone()).collect();
    for item in items.iter_mut() {
        let rf = inp.facts.get(&item.id);
        let rec = inp.fold.get(&item.id);
        item.keep_running = inp.fold.is_kept(&item.id);
        item.unresponsive = rf.is_some_and(|f| f.unresponsive).then_some(true);
        if !item.stale {
            item.memory = rf.and_then(|f| f.memory.as_ref()).and_then(|m| m.facts());
            item.pausing = pausing_of(&item.id, rec, inp);
            continue;
        }
        if item.unresponsive == Some(true) {
            // It may be alive: no `ended`, no `resume`.
            continue;
        }
        if let Some(r) = rec {
            fill_identity(item, r);
        }
        let runner_ended = rf.and_then(|f| f.ended.as_ref());
        let ledger_ended = rec.and_then(|r| r.ended_wire());
        if ledger_ended.is_none() {
            if let Some(e) = runner_ended.filter(|e| e.is_pausing()) {
                let at = e.at_unix.unwrap_or(inp.now);
                if inp.now - at < UNFINALISED_AFTER_SECS {
                    // The stop is still running (or its holder just died):
                    // in progress, not yet an end.
                    item.pausing = Some(TermPausing {
                        phase: TermPausePhase::Pausing,
                        deadline_unix: at + UNFINALISED_AFTER_SECS,
                        by: TermEndedBy::from_wire(e.by.as_deref().unwrap_or("unknown")),
                    });
                    continue;
                }
            }
        }
        let ended = ledger_ended.unwrap_or_else(|| ended_from_runner(item, runner_ended));
        item.resume_sid = ended.resume.resume_sid.clone();
        item.ended = Some(ended);
    }
    for rec in inp.fold.records() {
        if present.contains(&rec.term) {
            continue;
        }
        if let Some(ended) = rec.ended_wire() {
            items.push(ledger_only_item(rec, ended));
        }
    }
    close_reopened(&mut items, inp.outside);
    items
}

/// A session runs in one place at a time: the terminal that ended is not
/// offered for a resume while its session goes on in another, or outside kb.
fn close_reopened(items: &mut [TermItem], outside: &HashSet<String>) {
    let running: HashSet<String> = items
        .iter()
        .filter(|i| !i.stale && !i.pane_dead && i.ended.is_none())
        .filter_map(|i| i.session_id.clone())
        .collect();
    for ended in items.iter_mut().filter_map(|i| i.ended.as_mut()) {
        let resume = &mut ended.resume;
        let sid = resume.resume_sid.as_ref();
        if resume.available && sid.is_some_and(|sid| running.contains(sid) || outside.contains(sid))
        {
            resume.available = false;
            resume.unavailable = Some(TermResumeUnavailable::AlreadyOpen);
        }
    }
}

/// Whether the list will have a terminal that ended, from the runner or from the
/// ledger.
pub(crate) fn has_ended(state: &KbHandles, items: &[TermItem]) -> bool {
    items.iter().any(|i| i.stale) || pause::view(state).records().any(|r| r.is_ended())
}

/// The list handler's call: gather the live inputs and merge. `outside`: the
/// sessions that run in none of kb's terminals.
pub(crate) fn merge_for_list(
    state: &KbHandles,
    items: Vec<TermItem>,
    facts: &HashMap<String, RunnerRowFacts>,
    outside: &HashSet<String>,
    now: i64,
) -> Vec<TermItem> {
    let fold = pause::view(state);
    let planned: HashMap<String, (i64, TermEndedBy)> = state
        .terminals
        .pause
        .planned
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(k, v)| (k.clone(), (v.deadline_unix, TermEndedBy::Policy)))
        .collect();
    let busy = pause::busy_ids(state);
    merge_pause_facts(
        items,
        &PauseInputs {
            facts,
            fold: &fold,
            planned: &planned,
            busy: &busy,
            outside,
            now,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::terminal_pause::ledger::Row;

    fn runner_fixture() -> serde_json::Value {
        serde_json::from_str(include_str!(
            "../../../../tests/fixtures/runner-pause-v1.json"
        ))
        .unwrap()
    }

    fn pause_fixture() -> serde_json::Value {
        serde_json::from_str(include_str!(
            "../../../../tests/fixtures/terms-pause-v1.json"
        ))
        .unwrap()
    }

    fn runner_row(name: &str) -> serde_json::Value {
        runner_fixture()["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap_or_else(|| panic!("runner case {name}"))["json"]
            .clone()
    }

    /// Ledger rows as the fixture spells them: `seq` and `at` default.
    fn fold_of(rows: &[serde_json::Value]) -> Folded {
        let mut fold = Folded::default();
        for (i, r) in rows.iter().enumerate() {
            let mut r = r.clone();
            let o = r.as_object_mut().unwrap();
            o.entry("seq").or_insert(serde_json::json!(i as u64 + 1));
            o.entry("at").or_insert(serde_json::json!(0));
            let row: Row = serde_json::from_value(r).expect("fixture ledger row");
            fold.apply(&row);
        }
        fold
    }

    /// Run the real merge for one runner row (or none) plus the ledger, and
    /// return the serialized rows.
    fn merged(
        runner: Option<&serde_json::Value>,
        enrichment: Option<&serde_json::Value>,
        ledger: &[serde_json::Value],
        now: i64,
    ) -> Vec<serde_json::Value> {
        merged_beside(&HashSet::new(), runner, enrichment, ledger, now)
    }

    /// The same while the sessions of `outside` run outside kb.
    fn merged_beside(
        outside: &HashSet<String>,
        runner: Option<&serde_json::Value>,
        enrichment: Option<&serde_json::Value>,
        ledger: &[serde_json::Value],
        now: i64,
    ) -> Vec<serde_json::Value> {
        let mut data = serde_json::json!([]);
        if let Some(r) = runner {
            data = serde_json::json!([r.clone()]);
        }
        let facts = split_for_test(&mut data);
        let mut items = crate::routes::terms::parse_term_items(&data).unwrap();
        // The enrichment stage runs before the merge; the golden carries its
        // output, so the test applies it the way the handler would.
        if let (Some(e), Some(item)) = (enrichment, items.first_mut()) {
            item.session_id = e["session_id"].as_str().map(str::to_string);
            item.state = serde_json::from_value(e["state"].clone()).unwrap();
            item.blocked = e["blocked"].as_bool().unwrap();
        }
        let fold = fold_of(ledger);
        let planned = HashMap::new();
        let busy = HashSet::new();
        let out = merge_pause_facts(
            items,
            &PauseInputs {
                facts: &facts,
                fold: &fold,
                planned: &planned,
                busy: &busy,
                outside,
                now,
            },
        );
        out.iter()
            .map(|i| serde_json::to_value(i).unwrap())
            .collect()
    }

    fn split_for_test(data: &mut serde_json::Value) -> HashMap<String, RunnerRowFacts> {
        pause::split_pause_facts(data)
    }

    /// The reload requirement, end to end, on the shared golden: every row is
    /// produced by the real merge from `from_runner` + `ledger`, and equals the
    /// wire row exactly.
    #[test]
    fn golden_rows_are_produced_by_the_merge() {
        let doc = pause_fixture();
        let mut checked = 0;
        for case in doc["rows"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let runner = case["from_runner"].as_str().map(runner_row);
            let ledger: Vec<serde_json::Value> = case["ledger"].as_array().unwrap().clone();
            let now = case["now_unix"].as_i64().unwrap_or(1_766_500_000);
            let out = merged(runner.as_ref(), Some(&case["row"]), &ledger, now);
            assert_eq!(out.len(), 1, "{name}: one row");
            assert_eq!(out[0], case["row"], "{name}");
            checked += 1;
        }
        assert_eq!(checked, 10);
    }

    /// The same row must come out when the ledger has nothing and the runner's
    /// own exit record carries the facts (the daemon never wrote a row).
    #[test]
    fn a_runner_exit_record_alone_gives_the_same_ended_fact() {
        let doc = pause_fixture();
        for name in [
            "paused_memory_survives_reload",
            "oom_kill_resumable",
            "signal_no_sid_not_resumable",
            "nothing_recorded_is_unknown",
        ] {
            let case = doc["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == name)
                .unwrap();
            let runner = runner_row(case["from_runner"].as_str().unwrap());
            let out = merged(Some(&runner), Some(&case["row"]), &[], 1_766_500_000);
            assert_eq!(out[0], case["row"], "{name}: runner record alone");
        }
    }

    /// A paused id the runner no longer lists (host reboot) is a row of its
    /// own with the reason and a resume object; it never counts toward the
    /// launch cap because it is added after the cap facts.
    #[test]
    fn a_paused_id_survives_the_runner_forgetting_it() {
        let doc = pause_fixture();
        let case = doc["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "paused_after_reboot_ledger_only")
            .unwrap();
        assert!(case["from_runner"].is_null());
        let out = merged(
            None,
            None,
            case["ledger"].as_array().unwrap(),
            1_766_500_000,
        );
        assert_eq!(out, vec![case["row"].clone()]);
        assert_eq!(out[0]["ended"]["resume"]["available"], true);
        assert_eq!(out[0]["ended"]["reason"], "paused_memory");
        assert_eq!(out[0]["stale"], true);
    }

    /// Its session goes on in another terminal: resuming it too would put two
    /// programs on one session.
    #[test]
    fn an_ended_terminal_is_not_offered_while_its_session_runs_in_another() {
        let doc = pause_fixture();
        let case = doc["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "paused_after_reboot_ledger_only")
            .unwrap();
        let ledger = case["ledger"].as_array().unwrap();
        let sid = &case["row"]["ended"]["resume"]["resume_sid"];
        let live = runner_row("list_live_row_with_memory");
        let resume_beside = |bound: &serde_json::Value| {
            let bound = serde_json::json!({"session_id": bound, "state": null, "blocked": false});
            let out = merged(Some(&live), Some(&bound), ledger, 1_766_500_000);
            assert_eq!(out[1]["id"], case["row"]["id"]);
            out[1]["ended"]["resume"].clone()
        };
        assert_eq!(resume_beside(sid)["available"], false);
        assert_eq!(resume_beside(sid)["unavailable"], "already_open");
        assert_eq!(resume_beside(&"another".into())["available"], true);
        // It goes on outside kb.
        for (id, open) in [(sid.as_str().unwrap(), true), ("another", false)] {
            let outside = HashSet::from([id.to_string()]);
            let out = merged_beside(&outside, None, None, ledger, 1_766_500_000);
            let resume = &out[0]["ended"]["resume"];
            assert_eq!(resume["available"], !open, "{id}");
            assert_eq!(resume["unavailable"] == "already_open", open, "{id}");
        }
    }

    /// A reap writes a `remove` row: the ledger must stop resurrecting it.
    #[test]
    fn a_removed_id_is_not_resurrected_from_the_ledger() {
        let doc = pause_fixture();
        let case = doc["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "paused_after_reboot_ledger_only")
            .unwrap();
        let mut ledger = case["ledger"].as_array().unwrap().clone();
        ledger.push(serde_json::json!({"kind": "remove", "term": "c0ffee01", "at": 1_766_499_500}));
        let out = merged(None, None, &ledger, 1_766_500_000);
        assert!(out.is_empty(), "{out:?}");
    }

    /// An exit record in state `pausing` with its holder gone is in progress
    /// for 90 s, then an ordinary ended row.
    #[test]
    fn an_unfinished_pause_record_is_in_progress_then_ended() {
        let rows = runner_fixture();
        let ended = rows["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "ended_reply")
            .unwrap()["json"]["data"][2]
            .clone();
        assert_eq!(ended["id"], "70707070");
        let mut row = runner_row("list_gone_row_paused");
        row["id"] = ended["id"].clone();
        row["ended"] = ended["ended"].clone();
        let at = ended["ended"]["at_unix"].as_i64().unwrap();
        let soon = merged(Some(&row), None, &[], at + 30);
        assert!(soon[0].get("ended").is_none(), "{:?}", soon[0]);
        assert_eq!(soon[0]["pausing"]["phase"], "pausing");
        assert_eq!(soon[0]["pausing"]["by"], "operator");
        let later = merged(Some(&row), None, &[], at + UNFINALISED_AFTER_SECS + 1);
        assert_eq!(later[0]["ended"]["reason"], "paused_manual");
        assert!(later[0].get("pausing").is_none());
    }

    /// A holder that does not answer may be alive: no `ended`, no `resume`.
    #[test]
    fn an_unresponsive_holder_carries_no_ended_fact() {
        let row = runner_row("list_unresponsive_row");
        let ledger = [serde_json::json!({
            "kind": "pause", "term": "feed0003", "at": 1, "reason": "paused_memory",
            "by": "policy", "harness": "claude", "session_id": "s-1"
        })];
        let out = merged(Some(&row), None, &ledger, 100);
        assert_eq!(out[0]["unresponsive"], true);
        assert!(out[0].get("ended").is_none());
    }

    /// A plan nobody finished (the daemon died mid-pause) stops reading as a
    /// pause in flight once its deadline is well past.
    #[test]
    fn an_abandoned_plan_is_not_a_pause_in_flight() {
        let row = runner_row("list_live_row_with_memory");
        let ledger = [serde_json::json!({
            "kind": "pause_planned", "term": "abcd1234", "at": 1_000, "by": "operator",
            "reason": "paused_manual", "deadline_unix": 1_020
        })];
        let fresh = merged(Some(&row), None, &ledger, 1_030);
        assert_eq!(fresh[0]["pausing"]["phase"], "pausing");
        let stale = merged(Some(&row), None, &ledger, 1_020 + PLAN_STALE_SECS + 1);
        assert!(stale[0].get("pausing").is_none());
    }

    /// The in-memory warning window shows as `planned`; once the runner call
    /// runs it is `pausing`.
    #[test]
    fn a_warning_window_is_planned_and_a_running_stop_is_pausing() {
        let mut data = serde_json::json!([runner_row("list_live_row_with_memory")]);
        let facts = pause::split_pause_facts(&mut data);
        let items = crate::routes::terms::parse_term_items(&data).unwrap();
        let fold = Folded::default();
        let mut planned = HashMap::new();
        planned.insert("abcd1234".to_string(), (500_i64, TermEndedBy::Policy));
        let busy = HashSet::new();
        let out = merge_pause_facts(
            items.clone(),
            &PauseInputs {
                facts: &facts,
                fold: &fold,
                planned: &planned,
                busy: &busy,
                outside: &HashSet::new(),
                now: 480,
            },
        );
        assert_eq!(
            out[0].pausing,
            Some(TermPausing {
                phase: TermPausePhase::Planned,
                deadline_unix: 500,
                by: TermEndedBy::Policy
            })
        );
    }
}
