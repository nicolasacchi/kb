//! `POST /api/search/words` over real corpora and boards. What is near a word is
//! pinned in `kb_core::near_words`; here: where the words come from, what is
//! never offered, and that a missing word is named only when it is missing.

use super::slates::{seed_ledger, seeded_post, url};
use crate::common;
use kb_core::config::KbConfig;
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::net::SocketAddr;

const SHED: &str = "shed.html";

fn page(title: &str, metas: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title>{metas}</head>\
         <body><h1>{title}</h1><p>{body}</p></body></html>"
    )
}

async fn boot() -> (tempfile::TempDir, SocketAddr) {
    let tmp = tempfile::tempdir().unwrap();
    let secret = "machine git.example.com login demo password correcthorsebattery";
    let forgotten = "<meta name=\"kb-category\" content=\"memory-user\">\
                     <meta name=\"kb-status\" content=\"forgotten\">";
    let kept = "<meta name=\"kb-category\" content=\"memory-user\">";
    let talk = common::capture_html(&common::Captured {
        sid: "aaaa1111-0000-4000-8000-000000000001",
        prompt: "please prune the wisteria",
        cwd: "/srv/garden",
        at: 1_767_225_600,
        ..Default::default()
    });
    let files = [
        (
            "notes",
            SHED,
            page("The shed", "", "Raspberry jam and caffè."),
        ),
        ("notes", "keys.html", page("Keys", "", secret)),
        (
            "memory",
            "a.html",
            page("Roof", kept, "The scaffolding is rented."),
        ),
        (
            "memory",
            "b.html",
            page("Old", forgotten, "The trampoline is sold."),
        ),
        ("sessions", "session-1.html", talk),
    ];
    for (kb, name, html) in &files {
        let dir = tmp.path().join(kb);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), html).unwrap();
    }
    let root = tmp.path().display();
    let daemon = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let cfg = KbConfig::from_toml_str(&format!(
        "[daemon]\nname = \"{daemon}\"\n\
         [defaults]\ndisable_embedder_fallback = true\n\
         [kb.notes]\npath = \"{root}/notes\"\n\
         [kb.memory]\npath = \"{root}/memory\"\nmemory_scope = \"global\"\n\
         [kb.sessions]\npath = \"{root}/sessions\"\n"
    ))
    .unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), daemon);
    let at = chrono::Utc::now().timestamp() - 60;
    let post = seeded_post(1, "idea", "paint the greenhouse", "a", at);
    seed_ledger(&paths, "orchard", &[post]);
    private_note(&paths);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    for (kb, min) in [("notes", 2), ("memory", 2)] {
        common::wait_docs_listed(addr, kb, min).await;
    }
    // A row that came after the index was made is compared letter by letter, and
    // the list of a corpus leaves conversations out.
    for (typed, there) in [
        ("rasberry", "raspberry"),
        ("scafolding", "scaffolding"),
        ("wistria", "wisteria"),
    ] {
        common::poll_until("the index to cover the files", || async move {
            (near(&ask(addr, json!({ "text": typed })).await) == there).then_some(())
        })
        .await;
    }
    (tmp, addr)
}

/// The operator's own note on a document, with a word that is nowhere else.
fn private_note(paths: &KbPaths) {
    let kb = KbName::new("notes").unwrap();
    let id = kb_core::ids::ArtifactId::from_path(SHED).to_string();
    let file = paths.kb_review_file(&kb, &id);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let mut review = kb_core::review::ReviewFile::empty_skeleton(&kb, &id, "t");
    review.add_comment(kb_core::review::NewComment {
        file: id.clone(),
        file_label: "main".to_string(),
        anchor: kb_core::review::Anchor::File,
        author: kb_core::review::Author::You,
        body: "ask about the inheritance".to_string(),
        choices: Vec::new(),
        attachments: Vec::new(),
        user: None,
        tags: Vec::new(),
        private: true,
    });
    kb_core::review::save_atomic(&file, &review, None).unwrap();
}

