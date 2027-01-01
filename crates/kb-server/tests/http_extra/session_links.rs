//! Which session came from which, over HTTP: captures dropped into a corpus are
//! compared with each other, both sides show the link, and it survives another
//! capture. The rules themselves are pinned in `kb_core::sessions::links`.
use crate::common;
use crate::session_card::{boot, get_json, url};
use serde_json::{json, Value};
use std::net::SocketAddr;

/// `uuid role minute` as a row of a Claude Code transcript.
fn message(sid: &str, uuid: &str, role: &str, minute: u32) -> String {
    let words = format!("words of {uuid}");
    // An answer is always a list of blocks.
    let content = match role {
        "assistant" => json!([{"type": "text", "text": words}]),
        _ => json!(words),
    };
    json!({
        "type": role, "uuid": uuid, "sessionId": sid, "cwd": "/work/alpha",
        "timestamp": format!("2026-01-02T10:{minute:02}:00.000Z"), "promptSource": "typed",
        "message": {"role": role, "content": content},
    })
    .to_string()
}

fn write_capture(tmp: &tempfile::TempDir, file: &str, sid: &str, rows: &[(&str, &str, u32)]) {
    let lines: Vec<String> = rows
        .iter()
        .map(|(uuid, role, minute)| message(sid, uuid, role, *minute))
        .collect();
    let dir = tmp.path().join("corpus").join("sessions");
    std::fs::create_dir_all(&dir).unwrap();
    let html = common::wrap_transcript(sid, &lines.join("\n"));
    std::fs::write(dir.join(file), html).unwrap();
}

async fn detail(addr: SocketAddr, sid: &str) -> Value {
    let client = reqwest::Client::new();
    get_json(&client, addr, &format!("/api/sessions/{sid}"))
        .await
        .1
}

/// The detail of `sid` once `wanted` holds.
async fn once(addr: SocketAddr, sid: &str, wanted: fn(&Value) -> bool) -> Value {
    common::poll_until(sid, || async move {
        let v = detail(addr, sid).await;
        wanted(&v).then_some(v)
    })
    .await
}

const OLD: [(&str, &str, u32); 3] = [("a1", "user", 1), ("a2", "assistant", 2), ("a3", "user", 5)];
const NEW: [(&str, &str, u32); 3] = [
    ("a1", "user", 1),
    ("a2", "assistant", 2),
    ("c1", "user", 20),
];

#[tokio::test]
async fn two_captures_that_share_messages_lead_to_each_other() {
    let (tmp, addr, _paths) = boot().await;
    write_capture(&tmp, "old.html", "sid-old", &OLD);
    once(addr, "sid-old", |v| v["session_id"] == "sid-old").await;
    write_capture(&tmp, "new.html", "sid-new", &NEW);
    let new = once(addr, "sid-new", |v| v.get("origin").is_some()).await;
    assert_eq!(new["origin"]["kind"], "way", "{new}");
    assert_eq!(new["origin"]["session_id"], "sid-old", "{new}");
    assert_eq!(new["origin"]["left_at"]["n"], 1, "{new}");
    assert_eq!(new["origin"]["captured"], true, "{new}");
    assert_eq!(new["continued_from"]["session_id"], "sid-old", "{new}");
    let old = detail(addr, "sid-old").await;
    assert!(old.get("origin").is_none(), "{old}");
    assert_eq!(old["ways"][0]["session_id"], "sid-new", "{old}");
    assert_eq!(old["continued_in"][0]["session_id"], "sid-new", "{old}");

    // The card, the brief and the list say the same.
    let client = reqwest::Client::new();
    let card = get_json(&client, addr, "/api/sessions/sid-new/card")
        .await
        .1;
    assert_eq!(card["summary"]["origin"], new["origin"], "{card}");
    let text = card["text"].as_str().unwrap();
    assert!(text.contains("Another way, from message 1 of"), "{text}");
    let card = get_json(&client, addr, "/api/sessions/sid-old/card")
        .await
        .1;
    assert_eq!(card["summary"]["ways"], old["ways"], "{card}");

    // Each conversation has the other one at the last turn both have: here the
    // answer `a2`. Without a link nothing is named.
    for (sid, origin, other) in [
        ("sid-new", true, &new["origin"]),
        ("sid-old", false, &old["ways"][0]),
    ] {
        for fields in ["turns,lean", "conversation", "turns"] {
            let path = format!("/api/sessions/{sid}/view?fields={fields}");
            let view = get_json(&client, addr, &path).await.1;
            let at = view["ways_at"].as_array().unwrap();
            assert_eq!(at.len(), 1, "{view}");
            assert_eq!((&at[0]["origin"], &at[0]["way"]), (&json!(origin), other));
            assert_eq!(at[0]["turn_id"], "t-a2", "{view}");
        }
        let path = format!("/api/sessions/{sid}/view?fields=outline");
        let view = get_json(&client, addr, &path).await.1;
        assert!(view.get("ways_at").is_none(), "{view}");
    }
    let brief = get_json(&client, addr, "/api/sessions/sid-new/brief")
        .await
        .1;
    assert_eq!(
        brief["lineage"]["origin"]["session_id"], "sid-old",
        "{brief}"
    );
    let list = get_json(&client, addr, "/api/sessions?limit=10").await.1;
    let rows = list["sessions"].as_array().unwrap();
    let row = rows.iter().find(|r| r["session_id"] == "sid-new").unwrap();
    assert_eq!(row["origin"], new["origin"], "{row}");

    // A later capture of the same session keeps what is known.
    let mut more = NEW.to_vec();
    more.push(("c2", "assistant", 21));
    write_capture(&tmp, "new.html", "sid-new", &more);
    let more = once(addr, "sid-new", |v| v["message_count"] == 4).await;
    // Its file is another one now, and says when it was written.
    let known = |v: &serde_json::Value| {
        let mut origin = v["origin"].clone();
        origin.as_object_mut().unwrap().remove("at_unix");
        origin
    };
    assert_eq!(known(&more), known(&new), "{more}");
}

