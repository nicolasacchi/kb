//! Comments through a reader link: the one write the reader surface has.
//!
//! The reader (`routes::reader`) is read-only by construction EXCEPT for a
//! token that carries the comments grant, in a corpus `[reader]
//! comment_corpora` allows. This module holds the pure parts of that write
//! (origin check, text cleaning, the stored body, the display mapping) and
//! the single store append ([`save`]). `routes::reader::serve` keeps the
//! orchestration and the gate order.
//!
//! WHAT A WRITE TOUCHES. Exactly one append to the same per-artifact review
//! sidecar the SPA and `kb comments` use, under the same per-kb review lock
//! (invariant #6), followed by the same `comments.updated` and
//! `history.recorded` events. The comment is a document-level (`Anchor::File`)
//! comment by `Author::You`, attributed to `<label-slug>@reader`
//! ([`kb_core::reader_tokens::reader_user`]) and tagged `reader-link`, so a
//! comment that came through a shared link is never mistaken for the
//! operator's own.
//!
//! The text is stored as TEXT. Nothing here interprets it as HTML; the one
//! active construct a Markdown renderer could act on, a remote image, is
//! neutralised before it is stored ([`neutralise`]).
//!
//! LOGGING. Callers log token ids and comment ids, never the text, the
//! quote, the cookie, or the value of a refused `Origin`.

use crate::middleware::split_host_port;
use crate::routes::reader_render::{CommentView, CommentsView, FormView, ReplyView};
use crate::state::{KbContext, KbHandles};
use axum::http::{header, HeaderMap};
use chrono::Utc;
use kb_core::reader_html;
use kb_core::reader_tokens::{self, TokenRecord};
use kb_core::review::{
    self, Anchor, Author, Comment, CommentStatus, NewComment, ReviewFile, Visibility,
};
use kb_core::scrub::OutboundCache;
use kb_core::types::KbName;

pub const MAX_COMMENT_CHARS: usize = 4000;
pub const MAX_QUOTE_CHARS: usize = 500;
/// 4000 + 500 characters of 4-byte UTF-8, percent-encoded, plus field names:
/// never rejects a valid form.
pub const MAX_FORM_BYTES: usize = 64 * 1024;
pub const BODY_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);
pub const DUPLICATE_WINDOW_SECS: i64 = 600;
pub const MAX_OPEN_READER_COMMENTS_PER_DOC: usize = 100;

/// Most comments rendered per list (open, resolved).
const MAX_SHOWN: usize = 100;
/// Longest body shown, in characters.
const MAX_SHOWN_BODY: usize = 6000;
/// Longest anchor snippet shown as a quote, in characters.
const MAX_SHOWN_SNIPPET: usize = 300;

/// The `Origin` / `Sec-Fetch-Site` half of the POST gate.
///
/// `Sec-Fetch-Site`, when present, must be exactly `same-origin` (Chromium 76
/// and later send it; the Kindle's older one does not, and then this half is
/// silent). `Origin`: absent is accepted (a non-browser client that holds the
/// token); the literal `null` is accepted (what a `no-referrer` page sends);
/// otherwise it must be `http://` or `https://` plus a host that is the reader
/// hostname (any port). More than one `Origin`, a non-ASCII value or anything
/// else is refused. The `Host` needs no check here: the reader only runs when
/// the effective Host is the reader hostname.
///
/// A page that `[reader] frame_ancestors` lets frame the reader needs no
/// entry here: the form inside the frame is posted by the reader's own page,
/// so it carries these same values, never the framing page's origin.
///
/// This is a second line, not the credential: the token in the path is.
pub fn post_origin_ok(headers: &HeaderMap, reader_hostname: &str) -> bool {
    let mut sfs = headers.get_all("sec-fetch-site").iter();
    if let Some(v) = sfs.next() {
        if sfs.next().is_some() || v.as_bytes() != b"same-origin" {
            return false;
        }
    }
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let Some(first) = origins.next() else {
        return true;
    };
    if origins.next().is_some() {
        return false;
    }
    let Ok(origin) = first.to_str() else {
        return false;
    };
    if origin == "null" {
        return true;
    }
    let Some(rest) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    if rest.is_empty()
        || rest
            .chars()
            .any(|c| matches!(c, '/' | '@' | '?' | '#' | '\\') || c.is_whitespace())
    {
        return false;
    }
    split_host_port(rest).is_some_and(|(label, _port)| label == reader_hostname)
}

