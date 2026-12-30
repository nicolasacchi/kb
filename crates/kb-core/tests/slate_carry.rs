//! What a rotation carries into the new ledger, and what it leaves behind
//! (`slate::carry_over`). Pure: the files are tested in kb-server.

use kb_core::sessions::live::LivePolicy;
use kb_core::slate::{
    self, AskState, CarryOver, HideReason, Kind, Post, PostBody, ProjectOpts, SlateDigest,
};
use serde_json::{json, Value};

const NOW: i64 = 1_767_225_600;
const HOUR: i64 = 3_600;
const DAY: i64 = 86_400;

/// One stored post, `age` seconds old, by session `sid`.
fn p(seq: u64, kind: &str, sid: &str, age: i64, extra: Value) -> Post {
    let mut v = json!({
        "seq": seq, "id": format!("e_{seq:012x}"), "at": NOW - age,
        "kind": kind, "line": format!("{kind} {seq}?"),
        "prov": {"harness": "claude", "session_id": sid, "origin": "agent"},
    });
    for (k, x) in extra.as_object().unwrap() {
        v[k.as_str()] = x.clone();
    }
    serde_json::from_value(v).unwrap()
}

fn human(mut post: Post) -> Post {
    post.prov.origin = slate::Origin::Human;
    post
}

fn carry(posts: &[Post], keep: &[u64], generation: u32) -> CarryOver {
    slate::carry_over(posts, NOW, &LivePolicy::default(), &[], keep, generation)
}

fn board(posts: &[Post]) -> SlateDigest {
    let opts = ProjectOpts {
        all: true,
        ..ProjectOpts::default()
    };
    slate::project(posts, NOW, &LivePolicy::default(), &[], &opts)
}

fn seqs(posts: &[Post]) -> Vec<u64> {
    posts.iter().map(|p| p.seq).collect()
}

/// A board with one of everything. Session `taker` wrote its takes ten hours
/// ago and is live only through a later `tried`, which is not carried.
fn busy_board() -> Vec<Post> {
    vec![
        p(1, "now", "a", 9 * HOUR, json!({"topic": "api"})),
        p(2, "now", "a", 8 * HOUR, json!({"topic": "api"})),
        p(3, "warn", "a", 40 * DAY, json!({})),
        p(4, "hand", "a", 3 * DAY, json!({"subject": "docs"})),
        p(5, "ask", "a", 3 * DAY, json!({})),
        p(6, "answer", "b", 2 * DAY, json!({"re": 5})),
        p(7, "ask", "a", HOUR, json!({})),
        p(8, "done", "a", HOUR, json!({"re": 7})),
        p(
            9,
            "take",
            "taker",
            10 * HOUR,
            json!({"subject": "src/x.rs"}),
        ),
        p(10, "found", "a", DAY, json!({"refs": ["path:x"]})),
        p(11, "found", "a", 15 * DAY, json!({"refs": ["path:x"]})),
        p(12, "found", "a", 15 * DAY, json!({"refs": ["path:x"]})),
        human(p(13, "mark", "op", DAY, json!({"re": 12, "pin": true}))),
        p(14, "idea", "a", HOUR, json!({})),
        p(15, "drop", "a", HOUR, json!({"re": 14})),
        p(16, "tried", "taker", 60, json!({"failed": "no"})),
        p(
            17,
            "take",
            "gone",
            10 * HOUR,
            json!({"subject": "src/y.rs"}),
        ),
        p(18, "found", "a", 2 * DAY, json!({"refs": ["path:x"]})),
        p(
            19,
            "found",
            "a",
            HOUR,
            json!({"refs": ["path:x"], "supersedes": 18}),
        ),
        p(20, "mark", "b", HOUR, json!({"re": 10})),
        p(21, "hand", "a", 11 * HOUR, json!({"subject": "tests"})),
        p(22, "take", "taker", 10 * HOUR, json!({"re": 21})),
    ]
}