/// The parent can be behind when its copy is saved: what it said last is in its
/// next capture, and it can go on.
#[tokio::test]
async fn a_parent_that_goes_on_after_the_copy_changes_what_the_link_says() {
    let (tmp, addr, _paths) = boot().await;
    write_capture(&tmp, "old.html", "sid-old", &OLD[..2]);
    once(addr, "sid-old", |v| v["session_id"] == "sid-old").await;
    let copy = [OLD[0], OLD[1], OLD[2], ("c1", "user", 20)];
    write_capture(&tmp, "new.html", "sid-new", &copy);
    let new = once(addr, "sid-new", |v| v.get("origin").is_some()).await;
    assert_eq!(new["origin"]["kind"], "continued", "{new}");
    assert_eq!(new["origin"]["left_at"]["n"], 1, "{new}");
    let more = [OLD[0], OLD[1], OLD[2], ("a4", "user", 30)];
    write_capture(&tmp, "old.html", "sid-old", &more);
    let new = once(addr, "sid-new", |v| v["origin"]["kind"] == "way").await;
    assert_eq!(new["origin"]["session_id"], "sid-old", "{new}");
    assert_eq!(new["origin"]["left_at"]["n"], 2, "{new}");
}

#[tokio::test]
async fn the_backfill_writes_only_when_it_is_told_to() {
    let (tmp, addr, _paths) = boot().await;
    let rows: Vec<(&str, &str, u32)> = vec![("z1", "user", 1), ("z2", "assistant", 2)];
    write_capture(&tmp, "omp.html", "sid-plain", &rows);
    once(addr, "sid-plain", |v| v["session_id"] == "sid-plain").await;
    let client = reqwest::Client::new();
    let page = |query: &'static str| {
        let client = client.clone();
        async move {
            let path = format!("/api/sessions/backfill-links{query}");
            let resp = client.post(url(addr, &path)).send().await.unwrap();
            (resp.status().as_u16(), resp.json::<Value>().await.unwrap())
        }
    };
    for (query, apply) in [("", false), ("?apply=true", true)] {
        let (status, answer) = page(query).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            answer,
            json!({"apply": apply, "read": 1, "links": []}),
            "{answer}"
        );
    }
    // One capture at a time: the answer says where to go on, then stops.
    let (_, first) = page("?limit=1").await;
    let after = first["next"]["after"].as_str().expect("a full page");
    let path = format!("/api/sessions/backfill-links?limit=1&kb=smoke&after={after}");
    let last = client.post(url(addr, &path)).send().await.unwrap();
    let last: Value = last.json().await.unwrap();
    assert_eq!(last, json!({"apply": false, "read": 0, "links": []}));
}

