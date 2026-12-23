//! Outbound scrubbing primitive.
//!
//! Two transformations applied to artifact HTML before it leaves the
//! trusted boundary:
//!
//! 1. `strip_kb_prompt` — drops `<template id="kb-prompt">` via lol-html.
//!    Cheap and surgical; only the matched element is removed. Raw Markdown
//!    source has its own cut ([`scrub_export_markdown`]).
//! 2. `redactions` — ordered regex `pattern → replacement` rules applied
//!    against the post-strip body.
//!
//! Two callers share this exact transform:
//! - the daemon serve-path (`kb-server`), which scrubs an artifact when
//!   the request looks non-loopback (a tunnel / reverse proxy in front);
//! - the static-export engine (`kb_core::share`), which scrubs at export
//!   time because the published bytes bypass the daemon entirely.
//!
//! The *decision* of WHEN to scrub on the serve-path
//! (`kb_server::scrub::looks_non_loopback`) stays in `kb-server` — it
//! depends on the HTTP middleware's loopback rule. This module is the
//! pure transform plus the compiled-rule cache.

use crate::config::OutboundSection;
use lol_html::html_content::ContentType;
use lol_html::{element, HtmlRewriter, Settings};
use regex::Regex;
use std::ops::Range;
use std::sync::{Arc, LazyLock};

/// Compiled outbound rules for one kb. Built once (via [`OutboundCache::from_section`])
/// and reused per scrub. Invalid patterns are dropped at build time.
pub struct OutboundCache {
    pub strip_kb_prompt: bool,
    pub rules: Vec<CompiledRule>,
}

pub struct CompiledRule {
    pub regex: Regex,
    pub replacement: String,
}

impl OutboundCache {
    /// Build from an `OutboundSection`, dropping any regex that fails
    /// to compile (with a warn log). Returns `None` when there's
    /// nothing to do (no rules + strip_kb_prompt = false).
    pub fn from_section(section: &OutboundSection) -> Option<Arc<Self>> {
        let mut rules = Vec::with_capacity(section.redactions.len());
        for r in &section.redactions {
            match Regex::new(&r.pattern) {
                Ok(rx) => rules.push(CompiledRule {
                    regex: rx,
                    replacement: r.replacement.clone(),
                }),
                Err(e) => tracing::warn!(
                    pattern = %r.pattern, error = %e,
                    "outbound regex failed to compile — skipping"
                ),
            }
        }
        if !section.strip_kb_prompt && rules.is_empty() {
            return None;
        }
        Some(Arc::new(Self {
            strip_kb_prompt: section.strip_kb_prompt,
            rules,
        }))
    }
}

/// Apply `cache`'s rules to the HTML body. `strip_kb_prompt` runs
/// first via lol-html (one streaming pass); regex redactions then run
/// in declaration order against the result.
pub fn scrub(html: &str, cache: &OutboundCache) -> String {
    let stage1 = if cache.strip_kb_prompt {
        strip_kb_prompt_template(html)
    } else {
        html.to_string()
    };
    apply_regex_rules(stage1, cache)
}

fn strip_kb_prompt_template(html: &str) -> String {
    let mut output: Vec<u8> = Vec::with_capacity(html.len());
    let mut rewriter = HtmlRewriter::new(
        Settings::new().append_element_content_handler(element!(
            r#"template[id="kb-prompt"]"#,
            |el| {
                el.replace("", ContentType::Html);
                Ok(())
            }
        )),
        |c: &[u8]| output.extend_from_slice(c),
    );
    if rewriter.write(html.as_bytes()).is_err() {
        return html.to_string();
    }
    if rewriter.end().is_err() {
        return html.to_string();
    }
    String::from_utf8(output).unwrap_or_else(|_| html.to_string())
}

fn apply_regex_rules(mut s: String, cache: &OutboundCache) -> String {
    for rule in &cache.rules {
        s = rule
            .regex
            .replace_all(&s, rule.replacement.as_str())
            .into_owned();
    }
    s
}

/// Export scrub for `kb share`. **Always** strips `<template
/// id="kb-prompt">` — a static share is more exposed than the live daemon
/// (it's served by a third party with no daemon in the path), so the
/// generation prompt must never ride along, regardless of the kb's
/// `[outbound] strip_kb_prompt` setting. Then applies the kb's redaction
/// rules if any are configured. The serve-path [`scrub`] stays gated on
/// config; this is the share-only variant (doc 23 §06).
pub fn scrub_export(html: &str, rules: Option<&OutboundCache>) -> String {
    let stripped = strip_kb_prompt_template(html);
    match rules {
        Some(cache) => apply_regex_rules(stripped, cache),
        None => stripped,
    }
}

