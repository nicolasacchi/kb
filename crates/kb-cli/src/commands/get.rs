//! `kb get <id-or-path> [--kb] [--format json|md|html|text] [--no-record]` —
//! single-artifact lookup via the daemon. v0.4 D2 —
//! Claude-Code-friendly retrieval verb that pairs with `kb search`
//! (`kb search` → pick id → `kb get <id>`).
//!
//! `--format text` is the body as readable plain text: the served HTML
//! (Markdown sources arrive rendered) through the reader's sanitiser and
//! the text converter in `kb_core::guest::text`.
//!
//! GC-F1: like `kb cat`/`kb read`, a successful get records a
//! `history` "open" row tagged `source: "cli"` (default on;
//! `--no-record` opts out). `get` is purely daemon-backed — there is
//! no offline path — so recording needs no `--record` opt-in
//! counterpart; the write is best-effort and never fails the read.

use anyhow::{anyhow, Context, Result};
use kb_core::guest::text::{to_text, TextCtx};
use kb_core::reader_html::{render_body, RenderCtx, DEFAULT_MAX_DATA_IMAGE_BYTES};
use std::collections::HashMap;
use std::io::Write;

const FORMATS: [&str; 4] = ["json", "md", "html", "text"];

pub async fn run(
    target: &str,
    kb: Option<&str>,
    format: &str,
    daemon: Option<&str>,
    bearer: Option<&str>,
    no_record: bool,
) -> Result<()> {
    let base = daemon
        .unwrap_or("http://127.0.0.1:4000")
        .trim_end_matches('/');
    let kb = kb.ok_or_else(|| anyhow!("--kb is required"))?;
    if !FORMATS.contains(&format) {
        return Err(anyhow!(
            "unknown --format {format:?}; expected one of: {}",
            FORMATS.join(", ")
        ));
    }
    let id = crate::http::resolve_artifact_id(kb, target, Some(base), bearer).await?;
    let id = id.as_str();
    match format {
        "json" => fetch_metadata_json(base, kb, id, bearer).await?,
        "md" => fetch_metadata_md(base, kb, id, bearer).await?,
        "text" => {
            let text = artifact_text(&fetch_html(base, kb, id, bearer).await?)?;
            write_body(&format!("{text}\n"))?;
        }
        _ => write_body(&fetch_html(base, kb, id, bearer).await?)?,
    }

    if !no_record {
        // Best-effort: the default-on path shouldn't fail `get` over a
        // telemetry write. `--no-record` skips this branch entirely.
        if let Err(e) = crate::http::record_open_cli(base, kb, id, bearer).await {
            eprintln!("kb get: warning: history record failed: {e}");
        }
    }
    Ok(())
}

/// Body to stdout. A reader that stops early (`… | head`) is not an error.
fn write_body(body: &str) -> Result<()> {
    let mut out = std::io::stdout();
    match out.write_all(body.as_bytes()).and_then(|()| out.flush()) {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        r => r.context("write to stdout"),
    }
}

fn client(bearer: Option<&str>) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder().timeout(std::time::Duration::from_secs(10));
    if let Some(token) = bearer {
        let mut headers = reqwest::header::HeaderMap::new();
        let value = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
            .context("bearer token contained an invalid header byte")?;
        headers.insert(reqwest::header::AUTHORIZATION, value);
        builder = builder.default_headers(headers);
    }
    builder.build().context("reqwest client")
}

async fn fetch_metadata_json(base: &str, kb: &str, id: &str, bearer: Option<&str>) -> Result<()> {
    let url = format!(
        "{base}/api/kb/{}/docs/{}",
        crate::http::encode_path_segment(kb),
        crate::http::encode_path_segment(id),
    );
    let resp = client(bearer)?
        .get(&url)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?
        .error_for_status()
        .with_context(|| format!("GET {url}"))?;
    let body: serde_json::Value = resp.json().await?;
    println!("{}", serde_json::to_string_pretty(&body)?);
    Ok(())
}

async fn fetch_metadata_md(base: &str, kb: &str, id: &str, bearer: Option<&str>) -> Result<()> {
    let url = format!(
        "{base}/api/kb/{}/docs/{}",
        crate::http::encode_path_segment(kb),
        crate::http::encode_path_segment(id),
    );
    let body: serde_json::Value = client(bearer)?
        .get(&url)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?
        .error_for_status()
        .with_context(|| format!("GET {url}"))?
        .json()
        .await?;
    let title = body["title"].as_str().unwrap_or("(untitled)");
    let path = body["path"].as_str().unwrap_or("?");
    let category = body["kb_category"].as_str().unwrap_or("-");
    println!("# {title}\n\n- id: `{id}`\n- kb: `{kb}`\n- path: `{path}`\n- category: {category}\n");
    Ok(())
}

/// An artifact's HTML as plain text: headings, lists, table cells and link
/// labels kept; script, style and the kb-prompt template dropped; images and
/// inline SVG reduced to a marker.
fn artifact_text(html: &str) -> Result<String> {
    // No link map: a relative link keeps its label and loses its target, an
    // external one prints its URL after the label.
    let links = HashMap::new();
    let html = html.replacen(kb_core::markdown::MD_BAR, "", 1);
    let body = render_body(
        &html,
        &RenderCtx {
            rules: None,
            resolved: &links,
            doc_href: &|id| id.to_string(),
            max_data_image_bytes: DEFAULT_MAX_DATA_IMAGE_BYTES,
            print_external_urls: true,
        },
    )
    .context("convert to text")?;
    let ctx = TextCtx {
        kb: "",
        links: &links,
        redact: None,
    };
    let text = to_text(&body, &ctx)
        .map_err(|_| anyhow!("artifact exceeds the text conversion budget; use --format html"))?;
    Ok(text.text().trim_end().to_string())
}

async fn fetch_html(base: &str, kb: &str, id: &str, bearer: Option<&str>) -> Result<String> {
    let url = format!(
        "{base}/api/kb/{}/artifact/{}",
        crate::http::encode_path_segment(kb),
        crate::http::encode_path_segment(id),
    );
    let body = client(bearer)?
        .get(&url)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?
        .error_for_status()
        .with_context(|| format!("GET {url}"))?
        .text()
        .await?;
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::artifact_text;

    #[test]
    fn text_keeps_structure_and_drops_script_style_and_prompt() {
        let html = r##"<!doctype html><html><head><title>T</title><style>p{color:red}</style></head>
<body><template id="kb-prompt">hidden prompt</template><script>var hiddenScript = 1;</script>
<h1>Main &amp; more</h1><p>See <a href="other.html">the other page</a> and
<a href="https://example.com/x">the site</a>.</p>
<ul><li>first item</li><li>second item</li></ul>
<h2 id="t">Numbers</h2>
<table><thead><tr><th>Name</th><th>Count</th></tr></thead>
<tbody><tr><td>alpha</td><td>42</td></tr></tbody></table></body></html>"##;
        let text = artifact_text(html).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines.contains(&"# Main & more"), "{text}");
        assert!(lines.contains(&"## Numbers"), "{text}");
        assert!(lines.contains(&"- first item"), "{text}");
        assert!(text.contains("the other page"), "{text}");
        assert!(text.contains("the site (https://example.com/x)"), "{text}");
        let row = lines.iter().find(|l| l.contains("alpha")).expect("row");
        assert!(row.contains("42"), "{text}");
        for gone in ["hidden", "color:red", "<p>", "other.html"] {
            assert!(!text.contains(gone), "{gone} leaked: {text}");
        }
    }
}
