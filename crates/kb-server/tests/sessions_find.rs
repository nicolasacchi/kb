//! `POST /api/sessions/find` over the REAL router and a real index: the search
//! in conversations as the page Search and `kb search` ask it, beside the same
//! search as the page Terminals asks it. How a capture is read is unit-tested in
//! `routes/past_text.rs`; a slow or dead model is in `embed_degraded.rs`; that
//! reader and guest Hosts have no such route is in `reader_surface.rs` and
//! `guest_boundary.rs`. Every transcript is synthetic.

mod common;

use common::conversations::{
    boot, boot_with, capture, get, prompt, turn_id, uuid, Daemon, FIXTURE_TOKEN, KB, KEY,
};
use kb_core::config::SessionsSection;
use kb_core::sessions::{
    parse_subagent_jsonl, render_sidecar_text_block, replace_sidecar_text_block,
    replace_subagents_block,
};
use serde_json::{json, Value};
use std::io::Write;
use std::sync::{Arc, Mutex};
use tracing_subscriber::fmt::MakeWriter;

/// POST `body` to `path` as the web app sends it.
fn request(d: &Daemon, path: &str, body: &Value) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .post(format!("http://{}{path}", d.addr))
        .header("Origin", format!("http://{}", d.addr))
        .header("x-kb-intent", "terminal")
        .json(body)
}

async fn answer(d: &Daemon, path: &str, body: &Value) -> Value {
    let resp = request(d, path, body).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200, "{body}");
    assert_eq!(resp.headers()["cache-control"], "no-store");
    resp.json().await.unwrap()
}

async fn find(d: &Daemon, body: Value) -> Value {
    answer(d, "/api/sessions/find", &body).await
}

/// The same words at the door of the page Terminals.
async fn find_in_terminals(d: &Daemon, text: &str) -> Value {
    answer(d, "/api/terms/search/past", &json!({ "text": text })).await
}

fn ids<'r>(reply: &'r Value, list: &str) -> Vec<&'r str> {
    let sessions = reply[list].as_array().unwrap();
    sessions
        .iter()
        .map(|s| s["session_id"].as_str().unwrap())
        .collect()
}

/// `(who, text)` of the lines of one conversation of the first list.
fn lines<'r>(reply: &'r Value, session: &str) -> Vec<(&'r str, &'r str)> {
    let sessions = reply["sessions"].as_array().unwrap();
    let found = sessions.iter().find(|s| s["session_id"] == session);
    let lines = found.unwrap()["lines"].as_array().unwrap();
    lines
        .iter()
        .map(|l| (l["who"].as_str().unwrap(), l["text"].as_str().unwrap()))
        .collect()
}

fn assistant(sid: &str, n: u32, hour: u32, content: Value) -> Value {
    json!({
        "type": "assistant", "sessionId": sid, "uuid": uuid(n), "cwd": "/work/proj",
        "timestamp": format!("2026-06-01T{hour:02}:30:00Z"),
        "message": {"id": format!("m{n}"), "role": "assistant", "content": content},
    })
}

/// The first line of an omp session, of a helper when `root` is there.
fn omp(sid: &str, root: Option<&str>) -> Value {
    let mut line = json!({"sessionId": sid, "type": "adapter-meta", "harness": "omp"});
    if let Some(root) = root {
        line["parentSessionId"] = json!(root);
        line["rootSessionId"] = json!(root);
    }
    line
}

