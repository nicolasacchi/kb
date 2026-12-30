//! The routes under the search in everything, and the file that holds the page
//! and the command to the same requests: `tests/fixtures/search-asks.json`.

use crate::common;

use std::collections::BTreeSet;

use kb_core::config::KbConfig;
use kb_core::paths::KbPaths;
use kb_server::routes::lookup_all::LookupAllRequest;
use kb_server::routes::search_words::SearchWordsRequest;
use kb_server::routes::sessions_find::SessionsFindRequest;
use kb_server::routes::slates_search::SlatesSearchRequest;
use serde_json::Value;

const POSTS: [&str; 4] = [
    "/api/sessions/find",
    "/api/slates-search",
    "/api/lookup",
    "/api/search/words",
];

fn shared() -> Value {
    serde_json::from_str(include_str!("../../../../tests/fixtures/search-asks.json")).unwrap()
}

/// `body` read by the type of its route and written again.
fn through_its_type(path: &str, body: &Value) -> Value {
    fn again<T: serde::Serialize + serde::de::DeserializeOwned>(body: &Value) -> Value {
        let ask: T = serde_json::from_value(body.clone()).unwrap();
        serde_json::to_value(&ask).unwrap()
    }
    match path {
        "/api/sessions/find" => again::<SessionsFindRequest>(body),
        "/api/slates-search" => again::<SlatesSearchRequest>(body),
        "/api/lookup" => again::<LookupAllRequest>(body),
        "/api/search/words" => again::<SearchWordsRequest>(body),
        other => panic!("no such search: {other}"),
    }
}

async fn daemon(tmp: &tempfile::TempDir) -> std::net::SocketAddr {
    let paths = KbPaths::rooted_at(tmp.path(), "find-ground");
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(KbConfig::default(), paths)
        .await
        .unwrap();
    common::wait_http_up(addr).await;
    addr
}

/// A search that is not built yet says so; one that is answers.
async fn assert_taken(answer: reqwest::Response, what: &str) {
    let status = answer.status().as_u16();
    if status == 501 {
        let said: Value = answer.json().await.unwrap();
        assert_eq!(said["type"], "urn:kb:errors:not-here-yet", "{what}");
    } else {
        assert_eq!(status, 200, "{what}");
    }
}

#[test]
fn a_request_of_the_shared_file_loses_nothing_in_its_type() {
    let shared = shared();
    let own: BTreeSet<&str> = shared["own"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap())
        .collect();
    let mut asked_paths = BTreeSet::new();
    for ask in shared["asks"].as_array().unwrap() {
        let name = ask["name"].as_str().unwrap();
        let requests = ask["requests"].as_array().unwrap();
        let mut kinds = BTreeSet::new();
        for request in requests {
            let path = request["path"].as_str().unwrap();
            asked_paths.insert(path.to_string());
            kinds.insert(request["kind"].as_str().unwrap());
            let sent = if request["method"] == "POST" {
                let body = &request["body"];
                assert_eq!(&through_its_type(path, body), body, "{name}");
                body
            } else {
                let query = &request["query"];
                for (key, value) in query.as_object().unwrap() {
                    // The daemon ignores a query name it does not know.
                    let known = [
                        "q",
                        "mode",
                        "scope",
                        "holds",
                        "project",
                        "since_unix",
                        "until_unix",
                        "since_field",
                    ]
                    .contains(&key.as_str());
                    assert!(known && value.is_string(), "{name}: {key}");
                }
                query
            };
            // What is compared is never what each side may choose.
            assert!(
                sent.as_object()
                    .unwrap()
                    .keys()
                    .all(|k| !own.contains(k.as_str())),
                "{name}"
            );
        }
        for left_out in ask["left_out"].as_array().into_iter().flatten() {
            assert!(!kinds.contains(left_out.as_str().unwrap()), "{name}");
        }
    }
    // Asked after the others, so it has a list of its own.
    for ask in shared["words"].as_array().unwrap() {
        let body = &ask["body"];
        assert_eq!(&through_its_type("/api/search/words", body), body);
        asked_paths.insert("/api/search/words".to_string());
    }
    for path in POSTS {
        assert!(asked_paths.contains(path), "nothing asks {path}");
    }
}

#[tokio::test]
async fn the_daemon_takes_every_request_of_the_shared_file() {
    let tmp = tempfile::tempdir().unwrap();
    let addr = daemon(&tmp).await;
    let client = reqwest::Client::new();
    for ask in shared()["asks"].as_array().unwrap() {
        for request in ask["requests"].as_array().unwrap() {
            let url = format!("http://{addr}{}", request["path"].as_str().unwrap());
            let sent = if request["method"] == "POST" {
                client.post(url).json(&request["body"])
            } else {
                client.get(url).query(&request["query"])
            };
            let answer = sent.send().await.unwrap();
            assert_taken(answer, &format!("{}: {request}", ask["name"])).await;
        }
    }
    for ask in shared()["words"].as_array().unwrap() {
        let url = format!("http://{addr}/api/search/words");
        let answer = client.post(url).json(&ask["body"]).send().await.unwrap();
        assert_taken(answer, &format!("{ask}")).await;
    }
}

#[tokio::test]
async fn a_search_that_cannot_be_read_is_refused_without_its_words() {
    let tmp = tempfile::tempdir().unwrap();
    let addr = daemon(&tmp).await;
    let client = reqwest::Client::new();
    for path in POSTS {
        let url = format!("http://{addr}{path}");
        for (body, status) in [
            (
                r#"{"text": "quiet words", "colour": "blue"}"#.to_string(),
                400,
            ),
            (r#"{"text": ["quiet words"]}"#.to_string(), 400),
            (r#"{"text": " "}"#.to_string(), 400),
            (
                format!(r#"{{"text": "{}"}}"#, "quiet words ".repeat(800)),
                413,
            ),
        ] {
            let answer = client.post(&url).body(body.clone()).send().await.unwrap();
            assert_eq!(answer.status(), status, "{path}");
            assert_eq!(answer.headers()["cache-control"], "no-store", "{path}");
            let said = answer.text().await.unwrap();
            assert!(!said.contains("quiet"), "{path}: {said}");
        }
        // The words have no place in an address.
        let asked = client
            .get(format!("{url}?text=words"))
            .send()
            .await
            .unwrap();
        assert_eq!(asked.status(), 405, "{path}");
    }
}
