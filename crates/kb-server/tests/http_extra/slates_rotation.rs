//! A full slate rotates by itself: no post is refused for it, and what is
//! still in play stays on the board under its number. The selection is pinned
//! in `kb-core/tests/slate_carry.rs`, the crash points in
//! `routes/slates/rotation.rs`; here is the way through the routes.

use super::slates::{
    body, boot, close_asks, cursor, get_json, post, read_window, seed_ledger, seeded_post,
    slate_events, url, with_ref,
};
use kb_core::paths::KbPaths;
use kb_core::slate::{SlateSlug, LEDGER_MAX_BYTES, LEDGER_MAX_POSTS};
use serde_json::{json, Value};
use std::time::Duration;

const FULL: u64 = LEDGER_MAX_POSTS as u64;
const DAY: i64 = 86_400;

/// #1 a warn, #2 an ask (asker long gone), #3 a hand, then a `tried` in every
/// line up to `len`: none of those is carried.
fn seed(paths: &KbPaths, len: u64) {
    let now = chrono::Utc::now().timestamp();
    let mut hand = seeded_post(3, "hand", "docs next", "old", now - DAY);
    hand["subject"] = json!("docs");
    let mut ask = seeded_post(2, "ask", "which port?", "old", now - DAY);
    ask["refs"] = json!(["session:abc"]);
    let mut posts = vec![
        seeded_post(1, "warn", "one build at a time", "old", now - 90 * DAY),
        ask,
        hand,
    ];
    posts.extend((4..=len).map(|n| seeded_post(n, "tried", "no luck", "old", now - DAY)));
    seed_ledger(paths, "orchard", &posts);
}

fn lines(path: &std::path::Path) -> Vec<Value> {
    let raw = std::fs::read_to_string(path).unwrap_or_default();
    raw.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn seqs(posts: &[Value]) -> Vec<u64> {
    posts.iter().map(|p| p["seq"].as_u64().unwrap()).collect()
}

fn slug() -> SlateSlug {
    SlateSlug::new("orchard").unwrap()
}

fn meta(paths: &KbPaths) -> Value {
    serde_json::from_slice(&std::fs::read(paths.slate_meta_file(&slug())).unwrap()).unwrap()
}

#[tokio::test]
async fn a_post_at_the_cap_goes_in_and_keeps_the_board() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    seed(&paths, FULL);
    let before = std::fs::read(paths.slate_ledger_file(&slug())).unwrap();
    assert_eq!(
        cursor(&client, addr, "orchard", "reader", FULL).await.0,
        201
    );

    let b = with_ref(body("found", "the cap is no wall", Some("sess-a")));
    let (status, v) = post(&client, addr, "orchard", b).await;
    assert_eq!(status, 201, "{v}");
    assert_eq!(v["post"]["seq"], FULL + 1);
    assert_eq!(v["head_seq"], FULL + 1);
    assert_eq!(v["displaced_total"], 0, "nothing alarming: {v}");

    let archive = std::fs::read(paths.slate_archive_file(&slug(), 1)).unwrap();
    assert_eq!(archive, before, "the archive keeps every line");
    let live = lines(&paths.slate_ledger_file(&slug()));
    assert_eq!(seqs(&live), [1, 2, 3, FULL + 1]);
    let m = meta(&paths);
    assert_eq!(
        (&m["generation"], &m["rotated_from"]),
        (&json!(2), &json!(1))
    );

    // The read marker is still there, and only the new post is new to it.
    let rows = get_json(&client, addr, "/api/slates").await;
    assert_eq!(rows[0]["sessions_served"], 1, "{rows}");
    assert_eq!(rows[0]["generation_posts"], 1, "carried posts do not count");
    let new = get_json(
        &client,
        addr,
        &format!("/api/slates/orchard/posts?since={FULL}"),
    )
    .await;
    assert_eq!(seqs(new.as_array().unwrap()), [FULL + 1]);

    // `answer #2` and `done #1` still mean what they meant.
    for (kind, re) in [("answer", 2), ("done", 1)] {
        let mut b = body(kind, "4100", Some("sess-b"));
        b["re"] = json!(re);
        let (status, v) = post(&client, addr, "orchard", b).await;
        assert_eq!(status, 201, "{v}");
    }
    let d = get_json(&client, addr, "/api/slates/orchard").await;
    assert_eq!(d["warn_total"], 0, "{d}");
    assert_eq!(d["sections"]["ask"][0]["answers"], 1, "{d}");
}

