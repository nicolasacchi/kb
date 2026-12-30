//! The grammar of references: what somebody pastes to open a thing, and what a
//! search prints so that the thing can be opened again.
//!
//! | A reference to | As it is printed | Also read |
//! |---|---|---|
//! | a document or memory | `notes/3f2a9c01b7de#restore` | the id alone, `kb:` or `mem:` before it, the address of its own page (`<kb>--<id>.…`) |
//! | a file by its name | `plan.html`, `/a/notes/ops/plan.html?sec=restore` | the full address, a path, a dated name without its ending |
//! | a conversation, or one message of it | `<session id>#t-3f9c01b7de2a` | `session:`, `session://<id>`, `/sessions/<id>`, `/replay/<kb>/<id>` |
//! | the beginning of a conversation's id | `019a3f2c-7d` | `session:` |
//! | an open terminal | `/terminals/<id>` | `/term/<id>`, `/sessions?term=<id>` |
//! | a post on a board | `slate:notes#968` | `notes#968`, `/slates/notes?post=968` |
//!
//! [`parse`] only reads the text. It opens nothing and asks nothing, whatever
//! host an address names; the host is not even looked at. Whether the thing
//! exists here is the question of `POST /api/lookup`. What is only words is no
//! reference. `tests/fixtures/search-asks.json` pins the forms for the page and
//! the command.
//!
//! One board has one row of numbers, also across its archives, so a post needs
//! no generation.

use std::fmt;

use crate::slate::SlateSlug;
use crate::strutil::percent_decode;
use crate::types::KbName;

/// The longest text that is looked at.
pub const MAX_CHARS: usize = 2048;

/// The endings that make a name of several words a file name. In one word any
/// ending will do.
pub const ENDINGS: [&str; 6] = ["html", "htm", "md", "markdown", "pdf", "txt"];

/// The first part of every page address that is read here.
const PAGES: [&str; 6] = ["a", "sessions", "replay", "terminals", "term", "slates"];

/// The fewest signs of a session id that are taken for one.
const MIN_BEGINNING: usize = 8;

/// What a text refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FoundRef {
    /// A document or memory by its id. `kb`: the corpus, when it was named; ids
    /// are the same in two corpora that hold the same path.
    Document {
        kb: Option<KbName>,
        id: String,
        section: Option<String>,
    },
    /// A document by its path in the corpus `kb`, or by a name or path alone.
    File {
        kb: Option<KbName>,
        path: String,
        section: Option<String>,
    },
    /// A conversation. `turn`: one message, as the session page names it.
    Conversation { id: String, turn: Option<String> },
    /// The beginning of a session id. Many conversations can share it.
    ConversationStart { start: String },
    /// A terminal by its address.
    Terminal { id: String },
    /// A post by its number on its board.
    Post { board: SlateSlug, seq: u64 },
}

impl FoundRef {
    /// What it is, in the words of the shared file.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Document { .. } => "document",
            Self::File { .. } => "file",
            Self::Conversation { .. } => "conversation",
            Self::ConversationStart { .. } => "conversation_start",
            Self::Terminal { .. } => "terminal",
            Self::Post { .. } => "post",
        }
    }
}

/// What `text` refers to; `None` for plain words.
pub fn parse(text: &str) -> Option<FoundRef> {
    let text = text.trim();
    if text.chars().count() > MAX_CHARS || text.chars().any(char::is_control) {
        return None;
    }
    let text = unwrapped(text);
    if text.is_empty() {
        return None;
    }
    if let Some((scheme, rest)) = text.split_once("://") {
        // omp's own address of a conversation.
        if scheme == "session" {
            return named_conversation(rest);
        }
        let web = scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http");
        return if web { of_address(rest) } else { None };
    }
    if let Some(page) = text.strip_prefix('/') {
        let first = page.split(['/', '?', '#']).next().unwrap_or_default();
        return of_page(text).or_else(|| {
            // A path on the disk also begins like this.
            let ours = first.is_empty() || PAGES.contains(&first);
            if ours {
                None
            } else {
                file(text)
            }
        });
    }
    prefixed(text)
        .or_else(|| document(text))
        .or_else(|| post(text))
        .or_else(|| bare_conversation(text))
        .or_else(|| file(text))
}

