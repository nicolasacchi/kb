//! `POST /api/slates-search` over real files. What is found and in which order
//! is pinned in `kb_core::slate::find`; here: the archives of a rotation, a
//! board that cannot be read, and that a search leaves no trace.

use super::slates::{
    body, boot, get_json, post, read_window, seed_ledger, seeded_post, slate_events, url,
};
use kb_core::paths::KbPaths;
use kb_core::slate::SlateSlug;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::time::Duration;

async fn ask(addr: SocketAddr, body: Value) -> Value {
    let answer = reqwest::Client::new()
        .post(url(addr, "/api/slates-search"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 200);
    assert_eq!(answer.headers()["cache-control"], "no-store");
    answer.json().await.unwrap()
}

/// Board and number of each row.
fn rows(list: &Value) -> Vec<(&str, u64)> {
    let list = list.as_array().unwrap().iter();
    list.map(|p| (p["board"].as_str().unwrap(), p["seq"].as_u64().unwrap()))
        .collect()
}

fn slug(name: &str) -> SlateSlug {
    SlateSlug::new(name).unwrap()
}

fn ledger_and_meta(paths: &KbPaths, name: &str) -> (Vec<u8>, Vec<u8>) {
    let read = |file: std::path::PathBuf| std::fs::read(file).unwrap();
    (
        read(paths.slate_ledger_file(&slug(name))),
        read(paths.slate_meta_file(&slug(name))),
    )
}

#[tokio::test]
async fn posts_of_every_board_and_of_the_archives_are_found_once() {
    let (_tmp, addr, paths) = boot().await;
    let now = chrono::Utc::now().timestamp();
    let mut glue = seeded_post(2, "tried", "glue for the roof", "a", now - 50);
    glue["failed"] = json!("it melts in the sun");
    let posts = [
        seeded_post(1, "warn", "glue is flammable", "a", now - 60),
        glue,
    ];
    seed_ledger(&paths, "orchard", &posts);
    seed_ledger(
        &paths,
        "shed",
        &[seeded_post(1, "idea", "glue and nails", "b", now - 40)],
    );
    // A real rotation: #1 is carried over, #2 stays in the archive.
    let rotated = reqwest::Client::new()
        .post(url(addr, "/api/slates/orchard/rotate"))
        .send()
        .await
        .unwrap();
    assert_eq!(rotated.status(), 200);
    assert!(paths.slate_archive_file(&slug("orchard"), 1).exists());

    let found = ask(addr, json!({"text": "Glue"})).await;
    let all = [("shed", 1), ("orchard", 2), ("orchard", 1)];
    assert_eq!(rows(&found["posts"]), all, "{found}");
    assert_eq!(
        (&found["boards"], &found["more"]),
        (&json!(2), &json!(false))
    );
    assert_eq!(
        (&found["unreadable"], &found["late"]),
        (&json!([]), &json!([]))
    );
    let archived = &found["posts"][1];
    assert_eq!(archived["archived"], true, "{archived}");
    assert!(archived.get("open_at").is_none(), "no board draws it");
    assert_eq!(archived["failed"], "it melts in the sun");
    assert_eq!(found["posts"][2]["archived"], false);
    assert_eq!(found["posts"][2]["open_at"], 1);

    // One word that is nowhere: the second list.
    let some = ask(addr, json!({"text": "glue melts tuesday"})).await;
    assert_eq!(some["posts"], json!([]));
    assert_eq!(rows(&some["some"])[0], ("orchard", 2), "{some}");

    let narrowed = ask(
        addr,
        json!({"text": "glue", "board": "orchard", "limit": 1}),
    )
    .await;
    assert_eq!(rows(&narrowed["posts"]), [("orchard", 2)]);
    assert_eq!(
        (&narrowed["boards"], &narrowed["more"]),
        (&json!(1), &json!(true))
    );
    let nowhere = ask(addr, json!({"text": "glue", "board": "attic"})).await;
    assert_eq!(
        (&nowhere["boards"], &nowhere["posts"]),
        (&json!(0), &json!([]))
    );
}

#[tokio::test]
async fn a_board_that_cannot_be_read_is_named_and_the_others_are_searched() {
    let (_tmp, addr, paths) = boot().await;
    let now = chrono::Utc::now().timestamp();
    for name in ["attic", "orchard", "shed"] {
        let posts = [seeded_post(1, "idea", "blue paint", "a", now - 60)];
        seed_ledger(&paths, name, &posts);
    }
    std::fs::write(paths.slate_ledger_file(&slug("attic")), "no post\n").unwrap();
    std::fs::write(paths.slate_archive_file(&slug("shed"), 1), "no post\n").unwrap();
    let found = ask(addr, json!({"text": "paint"})).await;
    let mut there = rows(&found["posts"]);
    there.sort();
    assert_eq!(there, [("orchard", 1), ("shed", 1)]);
    assert_eq!(
        found["unreadable"],
        json!([{"board": "attic"}, {"board": "shed", "archive": 1}])
    );
    assert_eq!(found["boards"], 2);
}

#[tokio::test]
async fn a_search_is_no_event_and_no_seen_mark_and_shows_no_secret() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    let secret = format!("ghp_{}", "x7Q2".repeat(9));
    let line = format!("the paint shop token is {secret}");
    let posted = post(&client, addr, "orchard", body("warn", &line, Some("a"))).await;
    assert_eq!(posted.0, 201);
    let before = ledger_and_meta(&paths, "orchard");

    let found = ask(addr, json!({"text": "paint shop"})).await;
    assert_eq!(rows(&found["posts"]), [("orchard", 1)]);
    let said = found.to_string();
    assert!(!said.contains("x7Q2"), "{said}");
    assert!(!said.contains("/home/someone"), "no folder: {said}");
    let guessed = ask(addr, json!({"text": secret})).await;
    assert_eq!(
        (&guessed["posts"], &guessed["some"]),
        (&json!([]), &json!([]))
    );

    assert_eq!(ledger_and_meta(&paths, "orchard"), before);
    let boards = get_json(&client, addr, "/api/slates").await;
    assert_eq!(boards[0]["sessions_served"], 0);
    let events = read_window(
        addr,
        "/api/events?filter=slug:orchard",
        Duration::from_millis(900),
    )
    .await;
    assert_eq!(slate_events(&events).len(), 1, "the post alone: {events}");
}

