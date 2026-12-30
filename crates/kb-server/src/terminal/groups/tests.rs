use super::*;
use crate::dispatch_delivery::{DeliveryService, Op as Act};
use crate::terminal::when_done::tests::{hears, rig, Rig, SID, TERM};
use crate::terminal::wire::Harness;
use kb_core::terminal_pause::ledger::{Kind, Row};

type Said = Result<(Option<GroupResult>, Option<String>), StoreError>;

/// One mutation; `now` is also when it happens.
fn does(doc: &mut Doc, op: Op, now: i64) -> Said {
    doc.apply(op, now).map(|done| (done.result, done.group))
}

/// The omp session `sid` in the terminal `term`.
fn who(sid: &str, term: &str) -> Caller {
    Caller {
        term: term.to_string(),
        session: Some(sid.to_string()),
        harness: Some("omp".to_string()),
    }
}

fn joins(doc: &mut Doc, sid: &str, term: &str, name: &str) -> Result<GroupResult, StoreError> {
    let op = Op::Join(who(sid, term), name.to_string());
    does(doc, op, 20).map(|(result, _)| result.unwrap())
}

fn makes(
    doc: &mut Doc,
    sid: &str,
    term: &str,
    name: &str,
    anyway: bool,
) -> Result<(GroupResult, String), StoreError> {
    let op = Op::Make {
        who: who(sid, term),
        name: name.to_string(),
        anyway,
    };
    does(doc, op, 20).map(|(result, id)| (result.unwrap(), id.unwrap()))
}

/// The operator makes an open group.
fn added(doc: &mut Doc, name: &str) -> String {
    let (_, id) = does(doc, Op::Add(name.to_string(), None), 10).unwrap();
    id.unwrap()
}

fn moves(doc: &mut Doc, term: &str, group: Option<&str>) {
    let to = Target {
        term: Some(term.to_string()),
        session: None,
    };
    does(doc, Op::Move(to, group.map(str::to_string)), 30).unwrap();
}

fn binds(doc: &mut Doc, sid: &str, term: &str) {
    let op = Op::Bound {
        session: sid.to_string(),
        term: term.to_string(),
    };
    does(doc, op, 40).unwrap();
}

fn inherits(doc: &mut Doc, from: &str, term: &str) {
    let op = Op::Inherit {
        from: from.to_string(),
        term: term.to_string(),
    };
    does(doc, op, 40).unwrap();
}

/// `(group, by, from)` of a place, `None` when it is empty.
fn stood(
    doc: &Doc,
    sid: Option<&str>,
    term: Option<&str>,
) -> Option<(Option<String>, GroupBy, Option<String>)> {
    let place = doc.place_of(sid, term)?;
    Some((place.group.clone(), place.by, place.from.clone()))
}

fn patched(doc: &mut Doc, id: &str, ask: GroupPatch, rows: Option<Rows>) -> Said {
    let id = id.to_string();
    does(doc, Op::Patch { id, ask, rows }, 50)
}

fn ask(name: Option<&str>, open: Option<bool>, keep: Option<bool>) -> GroupPatch {
    GroupPatch {
        name: name.map(str::to_string),
        open,
        keep,
    }
}

/// What is listed, `(terminal, session, it runs or waits)`, a day later.
fn listed(rows: &[(&str, Option<&str>, bool)]) -> Rows {
    let row = |(term, sid, stands): &(&str, Option<&str>, bool)| RowNow {
        term: term.to_string(),
        session: sid.map(str::to_string),
        stands: *stands,
    };
    Rows {
        sure_before: 86_400,
        rows: rows.iter().map(row).collect(),
    }
}

// ---- names ----

#[test]
fn a_name_is_one_short_line_of_letters_numbers_and_simple_signs() {
    for (raw, want) in [
        ("Reader fonts", "Reader fonts"),
        ("  Reader \u{20} fonts ", "Reader fonts"),
        (
            "Q&A, part 2 (new) a/b c+d it's e.g.",
            "Q&A, part 2 (new) a/b c+d it's e.g.",
        ),
        ("Perché così", "Perché così"),
        // Written with a combining accent: stored as one letter.
        ("Perche\u{301}", "Perché"),
        ("読書の字体", "読書の字体"),
        ("हिन्दी", "हिन्दी"),
    ] {
        assert_eq!(check_name(raw).as_deref(), Ok(want), "{raw:?}");
    }
    let long = "x".repeat(MAX_NAME_CHARS);
    assert!(check_name(&long).is_ok());
    for raw in [
        "",
        "   ",
        "-rf",
        "--anyway",
        "- list",
        "&",
        "a\nb",
        "a\tb",
        "a\u{202e}b",
        "a\u{200b}b",
        // These count as letters or marks, and show nothing.
        "Corpora\u{fe0f}",
        "Cor\u{fe0e}pora",
        "a\u{3164}b",
        "a\u{34f}b",
        "a\u{1b}[2Jb",
        "a\u{a0}b",
        "\u{301}a",
        &format!("{long}x"),
    ] {
        assert_eq!(check_name(raw), Err(NotAName::Bad), "{raw:?}");
    }
    // Each sign that a shell or a prompt reads as more than a letter.
    for sign in "\"`$\\;|<>*?!#~%^={}[]:@_\u{2019}\u{1f600}".chars() {
        let raw = format!("a{sign}b");
        assert_eq!(check_name(&raw), Err(NotAName::Bad), "{raw:?}");
    }
}