/// A Claude Code session that asked a helper; the helper's text lies beside it
/// in the capture.
fn with_a_helper_beside(sid: &str, n: u32, hour: u32) -> (String, String) {
    let call = json!([{"type": "tool_use", "id": "call", "name": "Task", "input": {
        "description": "Look in the pond", "prompt": "go and look"}}]);
    let result = json!({
        "type": "user", "sessionId": sid, "uuid": uuid(n + 2), "cwd": "/work/proj",
        "timestamp": format!("2026-06-01T{hour:02}:40:00Z"),
        "toolUseResult": {"agentId": "a1", "status": "completed"},
        "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "call", "content": "nothing there"}]},
    });
    let mut asked = prompt(sid, n + 3, hour, "search the pond for a quokka mirror");
    asked["isSidechain"] = json!(true);
    asked["agentId"] = json!("a1");
    let texts = [("a1".to_string(), format!("{asked}\n"))];
    let rows = [parse_subagent_jsonl(&texts[0].1, "a1")];
    let (name, html) = capture(
        sid,
        hour,
        &[
            prompt(sid, n, hour, "ask somebody"),
            assistant(sid, n + 1, hour, call),
            result,
        ],
    );
    let html = replace_subagents_block(&html, &rows);
    let html = replace_sidecar_text_block(&html, render_sidecar_text_block(&texts));
    (name, html)
}

/// Seven conversations of both tools, one of them a helper's.
async fn seven() -> Daemon {
    let bash = json!([{"type": "tool_use", "id": "b", "name": "Bash",
        "input": {"command": "grep 'quokka mirror' notes"}}]);
    let mut elsewhere = prompt("elsewhere", 7, 8, "a quokka mirror");
    elsewhere["cwd"] = json!("/work/other");
    let (name, html) = capture("elsewhere", 8, &[elsewhere]);
    let slug = "<meta name=\"kb-project-slug\" content=\"other\"></head>";
    let elsewhere = (name, html.replacen("</head>", slug, 1));
    let d = boot(
        &[
            elsewhere,
            capture(
                "tool",
                9,
                &[prompt("tool", 1, 9, "go"), assistant("tool", 2, 9, bash)],
            ),
            capture("typed", 10, &[prompt("typed", 3, 10, "the Quokka mirror?")]),
            capture(
                "root",
                11,
                &[
                    omp("root", None),
                    prompt("root", 4, 11, "ask about animals"),
                ],
            ),
            capture(
                "kid",
                12,
                &[
                    omp("kid", Some("root")),
                    prompt("kid", 5, 12, "find me the quokka mirror"),
                ],
            ),
            with_a_helper_beside("keeper", 20, 13),
            capture("alone", 14, &[prompt("alone", 6, 14, "a quokka alone")]),
        ],
        &[
            "elsewhere",
            "tool",
            "typed",
            "root",
            "kid",
            "keeper",
            "alone",
        ],
    )
    .await;
    common::poll_until("every capture to be searchable", || async {
        let reply = find(&d, json!({"text": "quokka mirror"})).await;
        (ids(&reply, "sessions").len() == 5).then_some(())
    })
    .await;
    d
}