#[test]
fn a_rotation_carries_what_is_in_play_and_nothing_else() {
    let posts = busy_board();
    let new = carry(&posts, &[], 1);
    // Left behind: the displaced now, the closed ask, the aged find, the
    // dropped idea, the plain tried, the take nobody holds, the old version.
    assert_eq!(
        seqs(&new.posts),
        [2, 3, 4, 5, 6, 9, 10, 12, 13, 19, 20, 21, 22]
    );
    assert_eq!(new.left_out, 0);

    for copy in &new.posts {
        let original = posts.iter().find(|p| p.seq == copy.seq).unwrap();
        let mut plain = copy.clone();
        assert_eq!(plain.carried.take().unwrap().from, 1);
        if copy.seq == 22 {
            assert_eq!(plain.subject.take().as_deref(), Some("tests"));
        }
        assert_eq!(&plain, original, "number, id, time, author and text stay");
    }

    // The board reads the same: ages, liveness, answers, pins, marks.
    let (before, after) = (board(&posts).sections, board(&new.posts).sections);
    assert_eq!(after.now, before.now);
    assert_eq!(after.warn, before.warn);
    assert_eq!(after.hand, before.hand);
    assert_eq!(after.ask, before.ask);
    assert_eq!(after.ask[0].answers, Some(1));
    assert_eq!(after.take.len(), 2);
    for (a, b) in after.take.iter().zip(&before.take) {
        assert_eq!(
            (a.seq, a.liveness, a.silence_secs, a.age_secs),
            (b.seq, b.liveness, b.silence_secs, b.age_secs)
        );
    }
    let mut finds = before.found_idea.clone();
    finds.retain(|p| p.seq != 11);
    assert_eq!(after.found_idea, finds);
    assert!(after.tried.is_empty());
}

#[test]
fn an_ordinary_line_does_not_change_and_a_carried_one_is_marked() {
    let posts = busy_board();
    let line = slate::to_ledger_line(&posts[0]).unwrap();
    assert!(!line.contains("carried"), "{line}");
    let new = carry(&posts, &[], 3).posts;
    let text: String = new
        .iter()
        .map(|p| slate::to_ledger_line(p).unwrap() + "\n")
        .collect();
    assert_eq!(slate::parse_ledger(&text).unwrap(), new);
    assert_eq!(slate::carried_count(&new), new.len());
}

#[test]
fn a_second_rotation_keeps_the_same_posts_and_the_first_archive() {
    let first = carry(&busy_board(), &[], 1).posts;
    let second = carry(&first, &[], 2).posts;
    assert_eq!(
        second, first,
        "`from` still names the archive with the line"
    );
}

#[test]
fn an_edited_post_goes_on_under_its_number_and_older_numbers_find_it() {
    let edit = |seq, of, age| p(seq, "ask", "a", age, json!({"supersedes": of}));
    let posts = [
        p(1, "ask", "a", 5 * HOUR, json!({})),
        edit(2, 1, 4 * HOUR),
        p(3, "answer", "b", 3 * HOUR, json!({"re": 1})),
        edit(4, 2, 2 * HOUR),
    ];
    let new = carry(&posts, &[], 1).posts;
    assert_eq!(seqs(&new), [3, 4]);
    let ask = &board(&new).sections.ask[0];
    assert_eq!((ask.seq, ask.age_secs), (4, 5 * HOUR), "age of version one");
    assert_eq!(ask.answers, Some(1), "the answer named an archived version");

    for old in [1, 2, 4] {
        assert_eq!(slate::current_seq(&new, old), 4);
        assert!(
            matches!(slate::ask_state(&new, old), AskState::Resolved { head, .. } if head.seq == 4),
            "waiting on #{old}"
        );
    }
    assert_eq!(slate::ask_state(&new, 9), AskState::NotFound);

    let mut done: PostBody = serde_json::from_value(json!({
        "kind": "done", "line": "settled", "re": 1, "prov": {"harness": "claude"},
    }))
    .unwrap();
    slate::retarget_carried(&mut done, &new);
    assert_eq!(done.re, Some(4));
    let mut closed = new.clone();
    closed.push(Post::mint(done, 5, NOW));
    assert!(board(&closed).sections.ask.is_empty());

    // Edited again in the new generation, then rotated again.
    let mut again = new;
    again.push(edit(6, 4, HOUR));
    let third = carry(&again, &[], 2).posts;
    assert_eq!(seqs(&third), [3, 6]);
    assert_eq!(slate::current_seq(&third, 1), 6);
    assert_eq!(board(&third).sections.ask[0].age_secs, 5 * HOUR);
}

