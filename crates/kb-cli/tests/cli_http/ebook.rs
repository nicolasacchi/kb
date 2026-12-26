//! `kb ebook` against a real daemon, and a fake server in the place of Folio.
use crate::common;
use crate::guest_live::{fake, Fake};

use assert_cmd::Command;
use kb_core::config::EbookSection;
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;

const PAGE: &str = "https://folio.example.com/books/abc";

struct Stack {
    tmp: tempfile::TempDir,
    url: String,
}

/// A daemon over one folder of two chapters, sending to `folio` if given.
async fn boot(folio: Option<&Fake>) -> Stack {
    boot_without(&[], folio).await
}

/// The same, with `[ebook] new_skip`.
async fn boot_without(skip: &[&str], folio: Option<&Fake>) -> Stack {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("corpus");
    std::fs::create_dir_all(source.join("faro")).unwrap();
    for (rel, text) in [
        (
            "faro/ebook.toml",
            "title = \"Il faro spento\"\nauthor = \"Serena Bianchi\"\nlanguage = \"it\"\n",
        ),
        (
            "faro/1.md",
            "# La partenza\n\nElmer lasciò il porto all'alba.\n",
        ),
        ("faro/2.md", "# Il ritorno\n\nEgon vide la luce del faro.\n"),
    ] {
        std::fs::write(source.join(rel), text).unwrap();
    }
    let name = format!(
        "cli-ebook-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let kbs = BTreeMap::from([(KbName::new("libri").unwrap(), common::kb_section(source))]);
    let mut cfg = common::base_config(&name, kbs);
    cfg.ebook = folio.map(|folio| {
        let token_file = tmp.path().join("folio-token");
        std::fs::write(&token_file, "a-token\n").unwrap();
        EbookSection {
            folio_url: Some(folio.url.clone()),
            folio_token_file: Some(token_file),
            new_skip: skip.iter().map(|entry| entry.to_string()).collect(),
            ..Default::default()
        }
    });
    let paths = KbPaths::rooted_at(tmp.path(), name);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    let url = format!("http://{addr}");
    let docs = format!("{url}/api/kb/libri/docs");
    common::poll_until("both chapters listed", || async {
        let docs: Vec<Value> = reqwest::get(&docs).await.ok()?.json().await.ok()?;
        (docs.len() == 2).then_some(())
    })
    .await;
    Stack { tmp, url }
}

impl Stack {
    /// Run `kb ebook` with `args`: its exit code, stdout, stderr.
    fn kb_ebook(&self, args: &[&str]) -> (i32, Vec<u8>, String) {
        let out = Command::cargo_bin("kb")
            .unwrap()
            .env("KB_TEST_HTTP_TIMEOUT_SECS", common::http_timeout_secs())
            .args(["ebook", "--daemon", &self.url])
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code().unwrap(),
            out.stdout,
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// The same for the book of `faro`: whether it worked, stdout, stderr.
    fn ebook(&self, args: &[&str]) -> (bool, Vec<u8>, String) {
        let (code, stdout, stderr) = self.kb_ebook(&[&["faro"], args].concat());
        (code == 0, stdout, stderr)
    }

    async fn post(&self, route: &str, body: Value) -> Value {
        let resp = reqwest::Client::new()
            .post(format!("{}/api/{route}", self.url))
            .header("X-Requested-By", "kb-cli")
            .json(&body)
            .send()
            .await
            .unwrap();
        assert!(resp.status().is_success(), "{route}: {}", resp.status());
        resp.json().await.unwrap()
    }

    fn ebook_ok(&self, args: &[&str]) -> Vec<u8> {
        let (ok, stdout, stderr) = self.ebook(args);
        assert!(ok, "{args:?}: {stderr}");
        stdout
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_flag_it_shows_the_book_and_makes_nothing() {
    let st = boot(None).await;
    let text = String::from_utf8(st.ebook_ok(&[])).unwrap();
    assert!(text.starts_with("Il faro spento\n"), "{text}");
    for line in ["Serena Bianchi", "1. La partenza", "2. Il ritorno"] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert!(text.contains("kb ebook faro -o book.epub"), "{text}");
    let json: Value = serde_json::from_slice(&st.ebook_ok(&["--json"])).unwrap();
    assert_eq!(json["plan"]["title"], "Il faro spento");
    assert_eq!(json["folio"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_book_goes_to_a_file_or_to_a_pipe() {
    let st = boot(None).await;
    let file = st.tmp.path().join("faro.epub");
    let printed = st.ebook_ok(&["-o", file.to_str().unwrap()]);
    assert!(printed.is_empty(), "stdout stays free");
    let book = std::fs::read(&file).unwrap();
    assert!(book.starts_with(b"PK"));
    assert_eq!(st.ebook_ok(&["-o", "-"]), book, "the same book");

    let manifest = String::from_utf8(st.ebook_ok(&["--manifest"])).unwrap();
    assert!(manifest.contains("Il faro spento"), "{manifest}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_gets_the_book_under_its_own_name_whole_or_not_at_all() {
    let st = boot(None).await;
    let folder = st.tmp.path().join("libri");
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("Il faro spento - Serena Bianchi.epub");
    let into = folder.to_str().unwrap();
    st.ebook_ok(&["-o", into]);
    let book = std::fs::read(&file).unwrap();
    assert!(book.starts_with(b"PK"));

    // Files of one block at most, as on a disk that is full: the write fails.
    std::fs::write(&file, "the old one").unwrap();
    let kb = Command::cargo_bin("kb").unwrap();
    let out = std::process::Command::new("sh")
        .args(["-c", "trap '' XFSZ; ulimit -f 1; exec \"$@\"", "sh"])
        .arg(kb.get_program())
        .args(["ebook", "faro", "--daemon", &st.url, "-o", into])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && stderr.contains("write"),
        "{stderr}"
    );
    assert_eq!(std::fs::read(&file).unwrap(), b"the old one");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);

    st.ebook_ok(&["-o", into]);
    assert_eq!(std::fs::read(&file).unwrap(), book);
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_to_the_kindle_goes_through_folio_and_says_what_happened() {
    let taken = json!({
        "status": "created",
        "book": { "public_id": "abc", "title": "Il faro spento", "url": PAGE },
        "kindle": { "status": "queued", "device": "Kindle di Egon" },
    });
    let folio = fake(vec![("put /api/v1/library/", 201, taken.to_string())]).await;
    let st = boot(Some(&folio)).await;
    // `--kindle` alone is enough.
    let text = String::from_utf8(st.ebook_ok(&["--kindle"])).unwrap();
    assert_eq!(
        text,
        format!("Il faro spento: new in Folio\nKindle di Egon: on its way\n{PAGE}\n")
    );
    let json: Value = serde_json::from_slice(&st.ebook_ok(&["--folio", "--json"])).unwrap();
    assert_eq!(json["status"], "created");

    let calls = folio.calls();
    let asked: Vec<bool> = calls
        .iter()
        .map(|(head, _)| head.lines().next().unwrap().contains("kindle=1"))
        .collect();
    assert_eq!(asked, [true, false], "only when asked for");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_without_a_folio_fails_and_names_the_setting() {
    let st = boot(None).await;
    let (ok, stdout, stderr) = st.ebook(&["--folio"]);
    assert!(!ok && stdout.is_empty());
    assert!(stderr.contains("folio_url"), "{stderr}");
}

fn taken() -> String {
    json!({
        "status": "created",
        "book": { "public_id": "abc", "title": "Il faro spento", "url": PAGE },
        "kindle": null,
    })
    .to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keeping_a_book_is_a_word_with_the_send_or_after_it() {
    let folio = fake(vec![("put /api/v1/library/", 201, taken())]).await;
    let st = boot(Some(&folio)).await;
    let (ok, _, stderr) = st.ebook(&["--keep"]);
    assert!(!ok, "it was never sent");
    assert!(stderr.contains("kb ebook faro --folio --keep"), "{stderr}");

    let sent = String::from_utf8(st.ebook_ok(&["--folio", "--keep"])).unwrap();
    assert!(sent.contains("again when its documents change"), "{sent}");
    let list = |st: &Stack| {
        let (code, stdout, stderr) = st.kb_ebook(&["--sent"]);
        assert_eq!(code, 0, "{stderr}");
        String::from_utf8(stdout).unwrap()
    };
    let text = list(&st);
    assert!(text.starts_with("Il faro spento\n"), "{text}");
    assert!(text.contains("libri: faro/"), "{text}");
    assert!(text.contains("kept      yes"), "{text}");
    let plan = String::from_utf8(st.ebook_ok(&[])).unwrap();
    assert!(plan.contains("kept up to date"), "{plan}");

    st.ebook_ok(&["--no-keep"]);
    assert!(list(&st).contains("kept      no"));
    assert_eq!(folio.calls().len(), 1, "no send for it");

    // Not the book of the same path in another kb.
    st.ebook_ok(&["--keep"]);
    for name in ["faro", "Il faro spento"] {
        let (code, _, stderr) = st.kb_ebook(&[name, "--kb", "altra", "--no-keep"]);
        assert_eq!(code, 1, "{name}: {stderr}");
    }
    assert!(list(&st).contains("kept      yes"));

    // A book that can no longer be made can still be stopped, by its title.
    std::fs::write(st.tmp.path().join("corpus/faro/ebook.toml"), "titolo = 1\n").unwrap();
    let (code, _, stderr) = st.kb_ebook(&["il faro spento", "--no-keep"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(list(&st).contains("kept      no"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reading_list_is_found_by_its_title() {
    let st = boot(None).await;
    let list = st
        .post("kb/libri/lists", json!({ "title": "Da leggere" }))
        .await;
    let entries = format!("kb/libri/lists/{}/entries", list["id"].as_str().unwrap());
    for path in ["faro/2.md", "faro/1.md"] {
        st.post(&entries, json!({ "path": path })).await;
    }
    let (code, stdout, stderr) = st.kb_ebook(&["--list", "da leggere"]);
    assert_eq!(code, 0, "{stderr}");
    let text = String::from_utf8(stdout).unwrap();
    assert!(text.starts_with("Da leggere\n"), "{text}");
    let second = text.find("Il ritorno").unwrap();
    assert!(second < text.find("La partenza").unwrap(), "{text}");
    assert!(
        text.contains("kb ebook --list 'da leggere' -o book.epub"),
        "{text}"
    );
    let file = st.tmp.path().join("lista.epub");
    let (code, _, stderr) = st.kb_ebook(&["--list", "Da leggere", "-o", file.to_str().unwrap()]);
    assert_eq!(code, 0, "{stderr}");
    assert!(std::fs::read(&file).unwrap().starts_with(b"PK"));

    let (code, _, stderr) = st.kb_ebook(&["--list", "Altro"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("libri: Da leggere"), "{stderr}");
}

/// A timer runs it: nothing new is no failure, and no book.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_new_has_an_exit_code_of_its_own() {
    let folio = fake(vec![("put /api/v1/library/", 201, taken())]).await;
    let st = boot(Some(&folio)).await;
    common::poll_until("both chapters are new", || async {
        let (_, stdout, _) = st.kb_ebook(&["--new", "7d"]);
        let text = String::from_utf8(stdout).unwrap();
        (text.contains("La partenza") && text.contains("Il ritorno")).then_some(())
    })
    .await;
    for rel in ["faro/1.md", "faro/2.md"] {
        // A note is not for a book.
        let note = "---\nkb-category: note\n---\n# Promemoria\n\nChiamare Egon.\n";
        std::fs::write(st.tmp.path().join("corpus").join(rel), note).unwrap();
    }
    common::poll_until("nothing is new", || async {
        let (code, _, stderr) = st.kb_ebook(&["--new", "7d", "--folio"]);
        (code == 3).then(|| assert!(stderr.starts_with("Nothing new in libri"), "{stderr}"))
    })
    .await;
    let calls = folio.calls().len();
    let (code, stdout, _) = st.kb_ebook(&["--new", "7d", "-o", "-"]);
    assert_eq!((code, stdout.len()), (3, 0));
    assert_eq!(st.kb_ebook(&["--new", "ieri"]).0, 1, "a mistake is one");
    assert_eq!(folio.calls().len(), calls);
}

/// The timer shows only what the send prints.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_of_what_is_new_says_what_was_left_out() {
    let taken = json!({
        "status": "created",
        "book": { "public_id": "abc", "title": "Novità", "url": PAGE },
        "kindle": { "status": "queued", "device": "Kindle di Egon" },
    });
    let folio = fake(vec![("put /api/v1/library/", 201, taken.to_string())]).await;
    let st = boot_without(&["libri/faro/**"], Some(&folio)).await;
    common::poll_until("both chapters are left out", || async {
        let (code, stdout, stderr) = st.kb_ebook(&["--new", "7d", "--kindle"]);
        assert_eq!((code, stdout.len()), (3, 0), "{stderr}");
        let both = "Left out by [ebook] new_skip: 2 documents (libri/faro/1.md, libri/faro/2.md)";
        stderr.contains(both).then_some(())
    })
    .await;
    assert!(folio.calls().is_empty());

    let (code, stdout, stderr) = st.kb_ebook(&["--new", "7d", "--all"]);
    assert_eq!(code, 0, "{stderr}");
    let plan = String::from_utf8(stdout).unwrap();
    assert!(plan.contains("La partenza"), "{plan}");
    assert!(plan.contains("`kb ebook --new 7d --all -o"), "{plan}");

    // A kept book can be stopped also when the settings leave nothing of it.
    let (code, _, stderr) = st.kb_ebook(&["--new", "7d", "--all", "--folio", "--keep"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, _, stderr) = st.kb_ebook(&["--new", "7d", "--no-keep"]);
    assert_eq!(code, 0, "{stderr}");
    let (_, stdout, _) = st.kb_ebook(&["--sent"]);
    let sent = String::from_utf8(stdout).unwrap();
    assert!(sent.contains("kept      no"), "{sent}");

    let page = st.tmp.path().join("corpus/porto.md");
    std::fs::write(page, "# Il porto\n\nLe barche erano tornate.\n").unwrap();
    let printed = common::poll_until("the harbour is new", || async {
        let args = ["--new", "7d", "--kindle", "--kindle-days", "3"];
        let (code, stdout, _) = st.kb_ebook(&args);
        (code == 0).then(|| String::from_utf8(stdout).unwrap())
    })
    .await;
    assert!(printed.contains("new_skip: 2 documents"), "{printed}");
    assert!(printed.contains("stays on the Kindle"), "{printed}");
    let calls = folio.calls();
    let line = calls.last().unwrap().0.lines().next().unwrap();
    assert!(line.contains("kindle=1&keep_days=3"), "{line}");
}
