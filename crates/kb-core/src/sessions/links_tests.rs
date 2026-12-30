use super::*;
use serde_json::json;

fn cases(group: &str) -> Vec<Value> {
    let raw = include_str!("../../tests/fixtures/session_link_cases.json");
    let all: Value = serde_json::from_str(raw).unwrap();
    let cases = all[group].as_array().unwrap().clone();
    assert!(!cases.is_empty());
    cases
}

fn at(min: i64) -> String {
    format!("2026-12-01T10:{min:02}:00.000Z")
}

/// A Claude Code row: `who` is `you`, `tool` or `summary`.
fn row(sid: &str, key: &str, who: &str, min: i64) -> Value {
    let role = if who == "tool" { "assistant" } else { "user" };
    let mut v = json!({
        "type": role, "sessionId": sid, "uuid": key, "timestamp": at(min),
        "message": {"role": role, "content": [{"type": "text", "text": format!("text {key}")}]},
    });
    if who == "summary" {
        v["isCompactSummary"] = true.into();
    }
    v
}

fn jsonl(rows: &[Value]) -> String {
    rows.iter().map(|r| format!("{r}\n")).collect()
}

fn facts_of(jsonl: &str) -> OriginFacts {
    crate::sessions::parse_session_activity(jsonl).origin
}

#[test]
fn omp_headers_say_what_the_fixture_says() {
    for case in cases("omp") {
        let got = omp_origin(&case["header"]).map(
            |o| json!({"kind": o.kind.as_str(), "session_id": o.session_id, "at_id": o.at_id}),
        );
        assert_eq!(
            got.unwrap_or(Value::Null),
            case["expect"],
            "{}",
            case["name"]
        );
    }
}

#[test]
fn claude_rows_say_where_a_session_is_from() {
    for case in cases("claude") {
        let rows: Vec<Value> = case["child"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let key = r["key"].as_str().unwrap();
                let mut v = row(
                    "new",
                    key,
                    r["who"].as_str().unwrap(),
                    r["min"].as_i64().unwrap(),
                );
                if let Some(of) = r["of"].as_str() {
                    v["forkedFrom"] = json!({"sessionId": of, "messageUuid": key});
                }
                if let Some(of) = r["asked"].as_str() {
                    v["requestSessionId"] = of.into();
                }
                v
            })
            .collect();
        let facts = facts_of(&jsonl(&rows));
        assert_eq!(
            facts.first_message_key.as_deref(),
            case["child"][0]["key"].as_str()
        );
        let got = facts.origin.as_ref().map(|o| {
            json!({
                "kind": o.kind.as_str(), "from": o.session_id, "key": o.left_at.message_key,
                "n": o.left_at.n, "own": facts.own_from_line,
            })
        });
        assert_eq!(
            got.unwrap_or(Value::Null),
            case["expect"],
            "{}",
            case["name"]
        );
    }
}

fn shared_messages(rows: &Value) -> Messages {
    let rows: Vec<String> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let mut words = r.as_str().unwrap().split(' ');
            let (key, who, min) = (
                words.next().unwrap(),
                words.next().unwrap(),
                words.next().unwrap(),
            );
            row("any", key, who, min.parse().unwrap()).to_string()
        })
        .collect();
    messages_of("claude", &rows.join("\n"))
}

#[test]
fn shared_messages_decide_what_two_sessions_are() {
    for case in cases("shared") {
        let got = compare(
            &shared_messages(&case["first"]),
            &shared_messages(&case["second"]),
        );
        let got = got.map(|s| {
            let younger = match s.younger {
                Younger::First => "first",
                Younger::Second => "second",
            };
            let younger = (s.kind != LinkKind::Same).then_some(younger);
            json!({
                "younger": younger, "kind": s.kind.as_str(), "key": s.left_at.message_key,
                "n": s.left_at.n, "own": s.own_from_line,
            })
        });
        assert_eq!(
            got.unwrap_or(Value::Null),
            case["expect"],
            "{}",
            case["name"]
        );
    }
}