#[tokio::test]
async fn two_posts_at_once_at_the_cap_rotate_once() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    seed(&paths, FULL);
    let (a, b) = tokio::join!(
        post(
            &client,
            addr,
            "orchard",
            body("idea", "one", Some("sess-a"))
        ),
        post(
            &client,
            addr,
            "orchard",
            body("idea", "two", Some("sess-b"))
        ),
    );
    assert_eq!((a.0, b.0), (201, 201), "{a:?} {b:?}");
    let live = lines(&paths.slate_ledger_file(&slug()));
    assert_eq!(seqs(&live), [1, 2, 3, FULL + 1, FULL + 2]);
    assert_eq!(meta(&paths)["generation"], 2);

    let buf = read_window(
        addr,
        "/api/events?filter=slug:orchard",
        Duration::from_millis(900),
    )
    .await;
    let told: Vec<(String, u64)> = slate_events(&buf)
        .iter()
        .map(|e| {
            let p = &e["payload"];
            let kind = p["kind"].as_str().unwrap().to_string();
            (kind, p["seq"].as_u64().unwrap())
        })
        .collect();
    let want = [("rotate", FULL), ("idea", FULL + 1), ("idea", FULL + 2)];
    assert_eq!(told, want.map(|(k, n)| (k.to_string(), n)), "{buf}");
}

#[tokio::test]
async fn the_byte_cap_rotates_too() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    let now = chrono::Utc::now().timestamp();
    let long = "x".repeat(2_000);
    let posts: Vec<Value> = (1..=1_100)
        .map(|n| {
            // Too old to be on the board, but for the last ones.
            let age = if n > 1_090 { 0 } else { 20 * DAY };
            let mut p = seeded_post(n, "found", "big", "old", now - age);
            p["body"] = json!(long.as_str());
            p
        })
        .collect();
    seed_ledger(&paths, "orchard", &posts);
    let live = paths.slate_ledger_file(&slug());
    assert!(std::fs::metadata(&live).unwrap().len() > LEDGER_MAX_BYTES as u64);

    let (status, v) = post(&client, addr, "orchard", body("idea", "x", Some("a"))).await;
    assert_eq!(status, 201, "{v}");
    assert_eq!(seqs(&lines(&live)), (1_091..=1_101).collect::<Vec<_>>());
    assert_eq!(lines(&paths.slate_archive_file(&slug(), 1)).len(), 1_100);
}

#[tokio::test]
async fn only_an_accepted_post_rotates_and_the_other_limits_hold() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    seed(&paths, FULL);
    let mut bad = body("done", "what?", Some("sess-a"));
    bad["re"] = json!(FULL + 50);
    let (status, v) = post(&client, addr, "orchard", bad).await;
    assert_eq!((status, &v["code"]), (400, &json!("bad-target")), "{v}");
    assert_eq!(
        meta(&paths)["generation"],
        1,
        "a refused post rotates nothing"
    );

    for n in 0..6 {
        let b = body("idea", &format!("idea {n}"), Some("sess-a"));
        assert_eq!(post(&client, addr, "orchard", b).await.0, 201);
    }
    let (status, v) = post(&client, addr, "orchard", body("idea", "7", Some("sess-a"))).await;
    assert_eq!((status, &v["code"]), (429, &json!("slate-rate")), "{v}");
    assert_eq!(meta(&paths)["generation"], 2, "one rotation was enough");
}