/// Without the quotes or angle brackets around it.
fn unwrapped(text: &str) -> &str {
    for (open, close) in [('"', '"'), ('\'', '\''), ('`', '`'), ('<', '>')] {
        let inner = text.strip_prefix(open).and_then(|t| t.strip_suffix(close));
        if let Some(inner) = inner {
            return unwrapped(inner.trim());
        }
    }
    text
}

/// The typed forms of a board's references, and `slate:`.
fn prefixed(text: &str) -> Option<FoundRef> {
    let (prefix, rest) = text.split_once(':')?;
    match prefix {
        "kb" | "mem" => document(rest),
        "slate" => post(rest),
        "session" => named_conversation(rest),
        _ => None,
    }
}

/// `[<kb>/]<id>[#<section>]`.
fn document(text: &str) -> Option<FoundRef> {
    let (name, section) = match text.split_once('#') {
        Some((name, section)) => (name, Some(section_of(section)?)),
        None => (text, None),
    };
    let (kb, id) = match name.split_once('/') {
        Some((kb, id)) => (Some(KbName::new(kb).ok()?), id),
        None => (None, name),
    };
    is_document_id(id).then(|| FoundRef::Document {
        kb,
        id: id.to_string(),
        section,
    })
}

fn section_of(raw: &str) -> Option<String> {
    // `:~:` is the browser's own way to mark words, not the name of a section.
    let ok = !raw.is_empty() && !raw.contains(char::is_whitespace) && !raw.starts_with(":~:");
    ok.then(|| percent_decode(raw))
}

