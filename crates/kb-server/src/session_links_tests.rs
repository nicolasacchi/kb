use super::*;

fn act(request: &str) -> LedgerRow {
    LedgerRow {
        schema: SCHEMA.to_string(),
        request: request.to_string(),
        at: 10,
        state: LinkState::Planned,
        kind: LinkKind::Way,
        by: LinkBy::You,
        proof: LinkProof::Act,
        child: LinkChild {
            harness: "omp".to_string(),
            ..LinkChild::default()
        },
        from: LinkFrom {
            harness: "omp".to_string(),
            session_id: "s0".to_string(),
        },
        left_at: LeftAt::default(),
    }
}

fn line(row: &LedgerRow) -> Vec<u8> {
    let mut line = serde_json::to_vec(row).unwrap();
    line.push(b'\n');
    line
}

// invariant:6 a torn last line spoils only itself, an unknown schema is left alone
#[test]
fn a_torn_line_spoils_only_itself_and_an_unknown_schema_is_not_touched() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state").join("session-links.jsonl");
    assert_eq!(load(&path), Ok(Vec::new()), "no file yet");
    append(&path, &line(&act("l_1"))).unwrap();
    let mut text = std::fs::read(&path).unwrap();
    text.extend_from_slice(b"{\"schema\":\"kb-session-link/1\",\"requ");
    std::fs::write(&path, text).unwrap();
    append(&path, &line(&act("l_2"))).unwrap();
    let ids: Vec<String> = load(&path)
        .unwrap()
        .into_iter()
        .map(|r| r.request)
        .collect();
    assert_eq!(ids, ["l_1", "l_2"]);

    let newer = b"{\"schema\":\"kb-session-link/2\",\"what\":1}\n";
    std::fs::write(&path, newer).unwrap();
    assert_eq!(load(&path), Err(NotKept));
    assert_eq!(std::fs::read(&path).unwrap(), newer);
}

#[test]
fn an_act_that_ended_does_not_change_again() {
    let planned = act("l_1");
    let opened = next_row(std::slice::from_ref(&planned), "l_1", |row| {
        row.state = LinkState::Opened;
    });
    assert_eq!(opened.len(), 1);
    assert!(next_row(&opened, "l_1", |row| row.state = LinkState::Failed).is_empty());
    assert!(next_row(std::slice::from_ref(&planned), "l_1", |_| {}).is_empty());
    assert!(
        next_row(std::slice::from_ref(&planned), "l_2", |row| row.state =
            LinkState::Failed)
        .is_empty()
    );
}

// ---- the files of a new Claude Code session ----

#[test]
fn the_old_file_that_names_the_new_session_is_its_parent() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("projects");
    let folder = dir.join("-work-demo");
    std::fs::create_dir_all(&folder).unwrap();
    let write = |name: &str, rows: &str| std::fs::write(folder.join(name), rows).unwrap();
    write("other.jsonl", "{\"type\":\"user\"}\n");
    write("new.jsonl", "{\"type\":\"user\"}\n");
    assert_eq!(named_by_a_neighbour(&dir, "/work/demo", "new"), None);
    let goes_on = json!({"type": "continued-in", "continuedInSessionId": "new"});
    write("old.jsonl", &format!("{goes_on}\n"));
    let named = named_by_a_neighbour(&dir, "/work/demo", "new");
    assert_eq!(named, Some((LinkKind::Continued, "old".to_string())));
    assert_eq!(named_by_a_neighbour(&dir, "/work/demo", "third"), None);

    // A background copy says itself who it is from.
    let job = home.path().join("jobs").join("new");
    std::fs::create_dir_all(&job).unwrap();
    std::fs::write(job.join("state.json"), "{\"forkParentSessionId\":\"last\"}").unwrap();
    let named = named_by_a_neighbour(&dir, "/work/demo", "new");
    assert_eq!(named, Some((LinkKind::Way, "last".to_string())));
}

// ---- the captures ----

fn message(uuid: &str, role: &str, minute: u32) -> String {
    let at = format!("2026-01-02T10:{minute:02}:00.000Z");
    json!({"type": role, "uuid": uuid, "timestamp": at,
        "message": {"role": role, "content": format!("words of {uuid}")}})
    .to_string()
}

fn capture(dir: &Path, name: &str, lines: &[String]) -> PathBuf {
    let path = dir.join(format!("{name}.html"));
    std::fs::write(&path, format!("<pre>{}</pre>", lines.join("\n"))).unwrap();
    path
}

fn whole_of(session: &str, harness: &str, paths: &[&PathBuf]) -> Whole {
    Whole {
        session: session.to_string(),
        harness: harness.to_string(),
        artifact_id: format!("art-{session}"),
        paths: paths.iter().map(|p| p.to_path_buf()).collect(),
    }
}

