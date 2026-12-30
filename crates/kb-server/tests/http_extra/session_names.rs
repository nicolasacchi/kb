//! The name a person gives a session, over the REAL router and a real index: it
//! is shown and found everywhere, stays when the terminal is gone, belongs to
//! one session only, and goes when it is taken back. The store itself is
//! unit-tested in `session_names.rs`. Every transcript is synthetic.

use super::common;
use common::conversations::{boot, capture, get, prompt, Daemon, FIXTURE_TOKEN};
use common::fake_runner::{DEFAULT_CWD, PANE_PID, TERM_ID};
use reqwest::Method;
use serde_json::{json, Value};

fn ask(d: &Daemon, method: Method, path: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .request(method, format!("http://{}{path}", d.addr))
        .header("Origin", format!("http://{}", d.addr))
}

/// As the pages of the terminals ask.
fn ask_term(d: &Daemon, method: Method, path: &str) -> reqwest::RequestBuilder {
    ask(d, method, path).header("x-kb-intent", "terminal")
}

async fn ok(request: reqwest::RequestBuilder) -> Value {
    let resp = request.send().await.unwrap();
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap();
    assert_eq!(status, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}

async fn put_name(d: &Daemon, sid: &str, name: &str) -> Value {
    let path = format!("/api/sessions/{sid}/name");
    ok(ask(d, Method::PUT, &path).json(&json!({ "name": name }))).await
}

/// Bind `sid` to the runner's terminal, as its own program would.
async fn bind(d: &Daemon, sid: &str) {
    ok(ask_term(d, Method::GET, "/api/terms")).await;
    beat(d, sid, "start").await;
}

async fn beat(d: &Daemon, sid: &str, event: &str) {
    let beat = json!({
        "v": 1, "session_id": sid, "harness": "claude", "event": event,
        "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "cwd": DEFAULT_CWD, "pid": PANE_PID, "term": TERM_ID, "detail": {},
    });
    ok(ask(d, Method::POST, "/api/sessions/beat").json(&beat)).await;
}

/// Two conversations and one that goes on from the first under an id of its own.
async fn three() -> Daemon {
    let files = [
        capture("one", 10, &[prompt("one", 1, 10, "water the beds")]),
        capture("two", 11, &[prompt("two", 2, 11, "count the pots")]),
        capture("fork", 12, &[prompt("fork", 3, 12, "water the beds")]),
    ];
    let d = boot(&files, &["one", "two", "fork"]).await;
    *d.fake.label.lock().unwrap() = Some(Value::Null);
    d
}

async fn shown(d: &Daemon, sid: &str) -> Value {
    let row = get(d.addr, &format!("/api/sessions/{sid}")).await;
    row["display_name"].clone()
}

async fn live_name(d: &Daemon, sid: &str) -> (Value, Value) {
    let live = get(d.addr, "/api/sessions/live-status").await;
    let rows = live["sessions"].as_array().unwrap();
    let row = rows.iter().find(|r| r["session_id"] == sid).unwrap();
    (row["name"].clone(), row["name_source"].clone())
}

async fn label(d: &Daemon) -> Value {
    let list = ok(ask_term(d, Method::GET, "/api/terms")).await;
    list["terms"][0]["label"].clone()
}

#[tokio::test]
async fn renaming_a_terminal_names_the_session_it_has_and_no_other() {
    let d = three().await;
    bind(&d, "one").await;
    let term = format!("/api/terms/{TERM_ID}");
    let rename = |label: &str, session: bool| {
        let mut body = json!({ "label": label });
        if session {
            body["name_session"] = json!(true);
        }
        ok(ask_term(&d, Method::PATCH, &term).json(&body))
    };

    // A label that a page only carries over names no session.
    let carried = rename("Old label", false).await;
    assert!(carried.get("session_named").is_none(), "{carried}");
    assert_eq!(shown(&d, "one").await, "water the beds");

    let kept = rename("  Garden plan ", true).await;
    assert_eq!(kept["session_named"], true, "{kept}");
    assert_eq!(kept["label"], "Garden plan");
    assert_eq!(shown(&d, "one").await, "Garden plan");
    let operator = (json!("Garden plan"), json!("operator"));
    assert_eq!(live_name(&d, "one").await, operator);
    let card = get(d.addr, "/api/sessions/one/card").await;
    assert_eq!(card["summary"]["display_name"], "Garden plan", "{card}");
    // The same words began it, and it is another session.
    assert_eq!(shown(&d, "fork").await, "water the beds");

    // Another session takes the terminal, as after `/clear`: the first one keeps
    // its name, the second has none. (Its end is said first: two bound in the same
    // second are told apart by id alone.)
    beat(&d, "one", "end").await;
    bind(&d, "two").await;
    assert_eq!(shown(&d, "one").await, "Garden plan");
    assert_eq!(shown(&d, "two").await, "count the pots");
    assert_ne!(live_name(&d, "two").await.1, "operator");

    // Its own name is what the terminal shows then, whatever its label was.
    put_name(&d, "two", "Pots").await;
    assert_eq!(label(&d).await, "Pots");

    let gone = rename("", true).await;
    assert_eq!(gone["label"], Value::Null, "{gone}");
    assert_eq!(shown(&d, "two").await, "count the pots");
    assert_eq!(shown(&d, "one").await, "Garden plan");
    assert_eq!(label(&d).await, Value::Null);
}

#[tokio::test]
async fn a_session_is_found_by_the_name_a_person_gave_it() {
    let d = three().await;
    let named = put_name(&d, "one", "Città d'arte").await;
    assert_eq!(named, json!({"session_id": "one", "name": "Città d'arte"}));
    assert_eq!(get(d.addr, "/api/sessions/one/name").await, named);
    let none = json!({"session_id": "two", "name": null});
    assert_eq!(get(d.addr, "/api/sessions/two/name").await, none);

    let list = get(d.addr, "/api/sessions?q=citta").await;
    let rows = list["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{list}");
    assert_eq!(rows[0]["session_id"], "one");
    assert_eq!(rows[0]["display_name"], "Città d'arte");
    assert_eq!(rows[0]["given_name"], "Città d'arte");

    let find = |body: Value| ok(ask(&d, Method::POST, "/api/sessions/find").json(&body));
    let found = find(json!({"text": "arte citta"})).await;
    let first = &found["sessions"][0];
    assert_eq!(first["session_id"], "one", "{found}");
    assert_eq!(first["title"], "Città d'arte");
    assert_eq!(
        (&first["how"], &first["lines"]),
        (&json!("name"), &json!([]))
    );
    // The words of a message are still found, under the given name.
    let found = find(json!({"text": "water the beds"})).await;
    let sessions = found["sessions"].as_array().unwrap();
    let one = sessions.iter().find(|s| s["session_id"] == "one").unwrap();
    assert_eq!(
        (&one["title"], &one["how"]),
        (&json!("Città d'arte"), &json!("phrase"))
    );
    // A filter holds for a name too.
    let found = find(json!({"text": "citta", "tool": "omp"})).await;
    assert_eq!(found["sessions"], json!([]), "{found}");

    let past = ask_term(&d, Method::POST, "/api/terms/search/past");
    let past = ok(past.json(&json!({"text": "citta"}))).await;
    assert_eq!(past["sessions"][0]["session_id"], "one", "{past}");
    assert_eq!(past["sessions"][0]["by_name"], true);

    // Taken back: the automatic name again, and nothing by the old one.
    let back = put_name(&d, "one", " ").await;
    assert_eq!(back["name"], Value::Null);
    let row = get(d.addr, "/api/sessions/one").await;
    assert_eq!(row["display_name"], "water the beds");
    assert!(row.get("given_name").is_none(), "{row}");
    let found = find(json!({"text": "citta"})).await;
    assert_eq!(found["sessions"], json!([]), "{found}");
}

#[tokio::test]
async fn who_may_name_a_session_and_what_is_no_name() {
    let d = three().await;
    bind(&d, "one").await;
    let put = |sid: &str, body: String| {
        let path = format!("/api/sessions/{sid}/name");
        ask(&d, Method::PUT, &path)
            .header("Content-Type", "application/json")
            .body(body)
    };
    let metas = || {
        let reqs = d.fake.reqs.lock().unwrap();
        reqs.iter().filter(|r| r["op"] == "set_meta").count()
    };
    // Whoever may use the API: a token too, although no terminal is theirs. Its
    // label is then left alone, and the page of the terminals still shows the name.
    let named = put("one", json!({"name": "Garden plan"}).to_string())
        .header("Authorization", format!("Bearer {FIXTURE_TOKEN}"));
    ok(named).await;
    assert_eq!(metas(), 0);
    assert_eq!(label(&d).await, "Garden plan");
    // From a page that has the terminals, the label goes with it.
    let path = "/api/sessions/one/name";
    ok(ask_term(&d, Method::PUT, path).json(&json!({"name": "Shed"}))).await;
    assert_eq!(metas(), 1);
    assert_eq!(*d.fake.label.lock().unwrap(), Some(json!("Shed")));

    let key = format!("ghp_{}", "a1B2".repeat(9));
    let secret = json!({ "name": key }).to_string();
    for (sid, body, status) in [
        ("nobody", json!({"name": "x"}).to_string(), 404),
        ("one", "{}".to_string(), 400),
        ("one", json!({"name": "x", "by": "y"}).to_string(), 400),
        ("one", secret, 400),
    ] {
        let resp = put(sid, body).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), status);
        let said = resp.text().await.unwrap();
        assert!(!said.contains(&key), "a refusal repeats the text");
    }
    // Refused before the runner: the terminal has no such label either.
    let meta = json!({"label": key, "name_session": true});
    let meta = ask_term(&d, Method::PATCH, &format!("/api/terms/{TERM_ID}")).json(&meta);
    assert_eq!(meta.send().await.unwrap().status().as_u16(), 400);
    assert_eq!(metas(), 1);
    // A page inside a document cannot.
    let foreign = reqwest::Client::new()
        .put(format!("http://{}{path}", d.addr))
        .header(
            "Origin",
            "http://conversations--aaaaaaaaaaaa.artifacts.localhost:4000",
        )
        .json(&json!({"name": "x"}));
    assert_eq!(foreign.send().await.unwrap().status().as_u16(), 403);
    assert_eq!(shown(&d, "one").await, "Shed");
}

#[tokio::test]
async fn the_pages_hear_whose_name_changed_and_not_the_name() {
    let d = three().await;
    let url = format!("http://{}/api/events?types=session.named", d.addr);
    let mut stream = reqwest::get(url).await.unwrap();
    assert_eq!(stream.status().as_u16(), 200);
    put_name(&d, "one", "Quagmire").await;
    // The same name again is no change.
    put_name(&d, "one", "Quagmire").await;
    put_name(&d, "two", "Quagmire").await;
    let mut raw = String::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while !(raw.contains("\"two\"") && raw.ends_with("\n\n")) {
        match tokio::time::timeout_at(deadline, stream.chunk()).await {
            Ok(Ok(Some(b))) => raw.push_str(&String::from_utf8_lossy(&b)),
            other => panic!("the stream ended early ({other:?}): {raw}"),
        }
    }
    assert!(!raw.contains("Quagmire"), "{raw}");
    assert_eq!(raw.matches("\"one\"").count(), 1, "{raw}");
}