fn is_document_id(s: &str) -> bool {
    s.len() == 12 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `<board>#<number>`.
fn post(text: &str) -> Option<FoundRef> {
    let (board, seq) = text.split_once('#')?;
    post_of(board, seq)
}

fn post_of(board: &str, seq: &str) -> Option<FoundRef> {
    // `parse` alone would also take "+7".
    if !seq.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let seq = seq.parse::<u64>().ok().filter(|n| *n > 0)?;
    let board = SlateSlug::new(board).ok()?;
    Some(FoundRef::Post { board, seq })
}

/// `t-` and the turn's own signs, as `turnOfHash` of the web reads it.
fn is_turn(s: &str) -> bool {
    s.strip_prefix("t-").is_some_and(|t| {
        (1..=64).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn with_turn(text: &str) -> (&str, Option<&str>) {
    match text.split_once('#') {
        Some((id, turn)) if is_turn(turn) => (id, Some(turn)),
        _ => (text, None),
    }
}

/// What follows `session:`.
fn named_conversation(text: &str) -> Option<FoundRef> {
    let (id, turn) = with_turn(text);
    conversation(id, turn)
}

/// A conversation that is named as one, so any id will do.
fn conversation(id: &str, turn: Option<&str>) -> Option<FoundRef> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    if !ok {
        return None;
    }
    if turn.is_none() && is_beginning(id) {
        let start = id.to_ascii_lowercase();
        return Some(FoundRef::ConversationStart { start });
    }
    let id = if is_uuid(id) {
        id.to_ascii_lowercase()
    } else {
        id.to_string()
    };
    let turn = turn.map(str::to_string);
    Some(FoundRef::Conversation { id, turn })
}

/// A session id that shows by itself that it is one.
fn bare_conversation(text: &str) -> Option<FoundRef> {
    let (id, turn) = with_turn(text);
    (shows_itself(id, turn.is_some()) || (turn.is_none() && is_beginning(id)))
        .then(|| conversation(id, turn))
        .flatten()
}

fn shows_itself(id: &str, has_turn: bool) -> bool {
    let named = id.strip_prefix("ses_").is_some_and(|rest| rest.len() >= 8);
    is_uuid(id) || named || (has_turn && id.len() >= MIN_BEGINNING && !is_document_id(id))
}

/// Whether `s` is written like the first signs of a UUID.
fn follows_uuid(s: &str) -> bool {
    s.len() <= 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36 && follows_uuid(s)
}

/// With a digit in it: "feedface" is a word.
fn is_beginning(s: &str) -> bool {
    (MIN_BEGINNING..36).contains(&s.len())
        && follows_uuid(s)
        && s.bytes().any(|b| b.is_ascii_digit())
}

/// A file name or path, or a name like `2026-08-search-review`.
fn file(text: &str) -> Option<FoundRef> {
    let name = text.rsplit(['/', '\\']).next()?;
    let one_word = !text.contains(char::is_whitespace);
    let ending = name.rsplit_once('.').is_some_and(|(stem, ending)| {
        let short = (2..=8).contains(&ending.len())
            && ending.bytes().all(|b| b.is_ascii_alphanumeric())
            && ending.bytes().any(|b| b.is_ascii_alphabetic());
        let known = ENDINGS.iter().any(|e| ending.eq_ignore_ascii_case(e));
        !stem.trim().is_empty()
            && !stem.ends_with(char::is_whitespace)
            && short
            && (one_word || known)
    });
    (ending || is_joined_name(text)).then(|| FoundRef::File {
        kb: None,
        path: text.to_string(),
        section: None,
    })
}

/// Three parts or more, joined by `-` or `_`: nobody types that as words.
pub fn is_joined_name(s: &str) -> bool {
    s.split(['-', '_']).count() >= 3
        && s.split(['-', '_'])
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// An address without its scheme.
fn of_address(rest: &str) -> Option<FoundRef> {
    let at = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, page) = rest.split_at(at);
    // The page of one document has a host of its own, `<kb>--<id>`. The name of
    // the corpus is written there with other signs, so only the id is taken.
    let label = host.split('.').next().unwrap_or_default();
    let id = label.rsplit_once("--").map(|(_, id)| id);
    if let Some(id) = id.filter(|id| is_document_id(id)) {
        return Some(FoundRef::Document {
            kb: None,
            id: id.to_string(),
            section: None,
        });
    }
    of_page(page)
}

/// A page of the web app: path, query and fragment.
fn of_page(page: &str) -> Option<FoundRef> {
    let (page, fragment) = page.split_once('#').unwrap_or((page, ""));
    let (path, query) = page.split_once('?').unwrap_or((page, ""));
    let param = |name: &str| {
        query
            .split('&')
            .filter_map(|p| p.split_once('='))
            .find(|(k, v)| *k == name && !v.is_empty())
            .map(|(_, v)| percent_decode(&v.replace('+', " ")))
    };
    let parts: Vec<String> = path
        .split('/')
        .filter(|p| !p.is_empty())
        .map(percent_decode)
        .collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let turn = is_turn(fragment).then_some(fragment);
    match parts.as_slice() {
        ["a", kb, rel @ ..] => {
            let kb = KbName::new(*kb).ok()?;
            // A slash inside a part was written `%2F`; it could hide a "..".
            let bad = |p: &&str| matches!(*p, "." | "..") || p.contains('/');
            if rel.is_empty() || rel.iter().any(bad) {
                return None;
            }
            let section = param("sec").or_else(|| section_of(fragment));
            Some(match rel {
                [id] if is_document_id(id) => FoundRef::Document {
                    kb: Some(kb),
                    id: id.to_string(),
                    section,
                },
                _ => FoundRef::File {
                    kb: Some(kb),
                    path: rel.join("/"),
                    section,
                },
            })
        }
        ["sessions", id] | ["replay", _, id] => conversation(id, turn),
        ["terminals" | "term", id] => terminal(id),
        ["slates", board] => post_of(board, &param("post")?),
        // The addresses of the pages that were here before.
        ["sessions"] | [] => param("term")
            .and_then(|id| terminal(&id))
            .or_else(|| param("focus").and_then(|id| conversation(&id, None))),
        _ => None,
    }
}

/// The grammar of a terminal's address in the web (`lib/termId.ts`).
fn terminal(id: &str) -> Option<FoundRef> {
    let ok = (1..=32).contains(&id.len())
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    ok.then(|| FoundRef::Terminal { id: id.to_string() })
}

/// The printed form, which [`parse`] reads back as the same thing.
impl fmt::Display for FoundRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Document { kb, id, section } => {
                if let Some(kb) = kb {
                    write!(f, "{kb}/")?;
                }
                f.write_str(id)?;
                match section {
                    Some(s) => write!(f, "#{}", encoded(s)),
                    None => Ok(()),
                }
            }
            Self::File {
                kb: Some(kb),
                path,
                section,
            } => {
                write!(f, "/a/{kb}")?;
                for part in path.split('/') {
                    write!(f, "/{}", encoded(part))?;
                }
                match section {
                    Some(s) => write!(f, "?sec={}", encoded(s)),
                    None => Ok(()),
                }
            }
            Self::File { kb: None, path, .. } => f.write_str(path),
            Self::Conversation { id, turn } => {
                if !shows_itself(id, turn.is_some()) {
                    f.write_str("session:")?;
                }
                f.write_str(id)?;
                match turn {
                    Some(turn) => write!(f, "#{turn}"),
                    None => Ok(()),
                }
            }
            Self::ConversationStart { start } => f.write_str(start),
            Self::Terminal { id } => write!(f, "/terminals/{id}"),
            Self::Post { board, seq } => write!(f, "slate:{board}#{seq}"),
        }
    }
}

