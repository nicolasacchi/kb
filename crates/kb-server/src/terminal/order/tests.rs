use super::*;
use crate::terminal::when_done::tests::{hears, rig, SID, TERM};

const PROJ: &str = "project:proj";

fn ids(terms: &[&str]) -> HashSet<String> {
    terms.iter().map(|t| t.to_string()).collect()
}

/// A running terminal of the list, `(id, session, start)`.
fn row(term: &str, session: Option<&str>, started: i64) -> Listed {
    Listed {
        term: term.to_string(),
        session: session.map(str::to_string),
        started_unix: Some(started),
    }
}

/// What the tick brings at `now`: these run, all in one project.
fn seen(running: &[Listed], now: i64) -> Seen {
    let block = |r: &Listed| (r.term.clone(), PROJ.to_string());
    Seen {
        sure_before: now - FRESH_SECS,
        ids: running.iter().map(|r| r.term.clone()).collect(),
        running: running.to_vec(),
        over: Vec::new(),
        blocks: running.iter().map(block).collect(),
    }
}

/// Three terminals, `a` the oldest, each with the session `s-<id>`.
fn three() -> (Doc, Vec<Listed>) {
    let rows = vec![
        row("a", Some("s-a"), 100),
        row("b", Some("s-b"), 200),
        row("c", Some("s-c"), 300),
    ];
    let mut doc = Doc::empty();
    assert!(doc.settle(&seen(&rows, 1_000), 1_000));
    (doc, rows)
}

fn ask(term: &str, before: Option<&str>, after: Option<&str>, rows: &[&str]) -> TermOrderMove {
    let shown = |t: &&str| TermOrderRow {
        term: t.to_string(),
        block: PROJ.to_string(),
    };
    TermOrderMove {
        term: term.to_string(),
        before: before.map(str::to_string),
        after: after.map(str::to_string),
        rows: rows.iter().map(shown).collect(),
    }
}

/// The terminals that have a place in the block, in their order.
fn order(doc: &Doc) -> Vec<&str> {
    let mut out = Vec::new();
    for chain in &doc.chains {
        if chain.block.as_deref() != Some(PROJ) {
            continue;
        }
        let of = doc.terms.iter().filter(|(_, t)| t.chain == chain.id);
        out.extend(of.map(|(id, _)| id.as_str()));
    }
    out
}

/// When the first terminal of its chain started.
fn since(doc: &Doc, term: &str) -> i64 {
    doc.chain(doc.terms[term].chain).unwrap().since_unix
}

#[test]
fn a_block_nobody_moved_has_no_places() {
    let (doc, _) = three();
    assert!(doc.still().is_empty());
    assert!(order(&doc).is_empty());
}

#[test]
fn a_move_keeps_the_order_the_page_showed_and_moves_one_row() {
    let (mut doc, _) = three();
    // The page had the newest first.
    let shown = ["c", "b", "a"];
    doc.arrange(&ask("a", Some("c"), None, &shown), &[], 1_000);
    assert_eq!(order(&doc), ["a", "c", "b"]);
    doc.arrange(&ask("a", None, Some("c"), &shown), &[], 1_000);
    assert_eq!(order(&doc), ["c", "a", "b"]);
}

#[test]
fn two_moves_at_the_same_time_are_both_kept() {
    let (mut doc, _) = three();
    let shown = ["c", "b", "a"];
    // The second device still shows what was there before the first move.
    doc.arrange(&ask("a", Some("c"), None, &shown), &[], 1_000);
    doc.arrange(&ask("c", None, Some("b"), &shown), &[], 1_000);
    assert_eq!(order(&doc), ["a", "b", "c"]);
}

#[test]
fn a_new_terminal_goes_to_the_end_and_stays_there() {
    let (mut doc, mut rows) = three();
    doc.arrange(&ask("a", Some("c"), None, &["c", "b", "a"]), &[], 1_000);
    rows.push(row("d", None, 2_000));
    assert!(doc.settle(&seen(&rows, 2_000), 2_000));
    assert_eq!(order(&doc), ["a", "c", "b", "d"]);
    assert!(!doc.settle(&seen(&rows, 2_001), 2_001), "nothing new");
}