// ---------------------------------------------------------------------------
// What both have is counted and found once
// ---------------------------------------------------------------------------

/// One row of a conversation of this morning: `uuid`, minute, what it says, and
/// for an answer its tokens and the file it changed.
struct Said {
    uuid: &'static str,
    minute: i64,
    text: &'static str,
    answer: Option<(u64, &'static str)>,
}

fn asked(uuid: &'static str, minute: i64, text: &'static str) -> Said {
    Said {
        uuid,
        minute,
        text,
        answer: None,
    }
}

fn answered(uuid: &'static str, minute: i64, tokens: u64, file: &'static str) -> Said {
    Said {
        uuid,
        minute,
        text: "Done.",
        answer: Some((tokens, file)),
    }
}

/// `rows` as the capture of `sid`, `from` being the unix second of minute 0.
fn write_said(tmp: &tempfile::TempDir, sid: &str, from: i64, rows: &[&Said]) {
    let line = |s: &&Said| {
        let at = chrono::DateTime::from_timestamp(from + s.minute * 60, 0).unwrap();
        let mut row = json!({
            "type": "user", "uuid": s.uuid, "sessionId": sid, "cwd": "/work/alpha",
            "timestamp": at.format("%Y-%m-%dT%H:%M:%S.000Z").to_string(),
            "promptSource": "typed", "message": {"role": "user", "content": s.text},
        });
        if let Some((tokens, file)) = s.answer {
            row["type"] = json!("assistant");
            row["message"] = json!({
                "role": "assistant", "id": format!("msg-{}", s.uuid), "model": "model-x",
                "usage": {"input_tokens": tokens, "output_tokens": 0},
                "content": [
                    {"type": "text", "text": s.text},
                    {"type": "tool_use", "id": format!("call-{}", s.uuid), "name": "Edit",
                     "input": {"file_path": file, "old_string": "a", "new_string": "b"}},
                ],
            });
        }
        row.to_string()
    };
    let lines: Vec<String> = rows.iter().map(line).collect();
    let dir = tmp.path().join("corpus").join("sessions");
    std::fs::create_dir_all(&dir).unwrap();
    let html = common::wrap_transcript(sid, &lines.join("\n"));
    std::fs::write(dir.join(format!("{sid}.html")), html).unwrap();
}

/// The tokens of the one project all of it is in, once they are `wanted`.
async fn project_has(addr: SocketAddr, wanted: u64) {
    let what = format!("a project total of {wanted} tokens");
    common::poll_until(&what, || async move {
        let client = reqwest::Client::new();
        let v = get_json(&client, addr, "/api/sessions/projects").await.1;
        let projects = v["projects"].as_array()?;
        (projects.len() == 1 && projects[0]["token_total"] == wanted).then_some(())
    })
    .await
}

/// Two sessions share a question and an answer. A sum over both has them once,
/// each session keeps its own figures, a search shows one result for the two, and
/// both stay in the list. When the older one is deleted, the younger one has it
/// all: the common part is never counted zero times.
#[tokio::test]
async fn what_two_sessions_share_is_counted_and_found_once() {
    let (tmp, addr, _paths) = boot().await;
    let from = chrono::Utc::now().timestamp() - 3 * 3600;
    let first = asked("a1", 0, "Plan the zibberwock migration");
    let shared = answered("a2", 1, 100, "/work/alpha/plan.md");
    let on = asked("a3", 5, "Go on here");
    let old_end = answered("a4", 6, 40, "/work/alpha/both.md");
    let turn = asked("c1", 20, "Try it another way");
    let new_end = answered("c2", 21, 7, "/work/alpha/both.md");
    write_said(&tmp, "sid-old", from, &[&first, &shared, &on, &old_end]);
    once(addr, "sid-old", |v| v["session_id"] == "sid-old").await;
    write_said(&tmp, "sid-new", from, &[&first, &shared, &turn, &new_end]);
    let new = once(addr, "sid-new", |v| v.get("shared").is_some()).await;
    assert_eq!(new["shared"]["session_id"], "sid-old", "{new}");
    assert_eq!(new["shared"]["answers"], 1, "{new}");
    assert_eq!(new["way_count"], 2, "{new}");
    // After the two parted: not the plan, which only one of them wrote.
    assert_eq!(new["changed_in_both"], json!(["/work/alpha/both.md"]));
    assert_eq!(new["token_total"], 107, "its own total: {new}");
    let old = detail(addr, "sid-old").await;
    assert!(old.get("shared").is_none(), "{old}");
    assert_eq!(old["way_count"], 2, "{old}");
    assert_eq!(old["changed_in_both"], json!(["/work/alpha/both.md"]));
    assert_eq!(old["token_total"], 140, "its own total: {old}");
    project_has(addr, 147).await;

    let client = reqwest::Client::new();
    let folders = get_json(&client, addr, "/api/sessions/folders").await.1;
    assert_eq!(folders["folders"][0]["token_total"], 147, "{folders}");
    let list = get_json(&client, addr, "/api/sessions?limit=10").await.1;
    let mut ids: Vec<&str> = list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["session_id"].as_str())
        .collect();
    ids.sort_unstable();
    assert_eq!(ids, ["sid-new", "sid-old"], "a way stays in the list");