/// The person went back to the parent after the copy was made: by the times alone
/// the parent would be the copy.
#[test]
fn a_known_parent_stays_the_parent_when_it_is_written_on_in_later() {
    let parent = shared_messages(&json!(["a1 you 1", "a2 tool 2", "a3 you 5", "a4 you 30"]));
    let copy = shared_messages(&json!(["a1 you 1", "a2 tool 2", "a3 you 5", "c1 you 20"]));
    assert_eq!(compare(&parent, &copy).unwrap().younger, Younger::First);
    let got = compare_with_parent(&parent, &copy).unwrap();
    assert_eq!((got.younger, got.kind), (Younger::Second, LinkKind::Way));
    assert_eq!((got.left_at.n, got.own_from_line), (Some(2), 4));
    // One without a message of its own yet.
    let copy = shared_messages(&json!(["a1 you 1", "a2 tool 2"]));
    let got = compare_with_parent(&parent, &copy).unwrap();
    assert_eq!((got.younger, got.kind), (Younger::Second, LinkKind::Way));
}

fn omp_row(sid_tail: &str, id: &str, who: &str, min: i64) -> Value {
    let mut v = row("omp-session", &format!("{id}{sid_tail}"), who, min);
    v["sessionId"] = "omp-session".into();
    v
}

/// Eight characters can be equal by chance: only together with the time of the
/// row do they name a message.
#[test]
fn one_equal_omp_id_at_another_time_is_no_link() {
    let a = messages_of(
        "omp",
        &omp_row("-1111-4000", "aaaa0001", "you", 1).to_string(),
    );
    let b = messages_of(
        "omp",
        &omp_row("-2222-4000", "aaaa0001", "you", 7).to_string(),
    );
    assert_eq!(compare(&a, &b), None);
    let copy = [
        omp_row("-2222-4000", "aaaa0001", "you", 1).to_string(),
        omp_row("-2222-4000", "bbbb0001", "you", 9).to_string(),
    ];
    let b = messages_of("omp", &copy.join("\n"));
    assert_eq!(compare(&a, &b).unwrap().kind, LinkKind::Continued);
}

#[test]
fn an_omp_capture_carries_what_the_script_read() {
    let meta = json!({
        "type": "adapter-meta", "sessionId": "0c", "harness": "omp",
        "originKind": "way", "originSessionId": "0a", "originAt": format!("bbbb0002@{}", at(2)),
    });
    let rows = [
        meta,
        row("0c", "aaaa0001-tail", "you", 1),
        row("0c", "bbbb0002-tail", "tool", 2),
        row("0c", "cccc0003-tail", "you", 9),
    ];
    let facts = facts_of(&jsonl(&rows));
    let origin = facts.origin.unwrap();
    assert_eq!(
        (origin.kind, origin.harness.as_str()),
        (LinkKind::Way, "omp")
    );
    assert_eq!(origin.left_at.n, Some(1));
    assert_eq!(facts.own_from_line, Some(4));
    assert_eq!(facts.first_message_key, Some(format!("aaaa0001@{}", at(1))));
}

/// omp can name a row that is no message; then no place is said, and the two
/// transcripts are compared.
#[test]
fn a_place_that_is_no_message_of_the_copy_is_not_said() {
    let meta = json!({
        "type": "adapter-meta", "sessionId": "0c", "harness": "omp",
        "originKind": "way", "originSessionId": "0a", "originAt": format!("ffff0009@{}", at(2)),
    });
    let facts = facts_of(&jsonl(&[meta, row("0c", "aaaa0001-tail", "you", 1)]));
    assert!(facts.origin.unwrap().left_at.is_unknown());
    assert_eq!(facts.own_from_line, None);
}

/// A message that was left behind has no number in the conversation.
#[test]
fn what_was_left_behind_is_not_counted() {
    let left = |mut v: Value| {
        v["leftBehind"] = json!({"after": null});
        v
    };
    let omp = |id: &str, who, min| omp_row("-1111-4000", id, who, min);
    let old = [
        omp("aaaa0001", "you", 1),
        left(omp("aaaa0002", "you", 2)),
        omp("aaaa0003", "you", 3),
    ];
    let copy = [
        omp("aaaa0001", "you", 1),
        omp("aaaa0003", "you", 3),
        omp("cccc0001", "you", 9),
    ];
    let (old, copy) = (
        messages_of("omp", &jsonl(&old)),
        messages_of("omp", &jsonl(&copy)),
    );
    assert_eq!(compare(&old, &copy).unwrap().left_at.n, Some(2));
    // The old one went back after the copy was made: there it had its number.
    let old = [omp("aaaa0001", "you", 1), left(omp("aaaa0002", "you", 2))];
    let copy = [
        omp("aaaa0001", "you", 1),
        omp("aaaa0002", "you", 2),
        omp("cccc0001", "you", 9),
    ];
    let (old, copy) = (
        messages_of("omp", &jsonl(&old)),
        messages_of("omp", &jsonl(&copy)),
    );
    assert_eq!(compare(&old, &copy).unwrap().left_at.n, Some(2));
    // The same count in the capture of a copy whose header says where.
    let meta = json!({
        "type": "adapter-meta", "sessionId": "0c", "harness": "omp",
        "originKind": "way", "originSessionId": "0a", "originAt": format!("aaaa0003@{}", at(3)),
    });
    let rows = [
        meta,
        omp("aaaa0001", "you", 1),
        left(omp("aaaa0002", "you", 2)),
        omp("aaaa0003", "you", 3),
    ];
    let origin = facts_of(&jsonl(&rows)).origin.unwrap();
    assert_eq!(origin.left_at.n, Some(2));
}