#[test]
fn one_that_starts_again_stands_where_it_stood() {
    let (mut doc, _) = three();
    doc.arrange(&ask("a", Some("c"), None, &["c", "b", "a"]), &[], 1_000);
    // `c` ended, and was tidied away long before its session goes on.
    let left = [row("a", Some("s-a"), 100), row("b", Some("s-b"), 200)];
    assert!(doc.settle(&seen(&left, 5_000), 5_000));
    doc.trim();
    assert_eq!(order(&doc), ["a", "b"], "a closed one leaves no hole");
    assert!(doc.started("c2", "s-c", Start::GoesOn, &ids(&["a", "b"]), 6_000));
    assert_eq!(order(&doc), ["a", "c2", "b"]);
}

#[test]
fn it_counts_from_the_first_start_in_a_block_nobody_moved() {
    let (mut doc, _) = three();
    assert!(doc.started("b2", "s-b", Start::GoesOn, &ids(&["a", "c"]), 9_000));
    assert_eq!(since(&doc, "b2"), 200);
    // Found by its session alone too: the list has the terminal, no start did.
    let rows = [
        row("a", Some("s-a"), 100),
        row("b2", Some("s-b"), 9_000),
        row("c2", Some("s-c"), 9_500),
    ];
    doc.settle(&seen(&rows, 9_600), 9_600);
    assert_eq!(since(&doc, "c2"), 300);
}

#[test]
fn a_paused_one_kb_never_saw_running_gives_its_place_too() {
    let mut doc = Doc::empty();
    let mut now = seen(&[], 1_000);
    now.over = vec![row("old", Some("s-old"), 50)];
    now.ids = ids(&["old"]);
    assert!(doc.settle(&now, 1_000));
    assert!(doc.started("new", "s-old", Start::GoesOn, &ids(&[]), 2_000));
    assert_eq!(since(&doc, "new"), 50);
}

#[test]
fn a_copy_is_a_row_of_its_own_next_to_its_origin() {
    let shown = ["c", "b", "a"];
    let runs = ids(&shown);
    // Another way of it, and the same session in a second terminal.
    for how in [Start::Beside, Start::GoesOn] {
        let (mut doc, _) = three();
        doc.arrange(&ask("a", Some("c"), None, &shown), &[], 1_000);
        assert!(doc.started("c2", "s-c", how, &runs, 2_000));
        assert_eq!(order(&doc), ["a", "c", "c2", "b"], "{how:?}");
        assert_eq!(doc.sessions["s-c"].chain, doc.terms["c"].chain);
    }
}

#[test]
fn one_without_a_session_is_started_in_place_of_one_that_is_over() {
    let (mut doc, _) = three();
    let a = row("a", Some("s-a"), 100);
    let shown = ["c", "sh", "a"];
    doc.arrange(
        &ask("a", Some("sh"), None, &shown),
        &[row("sh", None, 400)],
        1_000,
    );
    assert_eq!(order(&doc), ["c", "a", "sh"]);
    // A list brought the new one a moment before its start was written down.
    let sh2 = row("sh2", None, 2_000);
    doc.enrol(&sh2, &ids(&["a", "sh2"]), 2_000);
    assert!(doc.in_place("sh2", "sh", &[a.clone(), sh2.clone()], 2_000));
    assert_eq!(doc.terms["sh2"].chain, doc.terms["sh"].chain);
    assert_eq!(since(&doc, "sh2"), 400);
    // A copy of one that runs stands next to it.
    assert!(doc.in_place("a2", "a", &[a, sh2], 2_001));
    assert_eq!(order(&doc), ["c", "a", "a2", "sh", "sh2"]);
    assert!(!doc.in_place("x", "nobody", &[], 2_002));
}