#[test]
fn a_secret_is_no_name_and_is_not_repeated() {
    // In two parts, so that no scanner takes this file for a leak.
    let secret = ["AKIA", "IOSFODNN7EXAMPLQ"].concat();
    let mut doc = Doc::empty();
    let made = makes(&mut doc, "s1", "t1", &secret, false);
    assert_eq!(made, Err(StoreError::Secret));
    assert_eq!(doc.groups.len(), 0);
}

#[test]
fn two_names_are_the_same_without_case_accents_spaces_and_signs() {
    for (a, b) in [
        ("Reader fonts", "reader-FONTS"),
        ("Perché", "perche"),
        ("Q & A", "q/a"),
    ] {
        assert_eq!(fold(a), fold(b), "{a} / {b}");
    }
    assert_ne!(fold("Fonts"), fold("Font"));
    // Marks that are no accents make another word.
    assert_ne!(fold("कि"), fold("की"));
}

#[test]
fn a_name_is_near_another_by_a_word_with_a_meaning_or_by_its_spelling() {
    for (a, b) in [
        ("Corpus", "Corpora"),
        ("Reader fonts", "Fonts of the page"),
        ("Search", "Serch"),
        ("Terminals", "Terminal keys"),
        ("Book export", "Bookexport"),
    ] {
        assert!(is_near(a, b) && is_near(b, a), "{a} / {b}");
    }
    for (a, b) in [
        ("Reader fonts", "Search speed"),
        // Only words that say nothing about it.
        ("New work on the site", "Work for the site"),
        ("Q1", "Q2"),
        ("Card", "Mail"),
        ("Backup", "Search"),
    ] {
        assert!(!is_near(a, b) && !is_near(b, a), "{a} / {b}");
    }
}

// ---- an agent fills an empty place, and no other ----

#[test]
fn a_join_fills_an_empty_place_and_the_same_again_changes_nothing() {
    let mut doc = Doc::empty();
    let id = added(&mut doc, "Reader fonts");
    let none = joins(&mut doc, "s1", "t1", "Search");
    assert_eq!(none, Err(StoreError::NotFound(vec!["Reader fonts".into()])));

    let first = joins(&mut doc, "s1", "t1", "reader FONTS");
    assert_eq!(first, Ok(GroupResult::Joined));
    let at = (Some(id), GroupBy::Command, None);
    assert_eq!(stood(&doc, Some("s1"), None), Some(at.clone()));
    assert_eq!(stood(&doc, None, Some("t1")), Some(at));
    let place = doc.place_of(Some("s1"), None).unwrap();
    assert_eq!(place.harness.as_deref(), Some("omp"));

    let again = Op::Join(who("s1", "t1"), "Reader fonts".to_string());
    let again = doc.apply(again, 21).unwrap();
    assert!(!again.changed && again.result == Some(GroupResult::Already));
}

// invariant:6 only the operator changes a place
#[test]
fn a_join_never_changes_a_choice() {
    let mut doc = Doc::empty();
    let fonts = added(&mut doc, "Reader fonts");
    added(&mut doc, "Search");
    // By the operator, by a command, by inheritance, and "by project".
    moves(&mut doc, "t1", Some(&fonts));
    joins(&mut doc, "s2", "t2", "Reader fonts").unwrap();
    inherits(&mut doc, "s2", "t3");
    moves(&mut doc, "t4", None);
    for (term, by, group) in [
        ("t1", GroupBy::You, Some("Reader fonts")),
        ("t2", GroupBy::Command, Some("Reader fonts")),
        ("t3", GroupBy::Inherited, Some("Reader fonts")),
        ("t4", GroupBy::You, None),
    ] {
        let sid = term.replace('t', "s");
        let before = stood(&doc, None, Some(term));
        let Err(StoreError::Placed(place)) = joins(&mut doc, &sid, term, "Search") else {
            panic!("{term} was moved");
        };
        assert_eq!((place.by, place.name.as_deref()), (by, group));
        let made = makes(&mut doc, &sid, term, "Backups", false);
        assert!(matches!(made, Err(StoreError::Placed(_))));
        assert_eq!(stood(&doc, None, Some(term)), before);
    }
    assert_eq!(doc.groups.len(), 2);
}

#[test]
fn a_closed_group_is_not_joined_and_its_name_is_not_made_again() {
    let mut doc = Doc::empty();
    let id = added(&mut doc, "Search");
    joins(&mut doc, "s1", "t1", "Search").unwrap();
    let close = ask(None, Some(false), None);
    patched(&mut doc, &id, close, Some(listed(&[]))).unwrap();
    assert_eq!(
        joins(&mut doc, "s2", "t2", "search"),
        Err(StoreError::Closed)
    );
    let made = makes(&mut doc, "s2", "t2", "Search", true);
    assert_eq!(made, Err(StoreError::Closed));
    assert_eq!(doc.groups.len(), 1);
}