/// No limit is asserted: a test that fails on a slow machine says nothing. The
/// line is shown by CI (`.config/nextest.toml`).
#[tokio::test]
async fn how_long_a_search_in_four_thousand_posts_takes() {
    let (_tmp, addr, paths) = boot().await;
    let now = chrono::Utc::now().timestamp();
    let text = "The build waits for the lock, è lenta, see crates/some/file.rs line 12. ".repeat(8);
    for name in ["attic", "orchard"] {
        let posts: Vec<Value> = (1..=2_000)
            .map(|n| {
                let line = format!("step {n} of the roof was checked against the old plan");
                let mut post = seeded_post(n, "found", &line, "a", now - 9_000 + n as i64);
                if n % 4 == 0 {
                    post["body"] = json!(text);
                }
                post
            })
            .collect();
        seed_ledger(&paths, name, &posts);
    }
    for (what, text) in [
        ("one post on each board", "step 1999 roof"),
        ("every post", "roof plan"),
        ("some of the words", "roof plan tuesday"),
        ("nothing", "tuesday"),
    ] {
        let found = ask(addr, json!({"text": text, "limit": 50})).await;
        assert_eq!((&found["boards"], &found["late"]), (&json!(2), &json!([])));
        let ms = &found["ms"];
        eprintln!("board search, 4,000 posts, {what}: {ms} ms");
    }
}
