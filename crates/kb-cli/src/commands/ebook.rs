//! `kb ebook <target> | --list TITLE | --new 7d [-o PATH | --folio | --kindle |
//! --manifest] [--keep | --no-keep]`: a document, a folder, reading lists or
//! what is new, as an ebook; and `kb ebook --sent`. HTTP only, like
//! `download`: the daemon makes the book and talks to Folio.
//!
//!   GET   /api/kb/{kb}/ebook/plan      (no flag: what the book would hold)
//!   GET   /api/kb/{kb}/ebook           (-o)
//!   GET   /api/kb/{kb}/ebook/manifest  (--manifest)
//!   POST  /api/kb/{kb}/ebook/send      (--folio, --kindle)
//!   the same at /api/ebook             (--list, --new)
//!   GET   /api/ebooks                  (--sent)
//!   PATCH /api/ebooks/{key}            (--keep, --no-keep without a send)

use anyhow::{bail, Context, Result};
use kb_core::config::KINDLE_DAYS;
use kb_core::reader_html::percent_decode;
use reqwest::header::{HeaderMap, CONTENT_DISPOSITION};
use serde_json::{json, Value};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use super::refs::thousands;
use super::sessions_handoff::sh_quote;
use crate::http::{
    client_with_timeout_and_bearer, encode_path_segment, resolve_default_kb, send_json, Refused,
};

const DEFAULT_DAEMON: &str = "http://127.0.0.1:4000";
/// A long book takes a while to make, and Folio a while to take it.
const TIMEOUT_SECS: u64 = 600;
/// `--new` found nothing, so there is no book. Not an error: a timer runs this.
const EXIT_NOTHING_NEW: i32 = 3;
const NOTHING_NEW: &str = "urn:kb:errors:nothing-new";

#[derive(Debug, clap::Args)]
pub struct EbookArgs {
    /// Artifact id, source-relative path or unique file name of a
    /// document; or a folder. A slash at the end always means the folder.
    #[arg(
        required_unless_present_any = ["list", "new", "sent"],
        conflicts_with_all = ["list", "new", "sent"]
    )]
    pub target: Option<String>,
    /// A reading list, by its title or id: its documents and sections in
    /// its order. Without `--kb`, the lists with this title of all kbs
    /// together.
    #[arg(long, value_name = "TITLE", conflicts_with_all = ["new", "manifest", "sent"])]
    pub list: Option<String>,
    /// What kb saw for the first time in the last days, today included (`7d`).
    /// Exit code 3 when there is nothing.
    #[arg(long, value_name = "DAYS", conflicts_with_all = ["manifest", "sent"])]
    pub new: Option<String>,
    /// With `--new`: also what `[ebook] new_skip` and `new_only` leave out,
    /// this once. A document with the tag `no-book` stays out.
    // The clashes too: `requires` alone passes when what is there excludes
    // `--new`.
    #[arg(long, requires = "new", conflicts_with_all = ["target", "list", "sent"])]
    pub all: bool,
    /// The books sent to Folio: which are kept up to date, when they were
    /// last sent, and what is wrong.
    #[arg(
        long,
        conflicts_with_all = ["kb", "out", "folio", "kindle", "manifest", "keep", "no_keep"]
    )]
    pub sent: bool,
    /// The kb of the target or of the list. With `--new` it can be several,
    /// separated by commas.
    #[arg(long)]
    pub kb: Option<String>,
    /// Write the book to this file, into this folder under the name of the
    /// book, or to stdout with `-`.
    #[arg(
        short = 'o',
        long,
        value_name = "FILE",
        conflicts_with_all = ["folio", "kindle", "manifest", "keep", "no_keep"]
    )]
    pub out: Option<PathBuf>,
    /// Send the book to Folio (`[ebook]` in the daemon's kb.toml).
    #[arg(long, conflicts_with = "manifest")]
    pub folio: bool,
    /// Send the book to Folio and from there to the Kindle; `--folio`
    /// is implied.
    #[arg(long, conflicts_with = "manifest")]
    pub kindle: bool,
    /// With `--kindle`: the book leaves the Kindle by itself after so many
    /// days, 1 to 365, and stays in Folio. A book of `--new` has the days of
    /// `[ebook] new_kindle_days` without it.
    #[arg(
        long,
        value_name = "N",
        requires = "kindle",
        conflicts_with_all = ["out", "manifest", "sent"],
        value_parser = clap::value_parser!(u32)
            .range(i64::from(*KINDLE_DAYS.start())..=i64::from(*KINDLE_DAYS.end()))
    )]
    pub kindle_days: Option<u32>,
    /// Keep the book up to date: kb sends it again by itself when its
    /// documents have changed. With `--folio` or `--kindle`, or alone for a
    /// book that was sent before.
    #[arg(long, conflicts_with_all = ["no_keep", "manifest"])]
    pub keep: bool,
    /// No longer keep the book up to date.
    #[arg(long, conflicts_with = "manifest")]
    pub no_keep: bool,
    /// Print an `ebook.toml` to start from: the title, the author and the
    /// chapters as they are now.
    #[arg(long)]
    pub manifest: bool,
    /// Print the daemon's answer as JSON.
    #[arg(long, conflicts_with_all = ["out", "manifest"])]
    pub json: bool,
    #[arg(long)]
    pub daemon: Option<String>,
}