/// Export scrub for RAW Markdown source (the native single-page `.md`
/// download). Like [`scrub_export`] it always strips the kb-prompt: a Markdown
/// artifact carries it as an inline `<template id="kb-prompt">` in the body
/// (see [`crate::markdown`]). The span is cut out of the source by byte range,
/// because an HTML rewriter would read code samples as markup. The kb's
/// redactions then apply, so a `.md` with no template and no outbound rules is
/// returned byte-for-byte.
pub fn scrub_export_markdown(src: &str, rules: Option<&OutboundCache>) -> String {
    let stripped = strip_kb_prompt_markdown(src);
    match rules {
        Some(cache) => apply_regex_rules(stripped, cache),
        None => stripped,
    }
}

static TEMPLATE_OPEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<template").expect("valid regex"));

/// A comment, a `</template>` end tag, or a `<template …>` start tag. A comment
/// is a token of its own because tags inside one are not tags.
static TEMPLATE_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?is)<!--.*?-->|</template(?:[\s/][^>]*)?>|<template(?:[\s/](?:[^"'>]|"[^"]*"|'[^']*')*)?>"#,
    )
    .expect("valid regex")
});

/// One attribute of a start tag: name, then the value in one of its three
/// quoting forms.
static TAG_ATTR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"([^\s"'>/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+)))?"#)
        .expect("valid regex")
});

/// Remove every inline `<template id="kb-prompt">…</template>` from Markdown
/// source and leave all other bytes as they are. A tag that Markdown shows as
/// text (in code, or escaped with a backslash) is a mention and stays.
fn strip_kb_prompt_markdown(src: &str) -> String {
    let (_, body) = crate::markdown::parse_frontmatter(src);
    if !TEMPLATE_OPEN.is_match(body) {
        return src.to_string();
    }
    let head = src.len() - body.len();
    let mut out = String::with_capacity(src.len());
    out.push_str(&src[..head]);
    cut_prompt_templates(body, &mut out);
    // The scan reads source text; what counts is what the renderer makes of it
    // (a `<!--` that Markdown escapes hides nothing). If the rendered page still
    // holds a prompt, give up the rest of the file rather than publish it.
    let page = crate::markdown::render_page(&out);
    if strip_kb_prompt_template(&page) != page {
        let at = TEMPLATE_OPEN
            .find_at(&out, head)
            .map_or(head, |m| m.start());
        out.truncate(at);
        tracing::warn!("Markdown export cut short: its kb-prompt could not be isolated");
    }
    out
}

/// Append `body` to `out` without its kb-prompt templates. A template with no
/// end tag runs to the end of the text, as it does in a browser.
fn cut_prompt_templates(body: &str, out: &mut String) {
    let code = code_ranges(body);
    let mut copied = 0;
    let mut pos = 0;
    // Start of the prompt template being skipped, and the template nesting depth.
    let mut open: Option<(usize, usize)> = None;
    while let Some(m) = TEMPLATE_TOKEN.find_at(body, pos) {
        if let Some(range) = code.iter().find(|r| r.contains(&m.start())) {
            pos = range.end;
            continue;
        }
        let backslashes = body[..m.start()]
            .bytes()
            .rev()
            .take_while(|b| *b == b'\\')
            .count();
        if backslashes % 2 == 1 {
            pos = m.start() + 1;
            continue;
        }
        pos = m.end();
        let token = m.as_str();
        if token.starts_with("<!--") {
            continue;
        }
        let closing = token.starts_with("</");
        open = match open {
            None if !closing && is_prompt_template(token) => Some((m.start(), 1)),
            None => None,
            Some((start, 1)) if closing => {
                out.push_str(&body[copied..start]);
                copied = m.end();
                None
            }
            Some((start, depth)) if closing => Some((start, depth - 1)),
            Some((start, depth)) => Some((start, depth + 1)),
        };
    }
    let end = open.map_or(body.len(), |(start, _)| start);
    out.push_str(&body[copied..end]);
}