#[test]
fn a_copy_that_runs_alone_keeps_its_own_place_when_it_starts_again() {
    let (mut doc, mut rows) = three();
    let shown = ["c", "b", "a"];
    doc.arrange(&ask("a", Some("c"), None, &shown), &[], 1_000);
    let runs = ids(&["a", "b", "c", "c2"]);
    assert!(doc.started("c2", "s-c", Start::GoesOn, &runs, 1_100));
    doc.bind("s-c", "c2", &runs, 1_101);
    let four = ["a", "c", "c2", "b"];
    doc.arrange(&ask("c2", None, Some("b"), &four), &[], 1_102);
    assert_eq!(order(&doc), ["a", "c", "b", "c2"]);
    // The first one is closed, then the copy is started again.
    rows.pop();
    rows.push(row("c2", Some("s-c"), 1_100));
    doc.settle(&seen(&rows, 5_000), 5_000);
    assert!(doc.started("c3", "s-c", Start::GoesOn, &ids(&["a", "b"]), 6_000));
    assert_eq!(order(&doc), ["a", "b", "c2", "c3"]);
}

#[test]
fn two_that_run_in_one_place_are_told_apart() {
    let (mut doc, _) = three();
    doc.arrange(&ask("a", Some("c"), None, &["c", "b", "a"]), &[], 1_000);
    // `c` was paused, its session went on in `c2`, which has another one by now;
    // then `c` itself runs again.
    assert!(doc.started("c2", "s-c", Start::GoesOn, &ids(&["a", "b"]), 2_000));
    doc.bind("s-x", "c2", &ids(&["a", "b", "c2"]), 2_001);
    let rows = [
        row("a", Some("s-a"), 100),
        row("b", Some("s-b"), 200),
        row("c2", Some("s-x"), 2_000),
        row("c", Some("s-c"), 3_000),
    ];
    assert!(doc.settle(&seen(&rows, 3_001), 3_001));
    assert_eq!(order(&doc), ["a", "c2", "c", "b"]);
    assert_eq!(doc.sessions["s-c"].chain, doc.terms["c"].chain);
    assert!(!doc.settle(&seen(&rows, 3_002), 3_002), "and that is all");
}

#[test]
fn a_session_that_is_not_known_gives_no_place() {
    let (mut doc, _) = three();
    assert!(!doc.started("x", "s-other", Start::GoesOn, &ids(&["a"]), 2_000));
    assert!(!doc.terms.contains_key("x"));
}

#[test]
fn another_conversation_in_the_same_terminal_moves_nothing() {
    let (mut doc, _) = three();
    let shown = ["c", "b", "a"];
    doc.arrange(&ask("a", Some("c"), None, &shown), &[], 1_000);
    // A new one, and then one that stood elsewhere and whose terminal is over.
    let runs = ids(&["b", "c"]);
    assert_eq!(doc.bind("s-new", "b", &runs, 2_000), Applied::QUIET);
    assert_eq!(doc.bind("s-a", "b", &runs, 2_000), Applied::QUIET);
    assert_eq!(order(&doc), ["a", "c", "b"]);
    assert_eq!(doc.bind("s-a", "b", &runs, 2_001), Applied::NOTHING);
}

#[test]
fn a_session_brings_its_place_to_a_terminal_nobody_placed() {
    let (mut doc, _) = three();
    doc.arrange(&ask("a", Some("c"), None, &["c", "b", "a"]), &[], 1_000);
    // A shell in which the operator typed the resume himself; `c` is over.
    let rows = [
        row("a", Some("s-a"), 100),
        row("b", Some("s-b"), 200),
        row("sh", None, 3_000),
    ];
    doc.settle(&seen(&rows, 3_000), 3_000);
    assert_eq!(order(&doc).last(), Some(&"sh"));
    let runs = ids(&["a", "b", "sh"]);
    assert_eq!(doc.bind("s-c", "sh", &runs, 3_001), Applied::SHOWS);
    assert_eq!(order(&doc), ["a", "sh", "b"]);
}

