//! PEERMSG: which session a message between two sessions came from or went to.
//! Only the record of the act proves it; what the records look like is pinned in
//! `kb_core::sessions::peer`.
use crate::common;
use crate::session_card::{boot, get_json, url};
use serde_json::{json, Value};
use std::net::SocketAddr;

const MESSAGE: &str = "11111111-2222-4333-8444-555555555555";
/// 2026-01-02T10:05:00Z, when the message went.
const AT: i64 = 1_767_348_300;

fn row(sid: &str, minute: u32, more: Value) -> String {
    let mut row = json!({
        "uuid": format!("{sid}-{minute}"), "sessionId": sid, "cwd": "/work/alpha",
        "timestamp": format!("2026-01-02T10:{minute:02}:00.000Z"),
    });
    let fields = more.as_object().unwrap().clone();
    row.as_object_mut().unwrap().extend(fields);
    row.to_string()
}

fn said(sid: &str, minute: u32) -> String {
    let message = json!({"role": "user", "content": format!("words of {sid}")});
    row(
        sid,
        minute,
        json!({"type": "user", "promptSource": "typed", "message": message}),
    )
}

/// The result of the call that sent the message.
fn sent(sid: &str) -> String {
    let result = json!({"success": true, "msg_id": MESSAGE});
    let block =
        json!([{"type": "tool_result", "tool_use_id": "t1", "content": result.to_string()}]);
    let message = json!({"role": "user", "content": block});
    row(
        sid,
        5,
        json!({"type": "user", "message": message, "toolUseResult": result}),
    )
}

fn received(sid: &str) -> String {
    let origin = json!({"kind": "peer", "from": "uds:/x.sock", "name": "a", "body": "hello",
                        "msg_id": MESSAGE});
    let message = json!({"role": "user", "content": "hello"});
    row(
        sid,
        5,
        json!({"type": "user", "isMeta": true, "origin": origin, "message": message}),
    )
}

fn save(tmp: &tempfile::TempDir, sid: &str, rows: &[String]) {
    let dir = tmp.path().join("corpus").join("sessions");
    std::fs::create_dir_all(&dir).unwrap();
    let html = common::wrap_transcript(sid, &rows.join("\n"));
    // The time in the name is that of the first capture: here the first turn went
    // on for longer than the message.
    let file = format!("session-20260102T103000Z-{sid}.html");
    std::fs::write(dir.join(file), html).unwrap();
}

async fn saved(addr: SocketAddr, sid: &str) {
    let client = reqwest::Client::new();
    let client = &client;
    common::poll_until(sid, || async move {
        let path = format!("/api/sessions/{sid}");
        let (status, _, _) = get_json(client, addr, &path).await;
        (status == 200).then_some(())
    })
    .await
}

async fn ask(addr: SocketAddr, body: Value) -> (u16, Value) {
    let client = reqwest::Client::new();
    let to = url(addr, "/api/sessions/other-end");
    let resp = client.post(to).json(&body).send().await.unwrap();
    (resp.status().as_u16(), resp.json().await.unwrap())
}

#[tokio::test]
async fn a_message_leads_to_the_session_whose_record_has_the_other_half() {
    let (tmp, addr, _paths) = boot().await;
    save(&tmp, "sid-from", &[said("sid-from", 1), sent("sid-from")]);
    save(&tmp, "sid-to", &[said("sid-to", 2), received("sid-to")]);
    // It printed both records, and sent and received nothing.
    let printed = json!({"type": "user", "message": {"role": "user", "content": "x"},
        "toolUseResult": {"stdout": format!("{}\n{}", sent("sid-from"), received("sid-to"))}});
    save(
        &tmp,
        "sid-reads",
        &[said("sid-reads", 1), row("sid-reads", 9, printed)],
    );
    for sid in ["sid-from", "sid-to", "sid-reads"] {
        saved(addr, sid).await;
    }

    for (was_sent, other) in [(true, "sid-to"), (false, "sid-from")] {
        let body = json!({"msg_id": MESSAGE, "sent": was_sent, "at_unix": AT});
        let (status, got) = ask(addr, body).await;
        assert_eq!(status, 200, "{got}");
        assert_eq!(got["session"]["session_id"], other, "{got}");
        assert_eq!(
            got["session"]["title"],
            format!("words of {other}"),
            "{got}"
        );
    }

    // The name of a session is no proof.
    let body = json!({"msg_id": "99999999-2222-4333-8444-555555555555", "sent": true,
                      "at_unix": AT, "name": "words of sid-to"});
    assert_eq!(ask(addr, body).await, (200, json!({"session": null})));
}

#[tokio::test]
async fn a_copy_of_the_conversation_is_not_the_one_that_sent_it() {
    let (tmp, addr, _paths) = boot().await;
    let answer = json!({"type": "assistant", "message": {"role": "assistant",
        "content": [{"type": "text", "text": "done"}]}});
    let answer = row("sid-first", 6, answer);
    let first = [said("sid-first", 1), sent("sid-first"), answer];
    save(&tmp, "sid-first", &first);
    saved(addr, "sid-first").await;
    // The copy has the same records, and ran later.
    let copied =
        first.map(|line| line.replace("\"sessionId\":\"sid-first\"", "\"sessionId\":\"sid-copy\""));
    let mut copy = copied.to_vec();
    copy.push(said("sid-copy", 20));
    save(&tmp, "sid-copy", &copy);
    let client = reqwest::Client::new();
    let client = &client;
    common::poll_until("the copy knows where it is from", || async move {
        let v = get_json(client, addr, "/api/sessions/sid-copy").await.1;
        (v["origin"]["session_id"] == "sid-first").then_some(())
    })
    .await;

    let body = json!({"msg_id": MESSAGE, "sent": false, "at_unix": AT});
    let (_, got) = ask(addr, body).await;
    assert_eq!(got["session"]["session_id"], "sid-first", "{got}");
}

#[tokio::test]
async fn a_question_without_the_id_of_a_message_is_refused() {
    let (_tmp, addr, _paths) = boot().await;
    for body in [
        json!({"msg_id": "../x", "sent": true, "at_unix": AT}),
        json!({"msg_id": MESSAGE, "sent": true}),
        json!({"msg_id": MESSAGE, "sent": true, "at_unix": AT, "more": 1}),
    ] {
        let (status, got) = ask(addr, body).await;
        assert_eq!(status, 400, "{got}");
        assert!(!got.to_string().contains("../x"), "{got}");
    }
}