#[tokio::test]
async fn a_post_about_an_old_post_finds_it_at_the_cap() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    // `take #3` takes its subject from the hand.
    seed(&paths, FULL);
    let mut take = body("take", "on it", Some("sess-a"));
    take["re"] = json!(3);
    let (status, v) = post(&client, addr, "orchard", take).await;
    assert_eq!(status, 201, "{v}");
    let d = get_json(&client, addr, "/api/slates/orchard").await;
    assert_eq!((&d["hand_total"], &d["take_total"]), (&json!(0), &json!(1)));
    // Another session still meets the claim.
    let mut second = body("take", "me too", Some("sess-b"));
    second["subject"] = json!("docs");
    let (status, v) = post(&client, addr, "orchard", second).await;
    assert_eq!((status, &v["code"]), (409, &json!("slate-taken")), "{v}");

    // `done` on a `tried`, which a rotation leaves behind otherwise.
    seed_again(&paths, FULL);
    let mut done = body("done", "not needed", Some("sess-a"));
    done["re"] = json!(10);
    let (status, v) = post(&client, addr, "orchard", done).await;
    assert_eq!(status, 201, "{v}");
    let live = lines(&paths.slate_ledger_file(&slug()));
    assert_eq!(seqs(&live), [1, 2, 3, 10, FULL + 1]);
}

/// A second full slate in the same daemon: files of the first removed.
fn seed_again(paths: &KbPaths, len: u64) {
    std::fs::remove_dir_all(paths.slate_dir(&slug())).unwrap();
    seed(paths, len);
}

#[tokio::test]
async fn close_and_asks_close_work_at_the_cap() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    seed(&paths, FULL);
    let (status, v) = close_asks(&client, addr, "orchard", "session:abc", "sess-a").await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["closed"], json!([{"ask_seq": 2, "done_seq": FULL + 1}]));
    assert_eq!(meta(&paths)["generation"], 2);

    seed_again(&paths, FULL);
    let resp = client
        .post(url(addr, "/api/slates/orchard/close"))
        .json(&json!({"line": "all shipped", "prov": {"harness": "claude"}}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: Value = resp.json().await.unwrap();
    assert_eq!((&v["closed"], &v["generation"]), (&json!(true), &json!(2)));

    // A closed slate stays closed when it is rotated, and keeps its line.
    let resp = client
        .post(url(addr, "/api/slates/orchard/rotate"))
        .send()
        .await
        .unwrap();
    let v: Value = resp.json().await.unwrap();
    assert_eq!((&v["closed"], &v["generation"]), (&json!(true), &json!(3)));
    assert_eq!(v["carried"], 4, "{v}");
    let d = get_json(&client, addr, "/api/slates/orchard").await;
    assert_eq!(d["sections"]["now"][0]["line"], "all shipped", "{d}");
    assert_eq!(d["closed"], true);
    assert_eq!(d["head_seq"], FULL + 1);
    let (status, v) = post(&client, addr, "orchard", body("idea", "late", Some("a"))).await;
    assert_eq!((status, &v["code"]), (409, &json!("slate-closed")), "{v}");
}

#[tokio::test]
async fn an_older_number_of_an_edited_post_still_opens_it() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    let first = body("ask", "which port?", Some("sess-a"));
    assert_eq!(post(&client, addr, "orchard", first).await.0, 201);
    let mut edit = body("ask", "which port for tests?", Some("sess-a"));
    edit["supersedes"] = json!(1);
    assert_eq!(post(&client, addr, "orchard", edit).await.0, 201);
    let mut answer = body("answer", "4100", Some("sess-b"));
    answer["re"] = json!(1);
    assert_eq!(post(&client, addr, "orchard", answer).await.0, 201);
    let resp = client
        .post(url(addr, "/api/slates/orchard/rotate"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);

    let v = get_json(&client, addr, "/api/slates/orchard/posts/1").await;
    assert_eq!(v["post"]["seq"], 2, "{v}");
    assert_eq!(v["thread"][0]["line"], "4100", "{v}");
    let mut done = body("done", "4100 it is", Some("sess-a"));
    done["re"] = json!(1);
    let (status, v) = post(&client, addr, "orchard", done).await;
    assert_eq!(status, 201, "{v}");
    assert_eq!(v["post"]["re"], 2, "{v}");
    let d = get_json(&client, addr, "/api/slates/orchard").await;
    assert_eq!(d["ask_total"], 0, "{d}");
}
