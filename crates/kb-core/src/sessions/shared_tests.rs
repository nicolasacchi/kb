use super::*;
use crate::sessions::links::{fold_rows, resolve, FileOrigin, LeftAt, LinkProof, OriginFacts};
use crate::sessions::usage_time::UsageSlot;
use serde_json::json;

fn at(min: u32) -> String {
    format!("2026-12-01T10:{min:02}:00.000Z")
}

fn said(key: &str, min: u32) -> Value {
    json!({
        "type": "user", "uuid": key, "timestamp": at(min),
        "message": {"role": "user", "content": format!("ask {key}")},
    })
}

/// An answer that used `tokens` and, with `file`, wrote it.
fn answer(key: &str, min: u32, tokens: u64, file: Option<(&str, &str)>) -> Value {
    let mut content = vec![json!({"type": "text", "text": format!("answer {key}")})];
    if let Some((tool, path)) = file {
        content.push(json!({
            "type": "tool_use", "id": format!("t-{key}"), "name": tool,
            "input": {"file_path": path},
        }));
    }
    json!({
        "type": "assistant", "uuid": key, "timestamp": at(min),
        "message": {
            "role": "assistant", "id": format!("m-{key}"), "model": "model-a", "content": content,
            "usage": {"input_tokens": tokens, "output_tokens": 0},
        },
    })
}

fn text(rows: &[Value]) -> String {
    rows.iter().map(|r| format!("{r}\n")).collect()
}

/// A session: its id, where it is from, and its transcript.
struct One {
    id: &'static str,
    from: Option<(LinkKind, &'static str)>,
    jsonl: String,
}

fn one(id: &'static str, from: Option<(LinkKind, &'static str)>, rows: &[Value]) -> One {
    One {
        id,
        from,
        jsonl: text(rows),
    }
}

/// `compared`: all that were there when they were compared. `saved`: the ones
/// that still are.
fn shares(compared: &[One], saved: &[&str]) -> Shares {
    let keys: Vec<(String, HashSet<String>)> = compared
        .iter()
        .map(|o| (o.id.to_string(), keys_of("claude", &o.jsonl)))
        .collect();
    let mut rows = Vec::new();
    let mut parts = Vec::new();
    for o in compared.iter().filter(|o| saved.contains(&o.id)) {
        rows.push(LinkRow {
            session_id: o.id.to_string(),
            harness: "claude".to_string(),
            facts: OriginFacts {
                origin: o.from.map(|(kind, from)| FileOrigin {
                    kind,
                    harness: "claude".to_string(),
                    session_id: from.to_string(),
                    left_at: LeftAt::default(),
                    proof: LinkProof::ToolPointer,
                }),
                ..OriginFacts::default()
            },
            ..LinkRow::default()
        });
        let others: Vec<_> = keys.iter().filter(|(id, _)| id != o.id).cloned().collect();
        let mut part = shared_parts("claude", std::slice::from_ref(&o.jsonl), &others);
        // As it is read from the row.
        let column = part.remove(0).to_column().unwrap();
        parts.push((o.id.to_string(), SharedPart::from_column(&column).unwrap()));
    }
    let rows = fold_rows(rows);
    Shares::new(&resolve(&[], &rows), &rows, parts)
}

fn own_tokens(shares: &Shares, o: &One) -> u64 {
    let own = parse_session_activity(&o.jsonl).token_total;
    own - shares.repeats(o.id).map_or(0, |c| c.tokens)
}

fn way(from: &'static str) -> Option<(LinkKind, &'static str)> {
    Some((LinkKind::Way, from))
}

/// `a` has four turns; `b` leaves it after the first, `c` after the second.
fn three() -> Vec<One> {
    let turn = |n: u32, tokens: u64| {
        let key = |w: &str| format!("{w}{n}");
        [
            said(&key("u"), n * 2),
            answer(&key("r"), n * 2 + 1, tokens, None),
        ]
    };
    let a: Vec<Value> = [turn(1, 10), turn(2, 20), turn(3, 40), turn(4, 80)].concat();
    let b = [&a[..2], &turn(5, 1_000)[..]].concat();
    let c = [&a[..4], &turn(6, 5_000)[..]].concat();
    vec![
        one("a", None, &a),
        one("b", way("a"), &b),
        one("c", way("a"), &c),
    ]
}