// ---- an agent makes a group ----

#[test]
fn a_session_makes_one_group_and_stands_in_it() {
    let mut doc = Doc::empty();
    let (result, id) = makes(&mut doc, "s1", "t1", "Reader fonts", false).unwrap();
    assert_eq!(result, GroupResult::Made);
    let at = Some((Some(id.clone()), GroupBy::Command, None));
    assert_eq!(stood(&doc, Some("s1"), Some("t1")), at);
    let made_by = doc.group(&id).unwrap().made_by.clone().unwrap();
    assert_eq!(made_by.by, GroupBy::Command);
    assert_eq!(made_by.harness.as_deref(), Some("omp"));
    assert_eq!(made_by.session.as_deref(), Some("s1"));

    // The operator put its terminal away and back to nothing chosen: still one.
    doc.sessions.clear();
    doc.terms.clear();
    let more = makes(&mut doc, "s1", "t1", "Backups", false);
    assert_eq!(more, Err(StoreError::MadeAlready));

    // A plain shell has no session that could answer for it.
    let shell = Caller {
        term: "t9".to_string(),
        session: None,
        harness: None,
    };
    let op = Op::Make {
        who: shell,
        name: "Backups".to_string(),
        anyway: false,
    };
    assert_eq!(does(&mut doc, op, 20), Err(StoreError::NotConfirmed));
}

#[test]
fn a_name_that_is_there_is_joined_and_a_near_one_is_asked_about() {
    let mut doc = Doc::empty();
    let id = added(&mut doc, "Corpora");
    let same = makes(&mut doc, "s1", "t1", "corpora", false);
    assert_eq!(same, Ok((GroupResult::Joined, id)));

    let near = makes(&mut doc, "s2", "t2", "Corpus", false);
    assert_eq!(near, Err(StoreError::Near(vec!["Corpora".into()])));
    assert_eq!((doc.groups.len(), stood(&doc, Some("s2"), None)), (1, None));
    let made = makes(&mut doc, "s2", "t2", "Corpus", true).unwrap();
    assert_eq!(made.0, GroupResult::Made);
    assert_eq!(doc.groups.len(), 2);
}

#[test]
fn agents_stop_at_twelve_open_groups_and_the_operator_at_twenty() {
    let mut doc = Doc::empty();
    let name = |i: usize| format!("Q{i}");
    for i in 0..MAX_OPEN_FOR_AGENTS {
        added(&mut doc, &name(i));
    }
    let made = makes(&mut doc, "s1", "t1", "Reader fonts", true);
    assert_eq!(made, Err(StoreError::Full(true)));
    // One that is open can be joined all the same.
    assert!(makes(&mut doc, "s1", "t1", "Q3", false).is_ok());

    for i in MAX_OPEN_FOR_AGENTS..MAX_OPEN {
        added(&mut doc, &name(i));
    }
    let more = |doc: &mut Doc| does(doc, Op::Add("Reader fonts".to_string(), None), 10);
    assert_eq!(more(&mut doc), Err(StoreError::Full(false)));
    let first = doc.groups[0].id.clone();
    let close = ask(None, Some(false), None);
    patched(&mut doc, &first, close, Some(listed(&[]))).unwrap();
    assert!(more(&mut doc).is_ok());
}

#[test]
fn one_an_agent_made_is_a_heading_with_two_in_it_or_once_it_is_kept() {
    let heading = |doc: &Doc, id: &str| doc.view(doc.group(id).unwrap()).heading;
    let one = || {
        let mut doc = Doc::empty();
        let (_, id) = makes(&mut doc, "s1", "t1", "Reader fonts", false).unwrap();
        assert!(!heading(&doc, &id));
        (doc, id)
    };
    let (mut doc, id) = one();
    // Another session in the same terminal is no second one.
    binds(&mut doc, "s2", "t1");
    assert!(!heading(&doc, &id));
    joins(&mut doc, "s3", "t3", "Reader fonts").unwrap();
    assert!(heading(&doc, &id) && !doc.group(&id).unwrap().kept);

    for keep in [ask(None, None, Some(true)), ask(Some("Fonts"), None, None)] {
        let (mut doc, id) = one();
        patched(&mut doc, &id, keep, None).unwrap();
        assert!(heading(&doc, &id) && doc.group(&id).unwrap().kept);
    }
    let (mut doc, id) = one();
    moves(&mut doc, "t5", Some(&id));
    assert!(doc.group(&id).unwrap().kept);

    let mut doc = Doc::empty();
    let own = added(&mut doc, "Search");
    assert!(heading(&doc, &own), "the operator's own, also empty");
}