/// Whether the start tag `tag` (`<template …>`) carries `id="kb-prompt"`.
fn is_prompt_template(tag: &str) -> bool {
    TAG_ATTR
        .captures_iter(&tag["<template".len()..tag.len() - 1])
        .find(|c| c[1].eq_ignore_ascii_case("id"))
        .and_then(|c| c.get(2).or_else(|| c.get(3)).or_else(|| c.get(4)))
        .is_some_and(|value| value.as_str() == "kb-prompt")
}

/// Byte ranges of `body` that Markdown shows as code: code blocks and inline
/// code spans, from the same parse the renderer uses.
fn code_ranges(body: &str) -> Vec<Range<usize>> {
    use comrak::nodes::NodeValue;
    let arena = comrak::Arena::new();
    let root = comrak::parse_document(&arena, body, &crate::markdown::kb_options());
    // comrak positions are a 1-based line and a 1-based byte column.
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(body.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let line_start = |line: usize| {
        line_starts
            .get(line.saturating_sub(1))
            .copied()
            .unwrap_or(body.len())
    };
    let mut out = Vec::new();
    for node in root.descendants() {
        let ast = node.data();
        let (start, end) = (ast.sourcepos.start, ast.sourcepos.end);
        let lines = line_start(start.line)..line_start(end.line + 1);
        match &ast.value {
            NodeValue::CodeBlock(_) => out.push(lines),
            NodeValue::Code(_) => {
                let span = line_start(start.line) + start.column.saturating_sub(1)
                    ..line_start(end.line) + end.column;
                // Columns can be off inside a table cell; the span has to start
                // and end on its backticks, or the whole line counts as code.
                let exact = body
                    .get(span.clone())
                    .is_some_and(|s| s.starts_with('`') && s.ends_with('`'));
                out.push(if exact { span } else { lines });
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache_with(strip: bool, rules: Vec<(&str, &str)>) -> OutboundCache {
        OutboundCache {
            strip_kb_prompt: strip,
            rules: rules
                .into_iter()
                .map(|(p, r)| CompiledRule {
                    regex: Regex::new(p).unwrap(),
                    replacement: r.to_string(),
                })
                .collect(),
        }
    }

    // invariant:5 kb-prompt
    #[test]
    fn scrub_strips_kb_prompt_template() {
        let html = r##"<html><body>
            <h1>Hi</h1>
            <template id="kb-prompt">SECRET PROMPT TEXT</template>
            <p>visible</p>
        </body></html>"##;
        let cache = cache_with(true, vec![]);
        let out = scrub(html, &cache);
        assert!(!out.contains("SECRET PROMPT TEXT"));
        assert!(out.contains("<p>visible</p>"));
        assert!(out.contains("<h1>Hi</h1>"));
    }

    #[test]
    fn scrub_applies_regex_redactions_in_order() {
        let html = "Email: alice@example.com, ID: 1234-5678";
        let cache = cache_with(
            false,
            vec![
                (r"[\w.+-]+@[\w-]+\.[\w.-]+", "<email>"),
                (r"\d{4}-\d{4}", "<id>"),
            ],
        );
        let out = scrub(html, &cache);
        assert_eq!(out, "Email: <email>, ID: <id>");
    }

    #[test]
    fn scrub_combines_strip_then_regex() {
        let html = r##"<template id="kb-prompt">prompt</template>
            See alice@example.com"##;
        let cache = cache_with(true, vec![(r"[\w.+-]+@[\w-]+\.[\w.-]+", "<email>")]);
        let out = scrub(html, &cache);
        assert!(!out.contains("prompt"));
        assert!(!out.contains("alice@example.com"));
        assert!(out.contains("<email>"));
    }

    #[test]
    fn scrub_noop_when_no_rules_and_no_strip() {
        let html = "<p>hi</p>";
        let cache = cache_with(false, vec![]);
        // (this exact configuration would have OutboundCache::from_section
        // return None, but the scrub path still no-ops.)
        let out = scrub(html, &cache);
        assert_eq!(out, html);
    }

    #[test]
    fn scrub_export_always_strips_even_without_config() {
        // The share variant must drop the kb-prompt with NO outbound config
        // at all (None) — the serve-path `scrub` would not.
        let html = r##"<p>keep</p><template id="kb-prompt">LEAK</template>"##;
        let out = scrub_export(html, None);
        assert!(!out.contains("LEAK"));
        assert!(out.contains("keep"));
    }

    #[test]
    fn scrub_export_also_applies_redactions() {
        let html = r##"<template id="kb-prompt">x</template>Email a@b.com"##;
        let cache = cache_with(false, vec![(r"[\w.+-]+@[\w-]+\.[\w.-]+", "<email>")]);
        let out = scrub_export(html, Some(&cache));
        assert!(!out.contains("x</template>") && !out.contains("a@b.com"));
        assert!(out.contains("<email>"));
    }

    #[test]
    fn scrub_export_markdown_is_byteperfect_without_rules() {
        // Raw `.md` source must survive untouched when there are no outbound
        // rules — no lol-html re-serialisation of `<`, `&`, or whitespace.
        let md = "# Title\n\nA `<tag>` & an & entity.\n\n- a\n- b\n";
        assert_eq!(scrub_export_markdown(md, None), md);
    }

    #[test]
    fn scrub_export_markdown_strips_the_prompt_and_applies_redactions() {
        // The strip does not depend on `[outbound] strip_kb_prompt`.
        let md = "See alice@example.com. <template id=\"kb-prompt\">SECRET</template> & more";
        let cache = cache_with(false, vec![(r"[\w.+-]+@[\w-]+\.[\w.-]+", "<email>")]);
        assert_eq!(
            scrub_export_markdown(md, Some(&cache)),
            "See <email>  & more"
        );
    }

    #[test]
    fn scrub_export_markdown_cuts_exactly_the_inline_template() {
        let before = "---\ntitle: T & U\n---\n# Title\n\n<b>raw</b>  two spaces\n\n";
        let after = "\n\n- a\n- `<b>` &amp; c\n\n<template id=\"other\">kept</template>\n";
        for prompt in [
            "<template id=\"kb-prompt\">\nSECRET\nlines\n</template>",
            "<TEMPLATE class='x' ID=kb-prompt>SECRET</TEMPLATE>",
            "<template\n  data-n=\"a > b\"\n  id='kb-prompt'>SECRET</template >",
            // An end tag the prompt only quotes does not end it.
            "<template id=\"kb-prompt\">\nSECRET\n\n```html\n</template>\n```\n\nSECRET\n</template>",
            "<template id=\"kb-prompt\">SECRET <!-- </template> --> SECRET</template>",
            // A nested template belongs to the prompt.
            "<template id=\"kb-prompt\"><template>SECRET</template>SECRET</template>",
        ] {
            assert_eq!(
                scrub_export_markdown(&format!("{before}{prompt}{after}"), None),
                format!("{before}{after}"),
                "prompt form: {prompt}"
            );
        }
    }

    #[test]
    fn scrub_export_markdown_keeps_a_mention_in_code() {
        let fenced = "# How to\n\n```html\n<template id=\"kb-prompt\">\nyour prompt\n</template>\n```\n\nBody.\n";
        let listed = "- step\n\n  ~~~\n  <template id=\"kb-prompt\">\n  ~~~\n\nBody.\n";
        let inline = "Put it in `<template id=\"kb-prompt\">` and\nclose ``</template>`` after.\n";
        let table =
            "| a \\| b | tag |\n|---|---|\n| x \\| y | `<template id=\"kb-prompt\">` |\n\nBody.\n";
        let escaped = "Write \\<template id=\"kb-prompt\"> as text.\n\nBody.\n";
        for md in [fenced, listed, inline, table, escaped] {
            assert_eq!(scrub_export_markdown(md, None), md);
        }
    }

    #[test]
    fn scrub_export_markdown_tells_a_mention_from_the_real_template() {
        let mention = "Use `<template id=\"kb-prompt\">`:\n\n```\n<template id=\"kb-prompt\">x</template>\n```\n\n";
        let md = format!("{mention}<template id=\"kb-prompt\">SECRET</template>\nend\n");
        assert_eq!(
            scrub_export_markdown(&md, None),
            format!("{mention}\nend\n")
        );
    }

    #[test]
    fn scrub_export_markdown_cuts_an_unclosed_template_to_the_end() {
        let md = "# Title\n\nBody.\n\n<template id=\"kb-prompt\">\nSECRET\n\nmore SECRET\n";
        assert_eq!(scrub_export_markdown(md, None), "# Title\n\nBody.\n\n");
    }

    #[test]
    fn scrub_export_markdown_never_leaves_a_prompt_the_page_would_carry() {
        // Markdown escapes a `<!--` its paragraph does not close, so the
        // template below is live although the source reads as commented out.
        let md = "Open <!-- here\n\n<template id=\"kb-prompt\">SECRET</template>\n\n--> close\n";
        assert_eq!(scrub_export_markdown(md, None), "Open <!-- here\n\n");
    }
}