pub async fn run(args: EbookArgs, bearer: Option<&str>) -> Result<()> {
    // Before the book is made, not after.
    refuse_terminal(args.out.as_deref(), std::io::stdout().is_terminal())?;
    match go(&args, bearer).await {
        Err(e) => match e.downcast_ref::<Refused>() {
            Some(refused) if refused.problem.as_deref() == Some(NOTHING_NEW) => {
                eprintln!("{}", refused.detail);
                std::process::exit(EXIT_NOTHING_NEW)
            }
            _ => Err(e),
        },
        done => done,
    }
}

async fn go(args: &EbookArgs, bearer: Option<&str>) -> Result<()> {
    let daemon = args.daemon.as_deref();
    let client = client_with_timeout_and_bearer(TIMEOUT_SECS, bearer)?;
    let api = format!(
        "{}/api",
        daemon.unwrap_or(DEFAULT_DAEMON).trim_end_matches('/')
    );
    let show = |answer: &Value, text: String| -> Result<()> {
        if args.json {
            println!("{}", serde_json::to_string_pretty(answer)?);
        } else {
            print!("{text}");
        }
        Ok(())
    };
    if args.sent {
        let kept = send_json(client.get(format!("{api}/ebooks")), "sent books").await?;
        let text = render_kept(&kept);
        return show(&kept, text);
    }

    let keep = match (args.keep, args.no_keep) {
        (true, _) => Some(true),
        (_, true) => Some(false),
        _ => None,
    };
    let sends = args.folio || args.kindle;
    if let (Some(keep), false) = (keep, sends) {
        let key = key_of_sent(args, &client, &api, bearer).await?;
        let url = format!("{api}/ebooks/{}", encode_path_segment(&key));
        let request = client.patch(url).json(&json!({ "keep": keep }));
        let book = send_json(request, "keep the ebook up to date").await?;
        let text = format!(
            "{}: {}\n",
            text(&book, "title"),
            if keep {
                "kb sends it again when its documents change"
            } else {
                "kb no longer sends it by itself"
            }
        );
        return show(&book, text);
    }

    let subject = Subject::of(args, &client, &api, bearer).await?;
    if let Some(path) = &args.out {
        let answer = super::download::fetch(&client, &subject.url("")?, None).await?;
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
    if args.manifest {
        let text = super::download::fetch_bytes(&client, &subject.url("/manifest")?, None).await?;
        return super::write_stdout(&text);
    }
    if sends {
        let mut body = subject.body;
        body["kindle"] = json!(args.kindle);
        if let Some(days) = args.kindle_days {
            body["kindle_days"] = json!(days);
        }
        if let Some(keep) = keep {
            body["keep"] = json!(keep);
        }
        let request = client.post(format!("{}/send", subject.base)).json(&body);
        let sent = send_json(request, "send to Folio").await?;
        let text = render_sent(&sent);
        show(&sent, text)
    } else {
        let preview = send_json(client.get(subject.url("/plan")?), "ebook").await?;
        let text = render_plan(&preview, &subject.command);
        show(&preview, text)
    }
}

/// What the book is made from, in the words of the daemon and of this command.
struct Subject {
    /// The routes of the book start with it.
    base: String,
    query: Vec<(&'static str, String)>,
    /// The same for a send.
    body: Value,
    /// `kb ebook …`, to go on with.
    command: String,
}

impl Subject {
    async fn of(
        args: &EbookArgs,
        client: &reqwest::Client,
        api: &str,
        bearer: Option<&str>,
    ) -> Result<Self> {
        let mut command = "kb ebook ".to_string();
        let kb = args.kb.as_deref();
        let subject = if let Some(title) = &args.list {
            command.push_str(&format!("--list {}", sh_quote(title)));
            let lists = lists_called(title, kb, client, api).await?;
            Self {
                base: format!("{api}/ebook"),
                body: json!({ "list": lists }),
                query: lists.into_iter().map(|list| ("list", list)).collect(),
                command,
            }
        } else if let Some(days) = &args.new {
            command.push_str(&format!("--new {}", sh_quote(days)));
            let mut query = vec![("new", days.clone())];
            query.extend(kb.map(|kb| ("kb", kb.to_string())));
            if args.all {
                command.push_str(" --all");
                query.push(("all", "1".to_string()));
            }
            Self {
                base: format!("{api}/ebook"),
                body: json!({ "new": days, "kb": kb, "all": args.all }),
                query,
                command,
            }
        } else {
            let target = args.target.clone().unwrap_or_default();
            command.push_str(&sh_quote(&target));
            let kb = resolve_default_kb(kb, args.daemon.as_deref(), bearer).await?;
            Self {
                base: format!("{api}/kb/{}/ebook", encode_path_segment(&kb)),
                body: json!({ "target": target }),
                query: vec![("target", target)],
                command,
            }
        };
        Ok(match kb {
            Some(kb) => Self {
                command: format!("{} --kb {}", subject.command, sh_quote(kb)),
                ..subject
            },
            None => subject,
        })
    }

    fn url(&self, tail: &str) -> Result<String> {
        let url = format!("{}{tail}", self.base);
        let url = reqwest::Url::parse_with_params(&url, &self.query);
        Ok(url.with_context(|| self.base.clone())?.into())
    }
}

/// `<kb>/<id>` of every list with this title, or of the one with this id.
async fn lists_called(
    name: &str,
    kb: Option<&str>,
    client: &reqwest::Client,
    api: &str,
) -> Result<Vec<String>> {
    let index = send_json(client.get(format!("{api}/lists")), "list index").await?;
    let lists: Vec<&Value> = index["lists"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|list| kb.is_none_or(|kb| text(list, "kb") == kb))
        .collect();
    let wanted = name.to_lowercase();
    let found: Vec<String> = lists
        .iter()
        .filter(|l| text(l, "id") == name || text(l, "title").to_lowercase() == wanted)
        .map(|l| format!("{}/{}", text(l, "kb"), text(l, "id")))
        .collect();
    if found.is_empty() {
        let place = kb.map_or("any kb".to_string(), |kb| format!("kb {kb}"));
        let mut why = format!("no reading list {name:?} in {place}; the lists are:\n");
        for list in &lists {
            why.push_str(&format!(
                "  {}: {}\n",
                text(list, "kb"),
                text(list, "title")
            ));
        }
        if lists.is_empty() {
            why.push_str("  (none; make one with `kb list create <title>`)\n");
        }
        bail!(why)
    }
    Ok(found)
}

/// The key of a book that was sent. When its documents can no longer be a book
/// (a list that is gone, a broken `ebook.toml`) its name is enough: that is the
/// book somebody wants to stop.
async fn key_of_sent(
    args: &EbookArgs,
    client: &reqwest::Client,
    api: &str,
    bearer: Option<&str>,
) -> Result<String> {
    let planned = async {
        let mut subject = Subject::of(args, client, api, bearer).await?;
        // It is the same book with and without the filters, and they may leave
        // nothing of it by now.
        if args.new.is_some() && !args.all {
            subject.query.push(("all", "1".to_string()));
        }
        let preview = send_json(client.get(subject.url("/plan")?), "ebook").await?;
        anyhow::Ok((preview, subject.command))
    }
    .await;
    match planned {
        Ok((preview, _)) if preview["sent"].is_number() => {
            let key = text(&preview["plan"], "identifier");
            Ok(key.trim_start_matches("urn:uuid:").to_string())
        }
        Ok((_, command)) => {
            bail!("kb never sent this book to Folio; send it with `{command} --folio --keep`")
        }
        Err(e) => {
            let kept = send_json(client.get(format!("{api}/ebooks")), "sent books").await?;
            let name = args.target.as_deref().or(args.list.as_deref());
            name.and_then(|name| key_by_name(&kept, name, args.kb.as_deref()))
                .ok_or(e)
        }
    }
}

/// The only book with this title, or made from this path, in `kb` when one is
/// named.
fn key_by_name(kept: &Value, name: &str, kb: Option<&str>) -> Option<String> {
    let wanted = name.trim_matches('/').to_lowercase();
    let mut found = kept["books"].as_array()?.iter().filter(|book| {
        let label = text(book, "source_label").trim_matches('/').to_lowercase();
        let named = text(book, "title").to_lowercase() == wanted || label == wanted;
        named && kb.is_none_or(|kb| text(book, "kb") == kb)
    });
    let book = found.next()?;
    let only = found.next().is_none();
    only.then(|| text(book, "key").to_string())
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
fn render_plan(preview: &Value, again: &str) -> String {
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
    if let Some(sent) = preview["sent"].as_i64() {
        let kept = match preview["keep"].as_bool() {
            Some(true) => ", kept up to date",
            _ => "",
        };
        s.push_str(&format!("  sent      {}{kept}\n", when(sent)));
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

    s.push_str(&render_notes(plan));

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

/// The `notes` of an answer, nothing when it has none.
fn render_notes(of: &Value) -> String {
    let notes = of["notes"].as_array().into_iter().flatten();
    let lines: String = notes
        .filter_map(Value::as_str)
        .map(|note| format!("  - {note}\n"))
        .collect();
    if lines.is_empty() {
        return lines;
    }
    format!("\nnotes:\n{lines}")
}

/// What became of a send: the book, then its Kindle copy when one was asked
/// for, then where the book is, then what there is to know about it.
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
        if let Some(days) = sent["kindle"]["keep_days"].as_u64() {
            s.push_str(&format!(
                "{device}: the book leaves it after {days} {}, unless somebody makes a note in it\n",
                if days == 1 { "day" } else { "days" }
            ));
        }
    }
    s.push_str(&format!("{}\n", text(sent, "url")));
    if sent["keep"].as_bool().unwrap_or(false) {
        s.push_str("kb sends it again when its documents change\n");
    }
    s.push_str(&render_notes(sent));
    s
}

fn when(unix: i64) -> String {
    let time = chrono::DateTime::from_timestamp(unix, 0).unwrap_or_default();
    let time = time.with_timezone(&chrono::Local);
    time.format("%Y-%m-%d %H:%M").to_string()
}

/// The books that were sent, one block each.
fn render_kept(kept: &Value) -> String {
    let mut s = String::new();
    if let Some(lost) = kept["lost"].as_str() {
        s.push_str(&format!("{lost}\n\n"));
    }
    let books = kept["books"].as_array().map_or(&[][..], Vec::as_slice);
    if books.is_empty() {
        s.push_str("no book was sent to Folio yet; `kb ebook <target> --folio` sends one\n");
        return s;
    }
    for (i, book) in books.iter().enumerate() {
        if i > 0 {
            s.push('\n');
        }
        s.push_str(&format!("{}\n", text(book, "title")));
        let from = match book["kb"].as_str() {
            Some(kb) => format!("{kb}: {}", text(book, "source_label")),
            None => text(book, "source_label").to_string(),
        };
        let keep = if book["keep"].as_bool().unwrap_or(false) {
            "yes"
        } else {
            "no"
        };
        let sent = when(book["last_sent"].as_i64().unwrap_or(0));
        for (name, value) in [("from", from.as_str()), ("kept", keep), ("sent", &sent)] {
            s.push_str(&format!("  {name:<8}  {value}\n"));
        }
        let problem = &book["problem"];
        if let Some(why) = problem["text"].as_str() {
            let since = when(problem["since"].as_i64().unwrap_or(0));
            let next = if problem["person"].as_bool().unwrap_or(false) {
                "it waits for you"
            } else {
                "kb tries again by itself"
            };
            s.push_str(&format!("  problem   {why} (since {since}; {next})\n"));
        }
        let notes = book["notes"].as_u64().unwrap_or(0);
        if notes > 0 {
            s.push_str(&format!("  notes     {notes} came back as comments\n"));
        }
        s.push_str(&format!("  {}\n", text(book, "url")));
    }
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
            render_plan(&preview(true), "kb ebook 'storie/il faro' --kb libri"),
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
        let text = render_plan(&preview(false), "kb ebook faro");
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
        let again = sent(
            "created",
            json!({ "status": "queued", "device": device, "keep_days": 14 }),
        );
        assert!(
            again.contains("Kindle di Egon: the book leaves it after 14 days"),
            "{again}"
        );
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
        for flag in ["--json", "--manifest"] {
            let typed = ["kb", "ebook", "storie/il faro/", "--kb", "libri", flag];
            let cli = <crate::Cli as clap::Parser>::try_parse_from(
                typed.into_iter().chain(["--daemon", &url]),
            );
            let crate::Cmd::Ebook(args) = cli.unwrap().cmd else {
                panic!("not an ebook");
            };
            run(args, None).await.unwrap();
        }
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