#[tokio::test]
async fn both_doors_name_the_same_conversations_and_a_helper_is_never_you() {
    let d = seven().await;
    let reply = find(&d, json!({"text": "quokka mirror"})).await;
    assert_eq!(reply["schema"], "kb-sessions-find/1");
    // Your own words first, then a helper's, then a tool's; the newest first.
    let order = ["typed", "elsewhere", "keeper", "root", "tool"];
    assert_eq!(ids(&reply, "sessions"), order, "{reply}");
    assert!(ids(&reply, "unread").is_empty(), "{reply}");
    assert_eq!(reply["more"], false);
    // What only has one of the words is about the same thing, and nothing is
    // named two times.
    let about = ids(&reply, "about");
    assert!(about.contains(&"alone"), "{reply}");
    assert!(about.iter().all(|a| !order.contains(a)), "{reply}");
    assert!(!about.contains(&"kid"), "{reply}");

    let past = find_in_terminals(&d, "quokka mirror").await;
    assert_eq!(ids(&past, "sessions"), order, "{past}");
    let texts = |reply: &Value| -> Vec<Vec<Value>> {
        let sessions = reply["sessions"].as_array().unwrap();
        let of = |s: &Value| {
            let lines = s["lines"].as_array().unwrap();
            lines.iter().map(|l| l["text"].clone()).collect()
        };
        sessions.iter().map(of).collect()
    };
    assert_eq!(texts(&reply), texts(&past));

    let typed = &reply["sessions"][0];
    assert_eq!(typed["kb"], KB);
    assert_eq!(typed["project"], "proj");
    assert_eq!(typed["harness"], "claude");
    assert_eq!(typed["how"], "phrase");
    // 2026-06-01T10:00:00Z.
    assert_eq!(typed["at_unix"], 1_780_308_000);
    assert_eq!(
        typed["lines"],
        json!([{"who": "you", "turn": turn_id(3), "at_unix": 1_780_308_000,
            "text": "the Quokka mirror?"}])
    );
    assert_eq!(lines(&reply, "tool")[0].0, "tool");

    // omp: the helper has a page of its own.
    assert_eq!(
        lines(&reply, "root"),
        [("helper", "find me the quokka mirror")]
    );
    let own = &reply["sessions"][3]["lines"][0];
    assert_eq!(own["helper_session"], "kid");
    assert_eq!(own["turn"], turn_id(5));
    let own = &past["sessions"][3]["lines"][0];
    assert_eq!(own["role"], "helper");
    assert_eq!(own["session_id"], "kid");
    // Claude Code: it is a part of the capture of who asked it.
    assert_eq!(
        lines(&reply, "keeper"),
        [("helper", "search the pond for a quokka mirror")]
    );
    let beside = &reply["sessions"][2]["lines"][0];
    assert_eq!(beside["helper_agent"], "a1");
    assert_eq!(beside["helper"], "Look in the pond");
    let beside = &past["sessions"][2]["lines"][0];
    assert_eq!(beside["role"], "helper");
    assert_eq!(beside["helper_agent"], "a1");
    assert_eq!(beside["helper"], "Look in the pond");
    // The page of the conversation asks for the helper's own turns, and the turn
    // of the line is one of them.
    assert_eq!(beside["turn"], turn_id(23));
    let page = "/api/sessions/keeper/view?agent=a1&fields=turns,lean&turns=0..9";
    let page = get(d.addr, page).await;
    assert_eq!(page["turns"][0]["id"], turn_id(23), "{page}");
}

#[tokio::test]
async fn a_filter_is_about_every_match_and_a_period_about_the_message() {
    let d = seven().await;
    let hour = |h: i64| 1_780_308_000 + (h - 10) * 3600;
    for (filter, want) in [
        (json!({"tool": "omp"}), vec!["root"]),
        (json!({"project": "other"}), vec!["elsewhere"]),
        (json!({"since_unix": hour(12)}), vec!["keeper", "root"]),
        (json!({"until_unix": hour(10)}), vec!["elsewhere", "tool"]),
        (
            json!({"since_unix": hour(10), "until_unix": hour(12)}),
            vec!["typed"],
        ),
    ] {
        let mut body = json!({"text": "quokka mirror"});
        let filter = filter.as_object().unwrap();
        body.as_object_mut().unwrap().extend(filter.clone());
        let reply = find(&d, body).await;
        assert_eq!(ids(&reply, "sessions"), want, "{filter:?}: {reply}");
    }
    let reply = find(&d, json!({"text": "quokka mirror", "limit": 2})).await;
    assert_eq!(ids(&reply, "sessions"), ["typed", "elsewhere"]);
    assert_eq!(reply["more"], true);
}