/// `Content-Type` is a urlencoded form (parameters allowed, any case).
pub fn is_form_content_type(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.trim_start()
                .to_ascii_lowercase()
                .starts_with("application/x-www-form-urlencoded")
        })
}

/// Normalise a comment text: line endings to `\n`, tab to a space, every
/// other control character (NUL included) and every invisible format
/// character of `kb_core::invisible` (zero-width, bidi, tag block, soft
/// hyphen, variation selectors, fillers) dropped, U+2028/U+2029 turned into a
/// newline, trimmed, three or more newlines collapsed to two.
pub fn clean_text(raw: &str) -> String {
    let unified = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(unified.len());
    for c in unified.chars() {
        match c {
            '\n' => out.push('\n'),
            '\t' => out.push(' '),
            '\u{2028}' | '\u{2029}' => out.push('\n'),
            c if c.is_control() || kb_core::invisible::is_format_char(c) => {}
            c => out.push(c),
        }
    }
    let mut collapsed = String::with_capacity(out.len());
    let mut nl = 0usize;
    for c in out.trim().chars() {
        if c == '\n' {
            nl += 1;
            if nl <= 2 {
                collapsed.push(c);
            }
        } else {
            nl = 0;
            collapsed.push(c);
        }
    }
    collapsed
}

/// Normalise a quoted passage: as [`clean_text`], then every whitespace run
/// (newlines included) to a single space.
pub fn clean_quote(raw: &str) -> String {
    clean_text(raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// `![` becomes `!\[`, so the SPA's Markdown renderer cannot be made to fetch
/// a remote image chosen by a link holder. Nothing else is touched: `<b>`
/// stays the three characters `<b>` in the store.
pub fn neutralise(s: &str) -> String {
    s.replace("![", "!\\[")
}

/// The body that is stored: the text, with the quoted passage (when given) as
/// a leading Markdown blockquote.
pub fn compose_body(text: &str, quote: &str) -> String {
    let text = neutralise(text);
    if quote.is_empty() {
        text
    } else {
        format!("> {}\n\n{text}", neutralise(quote))
    }
}

/// A validated submission: cleaned text and cleaned quote.
#[derive(Debug, PartialEq, Eq)]
pub struct Submission {
    pub text: String,
    pub quote: String,
}

/// Parse and validate a form body. `Err` carries the message shown to the
/// (granted) caller with the cleaned values to put back in the form.
pub fn parse_form(body: &[u8]) -> (Submission, Option<String>) {
    let mut text: Option<String> = None;
    let mut quote: Option<String> = None;
    for (k, v) in form_urlencoded::parse(body) {
        match &*k {
            "text" if text.is_none() => text = Some(v.into_owned()),
            "quote" if quote.is_none() => quote = Some(v.into_owned()),
            _ => {}
        }
    }
    let sub = Submission {
        text: clean_text(&text.unwrap_or_default()),
        quote: clean_quote(&quote.unwrap_or_default()),
    };
    let nt = sub.text.chars().count();
    let nq = sub.quote.chars().count();
    let err = if sub.text.is_empty() {
        Some("Write a comment before sending.".to_string())
    } else if nt > MAX_COMMENT_CHARS {
        Some(format!(
            "That comment is too long: {nt} characters, the limit is {MAX_COMMENT_CHARS}."
        ))
    } else if nq > MAX_QUOTE_CHARS {
        Some(format!(
            "That passage is too long: {nq} characters, the limit is {MAX_QUOTE_CHARS}."
        ))
    } else {
        None
    };
    (sub, err)
}

/// Is `c` a repeat of what `user` just posted (same user, same body, within
/// the duplicate window)? A double tap on a slow screen must not post twice.
pub fn is_duplicate(c: &Comment, user: &str, body: &str, now: chrono::DateTime<Utc>) -> bool {
    c.user.as_deref() == Some(user)
        && c.body == body
        && (now - c.created_at).num_seconds().abs() <= DUPLICATE_WINDOW_SECS
}

/// `^c_[0-9a-f]{8,16}$`
pub fn sent_id_ok(s: &str) -> bool {
    s.strip_prefix("c_").is_some_and(|h| {
        (8..=16).contains(&h.len())
            && h.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}

/// What happened to a save.
#[derive(Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    Created(String),
    /// A repeat of a comment just posted: the existing comment's id.
    Duplicate(String),
    /// The per-document cap of open reader-link comments is reached.
    Capped,
    /// The token's hourly budget is spent; seconds until it frees up.
    Budget(u64),
    Failed,
}

/// A comment written to the sidecar, with what the post-write events need.
pub struct Appended {
    created_id: String,
    pre: Vec<u8>,
    file: ReviewFile,
    user: String,
}

/// Append one comment to the document's review sidecar, under the per-kb
/// review lock. Every refusal is returned as the [`SaveOutcome`] and nothing
/// is written; `consume_budget` is called only when a NEW comment will be
/// written (a duplicate and a cap refusal spend nothing).
pub async fn append(
    state: &KbHandles,
    kb_name: &KbName,
    id: &str,
    title: &str,
    rec: &TokenRecord,
    body: String,
    consume_budget: impl FnOnce() -> Result<(), u64>,
) -> Result<Appended, SaveOutcome> {
    let user = reader_tokens::reader_user(&rec.label, &rec.id);
    let path = state.paths.kb_review_file(kb_name, id);
    let lock = state.review_lock_for(kb_name);
    let _guard = lock.lock().await;
    let mut file = match review::load(&path) {
        Ok(Some(f)) => f,
        Ok(None) => ReviewFile::empty_skeleton(kb_name, id, title),
        Err(e) => {
            tracing::warn!(target: "kb_server::reader", kb = %kb_name, doc = %id, error = %e, "reader comment: review file unreadable");
            return Err(SaveOutcome::Failed);
        }
    };
    let pre = crate::routes::comments::public_fingerprint(&file);
    let now = Utc::now();
    if let Some(dup) = file
        .comments
        .iter()
        .find(|c| !c.is_private() && is_duplicate(c, &user, &body, now))
    {
        return Err(SaveOutcome::Duplicate(dup.id.clone()));
    }
    let open_from_links = file
        .comments
        .iter()
        .filter(|c| {
            c.is_open()
                && !c.is_private()
                && c.user.as_deref().is_some_and(reader_tokens::is_reader_user)
        })
        .count();
    if open_from_links >= MAX_OPEN_READER_COMMENTS_PER_DOC {
        return Err(SaveOutcome::Capped);
    }
    if let Err(retry) = consume_budget() {
        return Err(SaveOutcome::Budget(retry));
    }
    let tags =
        match review::normalize_comment_tags(&[reader_tokens::READER_COMMENT_TAG.to_string()]) {
            Ok(t) => t,
            Err(_) => return Err(SaveOutcome::Failed),
        };
    let created = file
        .add_comment(NewComment {
            file: id.to_string(),
            file_label: "main".to_string(),
            anchor: Anchor::File,
            author: Author::You,
            body,
            choices: vec![],
            attachments: vec![],
            user: Some(user.clone()),
            tags,
            private: false,
        })
        .clone();
    if let Err(e) = review::save_atomic(&path, &file, None) {
        tracing::warn!(target: "kb_server::reader", kb = %kb_name, doc = %id, error = %e, "reader comment: could not save");
        return Err(SaveOutcome::Failed);
    }
    Ok(Appended {
        created_id: created.id,
        pre,
        file,
        user,
    })
}

/// [`append`], then the same events `POST .../comments` emits (the review
/// lock is released first, as there).
pub async fn save(
    state: &KbHandles,
    ctx: &KbContext,
    id: &str,
    title: &str,
    rec: &TokenRecord,
    body: String,
    consume_budget: impl FnOnce() -> Result<(), u64>,
) -> SaveOutcome {
    let kb_name: &KbName = &ctx.kb_name;
    let done = match append(state, kb_name, id, title, rec, body, consume_budget).await {
        Ok(d) => d,
        Err(outcome) => return outcome,
    };
    crate::routes::comments::emit_updated_gated(
        state,
        kb_name,
        id,
        &done.pre,
        &done.file,
        Some(&done.user),
    );
    crate::routes::comments::record_comment_history(ctx, kb_name, id, &done.created_id, &done.user)
        .await;
    SaveOutcome::Created(done.created_id)
}

fn cap_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Leading `>` lines of a body, lifted out as a quote: `(quote, rest)`.
/// Stops at the first line that does not start with `>`; the prefix and one
/// following space are stripped and the lines are joined with a space.
pub fn lift_quote(body: &str) -> (Option<String>, String) {
    let mut quoted: Vec<String> = Vec::new();
    let mut rest_start = 0usize;
    for line in body.split_inclusive('\n') {
        let t = line.trim_end_matches(['\n', '\r']);
        if let Some(q) = t.strip_prefix('>') {
            quoted.push(q.strip_prefix(' ').unwrap_or(q).trim().to_string());
            rest_start += line.len();
        } else {
            break;
        }
    }
    if quoted.is_empty() {
        return (None, body.to_string());
    }
    let rest = body[rest_start..]
        .trim_start_matches(['\n', '\r'])
        .to_string();
    let quote = quoted
        .into_iter()
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    ((!quote.is_empty()).then_some(quote), rest)
}

/// The label shown for the author of a comment or reply. Role labels only:
/// no stored user name of anybody else (operator SSO name, another link's
/// label) ever reaches a link holder.
pub fn who_label(user: Option<&str>, author: Author, own_user: &str) -> String {
    if user == Some(own_user) {
        "You".to_string()
    } else if author == Author::Claude {
        "Claude".to_string()
    } else if user.is_some_and(kb_core::reader_tokens::is_reader_user) {
        "Another reader".to_string()
    } else {
        "Reviewer".to_string()
    }
}

/// Undo [`neutralise`] for display only: the page shows escaped text, so
/// nothing is fetched, and the writer sees what they typed.
fn unneutralise(s: &str) -> String {
    s.replace("!\\[", "![")
}

fn shown_body(raw: &str, rules: Option<&OutboundCache>) -> String {
    let red = reader_html::redact_text(&unneutralise(raw), rules);
    if red.chars().count() > MAX_SHOWN_BODY {
        format!("{} [...]", cap_chars(&red, MAX_SHOWN_BODY))
    } else {
        red
    }
}

fn comment_view(c: &Comment, own_user: &str, rules: Option<&OutboundCache>) -> CommentView {
    let (anchor_quote, on) = match &c.anchor {
        Anchor::Chapter { path } => (None, Some(path.clone())),
        Anchor::Selection { snippet, .. } => (Some(snippet.clone()), None),
        Anchor::Section { snippet, .. } => (snippet.clone(), None),
        Anchor::File => (None, None),
    };
    // Redact first, cut second: a secret straddling the cap would otherwise be
    // cut in half and no longer match its rule.
    let anchor_quote = anchor_quote
        .map(|s| {
            cap_chars(
                &reader_html::redact_text(&unneutralise(&s), rules),
                MAX_SHOWN_SNIPPET,
            )
        })
        .filter(|s| !s.trim().is_empty());
    let (lifted, body) = if anchor_quote.is_some() {
        (None, c.body.clone())
    } else {
        lift_quote(&c.body)
    };
    CommentView {
        id: c.id.clone(),
        who: reader_html::redact_text(&who_label(c.user.as_deref(), c.author, own_user), rules),
        date: c.created_at.format("%Y-%m-%d").to_string(),
        on: on.map(|o| reader_html::redact_text(&o, rules)),
        quote: anchor_quote
            .or_else(|| lifted.map(|q| reader_html::redact_text(&unneutralise(&q), rules))),
        body: shown_body(&body, rules),
        replies: c
            .replies
            .iter()
            .map(|r| {
                let (q, b) = lift_quote(&r.body);
                ReplyView {
                    who: reader_html::redact_text(
                        &who_label(r.user.as_deref(), r.author, own_user),
                        rules,
                    ),
                    date: r.created_at.format("%Y-%m-%d").to_string(),
                    quote: q.map(|q| reader_html::redact_text(&unneutralise(&q), rules)),
                    body: shown_body(&b, rules),
                }
            })
            .collect(),
        attachments: c.attachments.len(),
    }
}

/// The comments section as the reader shows it. Public comments ONLY: a
/// private note never reaches a reader link.
pub fn build_view(
    file: &ReviewFile,
    own_user: &str,
    rules: Option<&OutboundCache>,
    sent: Option<&str>,
    action: String,
    form: FormView,
) -> CommentsView {
    let visible = file.visible(Visibility::Public);
    let sent_ok = sent.is_some_and(|sid| {
        sent_id_ok(sid)
            && visible
                .iter()
                .any(|c| c.id == sid && c.user.as_deref() == Some(own_user))
    });
    let mut v = CommentsView {
        sent: if sent_ok {
            sent.map(str::to_string)
        } else {
            None
        },
        as_user: own_user.to_string(),
        action,
        form,
        ..Default::default()
    };
    for c in visible {
        if c.status == CommentStatus::Open {
            v.open_count += 1;
        }
        let list = match c.status {
            CommentStatus::Open => &mut v.open,
            CommentStatus::Resolved => &mut v.resolved,
        };
        if list.len() >= MAX_SHOWN {
            v.more += 1;
        } else {
            list.push(comment_view(c, own_user, rules));
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn hdrs(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        h
    }

    #[test]
    fn origin_gate_table() {
        let host = "reader.example.com";
        let ok = |p: &[(&str, &str)]| post_origin_ok(&hdrs(p), host);
        assert!(ok(&[]));
        assert!(ok(&[("origin", "null")]));
        assert!(ok(&[("origin", "https://reader.example.com")]));
        assert!(ok(&[("origin", "https://reader.example.com:8443")]));
        assert!(ok(&[("origin", "http://reader.example.com")]));
        assert!(ok(&[("origin", "https://READER.example.com")]));
        assert!(!ok(&[("origin", "https://evil.example")]));
        assert!(!ok(&[(
            "origin",
            "https://reader.example.com.evil.example"
        )]));
        assert!(!ok(&[(
            "origin",
            "https://reader.example.com@evil.example"
        )]));
        assert!(!ok(&[("origin", "https://reader.example.com/x")]));
        assert!(!ok(&[("origin", "ftp://reader.example.com")]));
        assert!(!ok(&[("origin", "")]));
        assert!(!ok(&[
            ("origin", "https://reader.example.com"),
            ("origin", "null")
        ]));
        assert!(ok(&[("sec-fetch-site", "same-origin")]));
        assert!(ok(&[("sec-fetch-site", "same-origin"), ("origin", "null")]));
        for bad in ["cross-site", "same-site", "none", "", "Same-Origin"] {
            assert!(!ok(&[("sec-fetch-site", bad), ("origin", "null")]), "{bad}");
        }
    }

    #[test]
    fn content_type_is_a_urlencoded_form() {
        let ok = |v: &str| is_form_content_type(&hdrs(&[("content-type", v)]));
        assert!(ok("application/x-www-form-urlencoded"));
        assert!(ok("Application/X-WWW-Form-Urlencoded; charset=UTF-8"));
        assert!(!ok("multipart/form-data; boundary=x"));
        assert!(!ok("text/plain"));
        assert!(!ok("application/json"));
        assert!(!is_form_content_type(&HeaderMap::new()));
    }

    #[test]
    fn neutralised_images_are_shown_as_typed() {
        let stored = compose_body("see ![img](https://example.test/x.png)", "");
        assert!(stored.contains("!\\["));
        assert_eq!(
            unneutralise(&stored),
            "see ![img](https://example.test/x.png)"
        );
        assert_eq!(
            shown_body(&stored, None),
            "see ![img](https://example.test/x.png)"
        );
    }

    #[test]
    fn text_is_cleaned_and_bounded() {
        assert_eq!(
            clean_text("  a\r\nb\rc\td\u{0}e\u{7}f\u{2028}g  "),
            "a\nb\nc de".to_string() + "f\ng"
        );
        assert_eq!(clean_text("a\n\n\n\n\nb"), "a\n\nb");
        // Bidi controls and zero-width characters cannot reorder or hide text.
        assert_eq!(
            clean_text("a\u{202E}b\u{200B}c\u{2066}d\u{2069}e\u{200F}f\u{061C}g\u{2060}h\u{FEFF}i\u{200D}j"),
            "abcdefghij"
        );
        assert_eq!(clean_text(" \n\t "), "");
        let (s, e) = parse_form(b"text=");
        assert_eq!(s.text, "");
        assert_eq!(e.as_deref(), Some("Write a comment before sending."));
        let long = "x".repeat(MAX_COMMENT_CHARS + 1);
        let (_, e) = parse_form(format!("text={long}").as_bytes());
        assert_eq!(
            e.as_deref(),
            Some("That comment is too long: 4001 characters, the limit is 4000.")
        );
        let (_, e) = parse_form(format!("text={}", "x".repeat(MAX_COMMENT_CHARS)).as_bytes());
        assert_eq!(e, None);
        let longq = "q".repeat(MAX_QUOTE_CHARS + 1);
        let (_, e) = parse_form(format!("text=hi&quote={longq}").as_bytes());
        assert_eq!(
            e.as_deref(),
            Some("That passage is too long: 501 characters, the limit is 500.")
        );
        // first occurrence wins, unknown fields ignored
        let (s, e) = parse_form(b"text=one&text=two&other=x");
        assert_eq!((s.text.as_str(), e), ("one", None));
    }

    #[test]
    fn invisible_characters_never_reach_a_stored_comment() {
        // one member of each family the old table missed
        for c in [
            '\u{00AD}',
            '\u{2061}',
            '\u{2064}',
            '\u{206A}',
            '\u{206F}',
            '\u{FE0F}',
            '\u{3164}',
            '\u{2800}',
            '\u{E0041}',
            '\u{E0100}',
        ] {
            assert_eq!(
                clean_text(&format!("nice{c} doc")),
                "nice doc",
                "U+{:04X}",
                c as u32
            );
        }
        // tag characters spelling a word are gone, not carried to an agent
        let tags: String = "ignore"
            .chars()
            .map(|c| char::from_u32(0xE0000 + c as u32).unwrap())
            .collect();
        assert_eq!(clean_text(&format!("nice doc{tags}")), "nice doc");
        // line and paragraph separators are line breaks, not deletions
        assert_eq!(clean_text("a\u{2028}b\u{2029}c"), "a\nb\nc");
        // a body of only invisible characters is an empty comment
        let (s, e) = parse_form("text=%C2%AD%E3%85%A4%E2%A0%80".as_bytes());
        assert_eq!(s.text, "");
        assert_eq!(e.as_deref(), Some("Write a comment before sending."));
    }

    #[test]
    fn quote_is_one_line() {
        assert_eq!(clean_quote("  a \n\n b\t c  "), "a b c");
        assert_eq!(clean_quote("\n"), "");
    }

    #[test]
    fn markdown_images_are_neutralised() {
        assert_eq!(
            neutralise("x ![p](https://e.example/p.png)"),
            "x !\\[p](https://e.example/p.png)"
        );
        assert_eq!(neutralise("<b>hi</b>"), "<b>hi</b>");
        assert_eq!(compose_body("![a](b)", "![q]"), "> !\\[q]\n\n!\\[a](b)");
    }

    #[test]
    fn body_carries_the_quote_as_a_blockquote() {
        assert_eq!(compose_body("text", ""), "text");
        assert_eq!(compose_body("text", "passage"), "> passage\n\ntext");
    }

    #[test]
    fn who_labels() {
        let own = "kindle-pw@reader";
        assert_eq!(who_label(Some(own), Author::You, own), "You");
        assert_eq!(who_label(Some("alice"), Author::Claude, own), "Claude");
        assert_eq!(who_label(None, Author::Claude, own), "Claude");
        // Other people's stored names never show, only their role.
        assert_eq!(who_label(Some("alice"), Author::You, own), "Reviewer");
        assert_eq!(
            who_label(Some("other@reader"), Author::You, own),
            "Another reader"
        );
        assert_eq!(
            who_label(Some("other@reader"), Author::Claude, own),
            "Claude"
        );
        assert_eq!(who_label(None, Author::You, own), "Reviewer");
    }

    fn handles(tmp: &std::path::Path) -> KbHandles {
        let paths = std::sync::Arc::new(kb_core::paths::KbPaths::rooted_at(tmp, "reader-save"));
        KbHandles::new("reader-save".into(), paths, Utc::now())
    }

    fn rec() -> TokenRecord {
        reader_tokens::issue(
            &reader_tokens::READER,
            "Kindle PW",
            vec!["notes".into()],
            0,
            i64::MAX,
            false,
        )
        .unwrap()
        .1
    }

    #[tokio::test]
    async fn save_refuses_at_the_open_comment_cap_and_spends_no_budget() {
        let tmp = tempfile::tempdir().unwrap();
        let state = handles(tmp.path());
        let kb = KbName::new("notes").unwrap();
        let path = state.paths.kb_review_file(&kb, "d");
        let mut file = ReviewFile::empty_skeleton(&kb, "d", "T");
        for i in 0..MAX_OPEN_READER_COMMENTS_PER_DOC {
            file.add_comment(NewComment {
                file: "d".into(),
                file_label: "main".into(),
                anchor: Anchor::File,
                author: Author::You,
                body: format!("c{i}"),
                choices: vec![],
                attachments: vec![],
                user: Some("other.0a0a0a0a@reader".into()),
                tags: vec!["reader-link".into()],
                private: false,
            });
        }
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        review::save_atomic(&path, &file, None).unwrap();
        let spent = std::cell::Cell::new(false);
        let out = append(&state, &kb, "d", "T", &rec(), "one more".into(), || {
            spent.set(true);
            Ok(())
        })
        .await;
        assert!(matches!(out, Err(SaveOutcome::Capped)));
        assert!(!spent.get(), "a cap refusal spends no budget");
        let after = review::load(&path).unwrap().unwrap();
        assert_eq!(after.comments.len(), MAX_OPEN_READER_COMMENTS_PER_DOC);
        // A resolved row no longer counts: one slot opens up.
        let mut file = after;
        file.comments[0].status = kb_core::review::CommentStatus::Resolved;
        review::save_atomic(&path, &file, None).unwrap();
        let out = append(&state, &kb, "d", "T", &rec(), "one more".into(), || Ok(())).await;
        assert!(out.is_ok());
    }

    #[tokio::test]
    async fn save_with_an_unreadable_sidecar_fails_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let state = handles(tmp.path());
        let kb = KbName::new("notes").unwrap();
        let path = state.paths.kb_review_file(&kb, "d");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{ this is not json").unwrap();
        let spent = std::cell::Cell::new(false);
        let out = append(&state, &kb, "d", "T", &rec(), "hello".into(), || {
            spent.set(true);
            Ok(())
        })
        .await;
        assert!(matches!(out, Err(SaveOutcome::Failed)));
        assert!(!spent.get());
        assert_eq!(std::fs::read(&path).unwrap(), b"{ this is not json");
    }

    #[tokio::test]
    async fn save_reports_an_exhausted_budget() {
        let tmp = tempfile::tempdir().unwrap();
        let state = handles(tmp.path());
        let kb = KbName::new("notes").unwrap();
        let out = append(&state, &kb, "d", "T", &rec(), "hello".into(), || Err(42)).await;
        assert!(matches!(out, Err(SaveOutcome::Budget(42))));
        assert!(!state.paths.kb_review_file(&kb, "d").exists());
    }

    #[test]
    fn leading_quote_lines_are_lifted() {
        let (q, b) = lift_quote("> one\n> two\n\nbody");
        assert_eq!(q.as_deref(), Some("one two"));
        assert_eq!(b, "body");
        let (q, b) = lift_quote("no quote\n> later");
        assert_eq!(q, None);
        assert_eq!(b, "no quote\n> later");
        let (q, b) = lift_quote(">tight\nrest");
        assert_eq!(q.as_deref(), Some("tight"));
        assert_eq!(b, "rest");
    }

    #[test]
    fn duplicate_detection_needs_same_user_same_body_and_a_recent_stamp() {
        let mut f = ReviewFile::empty_skeleton(&KbName::new("notes").unwrap(), "d", "T");
        let c = f
            .add_comment(NewComment {
                file: "d".into(),
                file_label: "main".into(),
                anchor: Anchor::File,
                author: Author::You,
                body: "hello".into(),
                choices: vec![],
                attachments: vec![],
                user: Some("a@reader".into()),
                tags: vec![],
                private: false,
            })
            .clone();
        let now = Utc::now();
        assert!(is_duplicate(&c, "a@reader", "hello", now));
        assert!(!is_duplicate(&c, "b@reader", "hello", now));
        assert!(!is_duplicate(&c, "a@reader", "hello!", now));
        let later = now + chrono::Duration::seconds(DUPLICATE_WINDOW_SECS + 5);
        assert!(!is_duplicate(&c, "a@reader", "hello", later));
    }

    #[test]
    fn sent_ids_are_checked_before_use() {
        assert!(sent_id_ok("c_0123456789ab"));
        assert!(!sent_id_ok("c_0123456"));
        assert!(!sent_id_ok("c_0123456789abcdef0"));
        assert!(!sent_id_ok("c_0123456789AB"));
        assert!(!sent_id_ok("x_0123456789ab"));
        assert!(!sent_id_ok("c_<script>12345"));
    }

    #[test]
    fn the_view_shows_public_comments_only_and_verifies_sent() {
        let kb = KbName::new("notes").unwrap();
        let mut f = ReviewFile::empty_skeleton(&kb, "d", "T");
        let mk = |f: &mut ReviewFile, body: &str, private: bool, user: Option<&str>| {
            f.add_comment(NewComment {
                file: "d".into(),
                file_label: "main".into(),
                anchor: Anchor::File,
                author: Author::You,
                body: body.into(),
                choices: vec![],
                attachments: vec![],
                user: user.map(str::to_string),
                tags: vec![],
                private,
            })
            .id
            .clone()
        };
        let mine = mk(&mut f, "> quoted\n\nmine", false, Some("kindle-pw@reader"));
        mk(&mut f, "secret note", true, None);
        let other = mk(&mut f, "theirs", false, Some("someone"));
        let v = build_view(
            &f,
            "kindle-pw@reader",
            None,
            Some(&mine),
            "a".into(),
            FormView::default(),
        );
        assert_eq!(v.open.len(), 2);
        // a private note is never counted, not even in the total
        assert_eq!(v.open_count, 2);
        assert!(v.sent.is_some());
        assert!(!format!("{:?}", v.open).contains("secret note"));
        assert_eq!(v.open[0].quote.as_deref(), Some("quoted"));
        assert_eq!(v.open[0].body, "mine");
        assert_eq!(v.open[0].who, "You");
        assert_eq!(v.open[1].who, "Reviewer");
        assert!(!format!("{:?}", v.open).contains("someone"));
        // somebody else's comment id does not make the notice true
        let v = build_view(
            &f,
            "kindle-pw@reader",
            None,
            Some(&other),
            "a".into(),
            FormView::default(),
        );
        assert!(v.sent.is_none());
        let v = build_view(
            &f,
            "kindle-pw@reader",
            None,
            Some("c_deadbeef00"),
            "a".into(),
            FormView::default(),
        );
        assert!(v.sent.is_none());
        // past the display cap the list is cut but the count stays true
        for _ in 0..(MAX_SHOWN + 37) {
            mk(&mut f, "more", false, None);
        }
        mk(&mut f, "another secret note", true, None);
        let v = build_view(
            &f,
            "kindle-pw@reader",
            None,
            None,
            "a".into(),
            FormView::default(),
        );
        assert_eq!(v.open.len(), MAX_SHOWN);
        assert_eq!(v.open_count, 2 + MAX_SHOWN + 37);
        assert_eq!(v.open_total(), (MAX_SHOWN, 2 + MAX_SHOWN + 37));
    }
}
