//! `POST /api/lookup` over the REAL router and a real index: what a pasted text
//! is. The grammar is pinned in `kb_core::found_ref`; here is what is found for
//! each form, and what is not. Every text and id is made up.

mod common;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;

use common::fake_runner::{spawn_fake, Fake, TERM_ID};
use common::{capture_html, Captured};
use kb_core::config::{DaemonSection, DefaultsSection, KbConfig, KbSection, TerminalSection};
use kb_core::paths::KbPaths;
use kb_core::slate::SlateSlug;
use kb_core::types::KbName;
use serde_json::{json, Value};

const FIXTURE_TOKEN: &str = "test-token-fixture-deadbeef";
const KEY: &str = concat!("AKIA", "ABCDEFGHIJKLMNOP");
/// A terminal the runner does not have.
const ENDED: &str = "zz99yy88xx";
/// 2026-06-01, in unix seconds.
const DAY: i64 = 1_780_272_000;

struct Daemon {
    fake: Fake,
    paths: KbPaths,
    root: std::path::PathBuf,
    addr: SocketAddr,
    _tmp: tempfile::TempDir,
}

fn page(title: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><title>{title}</title></head>\
         <body><h1>{title}</h1><h2 id=\"restore\">Restore</h2><p>text</p></body></html>"
    )
}

/// The file of a captured session.
fn name_of(at: i64, sid: &str) -> String {
    let at = chrono::DateTime::from_timestamp(at, 0).unwrap();
    format!("session-{}-{sid}.html", at.format("%Y%m%dT%H%M%SZ"))
}

fn capture(session: &Captured<'_>) -> (String, String) {
    (name_of(session.at, session.sid), capture_html(session))
}

/// The same, of a session that ran in the terminal `term`.
fn capture_in(term: &str, session: &Captured<'_>) -> (String, String) {
    let (name, html) = capture(session);
    let meta = kb_core::sessions::render_term_meta(Some(term));
    (name, html.replacen("</head>", &format!("{meta}</head>"), 1))
}

/// A daemon over `(corpus, files)`, with every file indexed and a fake runner
/// that has the one terminal [`TERM_ID`].
async fn boot(corpora: &[(&str, Vec<(String, String)>)]) -> Daemon {
    let fake = spawn_fake();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let mut kb: BTreeMap<KbName, KbSection> = BTreeMap::new();
    for (name, files) in corpora {
        let source = root.join(name);
        std::fs::create_dir_all(&source).unwrap();
        for (file, text) in files {
            let file = source.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        let section = serde_json::from_value(json!({ "path": source })).unwrap();
        kb.insert(KbName::new(*name).unwrap(), section);
    }
    let name = format!("lookup-{}", root.file_name().unwrap().to_string_lossy());
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(name.clone()),
        },
        kb,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        terminal: TerminalSection {
            enabled: Some(true),
            runner_socket: Some(fake.socket.clone()),
            ..Default::default()
        },
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(&root, name);
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), FIXTURE_TOKEN).unwrap();
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths.clone())
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    for (name, files) in corpora {
        common::wait_docs_listed(addr, name, files.len()).await;
    }
    Daemon {
        fake,
        paths,
        root,
        addr,
        _tmp: tmp,
    }
}

impl Daemon {
    fn request(&self, text: &str) -> reqwest::RequestBuilder {
        reqwest::Client::new()
            .post(format!("http://{}/api/lookup", self.addr))
            .json(&json!({ "text": text }))
    }

    async fn answer(&self, request: reqwest::RequestBuilder) -> Value {
        let answer = request.send().await.unwrap();
        assert_eq!(answer.status(), 200);
        assert_eq!(answer.headers()["cache-control"], "no-store");
        answer.json().await.unwrap()
    }

    /// What `text` is, for a caller that may not use the terminals.
    async fn ask(&self, text: &str) -> Value {
        self.answer(self.request(text)).await
    }

    /// As the web page asks.
    async fn ask_page(&self, text: &str) -> Value {
        let request = self.request(text);
        let request = request.header("origin", format!("http://{}", self.addr));
        self.answer(request.header("x-kb-intent", "terminal")).await
    }