#[test]
fn a_row_the_operator_placed_stays_whatever_is_opened_in_it() {
    let (mut doc, _) = three();
    let rows = [
        row("a", Some("s-a"), 100),
        row("b", Some("s-b"), 200),
        row("sh", None, 3_000),
    ];
    doc.settle(&seen(&rows, 3_000), 3_000);
    doc.arrange(&ask("sh", Some("a"), None, &["a", "b", "sh"]), &[], 3_000);
    let runs = ids(&["a", "b", "sh"]);
    doc.bind("s-c", "sh", &runs, 3_001);
    assert_eq!(order(&doc), ["sh", "a", "b"]);
}

#[test]
fn the_automatic_order_comes_back_for_one_block_only() {
    let (mut doc, _) = three();
    let mut ask = ask("a", Some("c"), None, &["c", "b", "a"]);
    ask.rows[1].block = "project:other".to_string();
    doc.arrange(&ask, &[], 1_000);
    assert_eq!(doc.still().len(), 2);
    assert!(doc.automatic(&[PROJ.to_string()]));
    assert_eq!(doc.still(), HashSet::from(["project:other"]));
    assert!(!doc.automatic(&[PROJ.to_string()]), "nothing left to do");
}

#[test]
fn a_row_that_went_to_another_block_has_no_place_there_yet() {
    let (mut doc, rows) = three();
    doc.arrange(&ask("a", Some("c"), None, &["c", "b", "a"]), &[], 1_000);
    let mut now = seen(&rows, 1_100);
    now.blocks.insert("c".to_string(), "group:g-1".to_string());
    doc.settle(&now, 1_100);
    assert_eq!(
        order(&doc),
        ["a", "c", "b"],
        "that group does not stand still"
    );
    now.blocks.insert("c".to_string(), PROJ.to_string());
    assert!(!doc.settle(&now, 1_101), "and back it has its place");
}

#[test]
fn what_nothing_lists_is_forgotten_and_a_list_from_before_judges_nothing() {
    let (mut doc, _) = three();
    let shell = row("sh", None, 990);
    doc.settle(&seen(&[shell], 1_000), 1_000);
    assert_eq!(doc.terms.len(), 4, "written a moment ago");
    doc.settle(&seen(&[], 2_000), 2_000);
    doc.trim();
    assert!(doc.terms.is_empty());
    // The sessions may come back; a shell has none.
    assert_eq!((doc.sessions.len(), doc.chains.len()), (3, 3));
}

#[test]
fn over_the_limit_the_oldest_without_a_place_go_first() {
    let (mut doc, _) = three();
    doc.arrange(&ask("a", Some("b"), None, &["b", "a"]), &[], 1_000);
    for n in 0..MAX_SESSIONS as i64 {
        let chain = doc.fresh(n);
        let entry = SessionSeat {
            chain,
            seen_unix: 2_000 + n,
        };
        doc.sessions.insert(format!("s{n}"), entry);
    }
    doc.terms.clear();
    doc.trim();
    assert_eq!(doc.sessions.len(), MAX_SESSIONS);
    assert!(doc.sessions.contains_key("s-a") && doc.sessions.contains_key("s-b"));
    assert!(!doc.sessions.contains_key("s-c") && !doc.sessions.contains_key("s0"));
    assert_eq!(doc.chains.len(), MAX_SESSIONS);
}

#[test]
fn the_body_of_a_move_is_checked() {
    let good = ask(
        "aaaa1111",
        Some("bbbb2222"),
        None,
        &["aaaa1111", "bbbb2222"],
    );
    assert_eq!(issue(&good), None);
    let none = TermOrderMove {
        before: None,
        ..good.clone()
    };
    let both = TermOrderMove {
        after: good.before.clone(),
        ..good.clone()
    };
    let itself = TermOrderMove {
        before: Some("aaaa1111".to_string()),
        ..good.clone()
    };
    let nowhere = TermOrderMove {
        before: Some("cccc3333".to_string()),
        ..good.clone()
    };
    let mut twice = good.clone();
    twice.rows.push(good.rows[0].clone());
    for bad in [none, both, itself, nowhere, twice] {
        assert!(issue(&bad).is_some());
    }
    for (block, ok) in [
        ("project:kb", true),
        ("project:my notes", true),
        ("project:/", true),
        ("project:", false),
        ("project:/work/kb", false),
        ("project:a\nb", false),
        ("group:nothing", false),
        ("kb", false),
    ] {
        assert_eq!(is_block(block), ok, "{block:?}");
    }
}