#[test]
fn undo_takes_the_terminal_out_and_the_group_away_when_it_is_left_empty() {
    let mut doc = Doc::empty();
    let (_, id) = makes(&mut doc, "s1", "t1", "Reader fonts", false).unwrap();
    joins(&mut doc, "s2", "t2", "Reader fonts").unwrap();
    moves(&mut doc, "t1", None);
    assert!(doc.group(&id).is_some(), "somebody else is in it");
    moves(&mut doc, "t2", None);
    assert!(doc.group(&id).is_none());
    // By project is a choice: nobody puts it into a group again.
    let by_project = Some((None, GroupBy::You, None));
    assert_eq!(stood(&doc, Some("s1"), Some("t1")), by_project);

    // The operator's own stays when it is empty.
    let own = added(&mut doc, "Search");
    moves(&mut doc, "t1", Some(&own));
    moves(&mut doc, "t1", None);
    assert!(doc.group(&own).is_some());
}

#[test]
fn undo_after_clear_leaves_no_earlier_session_of_the_terminal_behind() {
    let start = || {
        let mut doc = Doc::empty();
        let (_, id) = makes(&mut doc, "s1", "t1", "Reader fonts", false).unwrap();
        binds(&mut doc, "s2", "t1");
        (doc, id)
    };
    let (mut doc, id) = start();
    moves(&mut doc, "t1", None);
    assert!(doc.group(&id).is_none(), "nothing else was in it");
    let by_project = Some((None, GroupBy::You, None));
    assert_eq!(stood(&doc, Some("s1"), None), by_project);

    // Of two terminals one is left, and one gets no heading.
    let (mut doc, id) = start();
    joins(&mut doc, "s3", "t3", "Reader fonts").unwrap();
    assert!(doc.view(doc.group(&id).unwrap()).heading);
    moves(&mut doc, "t1", None);
    assert!(!doc.view(doc.group(&id).unwrap()).heading);

    // In a group of the operator the earlier session keeps its place.
    let mut doc = Doc::empty();
    let own = added(&mut doc, "Search");
    joins(&mut doc, "s1", "t1", "Search").unwrap();
    binds(&mut doc, "s2", "t1");
    moves(&mut doc, "t1", None);
    let at = Some((Some(own), GroupBy::Command, None));
    assert_eq!(stood(&doc, Some("s1"), None), at);
}

// ---- inheritance ----

#[test]
fn after_undo_and_clear_the_new_session_is_by_project_too() {
    let mut doc = Doc::empty();
    added(&mut doc, "Search");
    joins(&mut doc, "s1", "t1", "Search").unwrap();
    moves(&mut doc, "t1", None);
    binds(&mut doc, "s2", "t1");
    let by_project = Some((None, GroupBy::Inherited, Some("s1".to_string())));
    assert_eq!(stood(&doc, Some("s2"), Some("t1")), by_project);
    let again = joins(&mut doc, "s2", "t1", "Search");
    assert!(matches!(again, Err(StoreError::Placed(_))));
}

#[test]
fn what_goes_on_from_a_session_gets_a_copy_of_its_place_once() {
    let mut doc = Doc::empty();
    let fonts = added(&mut doc, "Reader fonts");
    let search = added(&mut doc, "Search");
    joins(&mut doc, "s1", "t1", "Reader fonts").unwrap();
    // Also when the id names a part of a long session.
    inherits(&mut doc, "s1-p02", "t2");
    let copy = Some((
        Some(fonts.clone()),
        GroupBy::Inherited,
        Some("s1".to_string()),
    ));
    assert_eq!(stood(&doc, None, Some("t2")), copy);
    binds(&mut doc, "s2", "t2");
    assert_eq!(stood(&doc, Some("s2"), None), copy, "as it was chosen");

    moves(&mut doc, "t1", Some(&search));
    assert_eq!(stood(&doc, Some("s2"), Some("t2")), copy);
    assert_eq!(doc.place_of(Some("s1"), None).unwrap().by, GroupBy::You);

    // Nothing is known of this one: the place stays empty.
    inherits(&mut doc, "s9", "t9");
    binds(&mut doc, "s9", "t9");
    assert_eq!(stood(&doc, Some("s9"), Some("t9")), None);
}

#[test]
fn a_session_that_arrives_with_a_place_keeps_it() {
    let mut doc = Doc::empty();
    let fonts = added(&mut doc, "Reader fonts");
    added(&mut doc, "Search");
    joins(&mut doc, "s1", "t1", "Reader fonts").unwrap();
    joins(&mut doc, "s2", "t2", "Search").unwrap();
    binds(&mut doc, "s1", "t2");
    let own = Some((Some(fonts), GroupBy::Command, None));
    assert_eq!(stood(&doc, Some("s1"), None), own);
    assert_eq!(stood(&doc, None, Some("t2")), own);
    let again = Op::Bound {
        session: "s1".to_string(),
        term: "t2".to_string(),
    };
    assert!(!doc.apply(again, 41).unwrap().changed);
}

#[test]
fn the_group_the_operator_starts_it_in_wins_over_that_of_the_session() {
    let mut doc = Doc::empty();
    added(&mut doc, "Reader fonts");
    let search = added(&mut doc, "Search");
    joins(&mut doc, "s1", "t1", "Reader fonts").unwrap();
    let start = Op::StartedIn {
        term: "t2".to_string(),
        session: Some("s1".to_string()),
        group: search.clone(),
    };
    does(&mut doc, start, 40).unwrap();
    binds(&mut doc, "s1", "t2");
    let chosen = Some((Some(search), GroupBy::You, None));
    assert_eq!(stood(&doc, Some("s1"), Some("t2")), chosen);
}