/// A conversation without a slug shows its folder, and that name finds it. Two
/// projects that are shown by one name are both searched, and both named.
#[tokio::test]
async fn a_project_is_asked_for_by_the_name_that_is_shown() {
    let at = |sid: &str, n: u32, cwd: &str| {
        let mut said = prompt(sid, n, 8 + n, "a quokka mirror");
        said["cwd"] = json!(cwd);
        capture(sid, 8 + n, &[said])
    };
    let (name, html) = at("slugged", 3, "/work/x");
    let slug = "<meta name=\"kb-project-slug\" content=\"other\"></head>";
    let d = boot(
        &[
            at("alone", 1, "/work/shed"),
            at("folder", 2, "/work/other"),
            (name, html.replacen("</head>", slug, 1)),
        ],
        &["alone", "folder", "slugged"],
    )
    .await;
    let of = |project: &'static str| {
        let d = &d;
        async move { find(d, json!({"text": "quokka mirror", "project": project})).await }
    };
    let reply = common::poll_until("every capture to be searchable", || async {
        let reply = of("other").await;
        (ids(&reply, "sessions").len() == 2).then_some(reply)
    })
    .await;
    for found in reply["sessions"].as_array().unwrap() {
        assert_eq!(found["project"], "other", "{reply}");
    }
    let named = json!([
        {"project": "-work-other", "label": "other"},
        {"project": "other", "label": "other"},
    ]);
    assert_eq!(reply["projects"], named, "{reply}");

    // Each of them alone, by its id.
    let reply = of("-work-other").await;
    assert_eq!(ids(&reply, "sessions"), ["folder"], "{reply}");
    assert_eq!(reply["projects"].as_array().unwrap().len(), 1);
    let reply = of("shed").await;
    assert_eq!(ids(&reply, "sessions"), ["alone"], "{reply}");
    let reply = of("nowhere").await;
    assert!(ids(&reply, "sessions").is_empty(), "{reply}");
    assert_eq!(reply["projects"], json!([]));
    let reply = find(&d, json!({"text": "quokka mirror"})).await;
    assert!(reply.get("projects").is_none(), "{reply}");
}

/// A long conversation with `text` in the middle, where the word lane of the corpus
/// index has nothing of it.
fn long_around(sid: &str, text: &str) -> (String, String) {
    let filler = |from: usize| -> String {
        let words = (from..from + 6000).map(|n| format!("filler{n} "));
        words.collect()
    };
    capture(
        sid,
        9,
        &[
            prompt(sid, 1, 9, &filler(10_000)),
            prompt(sid, 2, 10, text),
            prompt(sid, 3, 11, &filler(20_000)),
        ],
    )
}

#[tokio::test]
async fn a_sentence_in_the_middle_of_a_long_conversation_needs_the_index_of_all_that_was_said() {
    let sentence = "the pangolin sleeps under the città";
    let ask = json!({"text": "pangolin sleeps under the citta"});
    let files = [
        long_around("long", sentence),
        capture(
            "short",
            12,
            &[prompt("short", 4, 12, "an unrelated numbat")],
        ),
    ];
    {
        let d = boot(&files, &["long", "short"]).await;
        common::poll_until("the other capture to be searchable", || async {
            let reply = find(&d, json!({"text": "numbat"})).await;
            (ids(&reply, "sessions") == ["short"]).then_some(())
        })
        .await;
        let reply = find(&d, ask.clone()).await;
        assert!(ids(&reply, "sessions").is_empty(), "{reply}");
        assert!(ids(&reply, "unread").is_empty(), "{reply}");
        assert!(!reply.to_string().contains("\"said\""), "{reply}");
        assert!(!d.said.exists(), "switched off it makes no file");
    }

    let on = SessionsSection {
        everything_said: Some(true),
        ..Default::default()
    };
    let d = boot_with(&files, &["long", "short"], on).await;
    let reply = common::poll_until("the sentence to be found", || async {
        let reply = find(&d, ask.clone()).await;
        // Until the index was compared once, the answer says that it is not whole.
        let mut lanes = reply["degraded"].as_array()?.iter();
        let whole = !lanes.any(|d| d["lane"] == "said");
        assert!(whole || reply["partial"] == true, "{reply}");
        (whole && !ids(&reply, "sessions").is_empty()).then_some(reply)
    })
    .await;
    assert_eq!(ids(&reply, "sessions"), ["long"], "{reply}");
    assert_eq!(lines(&reply, "long"), [("you", sentence)]);
    assert_eq!(reply["sessions"][0]["how"], "phrase");
    assert_eq!(reply["sessions"][0]["lines"][0]["turn"], turn_id(2));
    let past = find_in_terminals(&d, "pangolin sleeps").await;
    assert_eq!(ids(&past, "sessions"), ["long"], "{past}");
    // A filter holds here too.
    let other = find(&d, json!({"text": "pangolin sleeps", "tool": "omp"})).await;
    assert!(ids(&other, "sessions").is_empty(), "{other}");

    // `kb sessions rescrub` writes the file again. The word leaves the answers and
    // the bytes of the index.
    let in_the_file = |word: &str| {
        let all = ["", "-wal"].map(|end| format!("{}{end}", d.said.display()));
        let all = all.iter().filter_map(|f| std::fs::read(f).ok());
        let word = word.as_bytes();
        all.into_iter()
            .any(|bytes| bytes.windows(word.len()).any(|w| w == word))
    };
    assert!(in_the_file("pangolin"));
    let (name, html) = long_around("long", "the [redacted] sleeps under the città");
    std::fs::write(d.source.join(name), html).unwrap();
    common::poll_until("the word to leave the index", || async {
        (!in_the_file("pangolin")).then_some(())
    })
    .await;
    let reply = find(&d, ask).await;
    assert!(ids(&reply, "sessions").is_empty(), "{reply}");
    let ask = json!({"text": "redacted sleeps under"});
    let reply = find(&d, ask.clone()).await;
    assert_eq!(ids(&reply, "sessions"), ["long"], "{reply}");

    // Thrown away while the daemon runs, it is made again.
    for end in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{end}", d.said.display()));
    }
    common::poll_until("the index to be made again", || async {
        let reply = find(&d, ask.clone()).await;
        (d.said.exists() && ids(&reply, "sessions") == ["long"]).then_some(())
    })
    .await;
}