/// The line of a session's own beginning is the same whoever counts it.
#[test]
fn an_empty_line_counts_as_a_line() {
    let mut copied = row("new", "a1", "you", 1);
    copied["forkedFrom"] = json!({"sessionId": "old", "messageUuid": "a1"});
    let text = format!("\n{}", jsonl(&[copied, row("new", "c1", "you", 9)]));
    assert_eq!(facts_of(&text).own_from_line, Some(3));
}

#[test]
fn a_session_is_not_its_own_origin() {
    let mut own = row("new", "a1", "tool", 1);
    own["requestSessionId"] = "new".into();
    assert_eq!(facts_of(&jsonl(&[own])).origin, None);
}

#[test]
fn the_old_file_can_name_the_session_it_goes_on_in() {
    let rows = [
        row("old", "a1", "you", 1).to_string(),
        json!({"type": "continued-in", "continuedInSessionId": "new"}).to_string(),
        "{\"type\": \"continued-in\", \"continuedInSess".to_string(),
    ];
    assert_eq!(continued_in_of(rows.iter()).as_deref(), Some("new"));
    // Somebody who writes about it links nothing.
    let mut said = row("old", "a2", "you", 2);
    said["message"]["content"][0]["text"] = "continuedInSessionId".into();
    assert_eq!(continued_in_of([said.to_string()].iter()), None);
}

// ------------------------------------------------------------- the ledger

fn act(
    request: &str,
    kind: LinkKind,
    from: &str,
    child: Option<&str>,
    state: LinkState,
) -> LedgerRow {
    LedgerRow {
        schema: SCHEMA.to_string(),
        request: request.to_string(),
        at: 100,
        state,
        kind,
        by: LinkBy::You,
        proof: LinkProof::Act,
        child: LinkChild {
            harness: "claude".into(),
            session_id: child.map(str::to_string),
            term: Some("t1".into()),
        },
        from: LinkFrom {
            harness: "omp".into(),
            session_id: from.to_string(),
        },
        left_at: LeftAt::default(),
    }
}

fn session(id: &str) -> LinkRow {
    LinkRow {
        session_id: id.to_string(),
        harness: "claude".to_string(),
        started_at: 50,
        ..LinkRow::default()
    }
}

fn copied(id: &str, from: &str, kind: LinkKind, n: Option<u32>, proof: LinkProof) -> LinkRow {
    LinkRow {
        facts: OriginFacts {
            origin: Some(FileOrigin {
                kind,
                harness: "claude".into(),
                session_id: from.to_string(),
                left_at: LeftAt {
                    message_key: n.map(|n| format!("k{n}")),
                    n,
                },
                proof,
            }),
            ..OriginFacts::default()
        },
        ..session(id)
    }
}

fn rows(rows: Vec<LinkRow>) -> BTreeMap<String, LinkRow> {
    fold_rows(rows)
}

#[test]
fn a_ledger_survives_a_torn_line_and_refuses_a_schema_it_does_not_know() {
    let row = act("r1", LinkKind::Way, "old", None, LinkState::Planned);
    let line = serde_json::to_string(&row).unwrap();
    let torn = format!("{line}\n{}", &line[..40]);
    assert_eq!(parse_ledger(&torn), Ok(vec![row]));
    let newer = line.replace(SCHEMA, "kb-session-link/2");
    assert_eq!(
        parse_ledger(&format!("{line}\n{newer}\n")),
        Err(UnknownSchema)
    );
}

#[test]
fn one_request_is_one_link_and_an_open_one_stays_open() {
    let rows = [
        act("r1", LinkKind::Way, "old", None, LinkState::Planned),
        act("r1", LinkKind::Way, "old", None, LinkState::Planned),
        act("r1", LinkKind::Way, "old", Some("new"), LinkState::Opened),
        act("r1", LinkKind::Way, "old", None, LinkState::Failed),
    ];
    let acts = fold_ledger(&rows);
    assert_eq!(acts.len(), 1);
    assert_eq!(acts[0].state, LinkState::Opened);
    assert_eq!(acts[0].child.session_id.as_deref(), Some("new"));
}