// ---- closing ----

#[test]
fn a_group_is_not_closed_while_something_in_it_runs_or_waits() {
    let mut doc = Doc::empty();
    let id = added(&mut doc, "Search");
    joins(&mut doc, "s1", "t1", "Search").unwrap();
    joins(&mut doc, "s2", "t2", "Search").unwrap();
    let close = || ask(None, Some(false), None);
    let both = listed(&[("t1", Some("s1"), true), ("t2", Some("s2"), false)]);
    let refused = patched(&mut doc, &id, close(), Some(both));
    assert_eq!(refused, Err(StoreError::Busy(1)));
    let unknown = patched(&mut doc, &id, close(), None);
    assert_eq!(unknown, Err(StoreError::Runner));
    // The list may be from before a terminal that has just started.
    let early = Rows {
        sure_before: 20,
        rows: Vec::new(),
    };
    let refused = patched(&mut doc, &id, close(), Some(early));
    assert_eq!(refused, Err(StoreError::Busy(2)));
    assert!(doc.group(&id).unwrap().is_open());

    let over = listed(&[("t1", Some("s1"), false), ("t3", None, true)]);
    let op = Op::Patch {
        id: id.clone(),
        ask: close(),
        rows: Some(over),
    };
    assert_eq!(doc.apply(op, 50).unwrap().ended, ["t1"]);
    assert_eq!(doc.group(&id).unwrap().closed_unix, Some(50));

    // Its session runs again: open, and with its place.
    inherits(&mut doc, "s1", "t7");
    assert!(doc.group(&id).unwrap().is_open());
    patched(&mut doc, &id, close(), Some(listed(&[]))).unwrap();
    does(&mut doc, Op::RunsAgain("t1".to_string()), 60).unwrap();
    assert!(doc.group(&id).unwrap().is_open());
}

#[test]
fn a_group_that_never_had_a_session_is_gone_when_it_is_closed() {
    let mut doc = Doc::empty();
    let id = added(&mut doc, "Search");
    moves(&mut doc, "shell1", Some(&id));
    let close = ask(None, Some(false), None);
    patched(&mut doc, &id, close, Some(listed(&[]))).unwrap();
    assert!(doc.groups.is_empty() && doc.terms.is_empty());
}

#[test]
fn a_rename_keeps_the_name_of_another_group_free() {
    let mut doc = Doc::empty();
    let fonts = added(&mut doc, "Reader fonts");
    added(&mut doc, "Search");
    let taken = patched(&mut doc, &fonts, ask(Some("search"), None, None), None);
    assert_eq!(taken, Err(StoreError::Exists));
    patched(
        &mut doc,
        &fonts,
        ask(Some("reader FONTS"), None, None),
        None,
    )
    .unwrap();
    assert_eq!(doc.open_names(), ["reader FONTS", "Search"]);
}

#[test]
fn one_nobody_kept_closes_by_itself_and_no_other_does() {
    let mut doc = Doc::empty();
    let own = added(&mut doc, "Search");
    let (_, made) = makes(&mut doc, "s1", "t1", "Reader fonts", false).unwrap();
    let (_, kept) = makes(&mut doc, "s2", "t2", "Backups", false).unwrap();
    patched(&mut doc, &kept, ask(None, None, Some(true)), None).unwrap();
    let tidy = |doc: &mut Doc, rows| doc.apply(Op::Tidy(rows), 90_000).unwrap().changed;

    // It waits, or the list is from before it.
    let waits = &[("t1", Some("s1"), true), ("t2", Some("s2"), false)];
    assert!(!tidy(&mut doc, listed(waits)));
    let early = Rows {
        sure_before: 20,
        rows: Vec::new(),
    };
    assert!(!tidy(&mut doc, early));
    assert!(doc.group(&made).unwrap().is_open());

    let over = &[("t1", Some("s1"), false), ("t2", Some("s2"), false)];
    assert!(tidy(&mut doc, listed(over)));
    let closed = |id: &str| !doc.group(id).unwrap().is_open();
    assert_eq!(
        (closed(&made), closed(&kept), closed(&own)),
        (true, false, false)
    );
    // Its session is still found in it.
    assert!(doc.place_of(Some("s1"), None).unwrap().is_in(&made));

    // The terminals are gone from every list; the sessions stay.
    assert!(tidy(&mut doc, listed(&[])));
    assert!(doc.terms.is_empty() && doc.sessions.len() == 2);
}