/// What the person typed once in a long conversation in parts, and the words of it
/// here and there in many newer ones: helpers of another project, and runs.
#[tokio::test]
async fn the_sentence_of_the_person_is_before_scattered_words_of_others() {
    let sentence = "the axolotl naps beside the radiator";
    let header = |sid: &str, more: Value| {
        let mut line = json!({"sessionId": sid, "type": "adapter-meta", "harness": "omp"});
        let more = more.as_object().unwrap().clone();
        line.as_object_mut().unwrap().extend(more);
        line
    };
    let filler: String = (0..60_000).map(|n| format!("filler{n} ")).collect();
    let second = header(
        "long-p02",
        json!({"segmentOf": "long", "segmentIdx": 2, "rawSessionId": "long"}),
    );
    let mut files = vec![
        capture("long", 8, &[prompt("long", 1, 7, "begin")]),
        capture(
            "long-p02",
            9,
            &[
                second,
                assistant("long-p02", 2, 8, json!([{"type": "text", "text": filler}])),
                prompt("long-p02", 3, 8, sentence),
                assistant("long-p02", 4, 8, json!([{"type": "text", "text": filler}])),
            ],
        ),
    ];
    for n in 0..30 {
        let sid = format!("other-{n:02}");
        let first = if n % 2 == 0 {
            header(
                &sid,
                json!({"rootSessionId": "elsewhere", "parentSessionId": "elsewhere"}),
            )
        } else {
            header(&sid, json!({"one_shot": true}))
        };
        let mut asked = prompt(&sid, 100 + 3 * n, 12, "an axolotl beside the door");
        asked["cwd"] = json!("/work/other");
        let said = json!([{"type": "text", "text": "it naps, and the radiator is on"}]);
        files.push(capture(
            &sid,
            12,
            &[first, asked, assistant(&sid, 101 + 3 * n, 12, said)],
        ));
    }
    let sids: Vec<String> = (0..30).map(|n| format!("other-{n:02}")).collect();
    let mut known: Vec<&str> = sids.iter().map(String::as_str).collect();
    known.extend(["long", "long-p02"]);
    let on = SessionsSection {
        everything_said: Some(true),
        ..Default::default()
    };
    let d = boot_with(&files, &known, on).await;
    let reply = common::poll_until("every conversation to be in the index", || async {
        let reply = find(&d, json!({"text": sentence})).await;
        let mut lanes = reply["degraded"].as_array()?.iter();
        let whole = !lanes.any(|d| d["lane"] == "said");
        let all = ids(&reply, "sessions").len() > 1 && !ids(&reply, "runs").is_empty();
        (whole && all && ids(&reply, "sessions").contains(&"long")).then_some(reply)
    })
    .await;
    assert_eq!(ids(&reply, "sessions")[0], "long", "{reply}");
    assert_eq!(lines(&reply, "long"), [("you", sentence)]);
    let first = &reply["sessions"][0];
    assert_eq!(first["how"], "phrase");
    assert_eq!(first["lines"][0]["turn"], turn_id(3));
    assert_eq!(first["lines"][0]["part"], "long-p02");
    for other in &reply["sessions"].as_array().unwrap()[1..] {
        assert_eq!(other["how"], "conversation", "{reply}");
    }
    assert!(ids(&reply, "unread").is_empty(), "{reply}");
    // The list is full with what was said: nothing else is waited for.
    let reply = find(&d, json!({"text": sentence, "limit": 1})).await;
    assert_eq!(ids(&reply, "sessions"), ["long"], "{reply}");
    assert_eq!(reply["more"], true);
    let past = find_in_terminals(&d, sentence).await;
    assert_eq!(ids(&past, "sessions")[0], "long", "{past}");
}