// ---- the blocks themselves ----

fn ask_block(
    block: &str,
    before: Option<&str>,
    after: Option<&str>,
    shown: &[&str],
) -> TermOrderBlockMove {
    TermOrderBlockMove {
        block: block.to_string(),
        before: before.map(str::to_string),
        after: after.map(str::to_string),
        blocks: shown.iter().map(|b| b.to_string()).collect(),
    }
}

fn blocks(doc: &Doc) -> Vec<&str> {
    doc.blocks.iter().map(|b| b.block.as_str()).collect()
}

/// What a list says when these blocks have a terminal.
fn listing(blocks: &[&str]) -> HashMap<String, String> {
    let row = |(i, b): (usize, &&str)| (format!("t{i}"), b.to_string());
    blocks.iter().enumerate().map(row).collect()
}

const SHOWN: [&str; 4] = ["group:g", "project:a", "project:b", "project:c"];

#[test]
fn a_moved_block_goes_where_it_was_put_and_all_the_others_stay() {
    let mut doc = Doc::empty();
    let up = ask_block("project:c", Some("project:a"), None, &SHOWN);
    doc.arrange_blocks(&up, 1_000);
    assert_eq!(
        blocks(&doc),
        ["group:g", "project:c", "project:a", "project:b"]
    );
    // A project may stand before a named group.
    let top = ask_block("project:c", Some("group:g"), None, &SHOWN);
    doc.arrange_blocks(&top, 1_001);
    assert_eq!(
        blocks(&doc),
        ["project:c", "group:g", "project:a", "project:b"]
    );
    let down = ask_block("project:c", None, Some("project:b"), &SHOWN);
    doc.arrange_blocks(&down, 1_002);
    assert_eq!(blocks(&doc), SHOWN);
    assert!(doc.still().is_empty(), "their rows order themselves still");
}

#[test]
fn two_devices_that_move_blocks_at_the_same_time_are_both_kept() {
    let mut doc = Doc::empty();
    let first = ask_block("project:c", Some("group:g"), None, &SHOWN);
    doc.arrange_blocks(&first, 1_000);
    // This one still shows what was there before.
    let second = ask_block("project:a", None, Some("project:b"), &SHOWN);
    doc.arrange_blocks(&second, 1_000);
    assert_eq!(
        blocks(&doc),
        ["project:c", "group:g", "project:b", "project:a"]
    );
}

#[test]
fn a_new_block_goes_to_the_end_and_an_empty_one_keeps_its_place() {
    let mut doc = Doc::empty();
    assert!(!doc.meet_blocks(&listing(&SHOWN), 900), "nobody moved one");
    let top = ask_block("project:c", Some("group:g"), None, &SHOWN);
    doc.arrange_blocks(&top, 1_000);
    // `b` has no terminal any more, `0` is new.
    let now = listing(&["project:c", "group:g", "project:a", "project:0"]);
    assert!(doc.meet_blocks(&now, 1_100));
    let all = [
        "project:c",
        "group:g",
        "project:a",
        "project:b",
        "project:0",
    ];
    assert_eq!(blocks(&doc), all);
    assert!(!doc.meet_blocks(&now, 1_101), "nothing new");
    doc.trim();
    assert_eq!(blocks(&doc), all);
    // A page that does not show `b` moves another one past its place.
    let shown = ["project:c", "group:g", "project:a", "project:0"];
    let up = ask_block("project:0", Some("project:a"), None, &shown);
    doc.arrange_blocks(&up, 1_200);
    assert_eq!(
        blocks(&doc),
        [
            "project:c",
            "group:g",
            "project:0",
            "project:a",
            "project:b"
        ]
    );
}