#[test]
fn three_ways_from_two_points_count_each_message_once() {
    let all = three();
    let s = shares(&all, &["a", "b", "c"]);
    let sum: u64 = all.iter().map(|o| own_tokens(&s, o)).sum();
    assert_eq!(sum, 150 + 1_000 + 5_000);
    assert!(s.repeats("a").is_none(), "the first one has all of it");
    let of_b = s.repeats("b").unwrap();
    assert_eq!((of_b.with.as_str(), of_b.answers), ("a", 1));
    assert_eq!(s.repeated_answers("c"), Some((2, "a")));
    // What each session has for itself is not touched.
    assert_eq!(parse_session_activity(&all[1].jsonl).token_total, 1_010);
    for id in ["a", "b", "c"] {
        assert_eq!(s.way_count(id), Some(3), "{id}");
    }
}

#[test]
fn without_the_first_one_the_oldest_that_remains_has_the_common_part() {
    let all = three();
    let s = shares(&all, &["b", "c"]);
    let sum: u64 = all[1..].iter().map(|o| own_tokens(&s, o)).sum();
    // `b` and `c` share the first turn only; the second is now of `c` alone.
    assert_eq!(sum, 10 + 1_000 + 20 + 5_000);
    assert!(s.repeats("b").is_none(), "it went its own way first");
    assert_eq!(s.repeats("c").unwrap().with, "b");
    assert_eq!(s.way_count("c"), Some(2));
    // Only one is left: it counts all it has.
    let s = shares(&all, &["c"]);
    assert_eq!(own_tokens(&s, &all[2]), 5_030);
    assert_eq!(s.way_count("c"), None);
}

#[test]
fn a_copy_of_a_copy_repeats_the_nearest_one() {
    let mut all = three();
    let mut lines: Vec<Value> = all[2].jsonl.lines().map(json_of).collect();
    lines.extend([said("u7", 40), answer("r7", 41, 9, None)]);
    all.push(one("d", way("c"), &lines));
    let s = shares(&all, &["a", "b", "c", "d"]);
    let of_d = s.repeats("d").unwrap();
    assert_eq!((of_d.with.as_str(), of_d.answers), ("c", 3));
    let sum: u64 = all.iter().map(|o| own_tokens(&s, o)).sum();
    assert_eq!(sum, 150 + 1_000 + 5_000 + 9);
}

fn json_of(line: &str) -> Value {
    serde_json::from_str(line).unwrap()
}

#[test]
fn the_common_usage_has_the_steps_of_the_original() {
    let all = three();
    let s = shares(&all, &["a", "b", "c"]);
    let own = parse_session_activity(&all[0].jsonl).usage;
    let common = &s.repeats("c").unwrap().usage;
    let step: &UsageSlot = &common.models[0].slots[0];
    assert_eq!(common.models[0].model.as_deref(), Some("model-a"));
    assert_eq!((step.at, step.input), (own.models[0].slots[0].at, 30));
}

#[test]
fn an_empty_way_and_a_side_question_are_no_ways() {
    let mut all = three();
    all.truncate(2);
    let first: Vec<Value> = all[0].jsonl.lines().map(json_of).collect();
    all.push(one("empty", way("a"), &first));
    let asked = [&first[..], &[said("q1", 50), answer("q2", 51, 3, None)][..]].concat();
    all.push(one("aside", Some((LinkKind::Question, "a")), &asked));
    let s = shares(&all, &["a", "b", "empty", "aside"]);
    assert!(s.is_empty_way("empty") && !s.is_empty_way("b"));
    assert_eq!(s.way_count("a"), Some(2));
    assert_eq!((s.way_count("empty"), s.way_count("aside")), (None, None));
    // What a side question copied is still counted once.
    assert_eq!(own_tokens(&s, &all[3]), 3);
    assert_eq!(s.conversation("aside"), "a");
    // They are of the conversation, and no row of their own in a list of work.
    assert!(s.is_aside("empty") && s.is_aside("aside"));
    assert!(!s.is_aside("a") && !s.is_aside("b"));
    for id in ["a", "b", "aside"] {
        assert_eq!(s.family(id).as_deref(), Some("a"), "{id}");
    }
}

