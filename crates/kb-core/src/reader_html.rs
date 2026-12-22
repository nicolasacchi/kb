//! The reader surface's sanitising pipeline: artifact HTML in, a small
//! allowlisted body fragment out.
//!
//! The reader serves documents to a browser that cannot be trusted to honour
//! a CSP, on a link anyone holding the token can open. So the server-side
//! transform is the control, not the headers:
//!
//! 1. [`strip_kb_prompt`] - drop `<template id="kb-prompt">` UNCONDITIONALLY
//!    (not gated on a per-kb `[outbound]` flag) and FAIL CLOSED: a rewriter
//!    error is an error the caller turns into a stub page, never "return the
//!    original". (`kb_core::scrub`'s strip fails open, which is right for its
//!    callers and wrong here.)
//! 2. The kb's `[outbound]` redaction rules, when it has any.
//! 3. One lol-html pass: link rewriting (relative links that resolve to a
//!    document in the same kb become reader links, unresolved ones plain
//!    text, external ones non-clickable text with the URL printed, `#frag`
//!    kept under a prefix), heading ids prefixed, `data:` images capped by
//!    MIME and size, inline SVG/MathML replaced by a marker.
//! 4. ammonia with a tight allowlist (see [`TAGS`]) and a clean-content list
//!    that removes whole subtrees (`template`, `script`, `style`, `title`,
//!    `noscript`, `svg`, `math`, `iframe`, `object`, ...): ammonia's default
//!    for an unknown tag is to unwrap it and KEEP its text, which would print
//!    a generation prompt as body copy if step 1 ever missed it.
//! 5. The redaction rules once more over the sanitised output, replacements
//!    HTML-escaped, so an entity-encoded secret that step 2 could not match
//!    in the raw source is still caught after decoding; then ammonia runs a
//!    second time, because a rule that spans a quote or `>` can leave
//!    attacker-shaped markup behind.
//!
//! Pure and deterministic: same input, same bytes.

use crate::scrub::OutboundCache;
use lol_html::html_content::ContentType;
use lol_html::{element, end_tag, rewrite_str, HtmlRewriter, MemorySettings, Settings};
use std::collections::{HashMap, HashSet};

/// Prefix on every heading id and every kept `#fragment`, so a document's own
/// ids can never collide with the reader's chrome.
pub const ID_PREFIX: &str = "r-";

/// Default cap on one inline `data:` image, in decoded bytes.
pub const DEFAULT_MAX_DATA_IMAGE_BYTES: usize = 256 * 1024;

/// Memory ceiling for the strip pass. A document is capped by
/// `[reader] max_doc_bytes` before it gets here; this bounds a pathological
/// parse (and gives the fail-closed test a real error to provoke).
const STRIP_MEMORY_LIMIT: usize = 64 * 1024 * 1024;

/// Most distinct relative links resolved per document.
pub const MAX_RELATIVE_LINKS: usize = 200;

/// Tags that survive. Everything else is unwrapped (text kept) or, when in
/// [`CLEAN_CONTENT`], removed with its content.
pub const TAGS: &[&str] = &[
    "a",
    "abbr",
    "article",
    "aside",
    "b",
    "blockquote",
    "br",
    "caption",
    "cite",
    "code",
    "dd",
    "del",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "main",
    "mark",
    "nav",
    "ol",
    "p",
    "pre",
    "q",
    "s",
    "section",
    "small",
    "span",
    "strong",
    "sub",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "u",
    "ul",
];

/// Tags removed together with everything inside them.
pub const CLEAN_CONTENT: &[&str] = &[
    "template", "script", "style", "title", "noscript", "svg", "math", "iframe", "object", "head",
    "xmp", "noembed", "noframes", "applet", "canvas", "video", "audio", "frameset",
];

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RenderError {
    /// The kb-prompt strip could not be completed. The caller must show a
    /// stub, never the unstripped document.
    #[error("kb-prompt strip failed: {0}")]
    Strip(String),
    #[error("rewrite failed: {0}")]
    Rewrite(String),
}

