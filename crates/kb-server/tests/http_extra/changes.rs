//! OL IDEA5 route tests for `GET /api/changes`. Boots the in-process daemon
//! (the `slates.rs` convention) and drives the route end to end. The fold,
//! the window arithmetic and the wire-shape guarantees are unit-pinned in
//! `routes/changes.rs`; what these pin is the PLUMBING: the auth posture,
//! the 400s, the slate lane reading the real ledger on disk, and the
//! scrub floor on the wire.
use crate::session_card::{boot_two_kbs, get_json};
use crate::slates::{body, boot, post, url, FIXTURE_TOKEN};

use kb_core::paths::KbPaths;
use kb_core::storage::sqlite::{Db, SessionRow};
use kb_core::types::KbName;
use serde_json::{json, Value};

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

async fn changes(
    client: &reqwest::Client,
    addr: std::net::SocketAddr,
    query: &str,
) -> (u16, Value) {
    let resp = client
        .get(url(addr, &format!("/api/changes{query}")))
        .send()
        .await
        .unwrap();
    let status = resp.status().as_u16();
    (status, resp.json().await.unwrap_or(Value::Null))
}

fn since_query(secs_ago: i64) -> String {
    format!("?since={}", now() - secs_ago)
}

#[tokio::test]
async fn changes_token_less_non_loopback_is_401() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    let resp = client
        .get(url(addr, &format!("/api/changes{}", since_query(3600))))
        .header("X-Forwarded-For", "203.0.113.9")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 401);
}

#[tokio::test]
async fn changes_bearer_non_loopback_200_without_cwd_or_body() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    let b = json!({
        "kind": "now",
        "line": "wiring the changes route",
        "body": "BODY-MARKER with detail",
        "prov": {"harness": "claude", "session_id": "sess-a", "cwd": "/srv/abs/secret"},
    });
    assert_eq!(post(&client, addr, "orchard", b).await.0, 201);

    let resp = client
        .get(url(addr, &format!("/api/changes{}", since_query(3600))))
        .header("X-Forwarded-For", "203.0.113.9")
        .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(
        resp.headers()
            .get("cache-control")
            .unwrap()
            .to_str()
            .unwrap(),
        "no-store"
    );
    let text = resp.text().await.unwrap();
    assert!(
        text.contains("wiring the changes route"),
        "the line rides: {text}"
    );
    for needle in ["/srv/abs", "secret", "BODY-MARKER"] {
        assert!(!text.contains(needle), "wire leaked {needle:?}: {text}");
    }
}

#[tokio::test]
async fn changes_requires_since_400() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    let (status, v) = changes(&client, addr, "").await;
    assert_eq!(status, 400, "{v}");
    assert!(v["detail"].as_str().unwrap().contains("since"), "{v}");
}

#[tokio::test]
async fn changes_unparseable_since_400() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    let (status, v) = changes(&client, addr, "?since=yesterday").await;
    assert_eq!(status, 400, "{v}");
}

#[tokio::test]
async fn changes_future_since_400() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    let (status, v) = changes(&client, addr, &format!("?since={}", now() + 3600)).await;
    assert_eq!(status, 400, "{v}");
}

#[tokio::test]
async fn changes_small_skew_is_empty_200() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    let (status, v) = changes(&client, addr, &format!("?since={}", now() + 60)).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["projects"], json!([]));
    assert!(v["since_unix"].as_i64().unwrap() <= v["to_unix"].as_i64().unwrap() + 1);
}

#[tokio::test]
async fn changes_empty_window_shape() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    let (status, v) = changes(&client, addr, &since_query(3600)).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["projects"], json!([]));
    assert_eq!(v["projects_total"], 0);
    for flag in [
        "window_clamped",
        "projects_truncated",
        "sessions_scan_capped",
    ] {
        assert_eq!(v[flag], json!(false), "{flag}: {v}");
    }
    assert_eq!(v["trivial_sessions_hidden"], 0);
    assert!(v.get("degraded").is_none(), "{v}");
    assert!(v.get("slates_skipped").is_none(), "{v}");
}

