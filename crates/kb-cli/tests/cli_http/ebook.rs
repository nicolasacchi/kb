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
    /// Run `kb ebook faro` with `args`: whether it worked, stdout, stderr.
    fn ebook(&self, args: &[&str]) -> (bool, Vec<u8>, String) {
        let out = Command::cargo_bin("kb")
            .unwrap()
            .env("KB_TEST_HTTP_TIMEOUT_SECS", common::http_timeout_secs())
            .args(["ebook", "faro", "--daemon", &self.url])
            .args(args)
            .output()
            .unwrap();
        (
            out.status.success(),
            out.stdout,
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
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