#[test]
fn the_oldest_sessions_of_closed_groups_are_forgotten_first() {
    let mut doc = Doc::empty();
    let open = added(&mut doc, "Search");
    let closed = added(&mut doc, "Backups");
    doc.group_mut(&closed).unwrap().closed_unix = Some(11);
    for i in 0..MAX_SESSIONS + 2 {
        let group = if i % 2 == 0 { &open } else { &closed };
        let place = Place::new(Some(group.clone()), GroupBy::You, i as i64);
        let entry = SessionPlace { place, term: None };
        doc.sessions.insert(format!("s{i}"), entry);
    }
    doc.trim();
    assert_eq!(doc.sessions.len(), MAX_SESSIONS);
    let has = |sid: &str| doc.sessions.contains_key(sid);
    assert!(has("s0") && !has("s1") && !has("s3") && has("s5"));
}

#[test]
fn a_part_of_a_long_session_is_that_session() {
    for (id, want) in [
        ("s1-p02", "s1"),
        ("s1-p123", "s1"),
        ("s1-p2", "s1-p2"),
        ("s1-part", "s1-part"),
        ("-p02", "-p02"),
        ("019e-abc", "019e-abc"),
    ] {
        assert_eq!(raw_session(id), want);
    }
}

// ---- the file ----

fn told(state: &KbHandles) -> Vec<serde_json::Value> {
    let events = state.bus.snapshot_since(0);
    let ours = events.iter().filter(|e| e.type_ == "groups.changed");
    ours.map(|e| e.payload.clone()).collect()
}

async fn list_of(state: &Arc<KbHandles>) -> Response<Body> {
    let query = Query(ListQuery {
        term: None,
        session: None,
    });
    list(State(state.clone()), query).await
}

// invariant:6 a file this binary cannot read is left untouched
#[tokio::test]
async fn an_unreadable_file_stays_as_it_is_and_the_rows_are_by_project() {
    let rig = rig().await;
    let state = &rig.state;
    let file = state.paths.groups_file();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    for bytes in [
        "{ not json",
        r#"{"schema":"kb-groups/2","rev":4,"groups":[],"sessions":{},"terms":{}}"#,
    ] {
        std::fs::write(&file, bytes).unwrap();
        let add = change(state, Op::Add("Search".to_string(), None)).await;
        assert_eq!(add.err(), Some(StoreError::Corrupt));
        let answer = list_of(state).await;
        assert_eq!(answer.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let row = serde_json::json!({"id": TERM, "group": "g_x", "group_name": "x"});
        let mut rows = [serde_json::from_value::<TermItem>(row).unwrap()];
        name_rows(state, &mut rows).await;
        assert_eq!(
            (rows[0].group.as_ref(), rows[0].group_name.as_ref()),
            (None, None)
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), bytes);
    }
    assert!(told(state).is_empty());
}

#[tokio::test]
async fn one_event_per_change_and_no_name_in_it() {
    let rig = rig().await;
    let state = &rig.state;
    for _ in 0..2 {
        change(state, Op::Add("Reader fonts".to_string(), None))
            .await
            .unwrap();
    }
    assert_eq!(told(state), [serde_json::json!({"rev": 1})]);
    let (_, doc) = change(state, Op::Add("Search".to_string(), None))
        .await
        .unwrap();
    assert_eq!(doc.rev, 2);
    // What a log line could print of the answers says no name either.
    let shown = format!("{:?} {:?}", doc.views(), state.terminals.groups);
    assert!(
        !shown.contains("Reader") && !shown.contains("Search"),
        "{shown}"
    );
}

#[tokio::test]
async fn of_two_joins_at_the_same_moment_one_wins() {
    let rig = rig().await;
    let state = &rig.state;
    for name in ["Reader fonts", "Search"] {
        change(state, Op::Add(name.to_string(), None))
            .await
            .unwrap();
    }
    let join = |name: &str| change(state, Op::Join(who(SID, TERM), name.to_string()));
    let (a, b) = tokio::join!(join("Reader fonts"), join("Search"));
    let won = [a.is_ok(), b.is_ok()];
    assert!(won == [true, false] || won == [false, true], "{won:?}");
    let lost = a.err().or(b.err()).unwrap();
    assert!(matches!(lost, StoreError::Placed(_)));
}

// ---- with the rest of the daemon ----

async fn row_of(state: &KbHandles, term: &str, sid: Option<&str>) -> TermItem {
    let row = serde_json::json!({"id": term, "session_id": sid});
    let mut rows = [serde_json::from_value::<TermItem>(row).unwrap()];
    name_rows(state, &mut rows).await;
    let [row] = rows;
    row
}