/// A part of the chain `whole`.
fn part(whole: &str, idx: u32, n: u32, hour: u32, text: &str) -> (String, String) {
    let sid = format!("{whole}-p{idx:02}");
    let header = json!({
        "sessionId": sid, "type": "adapter-meta", "harness": "omp",
        "segmentOf": whole, "segmentIdx": idx, "rawSessionId": whole,
    });
    capture(&sid, hour, &[header, prompt(&sid, n, hour, text)])
}

/// A conversation in parts is named once, in both lists together. A part that
/// comes after a missing one is on no other page: it is found on its own.
#[tokio::test]
async fn the_parts_of_a_chain_are_named_once_and_one_after_a_gap_is_found() {
    let d = boot(
        &[
            capture("long", 8, &[prompt("long", 1, 8, "a quokka den, one")]),
            part("long", 2, 2, 9, "a quokka den, two"),
            capture("gap", 10, &[prompt("gap", 3, 10, "something else")]),
            part("gap", 3, 4, 11, "a quokka den, three"),
        ],
        &["long", "long-p02", "gap", "gap-p03"],
    )
    .await;
    let reply = common::poll_until("every capture to be searchable", || async {
        let reply = find(&d, json!({"text": "quokka den"})).await;
        let sessions = reply["sessions"].as_array()?;
        let lines = sessions.iter().filter_map(|s| s["lines"].as_array());
        (lines.map(Vec::len).sum::<usize>() == 3).then_some(reply)
    })
    .await;
    assert_eq!(ids(&reply, "sessions"), ["gap-p03", "long"], "{reply}");
    assert_eq!(lines(&reply, "gap-p03"), [("you", "a quokka den, three")]);
    assert_eq!(reply["sessions"][0]["lines"][0]["turn"], turn_id(4));
    assert!(ids(&reply, "about").is_empty(), "{reply}");
    // Each line leads to the part that has its turn.
    assert_eq!(
        lines(&reply, "long"),
        [("you", "a quokka den, two"), ("you", "a quokka den, one")]
    );
    let long = &reply["sessions"][1]["lines"];
    assert_eq!(long[0]["part"], "long-p02");
    assert_eq!(long[1]["part"], Value::Null);
    let past = find_in_terminals(&d, "quokka den").await;
    assert_eq!(past["sessions"][1]["lines"][0]["session_id"], "long-p02");
    assert_eq!(past["sessions"][1]["lines"][1]["session_id"], Value::Null);
    assert_eq!(ids(&past, "sessions"), ["gap-p03", "long"], "{past}");
}