/// As `encodeURIComponent` writes it.
fn encoded(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const UUID: &str = "0b1b1b1b-2222-3333-4444-555555555555";

    fn read(text: &str) -> FoundRef {
        parse(text).unwrap_or_else(|| panic!("no reference: {text}"))
    }

    /// The file the page and the command are held to as well.
    #[test]
    fn every_form_of_the_shared_file_goes_to_text_and_back() {
        let shared: Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/search-asks.json")).unwrap();
        let rows = shared["pasted"].as_array().unwrap();
        let mut kinds = std::collections::BTreeSet::new();
        for row in rows {
            let text = row["text"].as_str().unwrap();
            let found = parse(text);
            assert_eq!(
                found.as_ref().map(|r| r.kind()),
                row["kind"].as_str(),
                "{text}"
            );
            let printed = found.as_ref().map(|r| r.to_string());
            assert_eq!(printed.as_deref(), row["ref"].as_str(), "{text}");
            if let Some(found) = found {
                assert_eq!(read(&found.to_string()), found, "{text}");
                kinds.insert(found.kind());
            }
        }
        assert_eq!(kinds.len(), 6, "{kinds:?}");
        assert!(rows.iter().any(|r| r["kind"].is_null()));
    }

    #[test]
    fn a_reference_is_read_with_all_its_parts() {
        assert_eq!(
            read("https://kb.example.com/a/notes/ops%20notes/pi%C3%B9.html?p=2&sec=from%20backup"),
            FoundRef::File {
                kb: Some(KbName::new("notes").unwrap()),
                path: "ops notes/più.html".to_string(),
                section: Some("from backup".to_string()),
            }
        );
        assert_eq!(
            read("notes/3f2a9c01b7de#from%20backup"),
            FoundRef::Document {
                kb: Some(KbName::new("notes").unwrap()),
                id: "3f2a9c01b7de".to_string(),
                section: Some("from backup".to_string()),
            }
        );
        assert_eq!(
            read(&format!("/sessions/{UUID}#t-3f9c01b7de2a")),
            FoundRef::Conversation {
                id: UUID.to_string(),
                turn: Some("t-3f9c01b7de2a".to_string()),
            }
        );
        assert_eq!(
            read("notes#968"),
            FoundRef::Post {
                board: SlateSlug::new("notes").unwrap(),
                seq: 968,
            }
        );
    }

    #[test]
    fn an_id_that_does_not_show_itself_says_that_it_is_a_session() {
        for (text, printed) in [
            ("/sessions/build_7", "session:build_7"),
            ("session:3f2a9c01b7de", "session:3f2a9c01b7de"),
            ("/sessions/3f2a9c01b7de#t-1", "session:3f2a9c01b7de#t-1"),
            ("session:build_seven#t-1", "build_seven#t-1"),
        ] {
            let found = read(text);
            assert_eq!(found.kind(), "conversation", "{text}");
            assert_eq!(found.to_string(), printed);
            assert_eq!(read(printed), found);
        }
    }

    #[test]
    fn a_path_cannot_climb_and_a_wrong_part_is_no_reference() {
        for text in [
            "/a/notes/../other/x.html",
            "/a/notes/%2E%2E/x.html",
            "/a/notes/..%2F..%2Fx.html",
            "session://",
            "session://a/b",
            "/a/notes/",
            "/a/No%20Name/x.html",
            "/slates/notes?post=0",
            "/slates/notes",
            "https://example.com/sessions/a%2Fb",
            "notes#0",
            "notes#+7",
            "ftp://example.com/a/notes/x.html",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
        assert_eq!(parse(&"a".repeat(MAX_CHARS + 1)), None);
    }
}