/// The place of `sid` once the daemon has followed it into its terminal.
async fn settles(state: &Arc<KbHandles>, sid: &str) -> Option<GroupBy> {
    for _ in 0..200 {
        let doc = read(state).await.unwrap();
        if let Some(place) = doc.place_of(Some(sid), None) {
            return Some(place.by);
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    None
}

#[tokio::test]
async fn the_first_beat_of_a_session_takes_the_place_of_its_terminal() {
    let rig = rig().await;
    let state = &rig.state;
    let (_, doc) = change(state, Op::Add("Search".to_string(), None))
        .await
        .unwrap();
    let id = doc.groups[0].id.clone();
    // The operator started it there; no session is known, and no list was read.
    let placed = at_launch(state, TERM, Some(&id), None, None).await;
    assert_eq!(placed, Ok(()));
    let row = row_of(state, TERM, None).await;
    assert_eq!(row.group_name.as_deref(), Some("Search"));

    hears(state, "start", serde_json::json!({})).await;
    assert_eq!(settles(state, SID).await, Some(GroupBy::You));
    // A daemon that starts again has the row in it before any beat.
    state.terminals.groups.set(None);
    let row = row_of(state, TERM, None).await;
    assert_eq!(row.group.as_deref(), Some(id.as_str()));
    assert_eq!((row.group_by, row.group_alone), (Some(GroupBy::You), None));
}

#[tokio::test]
async fn a_resumed_session_takes_its_place_along_and_counts_once() {
    let rig = rig().await;
    let state = &rig.state;
    let make = Op::Make {
        who: who(SID, "old11111"),
        name: "Reader fonts".to_string(),
        anyway: false,
    };
    change(state, make).await.unwrap();
    assert_eq!(at_launch(state, TERM, None, Some(SID), None).await, Ok(()));
    // Before its first beat, so that no heading comes and goes.
    let row = row_of(state, TERM, None).await;
    assert_eq!(row.group_by, Some(GroupBy::Command));
    assert_eq!(row.group_alone, Some(true));
    // One that takes over from it is a second one.
    let handed = at_launch(state, "new11111", None, None, Some(SID)).await;
    assert_eq!(handed, Ok(()));
    let row = row_of(state, "new11111", None).await;
    assert_eq!(row.group_by, Some(GroupBy::Inherited));
    assert_eq!(row.group_alone, None);
    // Of a session nobody placed nothing is written.
    let rev = read(state).await.unwrap().rev;
    let plain = at_launch(state, "new22222", None, Some("s-other"), None).await;
    assert_eq!(plain, Ok(()));
    assert_eq!(read(state).await.unwrap().rev, rev);
}

#[tokio::test]
async fn a_session_brings_its_place_to_the_terminal_the_runner_attests() {
    let rig = rig().await;
    let state = &rig.state;
    change(state, Op::Add("Search".to_string(), None))
        .await
        .unwrap();
    let join = Op::Join(who(SID, "old11111"), "Search".to_string());
    change(state, join).await.unwrap();
    let attested = serde_json::json!([{
        "id": TERM, "pane_pid": 7, "harness": "omp", "cwd": "/w", "session_id": SID,
    }]);
    rig.answers("term_sessions", &attested.to_string());
    let zero = std::time::Duration::ZERO;
    rebind::rebind_for(state, SID, None, zero).await;
    for _ in 0..200 {
        if read(state).await.unwrap().terms.contains_key(TERM) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let row = row_of(state, TERM, None).await;
    assert_eq!(row.group_name.as_deref(), Some("Search"));
}

#[tokio::test]
async fn a_beat_that_is_not_verified_gives_a_session_nothing() {
    let rig = rig().await;
    let state = &rig.state;
    change(state, Op::Add("Search".to_string(), None))
        .await
        .unwrap();
    let join = Op::Join(who("s0", TERM), "Search".to_string());
    change(state, join).await.unwrap();
    // It only says that it is in the terminal.
    bound(state, "s-claims", TERM).await;
    let doc = read(state).await.unwrap();
    assert!(doc.place_of(Some("s-claims"), None).is_none());
}

async fn called(state: &Arc<KbHandles>, term: &str, session: Option<&str>) -> Option<Caller> {
    caller(state, term.to_string(), session.map(str::to_string))
        .await
        .ok()
}

#[tokio::test]
async fn the_caller_is_the_verified_session_and_never_the_id_that_was_sent() {
    let rig = rig().await;
    let state = &rig.state;
    rig.answers("term_sessions", "[]");
    // Nothing is bound yet.
    assert!(called(state, TERM, Some(SID)).await.is_none());
    hears(state, "start", serde_json::json!({})).await;
    for sent in [None, Some(SID), Some("s1-p02")] {
        let who = called(state, TERM, sent).await.expect("the session in it");
        assert_eq!(who.session.as_deref(), Some(SID));
        assert_eq!(who.harness.as_deref(), Some("omp"));
    }
    assert!(called(state, TERM, Some("s2")).await.is_none());

    // A plain shell that kb knows, and a terminal it does not.
    state.terminals.term_dir.insert("shell123", 9);
    let shell = called(state, "shell123", None).await.expect("a shell");
    assert_eq!((shell.session, shell.harness), (None, None));
    assert!(called(state, "shell123", Some(SID)).await.is_none());
    assert!(called(state, "nowhere1", None).await.is_none());
    assert!(called(state, "../../x", None).await.is_none());
}

/// Close the group the way its route does.
async fn close(state: &Arc<KbHandles>, id: &str) -> Result<Vec<String>, StoreError> {
    let op = Op::Patch {
        id: id.to_string(),
        ask: ask(None, Some(false), None),
        rows: asked_rows(state).await,
    };
    change(state, op).await.map(|(done, _)| done.ended)
}

/// A group with the session `SID` in `TERM`, chosen long ago.
async fn one_in_it(rig: &Rig) -> String {
    let state = &rig.state;
    let mut doc = Doc::empty();
    let id = added(&mut doc, "Search");
    joins(&mut doc, SID, TERM, "Search").unwrap();
    let file = state.paths.groups_file();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, serde_json::to_vec(&doc).unwrap()).unwrap();
    id
}

#[tokio::test]
async fn closing_asks_the_runner_and_counts_what_is_paused_or_silent() {
    let row = |more: serde_json::Value| {
        let mut row = serde_json::json!({"id": TERM, "harness": "omp"});
        row.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        serde_json::json!([row]).to_string()
    };
    for (more, want) in [
        (serde_json::json!({}), Err(StoreError::Busy(1))),
        (
            serde_json::json!({"stale": true, "unresponsive": true}),
            Err(StoreError::Busy(1)),
        ),
        (
            serde_json::json!({"pane_dead": true}),
            Ok(vec![TERM.into()]),
        ),
    ] {
        let rig = rig().await;
        let id = one_in_it(&rig).await;
        rig.answers("list", &row(more.clone()));
        assert_eq!(close(&rig.state, &id).await, want, "{more}");
    }

    let down = rig().await;
    let id = one_in_it(&down).await;
    down.is_silent("list");
    assert_eq!(close(&down.state, &id).await, Err(StoreError::Runner));

    for (kind, why, want) in [
        (Kind::Pause, TermEndReason::PausedManual, true),
        (Kind::EndedSeen, TermEndReason::HostRestart, true),
        (Kind::EndedSeen, TermEndReason::Exited, false),
    ] {
        let rig = rig().await;
        let id = one_in_it(&rig).await;
        rig.answers("list", "[]");
        let mut end = Row::new(kind, TERM, now_unix());
        end.reason = Some(why);
        end.harness = Some("omp".to_string());
        end.cwd = Some("/w".to_string());
        end.session_id = Some("019e0000-0000-7000-8000-000000000001".to_string());
        pause::append(&rig.state, end).await.unwrap();
        let closed = close(&rig.state, &id).await;
        assert_eq!(
            closed == Err(StoreError::Busy(1)),
            want,
            "{why:?}: {closed:?}"
        );
    }
}

#[tokio::test]
async fn an_act_of_a_verified_session_starts_beside_it_and_of_no_other() {
    use kb_core::dispatch::{Actor, Consent, FromKind, Kind, NewRow, Strength};
    for (from, consent, term, want) in [
        (SID, Consent::Free, "new11111", Some(GroupBy::Inherited)),
        // It only says so, or the operator had to be asked.
        ("s-claims", Consent::Free, "new22222", None),
        (SID, Consent::Operator, "new33333", None),
    ] {
        let rig = rig().await;
        let state = &rig.state;
        hears(state, "start", serde_json::json!({})).await;
        change(state, Op::Add("Search".to_string(), None))
            .await
            .unwrap();
        for sid in [SID, "s-claims"] {
            let mut who = who(sid, TERM);
            who.term = if sid == SID { TERM } else { "other111" }.to_string();
            change(state, Op::Join(who, "Search".to_string()))
                .await
                .unwrap();
        }
        state.config.write().await.dispatch.enabled = Some(true);
        let ledger = state.dispatch_ledger().unwrap();
        let actor = Actor {
            kind: FromKind::Session,
            id: from.to_string(),
            harness: "omp".to_string(),
            strength: Strength::Claimed,
        };
        let mut row = NewRow::new(now_unix(), Kind::Start, actor);
        row.consent = consent;
        row.body_raw = Some("hello");
        let act = ledger.append(row).unwrap();
        let launched = serde_json::json!({"id": term, "pane_pid": 99});
        rig.answers("launch", &launched.to_string());
        let hooks = crate::dispatch_delivery::LiveHooks(state.clone(), ledger.clone());
        crate::dispatch_delivery::Hooks::placing(&hooks, &act.id, None, term).await;
        let doc = read(state).await.unwrap();
        let by = doc.place_of(None, Some(term)).map(|p| p.by);
        assert_eq!(by, want, "{from} {consent:?}");
        if want.is_none() {
            continue;
        }
        // And the service asks for it before anybody hears of the terminal.
        let only_the_first = Rows {
            sure_before: i64::MAX,
            ..listed(&[(TERM, Some(SID), true)])
        };
        change(state, Op::Tidy(only_the_first)).await.unwrap();
        assert!(!read(state).await.unwrap().terms.contains_key(term));
        let svc = DeliveryService::live(state.clone(), ledger);
        let start = Act::Start {
            harness: Harness::Omp,
            cwd: "/w".to_string(),
            text: "hello".to_string(),
            resume_sid: None,
        };
        svc.submit(act.seq, start).await.unwrap();
        let doc = read(state).await.unwrap();
        assert!(doc.terms.contains_key(term));
        let events = state.bus.snapshot_since(0);
        let first = |kind: &str| events.iter().rposition(|e| e.type_ == kind).unwrap();
        assert!(first("groups.changed") < first("term.created"));
    }
}
