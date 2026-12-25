//! What the reader underlines in a book comes back as comments: the pass of
//! `kb_server::books::notes`, against a local server that stands in for Folio.

mod common;

use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use kb_core::config::KbConfig;
use kb_core::ids::ArtifactId;
use kb_core::paths::KbPaths;
use kb_core::review::{self, Anchor, Comment, CommentStatus};
use kb_core::types::{Envelope, KbName};
use kb_server::KbHandles;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

const DEPARTURE: &str = "faro/01-departure.md";
const RETURN: &str = "faro/02-return.md";
const HARBOUR: &str = "faro/03-harbour.html";
/// The only document of the other kb.
const DIARY: &str = "diary.md";

const FILES: &[(&str, &str)] = &[
    (
        DEPARTURE,
        "# The departure\n\nElmer left the harbour at dawn, on the boat of the Acme. \
         Nobody waved from the \"long\" pier.\n\nThe sea was calm. Serena counted the gulls \
         until there were none.\n",
    ),
    (
        RETURN,
        "# The return\n\nEgon saw the light of the tower -- and knew that *some*body had come \
         back.\n\nThe sea was calm. He closed the door behind him.\n",
    ),
    (
        HARBOUR,
        "<!doctype html><html><head><title>The harbour</title></head><body>\
         <h1>The harbour</h1><p>Serena keeps the <em>old</em> map in a drawer that nobody \
         opens.</p></body></html>",
    ),
];

/// What the stand-in for Folio has, and how it behaves.
#[derive(Default)]
struct Shelf {
    /// The notes in each book, by its key.
    books: BTreeMap<String, Vec<Value>>,
    /// The book that was sent first.
    first: String,
    rev: u32,
    /// Ids it has but does not give. `None`: an older Folio, that does not say.
    withheld: Option<Vec<&'static str>>,
    /// It cannot give the notes of this book.
    broken: Option<String>,
    /// It cannot count the notes just now.
    uncounted: bool,
    /// How often it was asked for the notes of a book.
    asked: u32,
}

struct Stack {
    _tmp: tempfile::TempDir,
    addr: SocketAddr,
    state: Arc<KbHandles>,
    shelf: Arc<Mutex<Shelf>>,
    client: reqwest::Client,
}