#[test]
fn by_name_forgets_the_order_of_the_blocks_and_keeps_the_one_of_the_rows() {
    let (mut doc, _) = three();
    doc.arrange(&ask("a", Some("c"), None, &["c", "b", "a"]), &[], 1_000);
    let top = ask_block("project:c", Some("group:g"), None, &SHOWN);
    doc.arrange_blocks(&top, 1_000);
    let by_name = || {
        Op::Automatic(TermOrderAutomatic {
            blocks: Vec::new(),
            by_name: Some(true),
        })
    };
    assert_eq!(doc.apply(by_name(), 1_001), Applied::SHOWS);
    assert!(doc.blocks.is_empty());
    assert_eq!(order(&doc), ["a", "c", "b"]);
    assert_eq!(doc.apply(by_name(), 1_002), Applied::NOTHING);
}

#[test]
fn over_the_limit_the_blocks_seen_longest_ago_go_first() {
    let mut doc = Doc::empty();
    for n in 0..=MAX_BLOCKS {
        doc.blocks.push(BlockSeat {
            block: format!("project:p{n}"),
            seen_unix: if n == 7 { 10 } else { 1_000 },
        });
    }
    doc.trim();
    assert_eq!(doc.blocks.len(), MAX_BLOCKS);
    assert!(doc.block_at("project:p7").is_none());
}

#[test]
fn the_body_of_a_block_move_is_checked() {
    let two = ["project:a", "project:b"];
    let good = ask_block("project:a", None, Some("project:b"), &two);
    assert_eq!(block_issue(&good), None);
    for bad in [
        ask_block("project:a", None, None, &two),
        ask_block("project:a", Some("project:b"), Some("project:b"), &two),
        ask_block("project:a", Some("project:a"), None, &two),
        ask_block("project:a", Some("project:z"), None, &two),
        ask_block("project:z", Some("project:a"), None, &two),
        ask_block("project:a", Some("project:a"), None, &["project:a"]),
        ask_block(
            "project:a",
            Some("project:b"),
            None,
            &["project:a", "project:b", "project:b"],
        ),
        ask_block(
            "project:a",
            Some("project:/w/b"),
            None,
            &["project:a", "project:/w/b"],
        ),
    ] {
        assert!(block_issue(&bad).is_some());
    }
}

fn item(row: serde_json::Value) -> TermItem {
    serde_json::from_value(row).unwrap()
}

/// The same cases as `ownOrder.test.ts`: both sides name a block alike.
#[test]
fn a_row_stands_in_the_block_the_page_shows_it_in() {
    for (row, want) in [
        (
            serde_json::json!({"id": "a", "project": "kb"}),
            Some("project:kb"),
        ),
        (
            serde_json::json!({"id": "a", "cwd": "/work/notes/"}),
            Some("project:notes"),
        ),
        (serde_json::json!({"id": "a"}), None),
        (
            serde_json::json!({"id": "a", "project": "kb", "group": "g-1"}),
            Some("group:g-1"),
        ),
        (
            serde_json::json!({
                "id": "a", "project": "kb", "group": "g-1", "group_alone": true,
            }),
            Some("project:kb"),
        ),
    ] {
        assert_eq!(block_of(&item(row.clone())).as_deref(), want, "{row}");
    }
}

// ---- with the rest of the daemon ----

async fn row_of(state: &KbHandles, term: &str, resumed: Option<&str>) -> TermItem {
    let row = serde_json::json!({"id": term, "cwd": "/w/proj", "resume_sid": resumed});
    let mut rows = [item(row)];
    name_rows(state, &mut rows).await;
    let [row] = rows;
    row
}

/// `old11111` had the session `SID`, `other111` is moved above it.
async fn moved(state: &Arc<KbHandles>) {
    let known = vec![
        row("old11111", Some(SID), 100),
        row("other111", Some("s-other"), 200),
    ];
    let shown = ["old11111", "other111"];
    let ask = ask("other111", Some("old11111"), None, &shown);
    change(state, Op::Move { ask, known }).await.unwrap();
}