#[test]
fn the_same_conversation_under_a_new_id_is_no_second_way() {
    let mut all = three();
    all.truncate(1);
    let mut lines: Vec<Value> = all[0].jsonl.lines().map(json_of).collect();
    lines.push(said("u9", 55));
    all.push(one("next", Some((LinkKind::Continued, "a")), &lines));
    let s = shares(&all, &["a", "next"]);
    assert_eq!(s.way_count("next"), None);
    assert_eq!(s.repeats("next").unwrap().answers, 4);
}

fn with_files() -> Vec<One> {
    let base = [
        said("u1", 1),
        answer("r1", 2, 1, Some(("Write", "/w/doc.md"))),
        answer("r2", 3, 1, Some(("Edit", "/w/both.rs"))),
    ];
    let edit = |key: &str, min: u32, path: &str| answer(key, min, 1, Some(("Edit", path)));
    let a = [&base[..], &[edit("a1", 10, "/w/both.rs")][..]].concat();
    let b = [
        &base[..],
        &[edit("b1", 5, "/w/both.rs"), edit("b2", 6, "/w/b.rs")][..],
    ]
    .concat();
    vec![one("a", None, &a), one("b", way("a"), &b)]
}

#[test]
fn a_copied_change_is_of_the_first_session_alone() {
    let s = shares(&with_files(), &["a", "b"]);
    assert!(s.repeats_change("b", "/w/doc.md", "write"));
    assert!(!s.repeats_change("a", "/w/doc.md", "write"));
    // It changed this one again itself.
    assert!(!s.repeats_change("b", "/w/both.rs", "edit"));
    assert_eq!((s.repeated_files("a"), s.repeated_files("b")), (0, 1));
}

#[test]
fn files_changed_in_both_ways_are_those_after_the_parting() {
    let all = with_files();
    let s = shares(&all, &["a", "b"]);
    assert_eq!(s.changed_in_both("a"), ["/w/both.rs"]);
    assert_eq!(s.changed_in_both("b"), ["/w/both.rs"]);
    // Without the last change of `a` only `b` changed it after the parting.
    let short: Vec<Value> = all[0].jsonl.lines().take(3).map(json_of).collect();
    let all = [
        one("a", None, &short),
        one(
            "b",
            way("a"),
            &all[1].jsonl.lines().map(json_of).collect::<Vec<_>>(),
        ),
    ];
    let s = shares(&all, &["a", "b"]);
    assert!(s.changed_in_both("a").is_empty() && s.changed_in_both("b").is_empty());
}

#[test]
fn the_files_changed_since_a_message_are_named_once() {
    let a = &with_files()[0].jsonl;
    let named = |min: u32| changed_since(a, &at(min)).into_iter().collect::<Vec<_>>();
    assert_eq!(named(1), ["/w/both.rs", "/w/doc.md"]);
    assert_eq!(named(3), ["/w/both.rs"]);
    assert!(named(11).is_empty());
}

#[test]
fn a_later_capture_changes_only_what_is_its_own() {
    let all = with_files();
    let keys = [("b".to_string(), keys_of("claude", &all[1].jsonl))];
    let short: Vec<Value> = all[0].jsonl.lines().take(3).map(json_of).collect();
    let was = shared_parts("claude", &[text(&short)], &keys);
    assert_eq!(was[0].common[0].since, None);
    let now = went_on(&[all[0].jsonl.clone()], &was);
    let whole = shared_parts("claude", &[all[0].jsonl.clone()], &keys);
    assert_eq!(now, whole);
    assert_eq!(now[0].common[0].since.as_deref(), Some(at(10).as_str()));
}