#[tokio::test]
async fn changes_slate_post_lands_in_slate_group() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    let (status, _) = post(
        &client,
        addr,
        "orchard",
        body("warn", "the pump is flaky", Some("sess-a")),
    )
    .await;
    assert_eq!(status, 201);
    let (status, v) = changes(&client, addr, &since_query(3600)).await;
    assert_eq!(status, 200, "{v}");
    let g = &v["projects"][0];
    assert_eq!(g["project"], "orchard");
    assert_eq!(g["source"], "slate");
    let p = &g["slate"]["posts"][0];
    assert_eq!(p["kind"], "warn");
    assert_eq!(p["line"], "the pump is flaky");
    assert_eq!(p["who"], "claude/sess");
    assert_eq!(p["closed"], false);
    assert_eq!(g["slate"]["posts_total"], 1);
}

#[tokio::test]
async fn changes_slate_drop_is_retracted_not_listed() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    assert_eq!(
        post(
            &client,
            addr,
            "orchard",
            body("warn", "wrong alarm", Some("sess-a"))
        )
        .await
        .0,
        201
    );
    let mut drop = body("drop", "that warn was wrong", Some("sess-a"));
    drop["re"] = json!(1);
    let (status, v) = post(&client, addr, "orchard", drop).await;
    assert_eq!(status, 201, "{v}");
    let (_, v) = changes(&client, addr, &since_query(3600)).await;
    let s = &v["projects"][0]["slate"];
    assert_eq!(s["posts"], json!([]), "{v}");
    assert_eq!(s["retracted_total"], 1);
    assert_eq!(s["other_total"], 1, "the drop itself");
}

#[tokio::test]
async fn changes_slate_done_lists_done_and_marks_target_closed() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    assert_eq!(
        post(
            &client,
            addr,
            "orchard",
            body("warn", "disk is full", Some("sess-a"))
        )
        .await
        .0,
        201
    );
    let mut done = body("done", "freed the disk", Some("sess-a"));
    done["re"] = json!(1);
    let (status, v) = post(&client, addr, "orchard", done).await;
    assert_eq!(status, 201, "{v}");
    let (_, v) = changes(&client, addr, &since_query(3600)).await;
    let posts = v["projects"][0]["slate"]["posts"]
        .as_array()
        .unwrap()
        .clone();
    let kinds: Vec<(&str, bool)> = posts
        .iter()
        .map(|p| (p["kind"].as_str().unwrap(), p["closed"].as_bool().unwrap()))
        .collect();
    assert_eq!(kinds, [("done", false), ("warn", true)], "{v}");
}

#[tokio::test]
async fn changes_slate_rotate_flags_archived_in_window() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    // A warn is carried into the new ledger, a plain `tried` is not.
    for kind in ["tried", "warn"] {
        let b = body(kind, "a line", Some("sess-a"));
        assert_eq!(post(&client, addr, "orchard", b).await.0, 201);
    }
    let resp = client
        .post(url(addr, "/api/slates/orchard/rotate"))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let (_, v) = changes(&client, addr, &since_query(3600)).await;
    let s = &v["projects"][0]["slate"];
    assert_eq!(s["archived_in_window"], true, "{v}");
    let listed = s["posts"].as_array().unwrap();
    assert_eq!(listed.len(), 1, "a carried post is listed once: {v}");
    assert_eq!(listed[0]["kind"], "warn", "the archive is not read");
}