    /// The first answer with `n` hits: a session row comes after its document.
    async fn hits(&self, text: &str, n: usize) -> Value {
        common::poll_until(&format!("{n} hits for {text}"), || async {
            let said = self.ask(text).await;
            (said["hits"].as_array().unwrap().len() == n).then_some(said)
        })
        .await
    }

    async fn id_of(&self, kb: &str, rel: &str) -> String {
        let url = format!("http://{}/api/kb/{kb}/lookup", self.addr);
        let request = reqwest::Client::new().get(url).query(&[("q", rel)]);
        let found: Value = request.send().await.unwrap().json().await.unwrap();
        found["id"].as_str().expect("an indexed file").to_string()
    }

    /// How often the runner was asked whether a terminal is there.
    fn asked_runner(&self) -> usize {
        let asked = self.fake.reqs.lock().unwrap();
        asked.iter().filter(|r| r["op"] == "exists").count()
    }
}

/// One field of every hit.
fn each<'a>(said: &'a Value, field: &str) -> Vec<&'a str> {
    let hits = said["hits"].as_array().unwrap();
    hits.iter()
        .map(|h| h[field].as_str().unwrap_or("-"))
        .collect()
}

#[tokio::test]
async fn a_document_is_found_by_link_id_path_and_whole_name_in_every_corpus() {
    let shared = "ops/backup-plan.html".to_string();
    let d = boot(&[
        ("archive", vec![(shared.clone(), page("Old backup plan"))]),
        (
            "notes",
            vec![
                (shared.clone(), page("Backup plan")),
                ("plan-b.html".to_string(), page("Plan B")),
                (
                    "2026-08-search-review.md".to_string(),
                    "# Search review\n\ntext\n".to_string(),
                ),
            ],
        ),
    ])
    .await;
    let id = d.id_of("notes", &shared).await;

    // One corpus is named: one row, and the section goes with it.
    for text in [
        format!("https://kb.example.com/a/notes/{shared}?sec=restore"),
        format!("notes/{id}#restore"),
    ] {
        let said = d.ask(&text).await;
        assert_eq!(each(&said, "kb"), ["notes"], "{text}: {said}");
        let hit = &said["hits"][0];
        assert_eq!(hit["kind"], "document");
        assert_eq!(hit["title"], "Backup plan");
        assert_eq!(hit["place"], "restore");
        assert_eq!(hit["ref"], format!("notes/{id}#restore"));
        assert!(hit["at_unix"].as_i64().unwrap() > 0);
        assert_eq!(said["more"], false);
        assert_eq!(said["degraded"], json!([]));
    }

    // None is named: the same path has the same id in both.
    for text in [id.as_str(), "backup-plan.html", "`ops/backup-plan.html`"] {
        let said = d.ask(text).await;
        assert_eq!(each(&said, "kb"), ["archive", "notes"], "{text}: {said}");
    }

    // A name without its ending, and a path where only the corpus stands
    // somewhere else.
    let said = d.ask("2026-08-search-review").await;
    assert_eq!(each(&said, "title"), ["Search review"]);
    let said = d.ask(&format!("/mnt/disk/notes/{shared}")).await;
    assert_eq!(each(&said, "kb"), ["notes"], "{said}");
    // Also from the home folder or the one somebody is in, and with nothing but
    // the name when the name says enough.
    let said = d.ask(&format!("~/work/notes/{shared}")).await;
    assert_eq!(each(&said, "kb"), ["notes"], "{said}");
    let said = d.ask(&format!("./{shared}")).await;
    assert_eq!(each(&said, "kb"), ["archive", "notes"], "{said}");
    let said = d.ask("/mnt/disk/docs/2026-08-search-review.md").await;
    assert_eq!(each(&said, "title"), ["Search review"], "{said}");
    let real = d.root.join("notes/plan-b.html");
    let said = d.ask(real.to_str().unwrap()).await;
    assert_eq!(each(&said, "title"), ["Plan B"]);

    // What is found can be pasted again.
    for reference in each(&d.ask("backup-plan.html").await, "ref") {
        assert_eq!(each(&d.ask(reference).await, "ref"), [reference]);
    }

    for text in [
        "ffffffffff00",
        "nosuch-kb/3f2a9c01b7de",
        "https://kb.example.com/a/elsewhere/plan-b.html",
        "backup-pla.html",
        // Part of a name is a question for the search.
        "2026-08-search",
        // Only the file name fits: every folder can have one.
        "/mnt/disk/plan-b.html",
    ] {
        let said = d.ask(text).await;
        assert!(said["asked"].is_string(), "{text} is a reference: {said}");
        assert_eq!(said["hits"], json!([]), "{text}: {said}");
        assert_eq!(said["degraded"], json!([]), "{text}: {said}");
    }
}