#[test]
fn a_session_in_parts_shares_by_its_parts() {
    let all = three();
    let lines: Vec<&str> = all[2].jsonl.lines().collect();
    let cut = |rows: &[&str]| rows.iter().map(|l| format!("{l}\n")).collect::<String>();
    let parts = [cut(&lines[..2]), cut(&lines[2..])];
    let keys = [("a".to_string(), keys_of("claude", &all[0].jsonl))];
    let got = shared_parts("claude", &parts, &keys);
    let answers: Vec<u32> = got.iter().map(|p| p.common[0].answers).collect();
    assert_eq!(answers, [1, 1]);
    assert!(got.iter().all(|p| p.common[0].since == Some(at(12))));
}

#[test]
fn a_commit_that_was_copied_is_taken_once() {
    let all = three();
    let mut s = shares(&all, &["a", "b"]);
    let sha = |s: &str| Some(s.to_string());
    let row = s.rows.get_mut("b").unwrap();
    row.part.common[0].commits = vec![
        ("commit".into(), sha("aaa"), None),
        ("push".into(), None, None),
    ];
    let commits = vec![
        ("commit", Some("aaa"), Some("filled in later")),
        ("push", None, None),
        ("push", None, None),
        ("commit", Some("bbb"), None),
    ];
    let own = s.own_commits("b", commits.clone(), |c| *c);
    assert_eq!(own, [("push", None, None), ("commit", Some("bbb"), None)]);
    assert_eq!(s.own_commits("a", commits.clone(), |c| *c), commits);
}

/// omp, as captured: the rest of a row's `uuid` is the session's own, so a copied
/// row is known by its eight characters and its time.
#[test]
fn a_fork_in_omp_counts_once_too() {
    let of = |sid: &str, rows: &[Value]| {
        let mut rows = rows.to_vec();
        for row in &mut rows {
            let id = row["uuid"].as_str().unwrap().to_string();
            row["uuid"] = json!(format!("{id}-0000-4000-8000-{sid}"));
        }
        text(&rows)
    };
    let base = [
        said("aaaaaaa1", 1),
        answer("aaaaaaa2", 2, 10, Some(("Write", "/w/doc.md"))),
    ];
    let old = [&base[..], &[said("aaaaaaa3", 3)]].concat();
    // Equal by chance, at another time: not the same message.
    let new = [
        &base[..],
        &[said("aaaaaaa3", 9), answer("bbbbbbb1", 10, 5, None)],
    ]
    .concat();
    let old = of("00000000000a", &old);
    let new = of("00000000000b", &new);
    let got = shared_parts("omp", &[new], &[("old".to_string(), keys_of("omp", &old))]);
    let common = &got[0].common[0];
    assert_eq!((common.answers, common.tokens), (1, 10));
    assert_eq!(common.until, at(2));
    assert_eq!(common.since.as_deref(), Some(at(9).as_str()));
    assert_eq!(got[0].changes[0].path, "/w/doc.md");
}

#[test]
fn two_sessions_with_nothing_in_common_are_said_to_have_nothing() {
    let all = three();
    let other = text(&[said("x1", 1)]);
    let keys = [("x".to_string(), keys_of("claude", &other))];
    let got = shared_parts("claude", &[all[0].jsonl.clone()], &keys);
    assert_eq!(
        (got[0].common[0].until.as_str(), got[0].common[0].answers),
        ("", 0)
    );
    assert_eq!(SharedPart::from_column("[2,{}]"), None);
}

// invariant:11 what copies have in common is shown and summed, never scored
#[test]
fn no_ranking_module_names_what_copies_share() {
    const RANKERS: &[(&str, &str)] = &[
        ("memory.rs", include_str!("../memory.rs")),
        ("fusion.rs", include_str!("../fusion.rs")),
        ("resurface.rs", include_str!("../resurface.rs")),
        ("triage.rs", include_str!("../triage.rs")),
        ("query.rs", include_str!("../query.rs")),
        ("sessions/projects.rs", include_str!("projects.rs")),
    ];
    for (name, src) in RANKERS {
        for word in ["sessions::shared", "SharedPart", "Shares", "shared_json"] {
            assert!(!src.contains(word), "{name} names `{word}` (#11)");
        }
    }
}