async fn folio(shelf: Arc<Mutex<Shelf>>) -> String {
    let app = axum::Router::new().fallback(move |req: axum::extract::Request| {
        let shelf = shelf.clone();
        async move {
            let mut shelf = shelf.lock().unwrap();
            let path = req.uri().path().trim_start_matches("/api/v1/library");
            let book = |key: &str| json!({ "key": key, "title": "Faro", "url": "http://folio/1" });
            let mut status = StatusCode::OK;
            let answer = match (req.method().as_str(), path) {
                ("PUT", key) => {
                    let key = key.trim_start_matches('/').to_string();
                    if shelf.first.is_empty() {
                        shelf.first = key.clone();
                    }
                    let answer = json!({ "status": "created", "book": book(&key), "kindle": null });
                    shelf.books.insert(key, Vec::new());
                    answer
                }
                (_, "") => {
                    let rev = if shelf.uncounted {
                        String::new()
                    } else {
                        format!("{:016x}", shelf.rev)
                    };
                    let entry = |(key, notes): (&String, &Vec<Value>)| {
                        let mut entry = book(key);
                        entry["notes"] = json!({ "count": notes.len(), "rev": rev });
                        entry
                    };
                    let books: Vec<Value> = shelf.books.iter().map(entry).collect();
                    json!({ "books": books })
                }
                (_, path) => {
                    shelf.asked += 1;
                    let key = path.trim_start_matches('/').trim_end_matches("/notes");
                    if shelf.broken.as_deref() == Some(key) {
                        status = StatusCode::INTERNAL_SERVER_ERROR;
                        json!({ "error": "this book breaks it" })
                    } else {
                        let mut answer = json!({ "book": book(key), "notes": shelf.books[key] });
                        if let Some(ids) = &shelf.withheld {
                            answer["withheld"] = json!(ids);
                        }
                        answer
                    }
                }
            };
            (status, axum::Json(answer))
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

/// A daemon over [`FILES`] that has sent the folder `faro` to Folio.
async fn boot() -> Stack {
    let tmp = tempfile::tempdir().unwrap();
    let corpus = tmp.path().join("corpus");
    for (rel, text) in FILES {
        let file = corpus.join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let other = tmp.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join(DIARY), "# Diary\n\nEgon slept badly.\n").unwrap();
    let shelf = Arc::new(Mutex::new(Shelf {
        withheld: Some(Vec::new()),
        ..Shelf::default()
    }));
    let url = folio(shelf.clone()).await;
    let token = tmp.path().join("folio-token");
    std::fs::write(&token, "a-token\n").unwrap();
    let name = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let cfg = KbConfig::from_toml_str(&format!(
        "[daemon]\nname = {name:?}\n\
         [defaults]\ndisable_embedder_fallback = true\n\
         [identity]\noperator = \"serena\"\n\
         [ebook]\nfolio_url = {url:?}\nfolio_token_file = {token:?}\nnotes_for = \"serena\"\n\
         [kb.libri]\npath = {corpus:?}\n\
         [kb.libri.outbound]\n\
         redactions = [{{ pattern = \"Acme\", replacement = \"a client\" }}]\n\
         [kb.diario]\npath = {other:?}\n"
    ))
    .unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), name);
    let (addr, _task, state) = kb_server::serve_on_random_port_with_handles(cfg, paths)
        .await
        .expect("serve");
    common::wait_docs_listed(addr, "libri", FILES.len()).await;
    common::wait_docs_listed(addr, "diario", 1).await;
    let st = Stack {
        _tmp: tmp,
        addr,
        state,
        shelf,
        client: reqwest::Client::new(),
    };
    st.ask("POST", "ebook/send", json!({ "target": "faro" }))
        .await;
    st
}

fn libri() -> KbName {
    KbName::new("libri").unwrap()
}

fn id(rel: &str) -> String {
    ArtifactId::from_path(rel).as_str().to_string()
}

fn anchor_of(comment: &Comment) -> (&str, &str) {
    match &comment.anchor {
        Anchor::Selection {
            css_path, snippet, ..
        } => (css_path, snippet),
        other => panic!("not on a sentence: {other:?}"),
    }
}

/// A note as Folio hands it out. `minute` tells two apart.
fn note(id: &str, minute: u32, text: &str, typed: Option<&str>) -> Value {
    json!({
        "id": id,
        "kind": if typed.is_some() { "note" } else { "highlight" },
        "text": text,
        "before": "",
        "after": "",
        "note": typed,
        "made_at": format!("2026-12-01T10:{minute:02}:00Z"),
        "share": null,
        "where": "kindle",
    })
}

fn with(mut note: Value, fields: Value) -> Value {
    for (key, value) in fields.as_object().unwrap() {
        note[key] = value.clone();
    }
    note
}

impl Stack {
    /// One write to the daemon, as the SPA sends it.
    async fn ask(&self, method: &str, route: &str, body: Value) -> Value {
        let resp = self
            .client
            .request(
                method.parse().unwrap(),
                format!("http://{}/api/kb/libri/{route}", self.addr),
            )
            .header("X-Requested-By", "kb-cli")
            .header("X-Kb-Visibility", "all")
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = resp.status();
        let text = resp.text().await.unwrap();
        assert!(status.is_success(), "{method} {route}: {status} {text}");
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    /// Folio has these notes now, and kb looks. The events it sent.
    async fn read(&self, notes: Vec<Value>) -> Vec<Envelope> {
        {
            let mut shelf = self.shelf.lock().unwrap();
            let first = shelf.first.clone();
            shelf.books.insert(first, notes);
            shelf.rev += 1;
        }
        self.look().await
    }

    async fn look(&self) -> Vec<Envelope> {
        let mut bus = self.state.bus.subscribe();
        kb_server::books::notes::pass(&self.state).await;
        let mut seen = Vec::new();
        while let Ok(event) = bus.try_recv() {
            if event.type_ == "comments.updated" || event.type_ == "history.recorded" {
                seen.push(event);
            }
        }
        seen
    }

    /// Of the book in the ledger that was sent first.
    fn key(&self) -> String {
        self.shelf.lock().unwrap().first.clone()
    }

    fn file(&self, id: &str) -> std::path::PathBuf {
        self.state.paths.kb_review_file(&libri(), id)
    }

    fn diary(&self) -> Vec<Comment> {
        let kb = KbName::new("diario").unwrap();
        let path = self.state.paths.kb_review_file(&kb, &id(DIARY));
        let file = review::load(&path).unwrap();
        file.map(|f| f.comments).unwrap_or_default()
    }

    /// How many comments the history knows of.
    async fn in_history(&self) -> usize {
        let storage = &self.state.kbs[&libri()].storage;
        let until = Utc::now().timestamp() + 60;
        let rows = storage.history_comments_in_window(0, until, 100).await;
        rows.unwrap().len()
    }

    fn comments_of(&self, id: &str) -> Vec<Comment> {
        let file = review::load(&self.file(id)).unwrap();
        file.map(|f| f.comments).unwrap_or_default()
    }

    fn comments(&self, rel: &str) -> Vec<Comment> {
        self.comments_of(&id(rel))
    }

    fn only(&self, rel: &str) -> Comment {
        let mut all = self.comments(rel);
        assert_eq!(all.len(), 1, "{rel}: {all:?}");
        all.remove(0)
    }
}

fn count(events: &[Envelope], kind: &str) -> usize {
    events.iter().filter(|e| e.type_ == kind).count()
}

#[tokio::test]
async fn notes_and_underlines_land_on_their_sentences_once() {
    let st = boot().await;
    let notes = vec![
        note(
            "n1",
            1,
            "Nobody waved from the \u{201c}long\u{201d} pier.",
            Some("Who else knew?"),
        ),
        note("n2", 2, "Serena counted the gulls", Some("How many?")),
        note("u1", 3, "Elmer left the harbour at dawn", None),
        note(
            "u2",
            4,
            "the light of the tower \u{2014} and knew that some\u{ad}body",
            None,
        ),
        with(
            note(
                "n3",
                5,
                "the old map in a drawer",
                Some("Which drawer? ![](http://a.example/x.png)"),
            ),
            json!({ "where": "web" }),
        ),
        with(
            note("u3", 6, "The harbour", None),
            json!({ "where": "web", "share": 0.95 }),
        ),
    ];
    let events = st.read(notes.clone()).await;

    let first = st.comments(DEPARTURE);
    let [n1, n2, u1] = first.as_slice() else {
        panic!("{first:?}");
    };
    assert_eq!(n1.body, "Who else knew?");
    assert_eq!(n1.user.as_deref(), Some("serena"));
    assert_eq!(n1.author, review::Author::You);
    assert_eq!(n1.status, CommentStatus::Open);
    assert_eq!(
        n1.created_at,
        "2026-12-01T10:01:00Z".parse::<DateTime<Utc>>().unwrap(),
        "when it was written, not when it arrived"
    );
    assert!(!n1.private && !n2.private);
    assert_eq!(
        anchor_of(n1),
        (
            "body > main:nth-of-type(1) > p:nth-of-type(1)",
            "Nobody waved from the \"long\" pier."
        )
    );
    assert!(u1.private, "an underline is nobody's task");
    assert_eq!(
        u1.body, "> Elmer left the harbour at dawn\n\nUnderlined on the Kindle",
        "the panel is the only place where he sees it"
    );
    assert_eq!(anchor_of(u1).1, "Elmer left the harbour at dawn");

    let split = st.only(RETURN);
    assert_eq!(
        anchor_of(&split).1,
        "the light of the tower -- and knew that somebody"
    );
    let html = st.comments(HARBOUR);
    assert_eq!(
        anchor_of(&html[0]),
        ("body > p:nth-of-type(1)", "the old map in a drawer")
    );
    assert!(!html[0].body.contains("!["), "{}", html[0].body);
    assert_eq!(html[1].body, "> The harbour\n\nUnderlined in Folio");

    // Two documents have something an agent can see, and each says so once.
    assert_eq!(count(&events, "comments.updated"), 2, "{events:?}");
    assert_eq!(count(&events, "history.recorded"), 3, "{events:?}");

    // The same again: not even asked for.
    let before: Vec<_> = FILES
        .iter()
        .map(|(rel, _)| std::fs::read(st.file(&id(rel))).unwrap())
        .collect();
    assert!(st.look().await.is_empty());
    assert_eq!(st.shelf.lock().unwrap().asked, 1);
    // One more note in one document leaves the others alone.
    let mut more = notes;
    more.push(note("n4", 7, "knew that somebody had come", Some("Who?")));
    let events = st.read(more).await;
    assert_eq!(count(&events, "comments.updated"), 1);
    assert_eq!(st.comments(RETURN).len(), 2);
    for (i, (rel, _)) in FILES.iter().enumerate().filter(|(i, _)| *i != 1) {
        let now = std::fs::read(st.file(&id(rel))).unwrap();
        assert_eq!(now, before[i], "{rel}");
    }
}

#[tokio::test]
async fn a_comment_that_was_touched_in_kb_stays_as_it_was_left() {
    let st = boot().await;
    let notes = |typed: &str| {
        vec![
            note("edited", 1, "Elmer left the harbour", Some(typed)),
            note("resolved", 2, "Nobody waved", Some(typed)),
            note("deleted", 3, "Serena counted the gulls", Some(typed)),
        ]
    };
    st.read(notes("As typed")).await;
    let at = format!("review/{}/comments", id(DEPARTURE));
    let ids: Vec<String> = st.comments(DEPARTURE).into_iter().map(|c| c.id).collect();
    st.ask(
        "PATCH",
        &format!("{at}/{}", ids[0]),
        json!({ "body": "Better said" }),
    )
    .await;
    st.ask("POST", &format!("{at}/{}/resolve", ids[1]), json!({}))
        .await;
    st.ask("DELETE", &format!("{at}/{}", ids[2]), json!({}))
        .await;
    let left = std::fs::read(st.file(&id(DEPARTURE))).unwrap();

    let gone = Vec::new;
    for notes in [
        notes("Typed again"),
        gone(),
        notes("And again"),
        notes("As typed"),
    ] {
        assert!(st.read(notes).await.is_empty());
        assert_eq!(std::fs::read(st.file(&id(DEPARTURE))).unwrap(), left);
    }
}

#[tokio::test]
async fn a_comment_nobody_touched_follows_its_note() {
    let st = boot().await;
    let grown = |typed| note("grows", 1, "Elmer left the harbour", typed);
    let answered = |typed| note("answered", 2, "Nobody waved", Some(typed));
    st.read(vec![
        grown(None),
        answered("Why?"),
        note("goes", 3, "Serena counted the gulls", Some("Never mind")),
    ])
    .await;
    let before = st.comments(DEPARTURE);
    let reply = format!("review/{}/comments/{}/replies", id(DEPARTURE), before[1].id);
    st.ask(
        "POST",
        &reply,
        json!({ "author": "claude", "body": "It was early." }),
    )
    .await;

    // An underline gets a note: now it is for everybody. The answered one is
    // written again, and the last is withdrawn.
    let events = st
        .read(vec![grown(Some("At dawn?")), answered("Why not?")])
        .await;
    let after = st.comments(DEPARTURE);
    assert_eq!(after.len(), 2, "{after:?}");
    assert_eq!(after[0].id, before[0].id);
    assert_eq!(after[0].body, "At dawn?");
    assert!(!after[0].private);
    assert_eq!(after[0].edited_at, None, "nobody edited it in kb");
    assert_eq!(after[0].anchor, before[0].anchor);
    assert_eq!(after[1].body, "Why not?");
    assert_eq!(after[1].replies.len(), 1);
    assert_eq!(count(&events, "comments.updated"), 1);

    // Its words go: private again. A comment with an answer stays without its
    // note.
    st.read(vec![grown(None)]).await;
    let last = st.comments(DEPARTURE);
    assert_eq!(last.len(), 2, "{last:?}");
    assert!(last[0].private);
    assert_eq!(
        last[0].body,
        "> Elmer left the harbour\n\nUnderlined on the Kindle"
    );
    assert_eq!(last[1].body, "Why not?");
}

#[tokio::test]
async fn what_is_not_found_is_kept_with_its_words() {
    let st = boot().await;
    // The book said "a client" where the document says another name.
    let text = "on the boat of the a client";
    st.read(vec![
        with(
            note("n1", 1, text, Some("Which client?")),
            json!({ "share": 0.05 }),
        ),
        with(
            note("u1", 2, "words of no document", None),
            json!({ "share": 0.5 }),
        ),
    ])
    .await;
    let lost = st.only(DEPARTURE);
    assert_eq!(lost.anchor, Anchor::File);
    assert_eq!(lost.body, format!("> {text}\n\nWhich client?"));
    let middle = st.only(RETURN);
    assert!(middle.private);
    assert_eq!(
        middle.body,
        "> words of no document\n\nUnderlined on the Kindle"
    );
}

#[tokio::test]
async fn the_same_words_in_two_documents_go_where_they_were_read() {
    let st = boot().await;
    let calm = |id, minute, fields| {
        with(
            note(id, minute, "The sea was calm.", Some("Again?")),
            fields,
        )
    };
    st.read(vec![
        calm("by the place", 1, json!({ "share": 0.6 })),
        // The words around it count for more than the place.
        calm(
            "by the words",
            2,
            json!({ "share": 0.6, "after": " Serena counted the gulls until" }),
        ),
    ])
    .await;
    assert_eq!(anchor_of(&st.only(RETURN)).1, "The sea was calm.");
    let first = st.only(DEPARTURE);
    assert_eq!(
        anchor_of(&first),
        (
            "body > main:nth-of-type(1) > p:nth-of-type(2)",
            "The sea was calm."
        )
    );
}

/// "The harbour" is once in the first document, but it was read in the last
/// one, where nothing tells which of two it is.
#[tokio::test]
async fn words_that_stand_twice_where_they_were_read_go_to_no_other_document() {
    let st = boot().await;
    let corpus = &st.state.kbs[&libri()].source_path;
    std::fs::write(
        corpus.join(HARBOUR),
        "<!doctype html><html><head><title>The harbour</title></head><body>\
         <h1>The harbour</h1><p>Serena never left the harbour.</p></body></html>",
    )
    .unwrap();
    st.read(vec![with(
        note("n1", 1, "the harbour", Some("Which one?")),
        json!({ "share": 0.95 }),
    )])
    .await;
    let comment = st.only(HARBOUR);
    assert_eq!(comment.anchor, Anchor::File);
    assert_eq!(comment.body, "> the harbour\n\nWhich one?");
}

#[tokio::test]
async fn notes_follow_a_document_that_moved() {
    let st = boot().await;
    let gulls = |typed| note("n1", 1, "Serena counted the gulls", Some(typed));
    st.read(vec![gulls("How many?")]).await;
    let to = "archive/the-departure.md";
    st.ask(
        "POST",
        &format!("docs/{}/move", id(DEPARTURE)),
        json!({ "to": to }),
    )
    .await;

    st.read(vec![
        gulls("Forty?"),
        note("n2", 2, "Elmer left the harbour", Some("When?")),
    ])
    .await;
    let bodies: Vec<String> = st.comments(to).into_iter().map(|c| c.body).collect();
    assert_eq!(bodies, ["Forty?", "When?"]);
    assert!(
        !st.file(&id(DEPARTURE)).exists(),
        "nothing is left under the old id"
    );
}

/// The comments were saved, but the ledger was not written any more.
#[tokio::test]
async fn a_pass_that_was_cut_short_makes_no_comment_twice() {
    let st = boot().await;
    let notes = vec![
        note("n1", 1, "Elmer left the harbour", Some("When?")),
        note("u1", 2, "words of no document", None),
    ];
    st.read(notes.clone()).await;
    let key = st.key();
    st.state
        .books
        .update(&key, |book| {
            book.notes.clear();
            book.notes_rev = None;
        })
        .await
        .unwrap()
        .expect("the book is known");
    assert!(st.look().await.is_empty());
    assert_eq!(st.comments(DEPARTURE).len(), 2);
    // And they are its own again.
    st.read(vec![note("n1", 1, "Elmer left the harbour", Some("Why?"))])
        .await;
    assert_eq!(st.only(DEPARTURE).body, "Why?");
}

#[tokio::test]
async fn what_was_answered_in_private_stays_private_when_the_underline_gets_a_note() {
    let st = boot().await;
    let mark = |typed| note("u1", 1, "Elmer left the harbour", typed);
    st.read(vec![mark(None)]).await;
    let comment = st.only(DEPARTURE).id;
    let reply = format!("review/{}/comments/{comment}/replies", id(DEPARTURE));
    let body = json!({ "author": "you", "body": "Do not tell Egon." });
    st.ask("POST", &reply, body).await;
    // Twice: the second time kb has to know its own text again.
    for typed in ["At dawn?", "At noon?"] {
        let events = st.read(vec![mark(Some(typed))]).await;
        assert!(events.is_empty(), "{events:?}");
        let c = st.only(DEPARTURE);
        assert!(c.private && c.replies.len() == 1, "{c:?}");
        assert_eq!(c.body, format!("> Elmer left the harbour\n\n{typed}"));
    }
    assert_eq!(st.in_history().await, 0);
}

#[tokio::test]
async fn only_a_note_that_folio_says_is_gone_takes_its_comment_along() {
    let st = boot().await;
    st.read(vec![note("n1", 1, "Nobody waved", Some("Why?"))])
        .await;
    for withheld in [Some(vec!["n1"]), None] {
        st.shelf.lock().unwrap().withheld = withheld;
        st.read(Vec::new()).await;
        assert_eq!(st.only(DEPARTURE).body, "Why?");
    }
    st.shelf.lock().unwrap().withheld = Some(Vec::new());
    st.read(Vec::new()).await;
    assert!(st.comments(DEPARTURE).is_empty());
}

#[tokio::test]
async fn notes_that_folio_cannot_count_are_read_later() {
    let st = boot().await;
    st.shelf.lock().unwrap().uncounted = true;
    let notes = vec![note("n1", 1, "Nobody waved", Some("Why?"))];
    st.read(notes).await;
    assert_eq!(st.shelf.lock().unwrap().asked, 0);
    st.shelf.lock().unwrap().uncounted = false;
    st.look().await;
    assert_eq!(st.only(DEPARTURE).body, "Why?");
}

#[tokio::test]
async fn a_paused_kb_gets_its_notes_when_it_is_back() {
    let st = boot().await;
    let gate = st.state.kbs[&libri()].ingest.gate();
    gate.set_paused(true);
    st.read(vec![
        note("n1", 1, "Nobody waved", Some("Why?")),
        note("u1", 2, "words of no document", None),
    ])
    .await;
    for (rel, _) in FILES {
        assert!(st.comments(rel).is_empty(), "{rel}");
    }
    gate.set_paused(false);
    st.look().await;
    assert_eq!(st.comments(DEPARTURE).len(), 2);
}

#[tokio::test]
async fn a_book_that_folio_cannot_read_does_not_stop_the_others() {
    let st = boot().await;
    st.ask("POST", "ebook/send", json!({ "target": HARBOUR }))
        .await;
    {
        let mut shelf = st.shelf.lock().unwrap();
        let keys: Vec<String> = shelf.books.keys().cloned().collect();
        assert_eq!(keys.len(), 2);
        // Both books have this document. The broken one is asked for first.
        for (n, key) in keys.iter().enumerate() {
            let text = ["Serena keeps", "in a drawer"][n];
            let notes = vec![note(&format!("n{n}"), 1, text, Some("Still?"))];
            shelf.books.insert(key.clone(), notes);
        }
        shelf.broken = Some(keys[0].clone());
        shelf.rev += 1;
    }
    st.look().await;
    assert_eq!(anchor_of(&st.only(HARBOUR)).1, "in a drawer");
    st.shelf.lock().unwrap().broken = None;
    st.look().await;
    assert_eq!(st.comments(HARBOUR).len(), 2);
}

#[tokio::test]
async fn a_comment_keeps_its_sentence_when_the_new_words_are_not_found() {
    let st = boot().await;
    st.read(vec![note("n1", 1, "Elmer left the harbour", Some("When?"))])
        .await;
    let before = st.only(DEPARTURE);
    st.read(vec![note(
        "n1",
        1,
        "Elmer had left that harbour",
        Some("When, then?"),
    )])
    .await;
    let after = st.only(DEPARTURE);
    assert_eq!(after.anchor, before.anchor);
    assert_eq!(after.body, "When, then?");
}

#[tokio::test]
async fn a_passage_that_was_rewritten_stays_with_its_neighbours() {
    let st = boot().await;
    let text = "Everybody cheered from the short one.";
    st.read(vec![with(
        note("n1", 1, text, Some("Who?")),
        json!({ "share": 0.95, "after": " The sea was calm. Serena counted the gulls" }),
    )])
    .await;
    let comment = st.only(DEPARTURE);
    assert_eq!(comment.anchor, Anchor::File);
    assert_eq!(comment.body, format!("> {text}\n\nWho?"));
}

/// The end of the book is of another kb, with other readers.
#[tokio::test]
async fn a_note_does_not_carry_the_words_of_one_kb_into_another() {
    let st = boot().await;
    let title = st
        .state
        .books
        .update(&st.key(), |book| {
            let last = book.pages.last_mut().expect("three pages");
            last.kb = "diario".into();
            last.doc = id(DIARY);
            last.rel = DIARY.into();
            book.title.clone()
        })
        .await
        .unwrap()
        .expect("the book is known");
    let at_the_end = |note| with(note, json!({ "share": 0.95 }));
    st.read(vec![
        at_the_end(note("n1", 1, "words of no document", Some("Which ones?"))),
        // Stands in the other kb, but so little of it can stand anywhere.
        at_the_end(note("n2", 2, "Nobody waved", Some("Why?"))),
        at_the_end(note("u1", 3, "words of no document", None)),
        // The words around it leave no doubt.
        with(
            note("n3", 4, "Nobody waved", Some("Really?")),
            json!({ "share": 0.95, "after": " from the long pier" }),
        ),
    ])
    .await;
    let diary = st.diary();
    let [n1, n2, u1] = diary.as_slice() else {
        panic!("{diary:?}");
    };
    let place = format!("In \u{201c}{title}\u{201d}, about 95 % in");
    assert_eq!(n1.body, format!("{place}\n\nWhich ones?"));
    assert_eq!(n2.body, format!("{place}\n\nWhy?"));
    assert!(u1.private && u1.body.starts_with("> words of no document"));
    assert_eq!(st.only(DEPARTURE).body, "Really?");

    // The underline gets a note, and with it other readers.
    st.read(vec![at_the_end(note(
        "u1",
        3,
        "words of no document",
        Some("Now what?"),
    ))])
    .await;
    let diary = st.diary();
    assert_eq!(diary.len(), 1);
    assert!(!diary[0].private);
    assert_eq!(diary[0].body, format!("{place}\n\nNow what?"));
}

/// The pass that made the comment private ended before it came to the history.
#[tokio::test]
async fn the_history_forgets_a_comment_that_is_private_already() {
    let st = boot().await;
    let mark = |typed| note("n1", 1, "Elmer left the harbour", typed);
    st.read(vec![mark(Some("When?"))]).await;
    assert_eq!(st.in_history().await, 1);
    let path = st.file(&id(DEPARTURE));
    let mut file = review::load(&path).unwrap().unwrap();
    file.comments[0].private = true;
    file.comments[0].body = "> Elmer left the harbour\n\nUnderlined on the Kindle".into();
    review::save_atomic(&path, &file, None).unwrap();
    st.read(vec![mark(None)]).await;
    assert_eq!(st.in_history().await, 0);
    assert!(st.only(DEPARTURE).private);
}

#[tokio::test]
async fn notes_with_one_time_find_their_own_comments_again() {
    let st = boot().await;
    // One time for all: an import gives it to notes that come without.
    let gulls = |typed| note("u1", 1, "Serena counted the gulls", typed);
    let harbour = note("u2", 1, "Elmer left the harbour", None);
    let lost = [
        note("u3", 1, "words of no document", None),
        note("u4", 1, "nor are these", None),
    ];
    st.read([vec![gulls(None), harbour.clone()], lost.to_vec()].concat())
        .await;
    let forget = |book: &mut kb_server::books::SentBook| book.notes.clear();
    st.state.books.update(&st.key(), forget).await.unwrap();
    // The other way round, and then one of them gets a note.
    for typed in [None, Some("Forty?")] {
        st.read([vec![harbour.clone(), gulls(typed)], lost.to_vec()].concat())
            .await;
    }
    let all = st.comments(DEPARTURE);
    assert_eq!(all.len(), 4, "{all:?}");
    let typed: Vec<&Comment> = all.iter().filter(|c| c.body == "Forty?").collect();
    assert_eq!(typed.len(), 1);
    assert_eq!(anchor_of(typed[0]).1, "Serena counted the gulls");
}

/// The book was taken off the list and sent again, and meanwhile a paragraph
/// was added above everything.
#[tokio::test]
async fn a_book_that_is_sent_again_finds_all_its_comments() {
    let st = boot().await;
    let notes = vec![
        note("n1", 1, "Elmer left the harbour", Some("When?")),
        note("n2", 2, "Nobody waved", Some("Why?")),
        note("n3", 3, "Serena counted the gulls", Some("How many?")),
        note("n4", 4, "The sea was calm.", None),
        note("n5", 5, "words of no document", Some("Where?")),
        // One time and one text for two, as an import can have them.
        note("n6", 6, "at dawn", Some("?")),
        note("n7", 6, "until there were none", Some("?")),
    ];
    st.read(notes.clone()).await;
    let made = st.comments(DEPARTURE);
    assert_eq!(made.len(), 7, "{made:?}");
    let at = format!("review/{}/comments", id(DEPARTURE));
    st.ask("POST", &format!("{at}/{}/resolve", made[1].id), json!({}))
        .await;
    let better = json!({ "body": "How many were there?" });
    st.ask("PATCH", &format!("{at}/{}", made[2].id), better)
        .await;
    let left = std::fs::read(st.file(&id(DEPARTURE))).unwrap();

    let path = st.state.kbs[&libri()].source_path.join(DEPARTURE);
    let text = std::fs::read_to_string(&path).unwrap();
    let text = text.replacen("\n\n", "\n\nThis was long ago.\n\n", 1);
    std::fs::write(&path, text).unwrap();
    let forget = |book: &mut kb_server::books::SentBook| book.notes.clear();
    st.state.books.update(&st.key(), forget).await.unwrap();
    let mut again = notes;
    again.reverse();
    assert!(st.read(again.clone()).await.is_empty());
    assert_eq!(std::fs::read(st.file(&id(DEPARTURE))).unwrap(), left);

    // Each note has its own comment again.
    again[0]["note"] = json!("None at all?");
    st.read(again).await;
    let now = st.comments(DEPARTURE);
    assert_eq!(now.len(), 7);
    let changed: Vec<&Comment> = now.iter().filter(|c| c.body == "None at all?").collect();
    assert_eq!(changed.len(), 1, "{now:?}");
    assert_eq!(changed[0].id, made[6].id);
}

#[tokio::test]
async fn a_withheld_note_that_comes_under_another_id_keeps_its_comment() {
    let st = boot().await;
    st.read(vec![note("5", 1, "Nobody waved", None)]).await;
    let before = st.only(DEPARTURE);
    st.shelf.lock().unwrap().withheld = Some(vec!["5"]);
    st.read(vec![note("7", 1, "Nobody waved", None)]).await;
    assert_eq!(st.only(DEPARTURE).id, before.id);
    let book = st.state.books.get(&st.key()).expect("the book is known");
    let known: Vec<&str> = book.notes.keys().map(String::as_str).collect();
    assert_eq!(known, ["7"], "one comment belongs to one note");
}