#[tokio::test]
async fn plain_words_are_looked_up_nowhere_and_no_address_is_called() {
    let d = boot(&[("notes", vec![("backup.html".to_string(), page("backup"))])]).await;
    for text in ["backup", "the backup of the server"] {
        let said = d.ask_page(text).await;
        assert!(said.get("asked").is_none(), "{said}");
        assert_eq!(said["hits"], json!([]), "{said}");
    }

    let foreign = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    foreign.set_nonblocking(true).unwrap();
    let host = foreign.local_addr().unwrap();
    for page in [
        "a/notes/backup.html",
        "terminals/ab12cd34ef",
        "sessions/0b1b1b1b-2222-3333-4444-555555555555",
        "some/other/page",
    ] {
        d.ask_page(&format!("http://{host}/{page}")).await;
    }
    let called = foreign.accept();
    assert_eq!(
        called.err().map(|e| e.kind()),
        Some(std::io::ErrorKind::WouldBlock)
    );
}

#[tokio::test]
async fn a_session_is_found_by_its_id_and_by_the_beginning_of_it() {
    let sid = |n: usize| format!("019a3f2c-7d1e-7000-8000-{n:012}");
    let other = "0b1b1b1b-2222-3333-4444-555555555555";
    let secret = format!("deploy with {KEY}");
    let ids: Vec<String> = (0..64).map(sid).collect();
    // Four a person started; their sixty helpers are all newer.
    let mut files: Vec<(String, String)> = ids
        .iter()
        .enumerate()
        .map(|(n, id)| {
            capture(&Captured {
                sid: id,
                prompt: "paint the shed",
                cwd: "/work/shed",
                at: DAY + n as i64 * 600,
                root: (n >= 4).then_some(ids[0].as_str()),
                ..Default::default()
            })
        })
        .collect();
    files.push(capture(&Captured {
        sid: other,
        prompt: &secret,
        cwd: "/work/shed",
        at: DAY,
        ..Default::default()
    }));
    let d = boot(&[("talks", files)]).await;
    for id in ids.iter().map(String::as_str).chain([other]) {
        d.hits(id, 1).await;
    }

    let said = d.ask("019a3f2c").await;
    assert_eq!(said["asked"], "conversation_start");
    assert_eq!(each(&said, "id"), [&ids[3], &ids[2], &ids[1]], "{said}");
    assert!(said["hits"][0].get("parent").is_none());
    assert_eq!(said["more"], true);

    // Four helpers still share all but the last sign.
    let said = d.ask(&ids[63][..35]).await;
    assert_eq!(each(&said, "id"), [&ids[63], &ids[62], &ids[61]], "{said}");
    assert_eq!(said["more"], true);
    let said = d.ask(&ids[63]).await;
    assert_eq!(each(&said, "parent"), [&ids[0]], "{said}");
    assert_eq!(said["hits"][0]["tool"], "omp");

    let said = d.ask("0b1b1b1b").await;
    assert_eq!(each(&said, "ref"), [other]);
    assert_eq!(said["more"], false);
    let title = said["hits"][0]["title"].as_str().unwrap();
    assert!(title.starts_with("deploy with"), "{title}");
    assert!(!title.contains(KEY), "{title}");

    // The message of the link goes with it.
    let said = d
        .ask(&format!(
            "https://kb.example.com/sessions/{other}#t-3f9c01b7de2a"
        ))
        .await;
    let hit = &said["hits"][0];
    assert_eq!(hit["kind"], "conversation");
    assert_eq!(hit["place"], "t-3f9c01b7de2a");
    assert_eq!(hit["ref"], format!("{other}#t-3f9c01b7de2a"));
    assert!(hit["project"].as_str().unwrap().ends_with("shed"));
    assert_eq!(hit["at_unix"], DAY + 60);

    // The capture is a file of its corpus, but what it names is the session.
    let said = d.ask(&name_of(DAY, other)).await;
    assert_eq!(each(&said, "kind"), ["conversation"], "{said}");
    assert_eq!(each(&said, "id"), [other]);

    for text in [
        "ffffffff-2222-3333-4444-555555555555",
        "ffffff00-22",
        "session:nobody",
    ] {
        assert_eq!(d.ask(text).await["hits"], json!([]), "{text}");
    }
}