#[test]
fn two_live_edits_of_one_ask_stay_one_ask() {
    let posts = [
        p(1, "ask", "a", 5 * HOUR, json!({})),
        p(2, "ask", "a", 4 * HOUR, json!({"supersedes": 1})),
        p(3, "ask", "a", 3 * HOUR, json!({"supersedes": 1})),
    ];
    let mut new = carry(&posts, &[], 1).posts;
    assert_eq!(seqs(&new), [2, 3]);
    new.push(p(4, "done", "a", 0, json!({"re": 2})));
    assert!(board(&new).sections.ask.is_empty(), "done closes both");
}

#[test]
fn a_dropped_take_gives_its_hand_back_after_a_rotation_too() {
    let mut new = carry(&busy_board(), &[], 1).posts;
    assert!(!board(&new).shown_seqs().contains(&21));
    new.push(p(23, "drop", "taker", 0, json!({"re": 22})));
    assert!(board(&new).shown_seqs().contains(&21));
}

#[test]
fn the_post_acted_on_goes_along_when_it_is_still_on_the_board() {
    // #16 is a plain tried, #14 was dropped, #1 displaced.
    let new = carry(&busy_board(), &[16, 14, 1], 1).posts;
    assert!(seqs(&new).contains(&16));
    assert!(!seqs(&new).contains(&14) && !seqs(&new).contains(&1));
}

#[test]
fn too_much_in_play_keeps_the_newest_and_counts_the_rest() {
    let find = |seq, extra| p(seq, "found", "a", HOUR, extra);
    let mut posts = vec![p(1, "warn", "a", 90 * DAY, json!({}))];
    posts.extend((2..=1_501).map(|n| find(n, json!({}))));
    let new = carry(&posts, &[], 1);
    assert_eq!(new.posts.len(), slate::CARRY_MAX_POSTS);
    assert_eq!(new.left_out, 1_501 - slate::CARRY_MAX_POSTS);
    assert_eq!(new.posts[0].seq, 1, "an old warn goes before any find");
    assert_eq!(new.posts[1].seq, 503, "then the newest finds");

    let body = "x".repeat(slate::BODY_MAX_CHARS);
    let posts: Vec<Post> = (1..=900)
        .map(|n| find(n, json!({"body": body.as_str()})))
        .collect();
    let new = carry(&posts, &[], 1);
    let bytes: usize = new
        .posts
        .iter()
        .map(|p| slate::to_ledger_line(p).unwrap().len() + 1)
        .sum();
    assert!(bytes <= slate::CARRY_MAX_BYTES, "{bytes}");
    assert!(new.left_out > 0);
    assert_eq!(new.posts.len() + new.left_out, 900);
    assert_eq!(new.posts.last().unwrap().seq, 900);
}

// ---------------------------------------------------------------------------
// A displaced NOW stays displaced
// ---------------------------------------------------------------------------

#[test]
fn removing_a_now_does_not_bring_the_older_one_back() {
    for verb in ["drop", "done"] {
        let mut posts = vec![
            p(1, "now", "a", 3 * HOUR, json!({"topic": "api"})),
            p(2, "now", "a", 2 * HOUR, json!({"topic": "api"})),
            p(3, "now", "b", 2 * HOUR, json!({})),
            p(4, verb, "a", HOUR, json!({"re": 2})),
        ];
        let d = board(&posts);
        assert_eq!(
            d.shown_seqs().into_iter().collect::<Vec<_>>(),
            [3],
            "{verb}"
        );
        assert_eq!(d.header.topics.len(), 1, "no topic without a now");
        let hidden = &d.hidden[&1];
        assert_eq!((hidden.by, hidden.reason), (2, HideReason::Superseded));
        assert_eq!(seqs(&carry(&posts, &[], 1).posts), [3]);

        // The way back is an edit, which is a new post.
        posts.push(p(
            5,
            "now",
            "a",
            0,
            json!({"topic": "api", "supersedes": 1}),
        ));
        assert!(board(&posts).shown_seqs().contains(&5), "{verb}");
    }
}

#[test]
fn only_a_now_stays_displaced() {
    // A dropped edit takes the whole post, as before; a warn beside it stays.
    let posts = [
        p(1, "warn", "a", 3 * HOUR, json!({})),
        p(2, "warn", "a", 2 * HOUR, json!({})),
        p(3, "drop", "a", HOUR, json!({"re": 2})),
    ];
    let d = board(&posts);
    assert_eq!(d.sections.warn.len(), 1);
    assert_eq!(d.sections.warn[0].kind, Kind::Warn);
}