#[tokio::test]
async fn changes_project_filter_matches_label() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    for slug in ["orchard", "meadow"] {
        assert_eq!(
            post(
                &client,
                addr,
                slug,
                body("warn", "something", Some("sess-a"))
            )
            .await
            .0,
            201
        );
    }
    let (_, all) = changes(&client, addr, &since_query(3600)).await;
    assert_eq!(all["projects_total"], 2, "{all}");
    let (status, v) = changes(
        &client,
        addr,
        &format!("{}&project=meadow", since_query(3600)),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(v["project"], "meadow");
    assert_eq!(v["projects"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["projects"][0]["label"], "meadow");
    let (_, none) = changes(
        &client,
        addr,
        &format!("{}&project=nope", since_query(3600)),
    )
    .await;
    assert_eq!(none["projects"], json!([]));
}

#[tokio::test]
async fn changes_window_older_than_31_days_is_clamped() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    let (status, v) = changes(&client, addr, "?since=1").await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["window_clamped"], true);
    let span = v["to_unix"].as_i64().unwrap() - v["since_unix"].as_i64().unwrap();
    assert_eq!(span, 31 * 86_400);
}

/// A session of the `smoke` corpus that ran from `started` to `ended`, and a
/// private note on a document it edited.
fn seed_day(paths: &KbPaths, started: i64, ended: i64) {
    let kb = KbName::new("smoke").unwrap();
    let mut db = Db::open(&paths.kb_sqlite(&kb)).unwrap();
    db.sessions_upsert(&SessionRow {
        artifact_id: "art-day".into(),
        session_id: "sess-day".into(),
        title: Some("prune the orchard".into()),
        started_at: started,
        ended_at: ended,
        active_secs: 60,
        harness: "claude".into(),
        project_key: Some("orchard".into()),
        ..Default::default()
    })
    .unwrap();
    let mut review = kb_core::review::ReviewFile::empty_skeleton(&kb, "doc-day", "Synthetic");
    review.add_comment(kb_core::review::NewComment {
        file: "a.html".into(),
        file_label: "a".into(),
        anchor: kb_core::review::Anchor::File,
        author: kb_core::review::Author::You,
        body: "PRIVATE-MARKER".into(),
        choices: Vec::new(),
        attachments: Vec::new(),
        user: None,
        tags: Vec::new(),
        private: true,
    });
    let path = paths.kb_review_dir(&kb).join("doc-day.json");
    kb_core::review::save_atomic(&path, &review, None).expect("save review file");
}

#[tokio::test]
async fn a_day_has_its_lanes_and_only_an_open_one_says_what_waits() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    let now = now();
    seed_day(&paths, now - 3_000, now - 2_000);
    let mut ask = body("ask", "Which tree first?", Some("sess-a"));
    ask["to"] = json!("you");
    let (status, v) = post(&client, addr, "orchard", ask).await;
    assert_eq!(status, 201, "{v}");

    // The day is not over: the question waits.
    let open = format!("?since={}&until={}&detail=day", now - 3_000, now + 3_600);
    let (status, v) = changes(&client, addr, &open).await;
    assert_eq!(status, 200, "{v}");
    let p = &v["projects"][0];
    assert_eq!(p["project"], "orchard", "{v}");
    assert_eq!(p["sessions"][0]["display_name"], "prune the orchard");
    assert_eq!(p["sessions"][0]["active_secs"], 60);
    assert_eq!(p["waiting"]["asks"][0]["line"], "Which tree first?");
    assert_eq!(p["waiting"]["asks_total"], 1);
    assert_eq!(v["totals"]["conversations"], 1);
    assert_eq!(v["totals"]["waiting"], 1, "a private note is not counted");
    assert!(p.get("written").is_none(), "nor is it a document: {v}");
    assert!(!v.to_string().contains("PRIVATE-MARKER"), "{v}");

    // Over: the same session, and nothing that is a fact of now.
    let over = format!("?since={}&until={}&detail=day", now - 3_000, now - 1_000);
    let (_, v) = changes(&client, addr, &over).await;
    assert_eq!(v["totals"]["conversations"], 1, "{v}");
    assert_eq!(v["totals"]["waiting"], 0);
    assert_eq!(v["to_unix"], now - 1_000);
    assert!(v["projects"][0].get("slate").is_none(), "{v}");

    // A day that ends when the session starts does not have it.
    let before = format!("?since={}&until={}&detail=day", now - 9_000, now - 3_000);
    let (_, v) = changes(&client, addr, &before).await;
    assert_eq!(v["projects"], json!([]));
    assert_eq!(v["totals"]["projects"], 0);
}