#[tokio::test]
async fn a_terminal_link_leads_to_the_terminal_while_it_is_open() {
    let session = |sid, at| Captured {
        sid,
        prompt: "paint the shed",
        cwd: "/work/shed",
        at,
        ..Default::default()
    };
    let (open, first, last) = ("sid-open-term", "sid-ended-first", "sid-ended-last");
    // The newest of the ended terminal is a run nobody was at.
    let (name, html) = capture_in(ENDED, &session("sid-ended-run", DAY + 9_000));
    let typed = "\"promptSource\":\"typed\"";
    let one_shot = html.replacen(typed, &format!("{typed},\"entrypoint\":\"sdk-cli\""), 1);
    assert_ne!(html, one_shot);
    let d = boot(&[(
        "talks",
        vec![
            capture_in(TERM_ID, &session(open, DAY)),
            capture_in(ENDED, &session(first, DAY)),
            capture_in(ENDED, &session(last, DAY + 6_000)),
            (name, one_shot),
        ],
    )])
    .await;
    let ended = format!("https://kb.example.com/terminals/{ENDED}");
    let link = format!("https://kb.example.com/terminals/{TERM_ID}");
    d.hits(&ended, 2).await;
    d.hits(&link, 1).await;
    assert_eq!(d.asked_runner(), 0, "asked for a caller without the gate");

    let said = d.ask_page(&link).await;
    assert_eq!(said["asked"], "terminal");
    assert_eq!(each(&said, "kind"), ["terminal", "conversation"], "{said}");
    assert_eq!(each(&said, "id"), [TERM_ID, open]);
    assert_eq!(said["hits"][0]["ref"], format!("/terminals/{TERM_ID}"));
    assert!(!said["hits"][0]["title"].as_str().unwrap().is_empty());
    assert_eq!(said["not_asked"], json!([]));
    assert_eq!(said["degraded"], json!([]));

    let said = d.ask_page(&ended).await;
    assert_eq!(each(&said, "id"), [last, first], "{said}");
    assert_eq!(d.asked_runner(), 2);

    // Neither without the intent nor with a token: the gate of the tier (#4).
    let token = d.request(&link).header("x-kb-intent", "terminal");
    let token = d.answer(token.bearer_auth(FIXTURE_TOKEN)).await;
    for said in [d.ask(&link).await, token] {
        assert_eq!(each(&said, "kind"), ["conversation"], "{said}");
        assert_eq!(said["not_asked"], json!(["terminals"]));
    }
    assert_eq!(d.asked_runner(), 2);

    assert_eq!(d.ask_page("/terminals/nobody1").await["hits"], json!([]));
}