/// Inputs to [`render_body`].
pub struct RenderCtx<'a> {
    /// The kb's `[outbound]` rules; the kb-prompt strip runs regardless.
    pub rules: Option<&'a OutboundCache>,
    /// Relative `href` (exactly as written in the source) to the id of the
    /// document it resolves to inside the same kb. Built by the caller from
    /// [`relative_hrefs`] plus an index lookup.
    pub resolved: &'a HashMap<String, String>,
    /// Builds the reader URL of a document from its id.
    pub doc_href: &'a dyn Fn(&str) -> String,
    /// Cap on one inline `data:` image, decoded bytes.
    pub max_data_image_bytes: usize,
    /// Print an external link's URL as text after its label (` (https://..)`).
    /// `true` is the reader's page; `false` keeps the label only (the guest
    /// text call: a URL a document carries is not daemon framing and is not
    /// worth the bytes). Never changes which links stay clickable.
    pub print_external_urls: bool,
}

/// Remove `<template id="kb-prompt">`, failing closed.
pub fn strip_kb_prompt(html: &str) -> Result<String, RenderError> {
    strip_kb_prompt_with_limit(html, STRIP_MEMORY_LIMIT)
}

/// Bytes fed to the rewriter per write. Streaming in chunks (rather than
/// `rewrite_str`'s single write) makes the memory ceiling real: a construct
/// that spans chunks is buffered, and the buffer is charged to the limit.
const STRIP_CHUNK_BYTES: usize = 16 * 1024;

fn strip_kb_prompt_with_limit(html: &str, memory_limit: usize) -> Result<String, RenderError> {
    let settings = Settings::new()
        .with_memory_settings(
            MemorySettings::new()
                .with_max_allowed_memory_usage(memory_limit)
                // No up-front arena: with a preallocation larger than the
                // limit lol-html trips a debug assertion instead of erroring.
                .with_preallocated_parsing_buffer_size(0),
        )
        .append_element_content_handler(element!(r#"template[id="kb-prompt"]"#, |el| {
            el.remove();
            Ok(())
        }));
    let mut out: Vec<u8> = Vec::with_capacity(html.len());
    let mut rewriter = HtmlRewriter::new(settings, |c: &[u8]| out.extend_from_slice(c));
    let bytes = html.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let end = (at + STRIP_CHUNK_BYTES).min(bytes.len());
        rewriter
            .write(&bytes[at..end])
            .map_err(|e| RenderError::Strip(e.to_string()))?;
        at = end;
    }
    rewriter
        .end()
        .map_err(|e| RenderError::Strip(e.to_string()))?;
    String::from_utf8(out).map_err(|e| RenderError::Strip(e.to_string()))
}

/// Apply the kb's redaction rules to plain text (a title, a summary).
pub fn redact_text(text: &str, rules: Option<&OutboundCache>) -> String {
    let mut s = text.to_string();
    if let Some(cache) = rules {
        for rule in &cache.rules {
            s = rule
                .regex
                .replace_all(&s, rule.replacement.as_str())
                .into_owned();
        }
    }
    s
}

/// Same rules, for text that is about to be emitted as HTML: each
/// replacement is expanded and then HTML-escaped.
fn redact_html_text(html: &str, rules: Option<&OutboundCache>) -> String {
    let Some(cache) = rules else {
        return html.to_string();
    };
    let mut s = html.to_string();
    for rule in &cache.rules {
        s = rule
            .regex
            .replace_all(&s, |caps: &regex::Captures<'_>| {
                let mut expanded = String::new();
                caps.expand(&rule.replacement, &mut expanded);
                escape_text(&expanded)
            })
            .into_owned();
    }
    s
}

pub fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn strip_controls(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect()
}

/// What an `href` is, after the whitespace/control characters browsers
/// ignore inside a URL are removed (so `java\tscript:` is still a scheme).
#[derive(Debug, PartialEq, Eq)]
enum HrefKind {
    Empty,
    Fragment(String),
    External(String),
    Relative(String),
}