/// The page of past work: short runs apart, one project when asked for, and
/// nothing of the slates, however much was posted on them.
#[tokio::test]
async fn the_short_runs_stand_apart_and_the_slates_are_left_out() {
    let (_tmp, addr, paths) = boot().await;
    let client = reqwest::Client::new();
    let now = now();
    seed_day(&paths, now - 3_000, now - 2_000);
    let mut ask = body("ask", "Which tree first?", Some("sess-a"));
    ask["to"] = json!("you");
    for (slug, line) in [
        ("orchard", ask),
        ("meadow", body("warn", "mud", Some("sess-a"))),
    ] {
        assert_eq!(post(&client, addr, slug, line).await.0, 201);
    }

    let week = format!(
        "?since={}&until={}&detail=day&fold=short",
        now - 7 * 86_400,
        now + 3_600
    );
    let (status, v) = changes(&client, addr, &week).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["totals"]["projects"], 1, "{v}");
    let p = &v["projects"][0];
    assert_eq!(p["project"], "orchard", "{v}");
    // The row counts no request, so it is short.
    assert_eq!(p["sessions"], json!([]));
    assert_eq!(
        (&p["sessions_total"], &p["talks_total"]),
        (&json!(1), &json!(0))
    );
    assert_eq!(p["short_runs"]["total"], 1);
    assert_eq!(p["short_runs"]["sessions"][0]["session_id"], "sess-day");
    assert!(p.get("slate").is_none(), "{v}");
    assert!(p.get("waiting").is_none(), "{v}");

    let (_, v) = changes(&client, addr, &format!("{week}&project=meadow")).await;
    assert_eq!(v["projects"], json!([]));
}

#[tokio::test]
async fn changes_refuses_an_unknown_detail_and_an_end_before_the_start() {
    let (_tmp, addr, _paths) = boot().await;
    let client = reqwest::Client::new();
    let since = now() - 3_600;
    for (query, word) in [
        (format!("?since={since}&detail=week"), "detail"),
        (format!("?since={since}&detail=day&fold=long"), "fold"),
        (format!("?since={since}&fold=short"), "fold"),
        (format!("?since={since}&until={since}"), "until"),
        (format!("?since={since}&until=tonight"), "until"),
    ] {
        let (status, v) = changes(&client, addr, &query).await;
        assert_eq!(status, 400, "{query}: {v}");
        assert!(v["detail"].as_str().unwrap().contains(word), "{v}");
    }
}