#[tokio::test]
async fn a_runner_that_fails_or_is_slow_is_named_and_hides_no_conversation() {
    let d = boot(&[(
        "talks",
        vec![capture_in(
            TERM_ID,
            &Captured {
                sid: "sid-open-term",
                prompt: "paint the shed",
                cwd: "/work/shed",
                at: DAY,
                ..Default::default()
            },
        )],
    )])
    .await;
    let link = format!("/terminals/{TERM_ID}");
    d.hits(&link, 1).await;
    // Longer than a look-up may take.
    d.fake.exists_delay_ms.store(20_000, Ordering::SeqCst);
    let said = d.ask_page(&link).await;
    assert_eq!(each(&said, "kind"), ["conversation"], "{said}");
    assert_eq!(said["degraded"][0]["kb"], "terminals", "{said}");
    assert_eq!(said["degraded"][0]["error_class"], "timeout", "{said}");
    std::fs::remove_file(&d.fake.socket).unwrap();
    let said = d.ask_page(&link).await;
    assert_eq!(each(&said, "kind"), ["conversation"], "{said}");
    assert_eq!(said["degraded"][0]["kb"], "terminals", "{said}");
    assert_eq!(said["degraded"][0]["error_class"], "other", "{said}");
}

#[tokio::test]
async fn a_post_is_found_by_its_number_also_in_an_archive() {
    let d = boot(&[("notes", vec![("a.html".to_string(), page("A"))])]).await;
    let post = |seq: u64, line: &str, origin: &str| {
        let post = json!({
            "seq": seq, "id": format!("e_{seq:012x}"), "at": DAY + seq as i64,
            "kind": "found", "line": line,
            "prov": {"harness": "omp", "session_id": "s1", "origin": origin},
        });
        format!("{post}\n")
    };
    let slug = SlateSlug::new("orchard").unwrap();
    std::fs::create_dir_all(d.paths.slate_dir(&slug)).unwrap();
    let old = post(1, &format!("the key was {KEY}"), "agent") + &post(2, "old", "agent");
    std::fs::write(d.paths.slate_archive_file(&slug, 1), old).unwrap();
    let live = post(3, "the port is taken", "human");
    std::fs::write(d.paths.slate_ledger_file(&slug), live).unwrap();
    let meta = json!({
        "schema": "kb-slate/1", "slug": "orchard", "created_unix": DAY,
        "closed_unix": null, "head_seq": 3, "generation": 2, "rotated_from": 1,
    });
    let meta = serde_json::to_vec(&meta).unwrap();
    std::fs::write(d.paths.slate_meta_file(&slug), &meta).unwrap();

    let said = d.ask("orchard#3").await;
    let hit = &said["hits"][0];
    assert_eq!(hit["kind"], "post", "{said}");
    assert_eq!(hit["title"], "the port is taken");
    assert_eq!(hit["board"], "orchard");
    assert_eq!(hit["ref"], "slate:orchard#3");
    assert!(hit.get("tool").is_none(), "a person wrote it: {said}");
    assert!(hit.get("kb").is_none(), "{said}");

    let said = d.ask("https://kb.example.com/slates/orchard?post=1").await;
    let hit = &said["hits"][0];
    assert_eq!(hit["id"], "1", "{said}");
    assert_eq!(hit["tool"], "omp");
    let title = hit["title"].as_str().unwrap();
    assert!(title.starts_with("the key was"), "{title}");
    assert!(!title.contains(KEY), "{title}");

    for text in ["orchard#9", "nowhere#1"] {
        let said = d.ask(text).await;
        assert_eq!(said["hits"], json!([]), "{text}");
        assert_eq!(said["degraded"], json!([]), "{text}");
    }
    // Looking is not reading: no cursor, no mark.
    assert_eq!(std::fs::read(d.paths.slate_meta_file(&slug)).unwrap(), meta);

    // A board that cannot be read is named, and is no "there is none".
    std::fs::write(d.paths.slate_archive_file(&slug, 1), "not a post\n").unwrap();
    assert_eq!(each(&d.ask("orchard#3").await, "id"), ["3"]);
    let said = d.ask("orchard#1").await;
    assert_eq!(said["hits"], json!([]));
    assert_eq!(said["degraded"][0]["kb"], "orchard", "{said}");
}