fn classify_href(raw: &str) -> HrefKind {
    let t = raw.trim();
    if t.is_empty() {
        return HrefKind::Empty;
    }
    if let Some(frag) = t.strip_prefix('#') {
        return HrefKind::Fragment(frag.to_string());
    }
    let squashed = strip_controls(t);
    let has_scheme = squashed.split_once(':').is_some_and(|(s, _)| {
        let mut ch = s.chars();
        ch.next().is_some_and(|c| c.is_ascii_alphabetic())
            && ch.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    if has_scheme || squashed.starts_with("//") || squashed.starts_with('\\') {
        return HrefKind::External(squashed);
    }
    HrefKind::Relative(t.to_string())
}

/// The distinct relative `href` values (as written) of `a` elements, in
/// document order, capped at [`MAX_RELATIVE_LINKS`]. The caller resolves them
/// against the index (an async lookup, which the sync rewriter cannot do) and
/// passes the result back in [`RenderCtx::resolved`].
pub fn relative_hrefs(html: &str) -> Vec<String> {
    use std::cell::RefCell;
    let found: RefCell<Vec<String>> = RefCell::new(Vec::new());
    let seen: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    let settings = Settings::new()
        .with_strict(false)
        .append_element_content_handler(element!("a[href]", |el| {
            if let Some(h) = el.get_attribute("href") {
                if let HrefKind::Relative(rel) = classify_href(&h) {
                    let mut f = found.borrow_mut();
                    if f.len() < MAX_RELATIVE_LINKS && seen.borrow_mut().insert(rel.clone()) {
                        f.push(rel);
                    }
                }
            }
            Ok(())
        }));
    // A parse failure here only means fewer links resolve (they render as
    // plain text); it never widens what is shown.
    if rewrite_str(html, settings).is_err() {
        return Vec::new();
    }
    found.into_inner()
}

/// Percent-decode (UTF-8, lossy). Used for fragments and relative link paths.
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The prefixed, charset-restricted form of a heading id / fragment.
pub fn safe_id(raw: &str) -> String {
    let decoded = percent_decode(raw);
    let mut out = String::from(ID_PREFIX);
    for c in decoded.chars().take(120) {
        if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
            out.push(c);
        } else {
            out.push('-');
        }
    }
    out
}

/// Is `src` an inline image the reader will show: `data:` + png/jpeg/gif +
/// base64, decoding to at most `cap` bytes. SVG is never accepted.
pub fn data_image_ok(src: &str, cap: usize) -> bool {
    let s = src.trim();
    let lower_prefix: String = s.chars().take(30).collect::<String>().to_ascii_lowercase();
    let rest = [
        "data:image/png;base64,",
        "data:image/jpeg;base64,",
        "data:image/gif;base64,",
    ]
    .iter()
    .find(|p| lower_prefix.starts_with(**p))
    .map(|p| &s[p.len()..]);
    let Some(rest) = rest else {
        return false;
    };
    if rest.is_empty()
        || !rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    {
        return false;
    }
    rest.len() / 4 * 3 <= cap
}

/// A final defensive check on whatever `href` survives the rewrite pass:
/// no scheme, no authority, nothing a browser could read as another origin.
fn href_safe(v: &str) -> bool {
    let t = v.trim();
    if t.is_empty() {
        return false;
    }
    let squashed = strip_controls(t);
    if squashed != t.replace(char::is_whitespace, "") {
        return false;
    }
    if squashed.starts_with("//") || squashed.starts_with('\\') || squashed.starts_with("/\\") {
        return false;
    }
    match squashed.find([':', '/', '?', '#']) {
        Some(i) => squashed.as_bytes()[i] != b':',
        None => true,
    }
}

/// Run the whole pipeline over one document's HTML.
pub fn render_body(html: &str, ctx: &RenderCtx<'_>) -> Result<String, RenderError> {
    let stripped = strip_kb_prompt(html)?;
    let redacted = redact_text(&stripped, ctx.rules);
    let rewritten = rewrite_pass(&redacted, ctx)?;
    let cleaned = sanitize(&rewritten, ctx.max_data_image_bytes);
    // The second redaction pass runs over serialised markup, so a greedy rule
    // can swallow a closing quote or `>` and turn the tail of an attribute
    // into live markup. Sanitise AGAIN after it: the allowlist, not the rule
    // set, is what decides which markup survives.
    let redacted = redact_html_text(&cleaned, ctx.rules);
    Ok(sanitize(&redacted, ctx.max_data_image_bytes))
}

fn rewrite_pass(html: &str, ctx: &RenderCtx<'_>) -> Result<String, RenderError> {
    let max_img = ctx.max_data_image_bytes;
    let resolved = ctx.resolved;
    let doc_href = ctx.doc_href;
    let print_external_urls = ctx.print_external_urls;
    let settings = Settings::new()
        .with_strict(false)
        .append_element_content_handler(element!("a", |el| {
            let Some(href) = el.get_attribute("href") else {
                // A named anchor with no href: an inert span.
                el.set_tag_name("span")?;
                el.remove_attribute("name");
                return Ok(());
            };
            match classify_href(&href) {
                HrefKind::Empty => {
                    el.remove_attribute("href");
                    el.set_tag_name("span")?;
                }
                HrefKind::Fragment(f) => {
                    if f.is_empty() {
                        el.set_attribute("href", "#")?;
                    } else {
                        el.set_attribute("href", &format!("#{}", safe_id(&f)))?;
                    }
                }
                HrefKind::External(url) => {
                    el.remove_attribute("href");
                    el.set_tag_name("span")?;
                    let lower = url.to_ascii_lowercase();
                    let printable = lower.starts_with("http://")
                        || lower.starts_with("https://")
                        || lower.starts_with("mailto:");
                    if printable && print_external_urls && el.can_have_content() {
                        let shown: String = url.chars().take(200).collect();
                        el.on_end_tag(end_tag!(move |end| {
                            end.after(&format!(" ({shown})"), ContentType::Text);
                            Ok(())
                        }))?;
                    }
                }
                HrefKind::Relative(rel) => {
                    let (_, frag) = match rel.split_once('#') {
                        Some((p, f)) => (p, Some(f)),
                        None => (rel.as_str(), None),
                    };
                    match resolved.get(&rel) {
                        Some(id) => {
                            let mut target = doc_href(id);
                            if let Some(f) = frag.filter(|f| !f.is_empty()) {
                                target.push('#');
                                target.push_str(&safe_id(f));
                            }
                            el.set_attribute("href", &target)?;
                        }
                        None => {
                            el.remove_attribute("href");
                            el.set_tag_name("span")?;
                        }
                    }
                }
            }
            Ok(())
        }))
        .append_element_content_handler(element!("img", move |el| {
            let ok = el
                .get_attribute("src")
                .is_some_and(|s| data_image_ok(&s, max_img));
            if !ok {
                el.replace("[image omitted]", ContentType::Text);
            }
            Ok(())
        }))
        .append_element_content_handler(element!("svg, math", |el| {
            el.replace("[figure omitted]", ContentType::Text);
            Ok(())
        }))
        .append_element_content_handler(element!("h1, h2, h3, h4, h5, h6", |el| {
            if let Some(id) = el.get_attribute("id") {
                el.set_attribute("id", &safe_id(&id))?;
            }
            Ok(())
        }));
    rewrite_str(html, settings).map_err(|e| RenderError::Rewrite(e.to_string()))
}

fn sanitize(html: &str, max_data_image_bytes: usize) -> String {
    let tags: HashSet<&str> = TAGS.iter().copied().collect();
    let clean_content: HashSet<&str> = CLEAN_CONTENT.iter().copied().collect();
    let mut tag_attrs: HashMap<&str, HashSet<&str>> = HashMap::new();
    tag_attrs.insert("a", HashSet::from(["href"]));
    tag_attrs.insert("img", HashSet::from(["src", "alt"]));
    tag_attrs.insert("td", HashSet::from(["colspan", "rowspan"]));
    tag_attrs.insert("th", HashSet::from(["colspan", "rowspan"]));
    for h in ["h1", "h2", "h3", "h4", "h5", "h6"] {
        tag_attrs.insert(h, HashSet::from(["id"]));
    }
    ammonia::Builder::empty()
        .tags(tags)
        .clean_content_tags(clean_content)
        .tag_attributes(tag_attrs)
        .generic_attributes(HashSet::new())
        .url_schemes(HashSet::from(["data"]))
        .url_relative(ammonia::UrlRelative::PassThrough)
        .link_rel(None)
        .strip_comments(true)
        .attribute_filter(
            move |element, attribute, value| match (element, attribute) {
                ("img", "src") => data_image_ok(value, max_data_image_bytes).then(|| value.into()),
                ("a", "href") => href_safe(value).then(|| value.into()),
                _ => Some(value.into()),
            },
        )
        .clean(html)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scrub::{CompiledRule, OutboundCache};

    fn render(html: &str) -> String {
        render_with(html, &HashMap::new(), None)
    }

    fn render_with(
        html: &str,
        resolved: &HashMap<String, String>,
        rules: Option<&OutboundCache>,
    ) -> String {
        let doc_href = |id: &str| format!("../d/{id}");
        render_body(
            html,
            &RenderCtx {
                rules,
                resolved,
                doc_href: &doc_href,
                max_data_image_bytes: DEFAULT_MAX_DATA_IMAGE_BYTES,
                print_external_urls: true,
            },
        )
        .expect("renders")
    }

    #[test]
    fn an_external_url_is_printed_only_when_asked() {
        let html = r#"<p><a href="https://evil.example/x?k=1">site</a> and <a href="mailto:a@b.example">mail</a></p>"#;
        let render_as = |print: bool| {
            let doc_href = |id: &str| format!("../d/{id}");
            render_body(
                html,
                &RenderCtx {
                    rules: None,
                    resolved: &HashMap::new(),
                    doc_href: &doc_href,
                    max_data_image_bytes: 0,
                    print_external_urls: print,
                },
            )
            .expect("renders")
        };
        let on = render_as(true);
        assert!(on.contains("(https://evil.example/x?k=1)"), "{on}");
        assert!(on.contains("(mailto:a@b.example)"), "{on}");
        let off = render_as(false);
        assert!(off.contains("site") && off.contains("mail"), "{off}");
        assert!(
            !off.contains("evil.example") && !off.contains("a@b.example"),
            "{off}"
        );
        assert!(
            !off.contains("href"),
            "an external link is never clickable: {off}"
        );
    }

    #[test]
    fn strips_script_and_event_handlers() {
        let out = render(
            r#"<html><head><style>body{color:red}</style><script>alert(1)</script></head>
            <body onload="evil()"><h1 onclick="x()" style="color:red">Hi</h1>
            <p onmouseover="y()">text <script>steal()</script><img src="x" onerror="z()"></p>
            <iframe src="https://evil.example"></iframe><object data="x"></object>
            <form action="/x"><input name="a"><button>go</button></form>
            <meta http-equiv="refresh" content="0;url=https://evil.example">
            <link rel="stylesheet" href="https://evil.example/a.css"></body></html>"#,
        );
        for bad in [
            "script",
            "alert",
            "steal",
            "onload",
            "onclick",
            "onerror",
            "onmouseover",
            "style",
            "iframe",
            "object",
            "<form",
            "<input",
            "<button",
            "refresh",
            "<link",
            "<meta",
            "evil.example",
            "color:red",
        ] {
            assert!(!out.contains(bad), "`{bad}` survived: {out}");
        }
        assert!(out.contains("Hi"), "{out}");
        assert!(out.contains("text"), "{out}");
    }

    #[test]
    fn strips_kb_prompt_unconditionally() {
        let html = r#"<body><template id="kb-prompt">GENERATION PROMPT SECRET</template><p>body</p></body>"#;
        // No rules at all: the strip does not depend on `[outbound]`.
        let out = render(html);
        assert!(!out.contains("GENERATION PROMPT SECRET"), "{out}");
        assert!(out.contains("body"));
        // The strip step on its own, so it is pinned independently of the
        // allowlist behind it.
        let stripped = strip_kb_prompt(html).unwrap();
        assert!(!stripped.contains("GENERATION PROMPT SECRET"), "{stripped}");
        assert!(stripped.contains("<p>body</p>"));
    }

    #[test]
    fn malformed_or_unclosed_prompt_templates_never_surface() {
        for html in [
            r#"<p>keep</p><template id="kb-prompt">LEAK-A"#,
            r#"<p>keep</p><template id='kb-prompt' ><div>LEAK-B</div></template ><p>after</p>"#,
            r#"<p>keep</p><TEMPLATE ID="kb-prompt">LEAK-C</TEMPLATE>"#,
            r#"<p>keep</p><template id="other"><p>LEAK-D</p></template>"#,
            r#"<p>keep</p><template id="kb-prompt"><template>LEAK-E</template>LEAK-F</template>"#,
        ] {
            let out = render(html);
            assert!(
                !out.contains("LEAK"),
                "prompt text surfaced for {html}: {out}"
            );
            assert!(out.contains("keep"), "{out}");
        }
    }

    #[test]
    fn strip_fails_closed_when_the_rewriter_errors() {
        // An open tag that spans several chunks must be buffered, and a
        // 100-byte ceiling cannot hold it: the rewriter errors, and the answer
        // is an error, never the original document.
        let html = format!(
            "<p>x</p><img alt=\"{}\"><template id=\"kb-prompt\">LEAK</template>",
            "a".repeat(STRIP_CHUNK_BYTES * 3)
        );
        let r = strip_kb_prompt_with_limit(&html, 100);
        assert!(
            matches!(r, Err(RenderError::Strip(_))),
            "{:?}",
            r.map(|s| s.len())
        );
        // The same input under the real ceiling strips normally.
        let ok = strip_kb_prompt(&html).unwrap();
        assert!(!ok.contains("LEAK"));
    }

    #[test]
    fn redaction_cannot_turn_attribute_tails_into_live_markup() {
        // A greedy rule starts inside `alt`, eats the closing quote and `>`,
        // and would leave an `onerror` attribute behind if the output were
        // not sanitised again.
        let cache = OutboundCache {
            strip_kb_prompt: false,
            rules: vec![CompiledRule {
                regex: regex::Regex::new(r"password:\S+").unwrap(),
                replacement: "[redacted]".to_string(),
            }],
        };
        let out = render_with(
            r#"<img src="data:image/png;base64,AAAA" alt="password&#58;a"> " onerror="alert(1)" <b>x"#,
            &HashMap::new(),
            Some(&cache),
        );
        assert!(!out.contains("onerror"), "{out}");
        assert!(!out.contains("alert"), "{out}");
    }

    #[test]
    fn redaction_rules_apply_to_source_and_to_decoded_text() {
        let cache = OutboundCache {
            strip_kb_prompt: false,
            rules: vec![CompiledRule {
                regex: regex::Regex::new(r"[\w.+-]+@[\w-]+\.[\w.-]+").unwrap(),
                replacement: "<email>".to_string(),
            }],
        };
        let out = render_with(
            "<p>mail alice@example.com or bob&#64;example.com</p>",
            &HashMap::new(),
            Some(&cache),
        );
        assert!(!out.contains("alice@"), "{out}");
        assert!(!out.contains("bob@"), "{out}");
        assert!(!out.contains("example.com"), "{out}");
        // The replacement is escaped on the second pass, never live markup.
        assert!(!out.contains("<email>"), "{out}");
    }

    #[test]
    fn external_links_not_clickable() {
        let out = render(
            r#"<p><a href="https://evil.example/path?q=1">label</a>
            <a href="http://x.example">two</a> <a href="mailto:a@b.example">mail</a>
            <a href="//proto.relative.example/x">pr</a>
            <a href="javascript:alert(1)">js</a> <a href="java&#x09;script:alert(2)">js2</a>
            <a href="data:text/html;base64,PHNjcmlwdD4=">d</a></p>"#,
        );
        assert!(!out.contains("<a"), "no anchor may survive: {out}");
        assert!(!out.contains("href"), "{out}");
        assert!(out.contains("label"), "{out}");
        assert!(
            out.contains("(https://evil.example/path?q=1)"),
            "URL printed as text: {out}"
        );
        assert!(out.contains("(http://x.example)"), "{out}");
        assert!(
            !out.contains("javascript"),
            "scheme-only values are not printed: {out}"
        );
    }

    #[test]
    fn relative_link_rewritten() {
        let mut resolved = HashMap::new();
        resolved.insert(
            "other.html#part one".to_string(),
            "abc123def456".to_string(),
        );
        resolved.insert("../x/y.md".to_string(), "fff000fff000".to_string());
        let out = render_with(
            r##"<p><a href="other.html#part one">a</a> <a href="../x/y.md">b</a>
            <a href="missing.html">c</a> <a href="#sec">d</a> <a name="anchor">e</a></p>
            <h2 id="sec">Sec</h2>"##,
            &resolved,
            None,
        );
        assert!(
            out.contains(r#"href="../d/abc123def456#r-part-one""#),
            "{out}"
        );
        assert!(out.contains(r#"href="../d/fff000fff000""#), "{out}");
        assert!(
            !out.contains("missing.html"),
            "unresolved becomes text: {out}"
        );
        assert!(out.contains(r##"href="#r-sec""##), "{out}");
        assert!(out.contains(r#"<h2 id="r-sec">"#), "{out}");
        assert!(out.contains(">c<") || out.contains(">c</span>"), "{out}");
    }

    #[test]
    fn relative_hrefs_lists_only_relative_distinct_links() {
        let v = relative_hrefs(
            r##"<a href="a.html">1</a><a href="a.html">2</a><a href="https://x.example/">3</a>
            <a href="#frag">4</a><a href="../b.md#s">5</a><a href="mailto:x@y.example">6</a>"##,
        );
        assert_eq!(v, vec!["a.html".to_string(), "../b.md#s".to_string()]);
    }

    #[test]
    fn heading_ids_are_prefixed_and_other_ids_dropped() {
        let out = render(r#"<h1 id="top">T</h1><div id="x" class="c">d</div><p id="y">p</p>"#);
        assert!(out.contains(r#"<h1 id="r-top">"#), "{out}");
        assert!(
            !out.contains(r#"id="x""#) && !out.contains(r#"id="y""#),
            "{out}"
        );
        assert!(!out.contains("class"), "{out}");
    }

    #[test]
    fn data_images_are_capped_by_mime_and_size() {
        let ok = "data:image/png;base64,iVBORw0KGgo=";
        assert!(data_image_ok(ok, 1024));
        assert!(!data_image_ok("data:image/svg+xml;base64,PHN2Zz4=", 1024));
        assert!(!data_image_ok("data:text/html;base64,PGI+", 1024));
        assert!(!data_image_ok("data:image/png,rawbytes", 1024));
        assert!(!data_image_ok("https://x.example/a.png", 1024));
        assert!(!data_image_ok("data:image/png;base64,iVBOR<script>", 1024));
        let big = format!("data:image/jpeg;base64,{}", "A".repeat(4000));
        assert!(!data_image_ok(&big, 1000));
        assert!(data_image_ok(&big, 10_000));
        let out = render(&format!(
            r#"<img src="{ok}" alt="dot"><img src="https://x.example/p.png"><img src="data:image/svg+xml;base64,PHN2Zz4=">"#
        ));
        assert!(out.contains(ok), "{out}");
        assert_eq!(out.matches("<img").count(), 1, "{out}");
        assert_eq!(out.matches("[image omitted]").count(), 2, "{out}");
    }

    #[test]
    fn svg_and_math_become_a_marker() {
        let out = render(
            r#"<p>a</p><svg><text>SVG-TEXT</text><script>x</script></svg><math><mi>MATH-TEXT</mi></math>"#,
        );
        assert!(
            !out.contains("SVG-TEXT") && !out.contains("MATH-TEXT"),
            "{out}"
        );
        assert_eq!(out.matches("[figure omitted]").count(), 2, "{out}");
    }

    #[test]
    fn title_noscript_and_head_content_never_become_body_text() {
        let out = render(
            "<html><head><title>PAGE-TITLE</title></head><body><noscript>NS-TEXT</noscript><p>ok</p></body></html>",
        );
        assert!(
            !out.contains("PAGE-TITLE") && !out.contains("NS-TEXT"),
            "{out}"
        );
        assert!(out.contains("ok"));
    }

    #[test]
    fn tables_lists_and_code_survive() {
        let out = render(
            "<table><caption>c</caption><tr><th colspan=2>h</th></tr><tr><td>1</td><td>2</td></tr></table>\
             <ul><li>a</li></ul><pre><code>x &lt; y</code></pre><blockquote>q</blockquote>",
        );
        for keep in [
            "<table",
            "<th colspan=\"2\">",
            "<td>1</td>",
            "<ul>",
            "<pre>",
            "<code>",
            "<blockquote>",
        ] {
            assert!(out.contains(keep), "`{keep}` missing: {out}");
        }
    }

    #[test]
    fn render_is_deterministic() {
        let html = r##"<h1 id="a">T</h1><p><a href="x.html">l</a> <a href="https://e.example">e</a></p><img src="data:image/gif;base64,R0lGODlhAQABAAAAACw="><svg></svg>"##;
        assert_eq!(render(html), render(html));
    }
}