/// One repository in three folders and two corpora. Every list that names
/// projects says the same of it, and a session that runs does too.
#[tokio::test]
async fn working_copies_count_to_their_repository_wherever_projects_are_named() {
    let (_tmp, addr, paths) = boot_two_kbs().await;
    let client = reqwest::Client::new();
    let now = now();
    for (kb, sid, folder, slug) in [
        ("smoke", "main", "/w/kb", Some("kb")),
        ("smoke", "tell", "/t/tell", Some("kb")),
        ("other", "see", "/t/see", Some("kb")),
        // Captured before there were slugs, in the other corpus.
        ("other", "old", "/t/tell", None),
        ("other", "notes", "/w/notes", Some("notes")),
        ("smoke", "loose", "/t/loose", None),
    ] {
        let mut db = Db::open(&paths.kb_sqlite(&KbName::new(kb).unwrap())).unwrap();
        db.sessions_upsert(&SessionRow {
            artifact_id: format!("art-{sid}"),
            session_id: sid.into(),
            title: Some(format!("work in {sid}")),
            started_at: now - 600,
            ended_at: now - 60,
            harness: "claude".into(),
            project_key: Some(folder.replace('/', "-")),
            cwd: Some(folder.into()),
            project_slug: slug.map(str::to_string),
            ..Default::default()
        })
        .unwrap();
    }

    let (_, v, _) = get_json(&client, addr, "/api/sessions/projects").await;
    let mut cards: Vec<(String, u64)> = v["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let id = p["project"].as_str().unwrap();
            (id.to_string(), p["count"].as_u64().unwrap())
        })
        .collect();
    cards.sort();
    let want = [("-t-loose", 1_u64), ("kb", 4), ("notes", 1)];
    let want = want.map(|(id, n)| (id.to_string(), n));
    assert_eq!(cards, want, "{v}");

    let listed = |v: &Value| -> Vec<String> {
        let rows = v["sessions"].as_array().unwrap().iter();
        let mut ids: Vec<String> = rows
            .map(|r| r["session_id"].as_str().unwrap().to_string())
            .collect();
        ids.sort();
        ids
    };
    for (id, count) in &cards {
        let path = format!("/api/sessions?project={id}");
        let (_, v, _) = get_json(&client, addr, &path).await;
        assert_eq!(listed(&v).len() as u64, *count, "{id}: {v}");
        for row in v["sessions"].as_array().unwrap() {
            assert_eq!(row["project"], id.as_str(), "{row}");
        }
        let path = format!("/api/sessions/ledger?project={id}");
        let (_, v, _) = get_json(&client, addr, &path).await;
        assert_eq!(v["totals"]["sessions"], *count, "{id}: {v}");
    }
    // An address from before: the one folder.
    let (_, v, _) = get_json(&client, addr, "/api/sessions?project=-t-tell").await;
    assert_eq!(listed(&v), ["old", "tell"], "{v}");

    let day = format!("?since={}&until={}&detail=day", now - 3_000, now + 3_600);
    let (_, v) = changes(&client, addr, &day).await;
    let mut groups: Vec<(String, u64)> = v["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let id = p["project"].as_str().unwrap();
            (id.to_string(), p["sessions_total"].as_u64().unwrap())
        })
        .collect();
    groups.sort();
    assert_eq!(groups, cards, "{v}");
    assert!(!v.to_string().contains("/t/"), "a name, never a path: {v}");
    let (_, v) = changes(&client, addr, &format!("{day}&project=kb")).await;
    let talks = v["projects"][0]["sessions"].as_array().unwrap();
    let copy = |sid: &str| {
        let talk = talks.iter().find(|s| s["session_id"] == sid);
        talk.unwrap().get("worktree").cloned()
    };
    assert_eq!((copy("main"), copy("tell")), (None, Some(json!("tell"))));

    // It runs in the second copy and was never captured.
    let resp = client
        .post(url(addr, "/api/sessions/beat"))
        .json(&json!({
            "v": 1,
            "session_id": "fresh",
            "harness": "claude",
            "event": "start",
            "at": now.to_string(),
            "cwd": "/t/see",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    // By its project, and by its folder as a saved filter has it.
    for (asked, there) in [("kb", true), ("see", true), ("notes", false)] {
        let path = format!("/api/sessions/live-status?project={asked}");
        let (_, v, _) = get_json(&client, addr, &path).await;
        let rows = v["sessions"].as_array().unwrap();
        let fresh = rows.iter().find(|r| r["session_id"] == "fresh");
        let project = fresh.map(|r| r["project"].as_str().unwrap());
        assert_eq!(project, there.then_some("kb"), "{asked}: {v}");
    }
    let (_, card, _) = get_json(&client, addr, "/api/sessions/fresh/card").await;
    assert_eq!(card["summary"]["project_slug"], "kb", "{card}");
}
