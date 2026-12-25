//! `kb ebook <target> [-o PATH | --folio | --kindle | --manifest]`: a document
//! or a folder as an ebook. HTTP only, like `download`: the daemon makes the
//! book and talks to Folio.
//!
//!   GET  /api/kb/{kb}/ebook/plan      (no flag: what the book would hold)
//!   GET  /api/kb/{kb}/ebook           (-o)
//!   GET  /api/kb/{kb}/ebook/manifest  (--manifest)
//!   POST /api/kb/{kb}/ebook/send      (--folio, --kindle)

use anyhow::{bail, Context, Result};
use kb_core::reader_html::percent_decode;
use reqwest::header::{HeaderMap, CONTENT_DISPOSITION};
use serde_json::{json, Value};
use std::io::IsTerminal;
use std::path::Path;

use super::refs::thousands;
use super::sessions_handoff::sh_quote;
use crate::http::{
    client_with_timeout_and_bearer, encode_path_segment, resolve_default_kb, send_json,
};

const DEFAULT_DAEMON: &str = "http://127.0.0.1:4000";
/// A long book takes a while to make, and Folio a while to take it.
const TIMEOUT_SECS: u64 = 600;

#[allow(clippy::too_many_arguments)]
pub async fn run(
    target: &str,
    kb: Option<&str>,
    out: Option<&Path>,
    folio: bool,
    kindle: bool,
    manifest: bool,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    // Before the book is made, not after.
    refuse_terminal(out, std::io::stdout().is_terminal())?;
    let kb_name = resolve_default_kb(kb, daemon, bearer).await?;
    let base = format!(
        "{}/api/kb/{}/ebook",
        daemon.unwrap_or(DEFAULT_DAEMON).trim_end_matches('/'),
        encode_path_segment(&kb_name),
    );
    let client = client_with_timeout_and_bearer(TIMEOUT_SECS, bearer)?;
    let query = ("target", target);

    if let Some(path) = out {
        let answer = super::download::fetch(&client, &base, Some(query)).await?;
        let name = file_name(answer.headers());
        let book = answer.bytes().await?;
        if is_stdout(path) {
            return super::write_stdout(&book);
        }
        let into_folder = path.is_dir().then(|| path.join(name));
        let path = into_folder.as_deref().unwrap_or(path);
        write_book(path, &book).with_context(|| format!("write {}", path.display()))?;
        eprintln!(
            "kb ebook: wrote {} ({} bytes)",
            path.display(),
            thousands(book.len() as u64)
        );
        return Ok(());
    }
    if manifest {
        let url = format!("{base}/manifest");
        let text = super::download::fetch_bytes(&client, &url, Some(query)).await?;
        return super::write_stdout(&text);
    }

    let (answer, text) = if folio || kindle {
        let body = json!({ "target": target, "kindle": kindle });
        let request = client.post(format!("{base}/send")).json(&body);
        let sent = send_json(request, "send to Folio").await?;
        let text = render_sent(&sent);
        (sent, text)
    } else {
        let request = client.get(format!("{base}/plan")).query(&[query]);
        let preview = send_json(request, "ebook").await?;
        let text = render_plan(&preview, target, kb);
        (preview, text)
    };
    if json_out {
        println!("{}", serde_json::to_string_pretty(&answer)?);
    } else {
        print!("{text}");
    }
    Ok(())
}

/// The name the daemon gives the book, for `-o <folder>`. Only a name: no
/// folder, nothing a terminal obeys, and no dot in front that would hide it.
fn file_name(headers: &HeaderMap) -> String {
    let value = headers
        .get(CONTENT_DISPOSITION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let name = match value.split_once("filename*=UTF-8''") {
        Some((_, rest)) => percent_decode(rest.split(';').next().unwrap_or_default()),
        None => {
            let quoted = value.split_once("filename=\"").map(|(_, rest)| rest);
            let name = quoted.and_then(|rest| rest.split('"').next());
            name.unwrap_or_default().to_string()
        }
    };
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last.chars().filter(|c| !c.is_control()).collect();
    match clean.trim().trim_start_matches('.') {
        "" => "book.epub".to_string(),
        name => name.to_string(),
    }
}

/// Replaces the file as a whole or not at all: half a book would open, and end
/// in the middle.
fn write_book(path: &Path, book: &[u8]) -> Result<()> {
    if std::fs::metadata(path).is_ok_and(|there| !there.is_file()) {
        // A pipe or a device takes what it is given and stays what it is.
        return Ok(std::fs::write(path, book)?);
    }
    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty());
    let named_folder = path.as_os_str().as_encoded_bytes().ends_with(b"/");
    if named_folder || folder.is_some_and(|folder| !folder.is_dir()) {
        bail!("there is no such folder");
    }
    // A link keeps leading to the book.
    let real = path.canonicalize();
    kb_core::fsx::write_atomic(real.as_deref().unwrap_or(path), book)?;
    Ok(())
}