fn near(session: &str, harness: &str, paths: &[&PathBuf], first: Option<&str>) -> Near {
    Near {
        whole: whole_of(session, harness, paths),
        first_message_key: first.map(str::to_string),
        has_origin: false,
    }
}

/// `(session, from, kind, n, first own line)`.
type Line = (String, String, LinkKind, Option<u32>, Option<i64>);

/// What [`among`] says of `own`.
fn said_of(own: &Whole, near: Vec<Near>) -> Vec<Line> {
    let mine = told_by(own, None, &mut { LOOK_BYTES }).unwrap();
    among(own, &mine, near, &mut { LOOK_BYTES })
        .into_iter()
        .map(|f| {
            assert_eq!(f.origin.proof, LinkProof::SharedMessages);
            let o = f.origin;
            (
                f.session,
                o.session_id,
                o.kind,
                o.left_at.n,
                f.own_from_line,
            )
        })
        .collect()
}

fn says_of(session: &str, from: &str, kind: LinkKind, n: u32, own: Option<i64>) -> Line {
    (session.to_string(), from.to_string(), kind, Some(n), own)
}

#[test]
fn a_copy_is_from_the_one_it_shares_the_most_with() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let old = [message("a1", "user", 1), message("a2", "assistant", 2)];
    let mid: Vec<String> = [&old[..], &[message("b1", "user", 10)]].concat();
    let new: Vec<String> = [&mid[..], &[message("c1", "user", 20)]].concat();
    let went_on: Vec<String> = [&old[..], &[message("a3", "user", 5)]].concat();
    let new = capture(dir, "new", &new);
    let old = capture(dir, "old", &went_on);
    let mid = capture(dir, "mid", &mid);
    let own = whole_of("new", "claude", &[&new]);
    let others = vec![
        near("old", "claude", &[&old], Some("a1")),
        near("mid", "claude", &[&mid], None),
    ];
    assert_eq!(
        said_of(&own, others),
        [says_of("new", "mid", LinkKind::Continued, 2, Some(4))]
    );
}

/// A long session is stored in parts. One of them alone would say that the copy
/// parts at its end, or that the parent is the copy.
#[test]
fn a_session_in_parts_is_compared_as_a_whole() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let first = [message("a1", "user", 1), message("a2", "assistant", 2)];
    let second = [message("a3", "user", 3), message("a4", "user", 9)];
    let more = [message("a3", "user", 3), message("c1", "user", 20)];
    let copy: Vec<String> = [&first[..], &more[..]].concat();
    let (p1, p2) = (capture(dir, "p1", &first), capture(dir, "p2", &second));
    let (c1, c2) = (capture(dir, "c1", &first), capture(dir, "c2", &more));
    let one = capture(dir, "one", &copy);
    let long = || near("long", "claude", &[&p1, &p2], Some("a1"));
    assert_eq!(
        said_of(&whole_of("copy", "claude", &[&one]), vec![long()]),
        [says_of("copy", "long", LinkKind::Way, 2, Some(4))]
    );
    // The copy is in parts too: its own first line is not in the first of them.
    let copy = near("copy", "claude", &[&c1, &c2], Some("a1"));
    assert_eq!(
        said_of(&long().whole, vec![copy]),
        [says_of("copy", "long", LinkKind::Way, 2, None)]
    );
}

/// A copy of omp that names nobody is found by what it shares, as one of Claude
/// Code is.
#[test]
fn a_copy_of_omp_is_found_by_its_messages_too() {
    let tmp = tempfile::tempdir().unwrap();
    let tail = |sid: &str, id: &str, role, minute| message(&format!("{id}-{sid}"), role, minute);
    let old = [
        tail("0000-01", "aaaa0001", "user", 1),
        tail("0000-01", "aaaa0002", "user", 5),
    ];
    let new = [
        tail("0000-02", "aaaa0001", "user", 1),
        tail("0000-02", "cccc0001", "user", 9),
    ];
    let old = capture(tmp.path(), "old", &old);
    let new = capture(tmp.path(), "new", &new);
    let first = "aaaa0001@2026-01-02T10:01:00.000Z";
    assert_eq!(
        said_of(
            &whole_of("new", "omp", &[&new]),
            vec![near("old", "omp", &[&old], Some(first))]
        ),
        [says_of("new", "old", LinkKind::Way, 1, Some(2))]
    );
}

#[test]
fn the_same_words_at_the_same_time_are_no_link() {
    let tmp = tempfile::tempdir().unwrap();
    let mine = [message("a1", "user", 1), message("a2", "assistant", 2)];
    let other = |l: &String| l.replace("a1", "b1").replace("a2", "b2");
    let twin: Vec<String> = mine.iter().map(other).collect();
    let mine = capture(tmp.path(), "one", &mine);
    let twin = capture(tmp.path(), "two", &twin);
    let twin = near("two", "claude", &[&twin], Some("b1"));
    assert!(said_of(&whole_of("one", "claude", &[&mine]), vec![twin]).is_empty());
}