async fn ask(addr: SocketAddr, body: Value) -> Value {
    let answer = reqwest::Client::new()
        .post(url(addr, "/api/search/words"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 200);
    assert_eq!(answer.headers()["cache-control"], "no-store");
    let answer: Value = answer.json().await.unwrap();
    assert_eq!(answer["schema"], "kb-search-words/1");
    answer
}

/// The proposed question, or "".
fn near(answer: &Value) -> &str {
    answer["near"]["text"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn the_word_that_finds_nothing_is_named_and_the_nearest_one_is_offered() {
    let (_tmp, addr) = boot().await;

    // From a document, a memory, a conversation and a board; in the document
    // with its accent.
    for (typed, missing, there) in [
        ("rasberry jam", "rasberry", "raspberry jam"),
        ("Jam with caffe", "caffe", "Jam with caffè"),
        ("scafolding roof", "scafolding", "scaffolding roof"),
        ("prune the wistera", "wistera", "prune the wisteria"),
        ("greenhuose", "greenhuose", "greenhouse"),
    ] {
        let said = ask(addr, json!({ "text": typed })).await;
        assert_eq!(said["missing"], json!([missing]), "{said}");
        assert_eq!(near(&said), there, "{said}");
        assert_eq!(said["near"]["changed"][0]["asked"], missing, "{said}");
        assert_eq!(
            (&said["partial"], &said["each_found"]),
            (&json!(false), &json!(false))
        );
    }

    let nothing = ask(addr, json!({"text": "raspberry zzyzxq"})).await;
    assert_eq!(nothing["missing"], json!(["zzyzxq"]), "{nothing}");
    assert_eq!(nothing["near"], Value::Null);

    let apart = ask(addr, json!({"text": "raspberry greenhouse"})).await;
    assert_eq!(apart["missing"], json!([]), "{apart}");
    assert_eq!(
        (&apart["each_found"], &apart["near"]),
        (&json!(true), &Value::Null)
    );
}

#[tokio::test]
async fn a_word_that_was_not_searched_for_is_not_offered() {
    let (_tmp, addr) = boot().await;
    for (typed, kinds, why) in [
        ("rasberry", json!(["memories", "boards"]), "another kind"),
        ("wistera", json!(["documents"]), "another kind"),
        ("greenhuose", json!(["conversations"]), "another kind"),
        ("trampolin", json!(["memories"]), "a forgotten memory"),
        ("inheritence", json!(["documents"]), "a private note"),
        ("correcthorsebatery", json!(["documents"]), "a password"),
    ] {
        let said = ask(addr, json!({ "text": typed, "kinds": kinds })).await;
        assert_eq!(said["missing"], json!([typed]), "{why}: {said}");
        assert_eq!(said["near"], Value::Null, "{why}: {said}");
    }
    // The private note and the password are offered by no kind at all.
    for typed in ["inheritence", "correcthorsebatery"] {
        assert_eq!(near(&ask(addr, json!({ "text": typed })).await), "");
    }

    // The search over every corpus that names no kind still finds a forgotten
    // memory, so its word is not called missing. It finds no conversation.
    let wide = json!({"text": "trampoline wisteria", "kinds": ["corpora"]});
    let wide = ask(addr, wide).await;
    assert_eq!(wide["missing"], json!(["wisteria"]), "{wide}");
    // Its word is not offered all the same.
    for place in [json!({"kinds": ["corpora"]}), json!({"kb": "memory"})] {
        let mut body = place;
        body["text"] = json!("trampolene");
        let said = ask(addr, body).await;
        assert_eq!(said["missing"], json!(["trampolene"]), "{said}");
        assert_eq!(said["near"], Value::Null, "{said}");
    }
    let kept = json!({"text": "trampoline wisteria", "kinds": ["memories"]});
    let kept = ask(addr, kept).await;
    assert_eq!(kept["missing"], json!(["trampoline", "wisteria"]), "{kept}");

    let one = ask(addr, json!({"text": "scafolding", "kb": "memory"})).await;
    assert_eq!(near(&one), "scaffolding", "{one}");
    let other = ask(addr, json!({"text": "scafolding", "kb": "notes"})).await;
    assert_eq!(near(&other), "", "{other}");
    let nowhere = reqwest::Client::new()
        .post(url(addr, "/api/search/words"))
        .json(&json!({"text": "jam", "kb": "attic"}))
        .send()
        .await
        .unwrap();
    assert_eq!(nowhere.status(), 404);
}