/// No lane of the index has these words. The capture says only that something
/// was left behind in it, as Claude Code writes it and as omp's adapter marks it.
#[tokio::test]
async fn what_was_left_behind_is_found_at_both_doors_in_both_tools() {
    let after = |parent: Option<u32>, mut record: Value| {
        record["parentUuid"] = parent.map(uuid).into();
        record
    };
    let mut left = prompt("marked", 5, 11, "dig for the bilby");
    left["leftBehind"] = json!({"after": uuid(4)});
    let d = boot(
        &[
            capture(
                "tree",
                10,
                &[
                    after(None, prompt("tree", 1, 8, "start")),
                    after(Some(1), prompt("tree", 2, 9, "look for the bilby")),
                    after(Some(1), prompt("tree", 3, 10, "climb for the glider")),
                ],
            ),
            capture(
                "marked",
                12,
                &[
                    omp("marked", None),
                    prompt("marked", 4, 10, "begin"),
                    left,
                    prompt("marked", 6, 12, "wait for the glider"),
                ],
            ),
        ],
        &["tree", "marked"],
    )
    .await;
    let reply = common::poll_until("both captures to be searchable", || async {
        let reply = find(&d, json!({"text": "the bilby"})).await;
        (ids(&reply, "sessions").len() == 2).then_some(reply)
    })
    .await;
    assert_eq!(ids(&reply, "sessions"), ["marked", "tree"], "{reply}");
    assert_eq!(lines(&reply, "marked"), [("you", "dig for the bilby")]);
    assert_eq!(lines(&reply, "tree"), [("you", "look for the bilby")]);
    let past = find_in_terminals(&d, "the bilby").await;
    assert_eq!(ids(&past, "sessions"), ["marked", "tree"], "{past}");
    let live = find(&d, json!({"text": "the glider"})).await;
    for i in 0..2 {
        assert_eq!(reply["sessions"][i]["lines"][0]["left_behind"], true);
        assert_eq!(past["sessions"][i]["lines"][0]["left_behind"], true);
        // Absent on a line of the conversation as it is now.
        let line = &live["sessions"][i]["lines"][0];
        assert!(line["text"].is_string(), "{live}");
        assert_eq!(line["left_behind"], Value::Null);
    }
    // The filters hold for these too.
    let one = find(&d, json!({"text": "the bilby", "tool": "omp"})).await;
    assert_eq!(ids(&one, "sessions"), ["marked"], "{one}");
}