    // One piece of work, by the link.
    let work = get_json(&client, addr, "/api/sessions/work").await.1;
    let groups = work["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1, "{work}");
    assert_eq!(groups[0]["term"], "link", "{work}");
    assert_eq!(groups[0]["ways"], 2, "{work}");

    // The page of what was done folds the two by this name, and says how many.
    let card = get_json(&client, addr, "/api/sessions/sid-new/card")
        .await
        .1;
    for field in ["shared", "way_count", "changed_in_both"] {
        assert_eq!(card["summary"][field], new[field], "{card}");
    }
    let since = from - 60;
    let path = format!("/api/changes?detail=day&since={since}");
    let day = get_json(&client, addr, &path).await.1;
    let rows = day["projects"][0]["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{day}");
    for row in rows {
        assert_eq!(
            (&row["family"], &row["way_count"]),
            (&json!("sid-old"), &json!(2))
        );
    }
    let row = rows.iter().find(|r| r["session_id"] == "sid-new").unwrap();
    assert_eq!(row["origin"], new["origin"], "{row}");
    assert_eq!(
        (&new["family"], &old["family"]),
        (&json!("sid-old"), &json!("sid-old"))
    );

    // One result, which names the other; `tree=flat` keeps each on its own.
    let search = |flat: &'static str| {
        let client = client.clone();
        async move {
            common::poll_until("both sessions found", || async {
                let path = format!("/api/sessions/recollect?q=zibberwock{flat}");
                let v = get_json(&client, addr, &path).await.1;
                let rows = v["sessions"].as_array()?.clone();
                let more = rows.iter().filter_map(|r| r["ways"].as_array());
                let found = rows.len() + more.map(Vec::len).sum::<usize>();
                (found == 2).then_some(rows)
            })
            .await
        }
    };
    let both = search("&tree=flat").await;
    assert_eq!(both.len(), 2, "{both:?}");
    let one = search("").await;
    assert_eq!(one.len(), 1, "{one:?}");
    // CI once saw the two differ in the last bit of an f32 (0.016666666 and 0.016666668).
    let score = |r: &Value| r["score"].as_f64().unwrap();
    let apart = (score(&one[0]) - score(&both[0])).abs();
    assert!(apart < 1e-6, "no score changes: {one:?} {both:?}");
    assert_eq!(one[0]["session_id"], both[0]["session_id"]);
    let other = &one[0]["ways"][0];
    assert_eq!(other["session_id"], both[1]["session_id"]);
    assert_eq!(other["summary"], both[1]["summary"], "its own hit");
    // The one that came from the other says from where.
    let of = |v: &Value| v["session_id"] == "sid-new";
    let young = if of(other) { other } else { &one[0] };
    assert_eq!(young["origin"]["session_id"], "sid-old", "{one:?}");
    assert!(both.iter().all(|r| r.get("origin").is_none()), "{both:?}");

    // Without the older one the younger has the common part.
    std::fs::remove_file(tmp.path().join("corpus/sessions/sid-old.html")).unwrap();
    project_has(addr, 107).await;
    let new = once(addr, "sid-new", |v| v.get("shared").is_none()).await;
    assert!(new.get("way_count").is_none(), "{new}");
    assert_eq!(new["token_total"], 107, "{new}");
}