#[tokio::test]
async fn a_change_tells_the_pages_and_names_nothing() {
    let rig = rig().await;
    moved(&rig.state).await;
    let events = rig.state.bus.snapshot_since(0);
    let ours = events.iter().filter(|e| e.type_ == "term.order");
    let told: Vec<_> = ours.map(|e| e.payload.clone()).collect();
    assert_eq!(told, [serde_json::json!({"rev": 1})]);
}

#[tokio::test]
async fn a_started_terminal_has_its_place_before_the_page_hears_of_it() {
    let rig = rig().await;
    let state = &rig.state;
    moved(state).await;
    let was = row_of(state, "old11111", None).await;
    assert_eq!(
        (was.order_fixed, was.order_since_unix),
        (Some(true), Some(100))
    );
    started(state, TERM, SID, Start::GoesOn).await;
    let now = row_of(state, TERM, None).await;
    assert_eq!((now.order_id, now.order_at), (was.order_id, was.order_at));
    assert!(now.order_at.is_some());
    // A daemon that starts again reads it from the file.
    state.terminals.order.set(None);
    let again = row_of(state, TERM, None).await;
    assert_eq!(again.order_at, was.order_at);
}

#[tokio::test]
async fn a_verified_session_brings_its_place_and_a_claim_does_not() {
    let rig = rig().await;
    let state = &rig.state;
    moved(state).await;
    bound(state, SID, TERM).await;
    assert!(!read(state).await.unwrap().terms.contains_key(TERM));
    hears(state, "start", serde_json::json!({})).await;
    for _ in 0..200 {
        if read(state).await.unwrap().terms.contains_key(TERM) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let doc = read(state).await.unwrap();
    assert_eq!(doc.terms[TERM].chain, doc.terms["old11111"].chain);
}

#[tokio::test]
async fn a_row_kb_has_not_written_yet_is_found_by_the_session_it_goes_on_with() {
    let rig = rig().await;
    let state = &rig.state;
    moved(state).await;
    let was = row_of(state, "old11111", None).await;
    let new = row_of(state, "new11111", Some("s1-p02")).await;
    assert_eq!(new.order_at, was.order_at);
}

#[tokio::test]
async fn the_rows_say_where_their_block_stands_after_a_restart_too() {
    let rig = rig().await;
    let state = &rig.state;
    let list = || async {
        let row = |(id, cwd): (&str, &str)| item(serde_json::json!({"id": id, "cwd": cwd}));
        // The two copies of `b` count to it; `0` is new.
        let copy = serde_json::json!({"id": "t2", "cwd": "/w/b-copy", "project": "b"});
        let mut rows = [
            row(("t0", "/w/a")),
            row(("t1", "/w/b")),
            item(copy),
            row(("t3", "/w/0")),
            item(serde_json::json!({"id": "t4"})),
        ];
        name_rows(state, &mut rows).await;
        rows.map(|r| r.order_block)
    };
    assert_eq!(list().await, [None; 5], "nobody moved one");
    let shown = ["project:a", "project:b"];
    let ask = ask_block("project:b", Some("project:a"), None, &shown);
    change(state, Op::MoveBlock(ask)).await.unwrap();
    let want = [Some(1), Some(0), Some(0), Some(2), None];
    assert_eq!(list().await, want);
    state.terminals.order.set(None);
    assert_eq!(list().await, want);
}

#[tokio::test]
async fn a_file_that_cannot_be_read_stays_and_the_rows_say_nothing() {
    let rig = rig().await;
    let state = &rig.state;
    let file = state.paths.term_order_file();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, r#"{"schema":"kb-term-order/9","rev":4}"#).unwrap();
    let row = row_of(state, TERM, None).await;
    assert_eq!((row.order_fixed, row.order_at), (None, None));
    let ask = TermOrderAutomatic {
        blocks: vec![PROJ.to_string()],
        by_name: None,
    };
    let done = change(state, Op::Automatic(ask)).await;
    assert_eq!(done.err(), Some(StoreError::Corrupt));
    let kept = std::fs::read_to_string(&file).unwrap();
    assert!(kept.contains("kb-term-order/9"));
}
