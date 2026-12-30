use super::*;
use crate::sessions::links::{compare, messages_of, omp_origin, LinkKind, Younger};

macro_rules! file {
    ($name:literal) => {
        include_str!(concat!(
            "../../../tests/fixtures/exact_copy/",
            $name,
            ".jsonl"
        ))
    };
}

const CLAUDE: &str = file!("claude");
const CLAUDE_ID: &str = "aaaaaaaa-0000-4000-8000-000000000001";
const CLAUDE_NEW: &str = "bbbbbbbb-0000-4000-8000-000000000002";
const OMP: &str = file!("omp");
const OMP_ID: &str = "0a0a0a0a-0000-7000-8000-000000000001";
const OMP_NEW: &str = "0b0b0b0b-0000-7000-8000-000000000002";
const NOW: &str = "2026-12-02T08:00:00.000Z";

/// `(before row, the file, from the last step, the person's messages in it)`.
type Case = (Option<u32>, &'static str, bool, u32);

const CLAUDE_CASES: [Case; 6] = [
    (Some(3), file!("claude-before-tools"), false, 1),
    // The results of three tools side by side: two hang beside the chain.
    (Some(12), file!("claude-before-picture"), false, 2),
    (Some(18), file!("claude-in-a-turn"), true, 4),
    (Some(20), file!("claude-left-behind"), false, 4),
    (Some(24), file!("claude-after-summary"), false, 4),
    // The last answer has a call that never ended.
    (None, file!("claude-whole"), true, 6),
];
const OMP_CASES: [Case; 6] = [
    (Some(5), file!("omp-before-tools"), false, 1),
    (Some(11), file!("omp-before-picture"), false, 2),
    (Some(15), file!("omp-in-a-turn"), true, 3),
    (Some(17), file!("omp-left-behind"), false, 4),
    (Some(20), file!("omp-after-summary"), false, 4),
    (None, file!("omp-whole"), true, 6),
];

/// The turn id kb gives the row `n` of the two files.
fn turn(n: u32) -> String {
    format!("t-{n:08x}0000")
}

fn claude(source: &str, before: Option<u32>) -> Result<ExactCopy, NoCopy> {
    let before = before.map(turn);
    let before = before.as_deref();
    exact_copy(Harness::Claude, source, CLAUDE_ID, before, CLAUDE_NEW, NOW)
}

fn omp(source: &str, before: Option<u32>) -> Result<ExactCopy, NoCopy> {
    let before = before.map(turn);
    let before = before.as_deref();
    exact_copy(Harness::Omp, source, OMP_ID, before, OMP_NEW, NOW)
}

fn json_rows(text: &str) -> Vec<Value> {
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn a_copy_of_claude_code_is_the_golden_one() {
    for (before, want, from_last_step, _) in CLAUDE_CASES {
        let got = claude(CLAUDE, before).unwrap();
        assert_eq!(got.contents, want, "{before:?}");
        assert_eq!(got.from_last_step, from_last_step, "{before:?}");
    }
}

#[test]
fn a_copy_of_omp_is_the_golden_one() {
    for (before, want, from_last_step, _) in OMP_CASES {
        let got = omp(OMP, before).unwrap();
        assert_eq!(got.contents, want, "{before:?}");
        assert_eq!(got.from_last_step, from_last_step, "{before:?}");
    }
}

#[test]
fn no_copy_has_a_call_without_its_result() {
    for (_, text, ..) in CLAUDE_CASES {
        let rows = json_rows(text);
        let ids = |kind: &str, key: &str| -> Vec<String> {
            let of = rows.iter().flat_map(|r| blocks(r, kind));
            let mut ids: Vec<String> = of.map(|b| b[key].as_str().unwrap().into()).collect();
            ids.sort();
            ids
        };
        assert_eq!(ids("tool_use", "id"), ids("tool_result", "tool_use_id"));
        assert!(!text.contains("file-history-snapshot"));
    }
    for (_, text, ..) in OMP_CASES {
        let rows = json_rows(text);
        let calls = rows.iter().flat_map(|r| blocks(r, "toolCall")).count();
        let answers = rows.iter().filter(|r| role(r) == Some("toolResult"));
        assert_eq!(calls, answers.count());
    }
}

/// The links reader finds the same parent and the same message in the file as
/// the act that made it wrote down.
#[test]
fn the_reader_of_links_finds_where_a_copy_is_from() {
    for (before, text, _, persons) in CLAUDE_CASES {
        let made = claude(CLAUDE, before).unwrap();
        let origin = crate::sessions::parse_session_activity(text).origin.origin;
        let origin = origin.unwrap();
        assert_eq!(origin.kind, LinkKind::Way);
        assert_eq!(origin.session_id, CLAUDE_ID);
        assert_eq!(origin.left_at.message_key, made.message_key, "{before:?}");
        assert_eq!(origin.left_at.n, Some(persons), "{before:?}");

        // Also by the messages alone, once something was said in the copy.
        let more = json!({
            "type": "user", "uuid": "cccccccc-0000-4000-8000-000000000003",
            "timestamp": "2026-12-03T10:00:00.000Z",
            "message": {"role": "user", "content": "goes another way"},
        });
        let (old, new) = (
            messages_of("claude", CLAUDE),
            messages_of("claude", &format!("{text}{more}\n")),
        );
        let shared = compare(&old, &new).unwrap();
        assert_eq!(shared.younger, Younger::Second, "{before:?}");
        assert_eq!(shared.left_at.message_key, made.message_key, "{before:?}");
    }
    for (before, text, ..) in OMP_CASES {
        let made = omp(OMP, before).unwrap();
        let origin = omp_origin(&json_rows(text)[1]).unwrap();
        assert_eq!(origin.kind, LinkKind::Way);
        assert_eq!(origin.session_id, OMP_ID);
        let key = made.message_key.unwrap();
        assert_eq!(key.split('@').next(), origin.at_id.as_deref(), "{before:?}");
    }
}

/// A copy can be copied: the messages keep their first name, so all three are
/// one family.
#[test]
fn a_copy_of_a_copy_names_the_copy_and_keeps_the_messages() {
    let third = "dddddddd-0000-4000-8000-000000000004";
    let copy = file!("claude-before-picture");
    let before = turn(3);
    let got = exact_copy(Harness::Claude, copy, CLAUDE_NEW, Some(&before), third, NOW).unwrap();
    for row in &json_rows(&got.contents)[1..] {
        assert_eq!(row["sessionId"], third);
        assert_eq!(row["forkedFrom"]["sessionId"], CLAUDE_NEW);
        assert_eq!(row["forkedFrom"]["messageUuid"], row["uuid"]);
    }
    assert_eq!(got.contents.matches("forkedFrom").count(), 2);

    let copy = file!("omp-before-picture");
    let third = "0c0c0c0c-0000-7000-8000-000000000003";
    let got = exact_copy(Harness::Omp, copy, OMP_NEW, Some(&turn(5)), third, NOW).unwrap();
    let head = &json_rows(&got.contents)[1];
    assert_eq!(head["parentSession"], OMP_NEW);
    assert_eq!(head["branchOf"], OMP_NEW);
}

#[test]
fn before_the_first_message_there_is_nothing() {
    assert_eq!(claude(CLAUDE, Some(1)), Err(NoCopy::FirstMessage));
    assert_eq!(omp(OMP, Some(2)), Err(NoCopy::FirstMessage));
    // After a `/clear` of omp the conversation begins again.
    let reset = json!({"type": "reset_boundary", "id": "00000003", "parentId": "00000002",
        "timestamp": NOW});
    let lines = OMP.lines().map(|l| match l.contains("\"answer\"") {
        true => reset.to_string(),
        false => l.to_string(),
    });
    let text = lines.collect::<Vec<_>>().join("\n");
    assert_eq!(omp(&text, Some(5)), Err(NoCopy::FirstMessage));
}

#[test]
fn only_a_message_of_the_person_is_a_place_to_start_from() {
    for n in [2, 9, 13, 23, 99] {
        assert_eq!(claude(CLAUDE, Some(n)), Err(NoCopy::NoMessage), "{n}");
    }
    for n in [3, 7, 19, 99] {
        assert_eq!(omp(OMP, Some(n)), Err(NoCopy::NoMessage), "{n}");
    }
}

#[test]
fn a_file_of_another_shape_is_refused() {
    let not = Err(NoCopy::NotRecognised);
    // Half a line that is not the last one.
    let broken = CLAUDE.replacen("{\"type\":\"mode\"", "{\"type", 1);
    assert_eq!(claude(&broken, Some(3)), not);
    // A parent that is not in the file.
    let gone = |text: &str, has: &str| -> String {
        let lines = text.lines().filter(|l| !l.contains(has));
        lines.collect::<Vec<_>>().join("\n")
    };
    let of = |n: u32| format!("\"uuid\":\"{n:08x}-");
    assert_eq!(claude(&gone(CLAUDE, &of(2)), Some(12)), not);
    assert_eq!(omp(&gone(OMP, "\"id\":\"00000003\""), Some(11)), not);
    // No chain at all.
    let flat = CLAUDE.replace("\"parentUuid\"", "\"before\"");
    assert_eq!(claude(&flat, None), not);
    // The message twice.
    let line = CLAUDE.lines().find(|l| l.contains(&of(12))).unwrap();
    assert_eq!(claude(&format!("{line}\n{CLAUDE}"), Some(12)), not);
    // The file of another session, and no new id.
    assert_eq!(
        exact_copy(Harness::Omp, OMP, CLAUDE_ID, None, OMP_NEW, NOW),
        not
    );
    assert_eq!(
        exact_copy(Harness::Claude, CLAUDE, CLAUDE_ID, None, CLAUDE_ID, NOW),
        not
    );
    assert_eq!(claude("", None), not);
}

/// A command that never ended, with an answer after it: nothing is left out in
/// silence.
#[test]
fn an_old_call_without_a_result_is_refused() {
    let without = |text: &str, has: &str| -> String {
        let lines = text.lines().filter(|l| !l.contains(has));
        lines.collect::<Vec<_>>().join("\n")
    };
    let text = without(CLAUDE, "\"content\":\"out c0\"");
    assert_eq!(claude(&text, Some(12)), Err(NoCopy::OpenCall));
    assert!(claude(&text, Some(3)).is_ok());
    let text = OMP.replacen("\"toolCallId\":\"c1\"", "\"toolCallId\":\"other\"", 1);
    assert_eq!(omp(&text, Some(11)), Err(NoCopy::OpenCall));
}

/// While Claude Code runs, the end it named last can be old.
#[test]
fn the_end_is_the_last_row_and_not_the_one_that_was_named_before() {
    let got = claude(CLAUDE, None).unwrap();
    assert!(got.contents.contains("\"content\":\"last\""));
    // Named after the last row, it is the end: the conversation went back.
    let whole = CLAUDE.lines().filter(|l| l.ends_with('}'));
    let mut text: String = whole.map(|l| format!("{l}\n")).collect();
    text.push_str(
        "{\"type\":\"last-prompt\",\"leafUuid\":\"00000002-0000-4000-8000-000000000000\"}\n",
    );
    assert_eq!(
        claude(&text, None).unwrap().contents,
        file!("claude-before-tools")
    );
}

#[test]
fn a_row_keeps_every_byte_that_is_not_changed() {
    let line = r#" { "a" : "x,}\"{" ,"id":"old", "n":1.50,"b":[1,{"id":"in"}]} "#;
    assert_eq!(
        spliced(
            line,
            &[("id", Some("\"new\"")), ("n", None), ("z", Some("[]"))]
        ),
        r#"{"a" : "x,}\"{","id":"new","b":[1,{"id":"in"}],"z":[]}"#
    );
    assert_eq!(spliced("{}", &[("a", Some("1"))]), r#"{"a":1}"#);
}

#[test]
fn the_place_of_a_message_says_how_many_come_after_it() {
    let place = |n: u32| place_of("claude", CLAUDE, Some(&turn(n)));
    let first = place(1).unwrap();
    assert!(first.first && first.left_at.message_key.is_none());
    assert_eq!((first.left_at.n, first.after), (Some(1), 5));
    let picture = place(12).unwrap();
    assert_eq!((picture.left_at.n, picture.after), (Some(3), 3));
    assert_eq!((picture.pictures, picture.first), (1, false));
    let made = claude(CLAUDE, Some(12)).unwrap();
    assert_eq!(picture.left_at.message_key, made.message_key);
    // What was left behind has no number any more.
    let left = place(20).unwrap();
    assert!(left.left_at.is_unknown() && left.after == 0 && !left.first);
    assert_eq!(place(99), None);
    let end = place_of("claude", CLAUDE, None).unwrap();
    assert_eq!((end.left_at.n, end.after), (Some(6), 0));
}

/// Claude Code writes a row in his place when he stops an answer. It is no message of
/// his: it is not counted, and nothing starts there.
#[test]
fn a_stopped_answer_is_no_message_of_the_person() {
    let row = |n: u32, of: &str, kind: &str, content: &str| {
        format!(
            r#"{{"type":"{kind}","uuid":"{n:08x}-0000-4000-8000-000000000000","parentUuid":{of},"sessionId":"{CLAUDE_ID}","timestamp":"2026-12-01T10:00:0{n}.000Z","message":{{"role":"{kind}","content":[{{"type":"text","text":"{content}"}}]}}}}"#
        )
    };
    let of = |n: u32| format!("\"{n:08x}-0000-4000-8000-000000000000\"");
    let text = [
        row(1, "null", "user", "one"),
        row(2, &of(1), "assistant", "half an ans"),
        row(3, &of(2), "user", "[Request interrupted by user]"),
        row(4, &of(3), "user", "two"),
    ]
    .join("\n");
    let place = |n: u32| place_of("claude", &text, Some(&turn(n)));
    assert_eq!(place(1).unwrap().after, 1);
    assert_eq!(place(4).unwrap().left_at.n, Some(2));
    assert_eq!(place(3), None);
}

/// An open call, an answer, and a message without one.
#[test]
fn a_transcript_ends_with_a_whole_answer_or_not() {
    for (cut, answered) in [(0, false), (4, true), (3, false)] {
        let lines: Vec<&str> = CLAUDE.lines().collect();
        let text = lines[..lines.len() - cut].join("\n");
        for turn in [None, Some(turn(12))] {
            let place = place_of("claude", &text, turn.as_deref()).unwrap();
            assert_eq!(place.answered, answered, "without the last {cut}");
        }
    }
}