#[test]
fn the_act_says_what_and_who_and_the_file_says_where() {
    let ledger = [act(
        "r1",
        LinkKind::Back,
        "old",
        Some("new"),
        LinkState::Opened,
    )];
    let known = rows(vec![
        session("old"),
        copied(
            "new",
            "old",
            LinkKind::Way,
            Some(11),
            LinkProof::ToolPointer,
        ),
    ]);
    let links = resolve(&ledger, &known);
    let link = links.origin("new").unwrap();
    assert_eq!(
        (link.kind, link.by, link.proof),
        (LinkKind::Back, LinkBy::You, LinkProof::Act)
    );
    // Eleven stayed: it went back to before the twelfth.
    assert_eq!(link.left_at.n, Some(12));
    assert_eq!(links.ways("old").len(), 1);
}

#[test]
fn a_real_copy_beats_the_line_it_took_over_from_its_parent() {
    let mut copy = copied("new", "mid", LinkKind::Way, None, LinkProof::SharedMessages);
    copy.marker = Some(("omp".into(), "first".into()));
    let mut mid = session("mid");
    mid.marker = Some(("omp".into(), "first".into()));
    let links = resolve(&[], &rows(vec![mid, copy]));
    assert_eq!(links.origin("new").unwrap().from, "mid");
    assert_eq!(links.origin("mid").unwrap().kind, LinkKind::Handover);
    assert_eq!(links.origin("mid").unwrap().by, LinkBy::Unknown);
}

#[test]
fn what_did_not_open_is_not_shown_unless_a_file_proves_it() {
    let failed = [act(
        "r1",
        LinkKind::Way,
        "old",
        Some("new"),
        LinkState::Failed,
    )];
    assert_eq!(
        resolve(&failed, &rows(vec![session("old")]))
            .ways("old")
            .len(),
        0
    );
    let proven = rows(vec![copied(
        "new",
        "old",
        LinkKind::Way,
        None,
        LinkProof::ToolPointer,
    )]);
    let link = resolve(&failed, &proven);
    let link = link.origin("new").unwrap();
    assert_eq!((link.state, link.by), (LinkState::Opened, LinkBy::You));
    // A side question that got no answer does not become another way.
    let asked = [act(
        "r2",
        LinkKind::Question,
        "old",
        Some("new"),
        LinkState::Failed,
    )];
    let links = resolve(&asked, &proven);
    assert_eq!(links.origin("new").unwrap().kind, LinkKind::Question);
    // The file of a session that is from another one proves nothing.
    let other = [act(
        "r3",
        LinkKind::Way,
        "third",
        Some("new"),
        LinkState::Failed,
    )];
    assert_eq!(resolve(&other, &proven).origin("new").unwrap().from, "old");
}

#[test]
fn a_terminal_without_a_session_waits() {
    let ledger = [act(
        "r1",
        LinkKind::Handover,
        "old",
        None,
        LinkState::Planned,
    )];
    let links = resolve(&ledger, &BTreeMap::new());
    assert_eq!(links.pending_in("t1").unwrap().from, "old");
    // Its new session has a name before it begins.
    let named = [act(
        "r1",
        LinkKind::Way,
        "old",
        Some("new"),
        LinkState::Planned,
    )];
    let links = resolve(&named, &BTreeMap::new());
    assert_eq!(links.pending_in("t1").unwrap().from, "old");
    assert!(links.origin("new").is_none());
    assert_eq!(links.ways("old")[0].state, LinkState::Planned);
    // A terminal that goes back has not gone back before the copy is open.
    let back = [act(
        "r1",
        LinkKind::Back,
        "old",
        Some("new"),
        LinkState::Planned,
    )];
    let links = resolve(&back, &BTreeMap::new());
    assert!(links.pending_in("t1").is_none() && links.origin("new").is_none());
}

/// Else it would be over again at once, for the time of its first try.
#[test]
fn an_act_that_is_tried_again_counts_from_then() {
    let first = act("r1", LinkKind::Way, "old", Some("new"), LinkState::Planned);
    let failed = LedgerRow {
        state: LinkState::Failed,
        ..first.clone()
    };
    let mut again = first.clone();
    again.at += 5000;
    again.child.session_id = Some("newer".to_string());
    again.child.term = None;
    let rows = [first, failed, again.clone()];
    assert_eq!(fold_ledger(&rows), [again]);
}