fn is_stdout(path: &Path) -> bool {
    path == Path::new("-")
}

fn refuse_terminal(out: Option<&Path>, stdout_is_terminal: bool) -> Result<()> {
    if out.is_some_and(is_stdout) && stdout_is_terminal {
        bail!("refusing to write an ebook to a terminal; redirect it or use `-o FILE`");
    }
    Ok(())
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn words(v: &Value) -> String {
    thousands(v["words"].as_u64().unwrap_or(0))
}

/// The plan for a person to read, and how to go on from it.
fn render_plan(preview: &Value, target: &str, kb: Option<&str>) -> String {
    let plan = &preview["plan"];
    let cover = match text(plan, "cover") {
        "drawn" => "drawn from the title and the author",
        _ => "a picture of the kb",
    };
    let length = words(plan);
    let mut s = format!("{}\n", text(plan, "title"));
    for (name, value) in [
        ("author", plan["author"].as_str().unwrap_or("not named")),
        ("language", text(plan, "language")),
        ("words", length.as_str()),
        ("cover", cover),
    ] {
        s.push_str(&format!("  {name:<8}  {value}\n"));
    }

    s.push_str("\nchapters:\n");
    let mut part = None;
    let chapters = plan["chapters"].as_array().into_iter().flatten();
    for (i, chapter) in chapters.enumerate() {
        let its_part = chapter["part"].as_str();
        if its_part != part {
            part = its_part;
            if let Some(title) = part {
                s.push_str(&format!("  {title}\n"));
            }
        }
        s.push_str(&format!(
            "  {:>3}. {} ({} words)\n",
            i + 1,
            text(chapter, "title"),
            words(chapter)
        ));
    }

    let notes: Vec<&str> = plan["notes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if !notes.is_empty() {
        s.push_str("\nnotes:\n");
        for note in notes {
            s.push_str(&format!("  - {note}\n"));
        }
    }

    let mut again = format!("kb ebook {}", sh_quote(target));
    if let Some(kb) = kb {
        again.push_str(&format!(" --kb {}", sh_quote(kb)));
    }
    let send = if preview["folio"].as_bool().unwrap_or(false) {
        format!("send it with `{again} --folio` or, for the Kindle too, `--kindle`")
    } else {
        "to send it, set `folio_url` and `folio_token_file` under [ebook] in the daemon's kb.toml"
            .to_string()
    };
    s.push_str(&format!(
        "\nWrite it with `{again} -o book.epub`; {send}.\n"
    ));
    s
}

/// What became of a send: the book, then its Kindle copy when one was asked
/// for, then where the book is.
fn render_sent(sent: &Value) -> String {
    let happened = match text(sent, "status") {
        "created" => "new in Folio",
        "updated" => "replaced the earlier copy in Folio",
        _ => "unchanged, Folio already has this copy",
    };
    let mut s = format!("{}: {happened}\n", text(sent, "title"));
    if let Some(status) = sent["kindle"]["status"].as_str() {
        let device = sent["kindle"]["device"].as_str().unwrap_or("Kindle");
        s.push_str(&match status {
            "queued" => format!("{device}: on its way\n"),
            "already" => format!("{device}: already has it\n"),
            _ => "Kindle: Folio has none to send it to\n".to_string(),
        });
    }
    s.push_str(&format!("{}\n", text(sent, "url")));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview(folio: bool) -> Value {
        json!({
            "folio": folio,
            "plan": {
                "title": "Il faro spento",
                "author": "Serena Bianchi",
                "language": "it",
                "words": 12345,
                "cover": "drawn",
                "chapters": [
                    { "title": "Prologo", "part": null, "words": 45 },
                    { "title": "La partenza", "part": "Parte I", "words": 6300 },
                    { "title": "Il porto", "part": "Parte I", "words": 2000 },
                    { "title": "Il ritorno", "part": "Parte II", "words": 4000 },
                ],
                "notes": ["Left out: the sub-folder `bozze`."],
            },
        })
    }

    #[test]
    fn a_plan_reads_like_a_table_of_contents() {
        assert_eq!(
            render_plan(&preview(true), "storie/il faro", Some("libri")),
            "Il faro spento\n\
             \x20 author    Serena Bianchi\n\
             \x20 language  it\n\
             \x20 words     12,345\n\
             \x20 cover     drawn from the title and the author\n\
             \n\
             chapters:\n\
             \x20   1. Prologo (45 words)\n\
             \x20 Parte I\n\
             \x20   2. La partenza (6,300 words)\n\
             \x20   3. Il porto (2,000 words)\n\
             \x20 Parte II\n\
             \x20   4. Il ritorno (4,000 words)\n\
             \n\
             notes:\n\
             \x20 - Left out: the sub-folder `bozze`.\n\
             \n\
             Write it with `kb ebook 'storie/il faro' --kb libri -o book.epub`; \
             send it with `kb ebook 'storie/il faro' --kb libri --folio` or, for the Kindle too, \
             `--kindle`.\n"
        );
    }

    #[test]
    fn a_plan_without_a_folio_says_how_to_set_one() {
        let text = render_plan(&preview(false), "faro", None);
        assert!(text.contains("`kb ebook faro -o book.epub`"), "{text}");
        assert!(text.contains("folio_url"), "{text}");
        assert!(!text.contains("--folio"), "{text}");
    }

    #[test]
    fn a_send_is_told_in_words() {
        let sent = |status: &str, kindle: Value| {
            render_sent(&json!({
                "status": status,
                "title": "Il faro spento",
                "url": "https://folio.example.com/books/abc",
                "kindle": kindle,
            }))
        };
        assert_eq!(
            sent("created", Value::Null),
            "Il faro spento: new in Folio\nhttps://folio.example.com/books/abc\n"
        );
        let device = "Kindle di Egon";
        let queued = sent("updated", json!({ "status": "queued", "device": device }));
        assert!(
            queued.contains("replaced") && queued.contains("Kindle di Egon: on its way"),
            "{queued}"
        );
        let already = sent(
            "unchanged",
            json!({ "status": "already", "device": device }),
        );
        assert!(
            already.contains("unchanged") && already.contains("Kindle di Egon: already has it"),
            "{already}"
        );
        let none = sent("created", json!({ "status": "none", "device": null }));
        assert!(none.contains("Folio has none"), "{none}");
    }

    #[test]
    fn only_a_book_for_the_terminal_itself_is_refused() {
        let stdout = Some(Path::new("-"));
        assert!(refuse_terminal(stdout, true).is_err());
        assert!(refuse_terminal(stdout, false).is_ok());
        assert!(refuse_terminal(Some(Path::new("book.epub")), true).is_ok());
        assert!(refuse_terminal(None, true).is_ok());
    }

    #[test]
    fn the_name_of_the_daemon_is_only_a_name() {
        let name = |disposition: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(CONTENT_DISPOSITION, disposition.parse().unwrap());
            file_name(&headers)
        };
        assert_eq!(
            name("attachment; filename=\"Il caff_.epub\"; filename*=UTF-8''Il%20caff%C3%A8.epub"),
            "Il caffè.epub"
        );
        assert_eq!(name("attachment; filename=\"faro.epub\""), "faro.epub");
        for (sent, safe) in [
            ("..%2F..%2Fegon%2Ffaro.epub", "faro.epub"),
            ("C%3A%5Cegon%5Cfaro.epub", "faro.epub"),
            ("%1B%5D0;faro.epub", "]0"),
            ("fa%0Aro%7F.epub", "faro.epub"),
            (".profile", "profile"),
            ("..", "book.epub"),
            ("%2F", "book.epub"),
            ("", "book.epub"),
        ] {
            assert_eq!(name(&format!("attachment; filename*=UTF-8''{sent}")), safe);
        }
        assert_eq!(file_name(&HeaderMap::new()), "book.epub");
    }

    #[test]
    fn a_book_goes_through_a_link_and_not_into_a_missing_folder() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        std::fs::write(at("faro.epub"), "old").unwrap();
        std::os::unix::fs::symlink("faro.epub", at("link.epub")).unwrap();
        write_book(&at("link.epub"), b"new").unwrap();
        assert!(at("link.epub").is_symlink());
        assert_eq!(std::fs::read(at("faro.epub")).unwrap(), b"new");
        for missing in ["none/faro.epub", "none/"] {
            assert!(write_book(&at(missing), b"new").is_err(), "{missing}");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[tokio::test]
    async fn the_target_is_sent_as_it_was_typed() {
        let (url, requests) = crate::http::tests::recording_stub("{}");
        let daemon = Some(url.as_str());
        let target = "storie/il faro/";
        let kb = Some("libri");
        run(target, kb, None, false, false, false, true, daemon, None)
            .await
            .unwrap();
        run(target, kb, None, false, false, true, false, daemon, None)
            .await
            .unwrap();
        for route in ["ebook/plan", "ebook/manifest"] {
            assert_eq!(
                requests
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .unwrap(),
                format!("GET /api/kb/libri/{route}?target=storie%2Fil+faro%2F HTTP/1.1")
            );
        }
    }
}