/// More runs than one list holds, each a better match of the index and newer than
/// what the person said, and one the environment of which named its parent.
#[tokio::test]
async fn runs_do_not_bury_a_conversation_and_are_all_there_at_both_doors() {
    let run = |i: u32| {
        let sid = format!("run-{i:02}");
        let mut asked = prompt(&sid, i + 1, 12, "quokka mirror quokka mirror");
        asked["entrypoint"] = json!("sdk-cli");
        let (name, html) = capture(&sid, 12, &[asked]);
        let by = kb_core::sessions::render_started_by_meta(Some("talk"));
        (name, html.replacen("</head>", &format!("{by}</head>"), 1))
    };
    let filler = "and what else is there to see ".repeat(40);
    let long = format!("a quokka mirror {filler}");
    let mut files: Vec<(String, String)> = (0..14).map(run).collect();
    let talk = [
        prompt("talk", 50, 8, &long),
        prompt("talk", 51, 9, "and then?"),
    ];
    files.push(capture("talk", 9, &talk));
    let sids: Vec<String> = (0..14).map(|i| format!("run-{i:02}")).collect();
    let mut known: Vec<&str> = sids.iter().map(String::as_str).collect();
    known.push("talk");
    let d = boot(&files, &known).await;
    let ask = json!({"text": "quokka mirror", "limit": 1});
    let reply = common::poll_until("every capture to be searchable", || async {
        let reply = find(&d, ask.clone()).await;
        (ids(&reply, "runs").len() == 14 && ids(&reply, "sessions").len() == 1).then_some(reply)
    })
    .await;
    assert_eq!(ids(&reply, "sessions"), ["talk"], "{reply}");
    // They are no further conversations of the first list.
    assert_eq!(reply["more"], false, "{reply}");
    assert!(ids(&reply, "about").is_empty(), "{reply}");
    let first = &reply["runs"][0];
    assert_eq!(first["run"], "recorded");
    assert_eq!(first["started_by"], "talk");
    assert_eq!(first["lines"][0]["who"], "brief");
    assert_eq!(reply["sessions"][0]["run"], Value::Null);
    let past = find_in_terminals(&d, "quokka mirror").await;
    assert_eq!(ids(&past, "sessions"), ["talk"], "{past}");
    assert_eq!(ids(&past, "runs"), ids(&reply, "runs"), "{past}");
    assert_eq!(past["runs"][0]["lines"][0]["role"], "brief");

    // A run that is only about the same thing says so, and is after the others.
    let near = find(&d, json!({"text": "quokka mirror nosuchword"})).await;
    let about = near["about"].as_array().unwrap();
    let marks: Vec<bool> = about.iter().map(|a| a["run"] == "recorded").collect();
    assert_eq!(about[0]["session_id"], "talk", "{near}");
    assert!(
        !marks[0] && marks.len() > 1 && marks[1..].iter().all(|m| *m),
        "{near}"
    );
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Log {
    type Writer = Log;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[tokio::test]
async fn the_words_are_in_no_log_and_in_no_list_and_a_secret_in_no_answer() {
    let log = Log::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(log.clone())
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .finish();
    // The daemon's tasks run on other threads, so it is the one of the process.
    let _ = tracing::subscriber::set_global_default(subscriber);

    let line = format!("the numbat key is {KEY} now");
    let d = boot(
        &[capture("one", 10, &[prompt("one", 1, 10, &line)])],
        &["one"],
    )
    .await;
    for door in ["/api/sessions/find", "/api/terms/search/past"] {
        let reply = common::poll_until("the capture to be searchable", || async {
            let reply = answer(&d, door, &json!({"text": "numbat key"})).await;
            (!ids(&reply, "sessions").is_empty()).then_some(reply)
        })
        .await;
        assert!(!reply.to_string().contains(KEY), "{reply}");
        // Nor can it be asked for: no line says that it is there.
        let reply = answer(&d, door, &json!({ "text": KEY })).await;
        assert!(ids(&reply, "sessions").is_empty(), "{reply}");
        assert!(!reply.to_string().contains(KEY), "{reply}");
        answer(&d, door, &json!({"text": "zyzzyva nosuchnumbat"})).await;
        // A text no index can read, and one that is refused.
        answer(&d, door, &json!({"text": "zyzzyva \"( AND"})).await;
        let refused = json!({"text": "zyzzyva", "surprise": "zyzzyva"});
        let refused = request(&d, door, &refused).send().await.unwrap();
        assert_eq!(refused.status().as_u16(), 400);
        assert!(!refused.text().await.unwrap().contains("zyzzyva"));
    }

    // An ordinary search is noted, so what stands before it would be too.
    let ordinary = format!("/api/search?q=ordinary&mode=keyword&kb={KB}");
    get(d.addr, &ordinary).await;
    let noted = common::poll_until("the ordinary search to be noted", || async {
        let rows = get(d.addr, &format!("/api/kb/{KB}/queries?limit=50")).await;
        (!rows.as_array()?.is_empty()).then_some(rows)
    })
    .await;
    let zero = get(d.addr, "/api/queries/zero-hit").await;
    let said = String::from_utf8_lossy(&log.0.lock().unwrap()).to_string();
    assert!(
        !said.is_empty(),
        "nothing was logged, so this proves nothing"
    );
    for word in ["numbat", "zyzzyva", KEY] {
        assert!(!noted.to_string().contains(word), "{noted}");
        assert!(!zero.to_string().contains(word), "{zero}");
        if let Some(line) = said.lines().find(|l| l.contains(word)) {
            panic!("the log has what was asked: {line}");
        }
    }
}

/// A caller with a token has this door, and still not that of the terminals.
#[tokio::test]
async fn a_token_opens_this_door_and_not_the_one_of_the_terminals() {
    let d = boot(
        &[capture("one", 10, &[prompt("one", 1, 10, "a numbat")])],
        &["one"],
    )
    .await;
    let body = json!({"text": "numbat"});
    let bearer = format!("Bearer {FIXTURE_TOKEN}");
    for (door, status) in [("/api/sessions/find", 200), ("/api/terms/search/past", 403)] {
        let asked = request(&d, door, &body).header("Authorization", &bearer);
        let resp = asked.send().await.unwrap();
        assert_eq!(resp.status().as_u16(), status, "{door}");
    }
}