#[test]
fn circles_and_links_to_oneself_are_dropped() {
    let known = rows(vec![
        copied("a", "b", LinkKind::Way, None, LinkProof::ToolPointer),
        copied("b", "a", LinkKind::Way, None, LinkProof::SharedMessages),
        copied("c", "c", LinkKind::Way, None, LinkProof::ToolPointer),
    ]);
    let links = resolve(&[], &known);
    assert_eq!(links.origin("a").unwrap().from, "b");
    assert!(links.origin("b").is_none() && links.origin("c").is_none());
}

#[test]
fn the_parts_of_a_long_session_are_read_from_its_columns() {
    let part = |id: &str, k: i64| LinkRow {
        segment_of: Some("long".into()),
        segment_idx: Some(k),
        // Every part carries the header of the first one.
        ..copied(id, "old", LinkKind::Way, None, LinkProof::ToolPointer)
    };
    let known = rows(vec![part("long-p02", 2), part("long-p03", 3)]);
    let links = resolve(&[], &known);
    assert_eq!(links.origin("long-p02").unwrap().from, "long");
    let third = links.origin("long-p03").unwrap();
    assert_eq!(
        (third.kind, third.from.as_str()),
        (LinkKind::Part, "long-p02")
    );
}

#[test]
fn a_family_leaves_out_side_questions_and_sessions_of_their_own() {
    let known = rows(vec![
        copied("b", "a", LinkKind::Way, None, LinkProof::ToolPointer),
        copied("c", "b", LinkKind::Continued, None, LinkProof::ToolPointer),
        copied("q", "b", LinkKind::Question, None, LinkProof::ToolPointer),
        copied("s", "a", LinkKind::Started, None, LinkProof::ToolPointer),
    ]);
    let links = resolve(&[], &known);
    for member in ["a", "b", "c"] {
        assert_eq!(links.family(member), ["a", "b", "c"]);
    }
    assert_eq!(links.family("q"), ["q"]);
}

#[test]
fn a_later_capture_without_the_fact_erases_nothing() {
    let newest = session("new");
    let older = copied("new", "old", LinkKind::Way, Some(3), LinkProof::ToolPointer);
    let known = rows(vec![newest, older]);
    assert_eq!(
        resolve(&[], &known).origin("new").unwrap().left_at.n,
        Some(3)
    );
}

#[test]
fn the_words_say_only_what_is_known() {
    let way = |kind, n, captured, term: Option<&str>| SessionWay {
        kind,
        harness: "omp".into(),
        session_id: Some("s1".into()),
        term: term.map(str::to_string),
        title: Some("Reader fonts".into()),
        captured,
        left_at: LeftAt {
            message_key: None,
            n,
        },
        by: LinkBy::You,
        at_unix: None,
        state: LinkState::Opened,
        proof: LinkProof::Act,
    };
    let words = |kind, n| way(kind, n, true, None).origin_words();
    assert_eq!(
        words(LinkKind::Way, Some(12)),
        "Another way, from message 12 of Reader fonts"
    );
    assert_eq!(words(LinkKind::Way, None), "Another way of Reader fonts");
    assert_eq!(
        words(LinkKind::Continued, None),
        "Goes on from Reader fonts"
    );
    assert_eq!(
        words(LinkKind::Handover, None),
        "Handed over from omp: Reader fonts"
    );
    assert_eq!(
        way(LinkKind::Way, None, false, Some("t1")).way_words(),
        "Another way: Reader fonts (not saved yet)"
    );
}

// invariant:11
#[test]
fn no_ranking_module_names_the_links() {
    const RANKERS: &[(&str, &str)] = &[
        ("memory.rs", include_str!("../memory.rs")),
        ("fusion.rs", include_str!("../fusion.rs")),
        ("resurface.rs", include_str!("../resurface.rs")),
        ("triage.rs", include_str!("../triage.rs")),
        ("query.rs", include_str!("../query.rs")),
        ("sessions/projects.rs", include_str!("projects.rs")),
    ];
    for (name, src) in RANKERS {
        for word in [
            "sessions::links",
            "links::resolve",
            "origin_session_id",
            "SessionWay",
        ] {
            assert!(
                !src.contains(word),
                "{name} names `{word}`: a link between sessions is shown, never scored (#11)"
            );
        }
    }
}
