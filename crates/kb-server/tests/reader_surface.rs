//! The reader surface (`[reader]`) as it is mounted in the REAL router.
//!
//! The reader is a second trust boundary beside the operator tier, so every
//! property that matters is pinned here against `build_router`, over raw
//! HTTP/1.1 with an attacker-chosen `Host`, never against a hand-built
//! miniature (the lesson of `host_guard_router.rs`). Every request originates
//! from a LOOPBACK peer: the reader must give that peer no bypass.
//!
//! Hostnames in this file are `reader.example.com` / `kb.example.com`.
//!
//! The reader is read-only except for two opt-in grants, so the second half of
//! this file pins the display preferences (text size, article view), every
//! gate of the comment forms, and the reading state a link keeps for the user
//! it reads as (`alice`, whom the website knows by the same name).

mod common;

use kb_core::config::{
    CaptureSection, DaemonSection, DefaultsSection, KbConfig, KbSection, OutboundSection,
    ReaderSection, RegexRule, ServerSection, UiSection,
};
use kb_core::paths::KbPaths;
use kb_core::reader_tokens;
use kb_core::types::KbName;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

const READER_HOST: &str = "reader.example.com";
const PARENT_HOST: &str = "kb.example.com";
/// The operator's bearer, written to the daemon's token file so `/api` would
/// admit it from a non-loopback peer. It must buy NOTHING on the reader Host.
const OPERATOR_BEARER: &str = "operator-bearer-fixture-0123456789";
const SPA_MARKER: &str = "SPA-SHELL-MARKER-DO-NOT-LEAK";

// ---------------------------------------------------------------- fixture ----

fn kb_section(path: PathBuf) -> KbSection {
    KbSection {
        path,
        skip_patterns: Vec::new(),
        ui: UiSection::default(),
        embedding_model: None,
        reranker_model: None,
        chunked_embeddings: false,
        graph_boost: None,
        outbound: None,
        atlas: None,
        templates: BTreeMap::new(),
        memory_scope: None,
        project_slugs: Vec::new(),
        default_search_category: None,
        code_url: None,
        code_repos: Default::default(),
        decay_policy: None,
        versions: None,
        git_dir: None,
        git_prefix: None,
        reading_progress: None,
        search: Default::default(),
        indexable_extensions: None,
        reconcile_secs: None,
        capture_dir: None,
        resurface: None,
        slo: None,
        id_patterns: Vec::new(),
    }
}

#[derive(Clone)]
struct Opts {
    reader_enabled: bool,
    rate_per_minute: u32,
    fail_per_minute: u32,
    max_doc_bytes: u64,
    page_size: usize,
    spa: bool,
    wait_for_index: bool,
    /// `[reader] unsafe_allow_personal_corpora`: waives the CONFIG-time
    /// refusals, leaving only the request-time floor.
    unsafe_personal: bool,
    /// `[reader] comment_corpora`.
    comment_corpora: Vec<&'static str>,
    /// `[reader] comments_per_hour`.
    comments_per_hour: u32,
    /// `[reader] frame_ancestors`.
    frame_ancestors: Vec<&'static str>,
    /// Extra `pub` documents for the search tests (a redacted value, the same
    /// word in plain prose beside a redacted value, a term only in a kb-prompt,
    /// a kb-prompt written with markup, a value straddling the excerpt cap).
    /// Off by default so every other test sees the original corpus.
    search_docs: bool,
    /// `[kb.pub.search] typo_tolerance`, for the operator-search twin test.
    typo: bool,
    /// `[reader] reading_users = ["alice"]`, and a document of several pages
    /// (`Long Read`) in `pub`.
    reading: bool,
    /// Short documents `Tale 00`, `Tale 01`, ... in `pub`, each with a value
    /// the corpus rules withhold in its title, and a kb-prompt.
    tales: usize,
    /// One more `[outbound]` rule of `pub`.
    extra_rule: Option<&'static str>,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            reader_enabled: true,
            rate_per_minute: 1000,
            fail_per_minute: 1000,
            max_doc_bytes: 20_000,
            page_size: 2,
            spa: false,
            wait_for_index: true,
            unsafe_personal: false,
            comment_corpora: vec!["pub"],
            comments_per_hour: 500,
            frame_ancestors: Vec::new(),
            search_docs: false,
            typo: false,
            reading: false,
            tales: 0,
            extra_rule: None,
        }
    }
}

struct Fx {
    tmp: tempfile::TempDir,
    addr: std::net::SocketAddr,
    tokens_dir: PathBuf,
    /// The daemon's state directory (last-use is persisted here).
    state_dir: PathBuf,
    /// Live token, grants pub + the personal corpora (which must still 404).
    good: String,
    good_id: String,
    expired: String,
    revoked: String,
    /// title -> doc id, for the `pub` corpus.
    pub_ids: BTreeMap<String, String>,
    other_id: String,
    /// Live token with the comments grant (label `Kindle PW`): pub + the
    /// others + `lib`.
    commenter: String,
    commenter_id: String,
    /// A second, independent commenting token.
    commenter2: String,
    /// Comment-granted records that are dead.
    commenter_expired: String,
    commenter_revoked: String,
    /// The document in `lib` (a reader corpus that is NOT a comment corpus and
    /// records no reading).
    lib_id: String,
    /// Live token with the comments grant that reads as `alice`: pub + lib.
    reader: String,
}

fn write_doc(dir: &Path, name: &str, body: &str) {
    let p = dir.join(name);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

const PROMPT_TAG: &str = "kb-prompt";

fn alpha_html() -> String {
    format!(
        r##"<!doctype html><html><head><title>Alpha Report</title>
<style>body{{color:red}}</style><script>window.LEAK_SCRIPT=1</script></head>
<body onload="LEAK_ONLOAD()"><template id="{PROMPT_TAG}">PROMPT-LEAK-MARKER</template>
<h1 id="intro">Alpha Report</h1>
<p>Contact SECRET-123 now. The zebrafish appears here.</p>
<p><a href="beta.html#part">to beta</a> <a href="https://evil.example/x">external site</a>
<a href="#intro">top</a> <a href="gone.html">gone link</a></p>
<svg><text>SVG-LEAK-TEXT</text></svg><img src="https://evil.example/t.png" alt="remote">
<h2 id="part">Part</h2><p onclick="LEAK_CLICK()">tail</p></body></html>"##
    )
}

/// The paragraphs of [`long_html`], each with a word of its own.
const LONG_PARAGRAPHS: usize = 16;

/// Four pages: the introduction (300 words), `Costs` over two (1000 words),
/// and a section (300 words) whose heading holds a value the corpus rules
/// withhold and has no id of its own.
fn long_html(first_word: &str) -> String {
    let para = |n: usize| format!("<p>para-{n:02} {}</p>\n", "word ".repeat(99));
    let paras = |from: usize, to: usize| (from..to).map(para).collect::<String>();
    format!(
        "<html><head><title>Long Read</title><meta name=\"kb-tags\" content=\"ink, travel\"></head><body>\
<h1>Long Read</h1>\n<p>{first_word}</p>{}<h2 id=\"costs\">Costs</h2>\n{}<h2>Key <span id=\"SECRET-777\">SECRET-777</span> part</h2>\n{}</body></html>",
        paras(0, 3),
        paras(3, 13),
        paras(13, LONG_PARAGRAPHS)
    )
}

async fn boot(opts: Opts) -> Fx {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();

    let pub_dir = root.join("pub-src");
    write_doc(&pub_dir, "alpha.html", &alpha_html());
    write_doc(
        &pub_dir,
        "beta.html",
        "<html><head><title>Beta Notes</title></head><body><h1>Beta Notes</h1><p>second doc</p></body></html>",
    );
    write_doc(
        &pub_dir,
        "gamma.md",
        "# Gamma Markdown\n\nA markdown doc with a [link](beta.html) and a zebrafish.\n",
    );
    write_doc(
        &pub_dir,
        "sub/delta.html",
        "<html><head><title>Delta Nested</title></head><body><h1>Delta Nested</h1><p>nested</p></body></html>",
    );
    write_doc(
        &pub_dir,
        "big.html",
        &format!(
            "<html><head><title>Big Document</title></head><body><p>{}</p></body></html>",
            "word ".repeat(10_000)
        ),
    );
    if opts.search_docs {
        write_doc(
            &pub_dir,
            "ledger.html",
            "<html><head><title>Ledger Entry</title></head><body><p>The key is SECRET-123456 today. A narwhal swims.</p></body></html>",
        );
        write_doc(
            &pub_dir,
            "garden.html",
            "<html><head><title>Garden Entry</title></head><body><p>A secret garden with a narwhal. The code is SECRET-123456.</p></body></html>",
        );
        write_doc(
            &pub_dir,
            "holder.html",
            &format!(
                "<html><head><title>Prompt Holder</title></head><body><template id=\"{PROMPT_TAG}\">xylophonic zeppelin</template><p>ordinary text</p></body></html>"
            ),
        );
        // A kb-prompt written with markup, no <title> and no visible <h1>: the
        // listed title is the file stem, never the prompt's heading.
        write_doc(
            &pub_dir,
            "markup-holder.html",
            &format!(
                "<html><body><template id=\"{PROMPT_TAG}\"><h1>Prompt Title</h1><h2>Constraints</h2><pre>codename vermilion</pre></template><p>A visible quasar sentence.</p></body></html>"
            ),
        );
        // A Markdown kb-prompt that MENTIONS its own closing tag: the rendered
        // heading is inside the template, a line scan of the source would
        // title the document with it.
        write_doc(
            &pub_dir,
            "leaky-prompt.md",
            "<template id=\"kb-prompt\">\n\nKeep the prompt in `<template id=\"kb-prompt\">...</template>`.\n\n# Codename Carmine constraints\n\n</template>\n\nA visible dolphin sentence.\n",
        );
        // `SECRET-123456` starts at character 395, so the stored 400-character
        // excerpt ends mid-value (`SECRE`), a fragment no rule matches.
        write_doc(
            &pub_dir,
            "straddle.html",
            &format!(
                "<html><head><title>Straddle Doc</title></head><body><p>{}abcd SECRET-123456 and a pelican.</p></body></html>",
                "lorem ".repeat(65)
            ),
        );
    }
    if opts.reading {
        write_doc(&pub_dir, "long.html", &long_html("start"));
    }
    for n in 0..opts.tales {
        write_doc(
            &pub_dir,
            &format!("tale-{n:02}.html"),
            &format!(
                "<html><head><title>Tale {n:02} of SECRET-4242</title></head><body><template id=\"{PROMPT_TAG}\">PROMPT-LEAK-MARKER</template><h1>Tale {n:02} of SECRET-4242</h1><p>Told by Serena.</p></body></html>"
            ),
        );
    }
    let other_dir = root.join("other-src");
    write_doc(
        &other_dir,
        "other.html",
        "<html><head><title>Other Secret Doc</title></head><body><p>OTHER-CORPUS-MARKER zebrafish</p></body></html>",
    );
    let mem_dir = root.join("memory-src");
    write_doc(
        &mem_dir,
        "mem.html",
        "<html><head><title>Memory Secret Doc</title></head><body><p>MEMORY-CORPUS-MARKER zebrafish</p></body></html>",
    );
    // A memory-scope corpus with a NEUTRAL name, so the request-time floor is
    // pinned by its scope and not by what it is called.
    let scoped_dir = root.join("scoped-src");
    write_doc(
        &scoped_dir,
        "sc.html",
        "<html><head><title>Scoped Secret Doc</title></head><body><p>SCOPED-CORPUS-MARKER zebrafish</p></body></html>",
    );
    let lib_dir = root.join("lib-src");
    write_doc(
        &lib_dir,
        "lib.html",
        "<html><head><title>Library Doc</title></head><body><h1>Library Doc</h1><p>lib body</p></body></html>",
    );
    let sess_dir = root.join("sessions-src");
    write_doc(
        &sess_dir,
        "s.html",
        "<html><head><title>Session Secret Doc</title></head><body><p>SESSIONS-CORPUS-MARKER zebrafish</p></body></html>",
    );

    let mut pub_sec = kb_section(pub_dir);
    pub_sec.outbound = Some(OutboundSection {
        strip_kb_prompt: false,
        redactions: std::iter::once(r"SECRET-\d+")
            .chain(opts.extra_rule)
            .map(|pattern| RegexRule {
                pattern: pattern.to_string(),
                replacement: "[redacted]".to_string(),
            })
            .collect(),
    });
    pub_sec.search.typo_tolerance = opts.typo;
    let mut mem_sec = kb_section(mem_dir);
    mem_sec.memory_scope = Some("global".to_string());
    let mut kb_map: BTreeMap<KbName, KbSection> = BTreeMap::new();
    let mut scoped_sec = kb_section(scoped_dir);
    scoped_sec.memory_scope = Some("global".to_string());
    kb_map.insert(KbName::new("memory-notes").unwrap(), mem_sec);
    kb_map.insert(KbName::new("scoped").unwrap(), scoped_sec);
    kb_map.insert(KbName::new("other").unwrap(), kb_section(other_dir));
    kb_map.insert(KbName::new("pub").unwrap(), pub_sec);
    let mut lib_sec = kb_section(lib_dir);
    lib_sec.reading_progress = Some(false);
    kb_map.insert(KbName::new("lib").unwrap(), lib_sec);
    let mut sess_sec = kb_section(sess_dir);
    sess_sec.memory_scope = Some("global".to_string());
    kb_map.insert(KbName::new("sessions").unwrap(), sess_sec);

    let tokens_dir = root.join("reader-tokens");
    let reader = if opts.reader_enabled {
        ReaderSection {
            enabled: true,
            hostname: READER_HOST.to_string(),
            // The ceiling LISTS the personal corpora on purpose: they must
            // still 404 (the request-time refusal), not merely fail config
            // validation. `other` is deliberately NOT listed.
            corpora: vec![
                "pub".into(),
                "memory-notes".into(),
                "sessions".into(),
                "scoped".into(),
                "lib".into(),
            ],
            comment_corpora: opts.comment_corpora.iter().map(|c| c.to_string()).collect(),
            comments_per_hour: opts.comments_per_hour,
            frame_ancestors: opts.frame_ancestors.iter().map(|o| o.to_string()).collect(),
            reading_users: if opts.reading {
                vec!["alice".into()]
            } else {
                vec![]
            },
            unsafe_allow_personal_corpora: opts.unsafe_personal,
            tokens_dir: tokens_dir.to_string_lossy().into_owned(),
            page_size: opts.page_size,
            max_doc_bytes: opts.max_doc_bytes,
            rate_per_minute: opts.rate_per_minute,
            fail_per_minute: opts.fail_per_minute,
            ..Default::default()
        }
    } else {
        ReaderSection::default()
    };

    let server = ServerSection {
        capture: Some(CaptureSection {
            default_kb: Some("other".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let daemon_name = format!("test-{}", root.file_name().unwrap().to_string_lossy());
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon_name.clone()),
        },
        server,
        ui: UiSection::default(),
        kb: kb_map,
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        reader,
        ..Default::default()
    };

    let paths = KbPaths::rooted_at(&root, daemon_name);
    let state_dir = paths.state.clone();
    std::fs::create_dir_all(&paths.config).unwrap();
    std::fs::write(paths.token_file(), OPERATOR_BEARER).unwrap();

    // Tokens: one live, one already expired, one live-then-revoked on disk.
    let now = chrono::Utc::now().timestamp();
    let kbs = vec![
        "pub".to_string(),
        "other".to_string(),
        "memory-notes".into(),
        "sessions".into(),
        "scoped".into(),
    ];
    let (good, good_rec) = reader_tokens::issue(
        &reader_tokens::READER,
        "device",
        kbs.clone(),
        now,
        now + 86_400,
        false,
    )
    .unwrap();
    let (expired, expired_rec) = reader_tokens::issue(
        &reader_tokens::READER,
        "old",
        kbs.clone(),
        now - 200,
        now - 100,
        false,
    )
    .unwrap();
    let (revoked, mut revoked_rec) = reader_tokens::issue(
        &reader_tokens::READER,
        "lost",
        kbs,
        now,
        now + 86_400,
        false,
    )
    .unwrap();
    revoked_rec.revoked = true;
    revoked_rec.revoked_at = Some(now);
    let mut ckbs = vec![
        "pub".to_string(),
        "other".to_string(),
        "memory-notes".into(),
        "sessions".into(),
        "scoped".into(),
        "lib".into(),
    ];
    let (commenter, mut commenter_rec) = reader_tokens::issue(
        &reader_tokens::READER,
        "Kindle PW",
        ckbs.clone(),
        now,
        now + 86_400,
        false,
    )
    .unwrap();
    commenter_rec.comments = true;
    let (commenter2, mut commenter2_rec) = reader_tokens::issue(
        &reader_tokens::READER,
        "Second Device",
        ckbs.clone(),
        now,
        now + 86_400,
        false,
    )
    .unwrap();
    commenter2_rec.comments = true;
    let (commenter_expired, mut commenter_expired_rec) = reader_tokens::issue(
        &reader_tokens::READER,
        "old",
        ckbs.clone(),
        now - 200,
        now - 100,
        false,
    )
    .unwrap();
    commenter_expired_rec.comments = true;
    let (reader_token, mut reader_rec) = reader_tokens::issue(
        &reader_tokens::READER,
        "E-reader",
        vec!["pub".into(), "lib".into(), "other".into()],
        now,
        now + 86_400,
        false,
    )
    .unwrap();
    reader_rec.comments = true;
    reader_rec.reads_as = Some("alice".into());
    ckbs.truncate(5);
    let (commenter_revoked, mut commenter_revoked_rec) = reader_tokens::issue(
        &reader_tokens::READER,
        "lost",
        ckbs,
        now,
        now + 86_400,
        false,
    )
    .unwrap();
    commenter_revoked_rec.comments = true;
    commenter_revoked_rec.revoked = true;
    commenter_revoked_rec.revoked_at = Some(now);
    for r in [
        &good_rec,
        &expired_rec,
        &revoked_rec,
        &commenter_rec,
        &commenter2_rec,
        &commenter_expired_rec,
        &commenter_revoked_rec,
        &reader_rec,
    ] {
        reader_tokens::write_record(&tokens_dir, r).unwrap();
    }

    let spa_dist = if opts.spa {
        let d = root.join("spa");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("index.html"),
            format!("<!doctype html><html><body>{SPA_MARKER}</body></html>"),
        )
        .unwrap();
        Some(d)
    } else {
        None
    };
    let (addr, _task) = kb_server::serve_on_random_port_with_paths_and_spa(cfg, paths, spa_dist)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;

    let mut pub_ids = BTreeMap::new();
    let mut other_id = String::new();
    let mut lib_id = String::new();
    if opts.wait_for_index {
        common::wait_docs_listed(addr, "lib", 1).await;
        lib_id = api_titles(addr, "lib").await.into_values().next().unwrap();
        let searched = if opts.search_docs { 5 } else { 0 };
        let docs = 5 + searched + usize::from(opts.reading) + opts.tales;
        common::wait_docs_listed(addr, "pub", docs).await;
        common::wait_docs_listed(addr, "other", 1).await;
        for (title, id) in api_titles(addr, "pub").await {
            pub_ids.insert(title, id);
        }
        other_id = api_titles(addr, "other")
            .await
            .into_values()
            .next()
            .unwrap();
    }
    Fx {
        tmp,
        addr,
        tokens_dir,
        state_dir,
        good,
        good_id: good_rec.id,
        expired,
        revoked,
        pub_ids,
        other_id,
        commenter,
        commenter_id: commenter_rec.id,
        commenter2,
        commenter_expired,
        commenter_revoked,
        lib_id,
        reader: reader_token,
    }
}

async fn api_titles(addr: std::net::SocketAddr, kb: &str) -> BTreeMap<String, String> {
    let docs: Vec<serde_json::Value> = reqwest::Client::new()
        .get(format!("http://{addr}/api/kb/{kb}/docs?limit=200"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    docs.iter()
        .map(|d| {
            (
                d["title"].as_str().unwrap_or("").to_string(),
                d["id"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

// ------------------------------------------------------------------- http ----

#[derive(Debug, Clone, PartialEq, Eq)]
struct Resp {
    status: u16,
    /// Lower-cased names, `date` removed (the only legitimately varying one).
    headers: Vec<(String, String)>,
    body: String,
}

impl Resp {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    fn raw_headers(&self) -> String {
        self.headers
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn dechunk(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(pos) = rest.windows(2).position(|w| w == b"\r\n") {
        let size =
            usize::from_str_radix(std::str::from_utf8(&rest[..pos]).unwrap_or("0").trim(), 16)
                .unwrap_or(0);
        if size == 0 {
            break;
        }
        let start = pos + 2;
        if start + size > rest.len() {
            break;
        }
        out.extend_from_slice(&rest[start..start + size]);
        rest = &rest[(start + size + 2).min(rest.len())..];
    }
    out
}

async fn send(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    host: &str,
    extra: &[(&str, &str)],
) -> Resp {
    send_raw(addr, method, path, host, extra, b"").await
}

/// A urlencoded form post (the shape a browser sends), with a real
/// `Content-Length`.
async fn send_form(
    addr: std::net::SocketAddr,
    path: &str,
    host: &str,
    extra: &[(&str, &str)],
    body: &str,
) -> Resp {
    let mut headers = vec![("Content-Type", "application/x-www-form-urlencoded")];
    headers.extend_from_slice(extra);
    send_raw(addr, "POST", path, host, &headers, body.as_bytes()).await
}

async fn send_raw(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    host: &str,
    extra: &[(&str, &str)],
    body: &[u8],
) -> Resp {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\n");
    for (k, v) in extra {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    ));
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    // The server may answer (and close) before an over-large body is sent in
    // full: a failed write or a reset read is not a test failure, the
    // response that did arrive is what is asserted.
    let _ = stream.write_all(req.as_bytes()).await;
    let _ = stream.write_all(body).await;
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf).await;
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or(buf.len());
    let head = String::from_utf8_lossy(&buf[..split]).into_owned();
    let raw_body = if split + 4 <= buf.len() {
        &buf[split + 4..]
    } else {
        &[][..]
    };
    let mut lines = head.lines();
    let status: u16 = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let mut headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .filter(|(k, _)| k != "date")
        .collect();
    headers.sort();
    let chunked = headers
        .iter()
        .any(|(k, v)| k == "transfer-encoding" && v.contains("chunked"));
    let body_bytes = if chunked {
        dechunk(raw_body)
    } else {
        raw_body.to_vec()
    };
    Resp {
        status,
        headers,
        body: String::from_utf8_lossy(&body_bytes).into_owned(),
    }
}

async fn get(fx: &Fx, path: &str) -> Resp {
    send(fx.addr, "GET", path, READER_HOST, &[]).await
}

fn r(token: &str, tail: &str) -> String {
    format!("/r/{token}{tail}")
}

/// Resolve `href` against `base` (an absolute path, maybe with a query) the
/// way a browser does for same-origin relative references.
fn resolve(base: &str, href: &str) -> String {
    let href = href.replace("&amp;", "&");
    let href = href.split('#').next().unwrap_or("");
    let base_path = base.split('?').next().unwrap_or("");
    if href.is_empty() {
        return base_path.to_string();
    }
    let (hp, hq) = match href.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (href, None),
    };
    let mut segs: Vec<&str> = if hp.starts_with('/') {
        Vec::new()
    } else {
        let dir = &base_path[..base_path.rfind('/').map(|i| i + 1).unwrap_or(0)];
        dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    let mut trailing = hp.ends_with('/');
    if hp.is_empty() {
        trailing = base_path.ends_with('/');
    }
    for s in hp.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                segs.pop();
            }
            s => segs.push(s),
        }
    }
    if hp.ends_with("/.") || hp.ends_with("/..") || hp == "." || hp == ".." {
        trailing = true;
    }
    let mut out = format!("/{}", segs.join("/"));
    if trailing && !out.ends_with('/') {
        out.push('/');
    }
    if let Some(q) = hq {
        out.push('?');
        out.push_str(q);
    }
    out
}

fn links_in(body: &str) -> Vec<String> {
    // A `method="post"` form is not a link: following its action with a GET
    // is not what a browser does.
    let post_form = regex::Regex::new(r#"<form[^>]*method="post"[^>]*>"#).unwrap();
    let body = post_form.replace_all(body, "");
    let re = regex::Regex::new(r#"(?:href|action)="([^"]*)""#).unwrap();
    re.captures_iter(&body).map(|c| c[1].to_string()).collect()
}

fn assert_uniform_404(resp: &Resp, what: &str) {
    assert_eq!(resp.status, 404, "{what}: {resp:?}");
    assert!(
        resp.body.is_empty(),
        "{what}: refusal must have an empty body: {resp:?}"
    );
}

// ------------------------------------------------------------------ tests ----

#[tokio::test]
async fn reader_disabled_by_default_404() {
    let fx = boot(Opts {
        reader_enabled: false,
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    // With no `[reader]` the reader Host is just an unknown Host: a reader
    // path behaves exactly like any other unmatched path on that Host.
    let probe = send(fx.addr, "GET", &r(&fx.good, "/"), READER_HOST, &[]).await;
    let baseline = send(fx.addr, "GET", "/no-such-page/", READER_HOST, &[]).await;
    assert_eq!(probe.status, baseline.status, "{probe:?} vs {baseline:?}");
    assert_eq!(probe.body, baseline.body);
    assert!(!probe.body.contains("Library"), "{probe:?}");
}

#[tokio::test]
async fn valid_token_home_lists_only_allowed_corpora() {
    let fx = boot(Opts::default()).await;
    let home = get(&fx, &r(&fx.good, "/")).await;
    assert_eq!(home.status, 200, "{home:?}");
    assert!(home.body.contains("Library"));
    assert!(home.body.contains(">pub<"), "{}", home.body);
    // Not in the ceiling, memory-scoped, and sessions: never named, counted
    // or sampled, even though the token itself names them all.
    for hidden in [
        ">other<",
        "memory-notes",
        "sessions",
        "Other Secret Doc",
        "Memory Secret Doc",
        "Session Secret Doc",
    ] {
        assert!(
            !home.body.contains(hidden),
            "`{hidden}` leaked onto the home page: {}",
            home.body
        );
    }
    assert!(
        home.body.contains("5 documents"),
        "count derives from the grant only: {}",
        home.body
    );
    assert!(home.body.contains("Alpha Report") || home.body.contains("Beta Notes"));
}

#[tokio::test]
async fn bad_token_404_identical_to_unknown_path() {
    let fx = boot(Opts::default()).await;
    let unknown_path = send(fx.addr, "GET", "/nothing/here", READER_HOST, &[]).await;
    assert_uniform_404(&unknown_path, "unknown path");
    let wrong_shape = get(&fx, "/r/short/").await;
    let wrong_token = get(&fx, &r(&format!("kbr_{}", "A".repeat(43)), "/")).await;
    let valid_unknown_route = get(&fx, &r(&fx.good, "/zzz/qqq")).await;
    let post = send(fx.addr, "POST", &r(&fx.good, "/"), READER_HOST, &[]).await;
    for (what, resp) in [
        ("short token", &wrong_shape),
        ("well-formed but unknown token", &wrong_token),
        ("valid token, unknown route", &valid_unknown_route),
    ] {
        assert_eq!(
            resp, &unknown_path,
            "{what} must be byte-identical to an unknown path"
        );
    }
    assert_uniform_404(&post, "POST");
    assert_eq!(
        post.headers, unknown_path.headers,
        "POST must carry the same refusal"
    );
}

#[tokio::test]
async fn expired_token_404() {
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    let baseline = get(&fx, &r(&format!("kbr_{}", "B".repeat(43)), "/")).await;
    let resp = get(&fx, &r(&fx.expired, "/")).await;
    assert_eq!(resp, baseline);
    assert_uniform_404(&resp, "expired");
    // The live token next to it still works, so the 404 above is the expiry
    // check and not a broken store.
    assert_eq!(get(&fx, &r(&fx.good, "/")).await.status, 200);
}

#[tokio::test]
async fn revoked_token_404_after_file_reload() {
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    // The fixture wrote `revoked` already revoked: refused.
    assert_uniform_404(&get(&fx, &r(&fx.revoked, "/")).await, "revoked at boot");
    // Revoke the LIVE token the way the CLI does: tmp + rename-replace over
    // the existing record. The daemon must notice within its re-stat window
    // (a bind-mounted single file would have kept the old inode).
    assert_eq!(get(&fx, &r(&fx.good, "/")).await.status, 200);
    let now = chrono::Utc::now().timestamp();
    let rec =
        reader_tokens::revoke(&reader_tokens::READER, &fx.tokens_dir, &fx.good_id, now).unwrap();
    assert!(rec.revoked);
    let fxr = &fx;
    common::poll_until("the revoked token to stop working", || async move {
        let resp = get(fxr, &r(&fxr.good, "/")).await;
        (resp.status == 404).then_some(())
    })
    .await;
    assert_uniform_404(&get(&fx, &r(&fx.good, "/")).await, "revoked after reload");
}

#[tokio::test]
async fn corrupt_record_fails_closed_then_recovers() {
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    assert_eq!(get(&fx, &r(&fx.good, "/")).await.status, 200);
    let bad = fx.tokens_dir.join("deadbeef.json");
    std::fs::write(&bad, b"{ this is not json").unwrap();
    let fxr = &fx;
    common::poll_until("an unparsable record to deny every token", || async move {
        (get(fxr, &r(&fxr.good, "/")).await.status == 404).then_some(())
    })
    .await;
    std::fs::remove_file(&bad).unwrap();
    common::poll_until("the store to recover once repaired", || async move {
        (get(fxr, &r(&fxr.good, "/")).await.status == 200).then_some(())
    })
    .await;
}

#[tokio::test]
async fn non_allowlisted_corpus_404_same_body_as_missing_kb() {
    let fx = boot(Opts::default()).await;
    let missing = get(&fx, &r(&fx.good, "/k/no-such-kb/")).await;
    assert_uniform_404(&missing, "missing kb");
    // `other` exists, the token names it, but it is outside `[reader] corpora`.
    for tail in [
        "/k/other/".to_string(),
        "/k/other".to_string(),
        "/k/other/search?q=zebrafish".to_string(),
        format!("/k/other/d/{}", fx.other_id),
    ] {
        let resp = get(&fx, &r(&fx.good, &tail)).await;
        assert_eq!(resp, missing, "{tail}");
    }
}

#[tokio::test]
async fn memory_corpus_404_even_if_listed() {
    let fx = boot(Opts::default()).await;
    let missing = get(&fx, &r(&fx.good, "/k/no-such-kb/")).await;
    for tail in ["/k/memory-notes/", "/k/memory-notes/search?q=zebrafish"] {
        assert_eq!(get(&fx, &r(&fx.good, tail)).await, missing, "{tail}");
    }
    let home = get(&fx, &r(&fx.good, "/")).await;
    assert!(!home.body.contains("memory-notes") && !home.body.contains("MEMORY-CORPUS"));
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn memory_scope_corpus_with_a_neutral_name_404_even_if_listed() {
    // Layer 1 (config): the scope alone drops `scoped` from the ceiling.
    let fx = boot(Opts::default()).await;
    let missing = get(&fx, &r(&fx.good, "/k/no-such-kb/")).await;
    assert_eq!(get(&fx, &r(&fx.good, "/k/scoped/")).await, missing);
    // Layer 2 (request time): even with every config refusal waived, a corpus
    // that carries `memory_scope` is never granted. Canary 04 removes THIS
    // check and expects this test to fail.
    let fx = boot(Opts {
        unsafe_personal: true,
        ..Opts::default()
    })
    .await;
    let missing = get(&fx, &r(&fx.good, "/k/no-such-kb/")).await;
    for tail in ["/k/scoped/", "/k/scoped/search?q=zebrafish"] {
        assert_eq!(get(&fx, &r(&fx.good, tail)).await, missing, "{tail}");
    }
    let home = get(&fx, &r(&fx.good, "/")).await;
    assert_eq!(home.status, 200, "pub is still granted");
    assert!(
        !home.body.contains("scoped") && !home.body.contains("SCOPED-CORPUS"),
        "{}",
        home.body
    );
}

#[tokio::test]
async fn sessions_corpus_404_even_if_listed() {
    let fx = boot(Opts::default()).await;
    let missing = get(&fx, &r(&fx.good, "/k/no-such-kb/")).await;
    for tail in ["/k/sessions/", "/k/sessions/search?q=zebrafish"] {
        assert_eq!(get(&fx, &r(&fx.good, tail)).await, missing, "{tail}");
    }
    let home = get(&fx, &r(&fx.good, "/")).await;
    assert!(!home.body.contains("sessions") && !home.body.contains("SESSIONS-CORPUS"));
}

/// The operator sees which session wrote a document; a reader never does.
#[tokio::test]
async fn the_session_that_wrote_a_document_never_reaches_a_reader_page() {
    use kb_core::storage::sqlite::{Db, SessionFileRow, SessionRow};
    let fx = boot(Opts::default()).await;
    let beta = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let root = fx.tmp.path();
    let paths = KbPaths::rooted_at(
        root,
        format!("test-{}", root.file_name().unwrap().to_string_lossy()),
    );
    // The daemon opened this file too; WAL lets a second connection write.
    let sid = "4b1f6a2e-session";
    let name = "Plan the harbour works";
    {
        let mut db = Db::open(&paths.kb_sqlite(&KbName::new("sessions").unwrap())).unwrap();
        db.sessions_upsert(&SessionRow {
            artifact_id: "capture00001".into(),
            session_id: sid.into(),
            started_at: 1_740_823_200,
            ended_at: 1_740_823_260,
            first_user_prompt: Some(name.into()),
            source_relative: "capture.html".into(),
            harness: "claude".into(),
            ..Default::default()
        })
        .unwrap();
        db.session_files_replace(
            "capture00001",
            &[SessionFileRow {
                artifact_id_session: "capture00001".into(),
                session_id: sid.into(),
                path: "/srv/pub/beta.html".into(),
                basename: "beta.html".into(),
                action: "write".into(),
                in_corpus: true,
                target_kb: Some("pub".into()),
                target_artifact_id: Some(beta.clone()),
                via_subagent: false,
            }],
        )
        .unwrap();
    }
    // The operator is told which session wrote it.
    let told: serde_json::Value = reqwest::get(format!(
        "http://{}/api/artifacts/pub/{beta}/sessions",
        fx.addr
    ))
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(told["written_by"]["session_id"], sid, "{told}");
    assert_eq!(told["written_by"]["display_name"], name, "{told}");

    for (token, tail) in [
        (&fx.good, format!("/k/pub/d/{beta}")),
        (&fx.commenter, format!("/k/pub/d/{beta}")),
        (&fx.good, "/k/pub/".to_string()),
        (&fx.good, "/k/pub/search?q=second".to_string()),
        (&fx.good, "/".to_string()),
    ] {
        let page = get(&fx, &r(token, &tail)).await;
        assert_eq!(page.status, 200, "{tail}");
        for secret in [sid, name, "/sessions/", "ritten by"] {
            assert!(
                !page.body.contains(secret),
                "`{secret}` in {tail}: {}",
                page.body
            );
        }
    }
}

#[tokio::test]
async fn post_put_delete_patch_rejected_on_every_reader_path() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let paths = [
        r(&fx.good, "/"),
        r(&fx.good, "/k/pub/"),
        r(&fx.good, "/k/pub/search?q=zebrafish"),
        r(&fx.good, &format!("/k/pub/d/{id}")),
        r(&fx.commenter, "/"),
        r(&fx.commenter, "/k/pub/"),
        r(&fx.commenter, &format!("/k/pub/d/{id}")),
        r(&fx.commenter, &format!("/k/pub/d/{id}/comment")),
        r(&fx.commenter, "/keep"),
        r(&fx.commenter, &format!("/k/pub/d/{id}/keep")),
        "/r/x/".to_string(),
    ];
    for method in ["POST", "PUT", "DELETE", "PATCH"] {
        for path in &paths {
            // Same-origin Origin header, the shape a form POST would carry.
            let origin = format!("https://{READER_HOST}");
            for extra in [vec![], vec![("Origin", origin.as_str())]] {
                let resp = send(fx.addr, method, path, READER_HOST, &extra).await;
                assert!(
                    (400..500).contains(&resp.status),
                    "{method} {path} must be refused, got {}: {resp:?}",
                    resp.status
                );
                assert!(!resp.body.contains("Beta Notes") && !resp.body.contains("Library"));
            }
        }
    }
}

// invariant:4 the groups of the operator are no part of what a reader reads
#[tokio::test]
async fn no_group_name_reaches_the_reader_host() {
    let fx = boot(Opts::default()).await;
    let groups = r#"{"schema":"kb-groups/1","rev":1,"groups":[{"id":"g_0123456789ab","name":"Quagmire canary","created_unix":1}]}"#;
    std::fs::write(fx.state_dir.join("groups.json"), groups).unwrap();
    let bearer = format!("Bearer {OPERATOR_BEARER}");
    let auth = [("Authorization", bearer.as_str())];
    // The daemon does know the group.
    let here = fx.addr.to_string();
    let own = send(fx.addr, "GET", "/api/groups", &here, &auth).await;
    assert!(own.body.contains("Quagmire canary"), "{own:?}");
    for path in [
        "/api/groups".to_string(),
        "/api/sessions?group=g_0123456789ab".to_string(),
        r(&fx.good, "/"),
        r(&fx.good, "/k/pub/"),
        r(&fx.good, "/api/groups"),
        "/api/windows/g/g_0123456789ab/manifest.webmanifest".to_string(),
        r(
            &fx.good,
            "/api/windows/g/g_0123456789ab/manifest.webmanifest",
        ),
    ] {
        let resp = send(fx.addr, "GET", &path, READER_HOST, &auth).await;
        assert!(!resp.body.contains("Quagmire"), "{path}: {resp:?}");
    }
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn api_unreachable_on_reader_host_even_with_valid_bearer() {
    let fx = boot(Opts::default()).await;
    let bearer = format!("Bearer {OPERATOR_BEARER}");
    for (method, path) in [
        ("GET", "/api/kbs"),
        ("GET", "/api/identity"),
        ("GET", "/api/kb/pub/docs"),
        ("GET", "/metrics"),
        ("POST", "/capture"),
        ("POST", "/api/sessions/find"),
        ("POST", "/api/sessions/other-end"),
        ("POST", "/api/slates-search"),
        ("POST", "/api/search/words"),
        ("POST", "/api/lookup"),
    ] {
        let resp = send(
            fx.addr,
            method,
            path,
            READER_HOST,
            &[
                ("Authorization", bearer.as_str()),
                ("X-Kb-Token", OPERATOR_BEARER),
            ],
        )
        .await;
        assert_eq!(
            resp.status, 403,
            "{method} {path} on the reader Host: {resp:?}"
        );
        assert!(
            resp.body.contains(kb_server::middleware::ERR_HOST_REFUSED),
            "{method} {path}: {resp:?}"
        );
        assert!(!resp.body.contains("pub"), "{resp:?}");
        // The refusal must come from the reader branch of `host_guard`, not
        // from the generic "not in this daemon's allowlist" one.
        assert!(
            resp.body.contains("reader origin"),
            "{method} {path}: wrong refusal: {resp:?}"
        );
    }
    // A reader token in the Authorization slot buys nothing either.
    let tok = format!("Bearer {}", fx.good);
    let resp = send(
        fx.addr,
        "GET",
        "/api/kbs",
        READER_HOST,
        &[("Authorization", tok.as_str())],
    )
    .await;
    assert_eq!(resp.status, 403);
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn spa_shell_not_served_on_reader_host() {
    let fx = boot(Opts {
        spa: true,
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    // Sanity: the shell IS served on another Host, so absence below means
    // something.
    let parent = send(fx.addr, "GET", "/", PARENT_HOST, &[]).await;
    assert!(parent.body.contains(SPA_MARKER), "{parent:?}");
    for path in [
        "/",
        "/index.html",
        "/assets/app.js",
        "/a/pub/alpha.html",
        "/some/spa/route",
        "/r/",
    ] {
        let resp = send(fx.addr, "GET", path, READER_HOST, &[]).await;
        assert_uniform_404(&resp, path);
        assert!(!resp.body.contains(SPA_MARKER));
    }
}

#[tokio::test]
async fn reader_paths_404_on_parent_host() {
    let fx = boot(Opts {
        spa: true,
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    // On any other Host the reader is not there: `/r/<token>/` is whatever
    // the SPA fallback made of any unknown path before this feature existed.
    let reader_path = send(fx.addr, "GET", &r(&fx.good, "/"), PARENT_HOST, &[]).await;
    let other_path = send(fx.addr, "GET", "/zz/qq/", PARENT_HOST, &[]).await;
    assert_eq!(reader_path.status, other_path.status);
    assert_eq!(reader_path.body, other_path.body);
    assert!(!reader_path.body.contains("Library"));
    assert_ne!(
        reader_path.header("content-security-policy"),
        Some(kb_server::routes::reader::READER_CSP),
        "no reader headers off the reader Host"
    );
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn loopback_peer_gets_no_bypass() {
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    // Every request here comes from 127.0.0.1. /api would admit it as the
    // operator; the reader treats it as an ordinary anonymous client.
    for extra in [
        vec![],
        vec![("X-Forwarded-For", "127.0.0.1")],
        vec![("X-Forwarded-For", "::1")],
    ] {
        let no_token = send(fx.addr, "GET", "/r/", READER_HOST, &extra).await;
        assert_uniform_404(&no_token, "loopback without a token");
        let home = send(fx.addr, "GET", "/", READER_HOST, &extra).await;
        assert_uniform_404(&home, "loopback home");
    }
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn remote_user_header_ignored() {
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    let bad = format!("kbr_{}", "C".repeat(43));
    for hdr in [
        ("Remote-User", "operator"),
        ("X-Kb-Token", OPERATOR_BEARER),
        ("Authorization", "Bearer x"),
    ] {
        let resp = send(fx.addr, "GET", &r(&bad, "/"), READER_HOST, &[hdr]).await;
        assert_uniform_404(&resp, hdr.0);
    }
    // And a good token is unchanged by them.
    let plain = get(&fx, &r(&fx.good, "/")).await;
    let with = send(
        fx.addr,
        "GET",
        &r(&fx.good, "/"),
        READER_HOST,
        &[("Remote-User", "someone-else")],
    )
    .await;
    assert_eq!(plain, with);
}

#[tokio::test]
async fn token_never_echoed_in_body_or_headers() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Alpha Report").unwrap().clone();
    let secret = &fx.good[reader_tokens::READER.prefix.len()..];
    // Every route, with and without the trailing slash, plus the refusals.
    // (`/r/<token>` itself is the one URL whose RELATIVE links must name the
    // token segment, so it is checked separately below.)
    let tails = [
        "/".to_string(),
        "/k/pub".to_string(),
        "/k/pub/".to_string(),
        "/k/pub/search".to_string(),
        "/k/pub/search/".to_string(),
        "/k/pub/search?q=zebrafish".to_string(),
        "/search".to_string(),
        "/search?q=zebrafish".to_string(),
        format!("/k/pub/d/{id}"),
        format!("/k/pub/d/{id}/"),
        format!("/k/pub/d/{id}?p=1"),
        format!("/k/pub/d/{id}/contents"),
        "/k/other/".to_string(),
        "/nothing".to_string(),
    ];
    for tail in tails {
        let resp = get(&fx, &r(&fx.good, &tail)).await;
        assert!(!resp.body.contains(secret), "{tail}: token in body");
        assert!(!resp.body.contains(&fx.good), "{tail}: token in body");
        assert!(
            !resp.raw_headers().contains(secret),
            "{tail}: token in headers"
        );
        assert!(resp.header("location").is_none(), "{tail}: no redirects");
        assert!(resp.header("set-cookie").is_none(), "{tail}: no cookies");
    }
    let bad = r(&format!("kbr_{}", "D".repeat(43)), "/");
    let resp = get(&fx, &bad).await;
    assert!(!resp.raw_headers().contains("DDDDDDDD") && !resp.body.contains("DDDDDDDD"));
    // A preference change answers a redirect and a cookie; neither may carry
    // the token.
    for tail in [
        "/?fs=4".to_string(),
        "/?am=1&at=end".to_string(),
        "/k/pub?fs=2".to_string(),
        "/k/pub/?fs=2&page=2".to_string(),
        "/k/pub/search?q=zebrafish&fs=5".to_string(),
        format!("/k/pub/d/{id}?fs=1"),
        format!("/k/pub/d/{id}/?am=1&at=end"),
    ] {
        let resp = get(&fx, &r(&fx.good, &tail)).await;
        assert_eq!(resp.status, 303, "{tail}: {resp:?}");
        assert!(
            !resp.raw_headers().contains(secret),
            "{tail}: token in headers"
        );
        assert!(!resp.body.contains(secret), "{tail}");
    }
}

#[tokio::test]
async fn every_page_depth_links_to_pages_that_resolve() {
    let fx = boot(Opts {
        rate_per_minute: 100_000,
        reading: true,
        ..Opts::default()
    })
    .await;
    let id = fx.pub_ids.get("Alpha Report").unwrap().clone();
    let long = fx.pub_ids.get("Long Read").unwrap().clone();
    let t = &fx.good;
    // M3: the same page at both spellings of every route; each link on it,
    // resolved as a browser would, must land on a 200.
    let pages = [
        format!("/r/{t}"),
        format!("/r/{t}/"),
        format!("/r/{t}/k/pub"),
        format!("/r/{t}/k/pub/"),
        format!("/r/{t}/k/pub/?page=2"),
        format!("/r/{t}/k/pub/search"),
        format!("/r/{t}/k/pub/search/"),
        format!("/r/{t}/k/pub/search?q=zebrafish"),
        format!("/r/{t}/k/pub/d/{id}"),
        format!("/r/{t}/k/pub/d/{id}/"),
        format!("/r/{t}/search"),
        format!("/r/{t}/search/?q=zebrafish"),
        format!("/r/{t}/k/pub/?tag=ink"),
        format!("/r/{t}/k/pub/d/{long}?p=2"),
        format!("/r/{t}/k/pub/d/{long}/?p=2"),
        format!("/r/{t}/k/pub/d/{long}/contents"),
        format!("/r/{t}/k/pub/d/{long}/contents/"),
    ];
    // The same pages as the plain token, as the comments token (its document
    // page carries one more section), and under the extreme view cookies.
    let commenter_pages: Vec<String> = pages
        .iter()
        .map(|p| p.replace(t.as_str(), &fx.commenter))
        .collect();
    // The link that reads as somebody has the most on its pages.
    let r = &fx.reader;
    let mut reader_pages: Vec<String> = pages.iter().map(|p| p.replace(t.as_str(), r)).collect();
    reader_pages.extend([
        format!("/r/{r}/k/pub/?show=unread"),
        format!("/r/{r}/comments"),
        format!("/r/{r}/comments/"),
        format!("/r/{r}/k/pub/d/{long}/comments"),
        format!("/r/{r}/k/pub/d/{long}/comments/?s=2"),
    ]);
    let runs: Vec<(Vec<String>, Option<&str>)> = vec![
        (pages.to_vec(), None),
        (commenter_pages, None),
        (reader_pages, None),
        (pages.to_vec(), Some("kbr_view=f1a0")),
        (pages.to_vec(), Some("kbr_view=f5a1")),
    ];
    for (pages, cookie) in runs {
        let extra: Vec<(&str, &str)> = cookie.map(|c| ("Cookie", c)).into_iter().collect();
        for page in pages {
            let resp = send(fx.addr, "GET", &page, READER_HOST, &extra).await;
            assert_eq!(resp.status, 200, "{page}: {resp:?}");
            let links = links_in(&resp.body);
            assert!(
                !links.is_empty(),
                "{page}: a page with no links is a dead end"
            );
            for href in links {
                assert!(
                    !href.starts_with("http") && !href.starts_with("//") && !href.starts_with('/'),
                    "{page}: link `{href}` must be relative"
                );
                let mut target = resolve(&page, &href);
                let mut next = send(fx.addr, "GET", &target, READER_HOST, &extra).await;
                if next.status == 303 {
                    // A view-control link, or a link to a heading of another
                    // document: a redirect whose relative `Location` must land
                    // on a page.
                    let loc = next
                        .header("location")
                        .expect("303 has a Location")
                        .to_string();
                    assert!(!loc.starts_with('/') && !loc.starts_with("http"), "{loc}");
                    target = resolve(&target, &loc);
                    next = send(fx.addr, "GET", &target, READER_HOST, &extra).await;
                }
                assert_eq!(
                    next.status, 200,
                    "{page}: `{href}` resolves to {target}: {next:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn search_never_returns_other_kb_hits() {
    let fx = boot(Opts::default()).await;
    // The same word is in every corpus. Searching `pub` returns pub's docs
    // and nothing from the others, whatever they hold.
    let resp = get(&fx, &r(&fx.good, "/k/pub/search?q=zebrafish")).await;
    assert_eq!(resp.status, 200, "{resp:?}");
    assert!(resp.body.contains("Alpha Report"), "{}", resp.body);
    for foreign in [
        "Other Secret Doc",
        "Memory Secret Doc",
        "Session Secret Doc",
        "CORPUS-MARKER",
    ] {
        assert!(
            !resp.body.contains(foreign),
            "`{foreign}` leaked into pub search: {}",
            resp.body
        );
    }
    // A kb outside the grant cannot be searched at all.
    let missing = get(&fx, &r(&fx.good, "/k/no-such-kb/")).await;
    assert_eq!(
        get(&fx, &r(&fx.good, "/k/other/search?q=zebrafish")).await,
        missing
    );
    // Over-long and hostile queries are bounded, not reflected raw.
    let long = "a".repeat(5000);
    let big = get(&fx, &r(&fx.good, &format!("/k/pub/search?q={long}"))).await;
    assert_eq!(big.status, 200);
    assert!(big.body.len() < 20_000, "{}", big.body.len());
    let xss = get(
        &fx,
        &r(
            &fx.good,
            "/k/pub/search?q=%22%3E%3Cscript%3Ealert(1)%3C/script%3E",
        ),
    )
    .await;
    assert!(!xss.body.contains("<script"), "{}", xss.body);
}

#[tokio::test]
async fn search_is_not_an_oracle_for_redacted_strings() {
    let fx = boot(Opts::default()).await;
    // `pub` redacts `SECRET-<digits>`; alpha.html contains `SECRET-123`. The
    // plain word still finds alpha, the redacted string must not.
    let ok = get(&fx, &r(&fx.good, "/k/pub/search?q=zebrafish")).await;
    assert!(ok.body.contains("Alpha Report"), "{}", ok.body);
    let probe = get(&fx, &r(&fx.good, "/k/pub/search?q=SECRET-123")).await;
    assert_eq!(probe.status, 200, "{probe:?}");
    assert!(
        !probe.body.contains("Alpha Report"),
        "a hit confirmed a redacted string: {}",
        probe.body
    );
}

// ------------------------------------------------- search is a floor (GSEARCH) --

/// Titles the operator's own keyword search returns in `pub` (the unchanged
/// BM25 path), in the order served.
async fn operator_titles(fx: &Fx, q: &str) -> Vec<String> {
    let v: serde_json::Value = reqwest::Client::new()
        .get(format!(
            "http://{}/api/search?q={q}&mode=keyword&kb=pub&limit=20",
            fx.addr
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut t: Vec<String> = v["hits"]
        .as_array()
        .unwrap_or_else(|| panic!("no hits array: {v}"))
        .iter()
        .map(|h| h["title"].as_str().unwrap().to_string())
        .collect();
    t.sort();
    t
}

async fn reader_search(fx: &Fx, q: &str) -> Resp {
    let resp = get(fx, &r(&fx.good, &format!("/k/pub/search?q={q}"))).await;
    assert_eq!(resp.status, 200, "`{q}`: {resp:?}");
    resp
}

fn search_opts() -> Opts {
    Opts {
        search_docs: true,
        ..Default::default()
    }
}

#[tokio::test]
async fn reader_search_never_matches_a_term_only_in_a_kb_prompt() {
    let fx = boot(search_opts()).await;
    // Control: the operator's search DOES see the prompt column, so a reader
    // that still searched it would list the document.
    assert_eq!(operator_titles(&fx, "xylophonic").await, ["Prompt Holder"]);
    for q in ["xylophonic", "zeppelin", "xylophonic%20zeppelin"] {
        let resp = reader_search(&fx, q).await;
        assert!(
            !resp.body.contains("Prompt Holder"),
            "`{q}` matched a kb-prompt: {}",
            resp.body
        );
    }
    // The document is still found by what it says in the open.
    assert!(reader_search(&fx, "ordinary")
        .await
        .body
        .contains("Prompt Holder"));
}

// GSEARCH review R1 — a kb-prompt written WITH MARKUP used to put its text in
// `headings`/`code` and, with no <title>/<h1>, its <h1> in the listed title.
// Deleting the template skip in the parser's `first_text`/`collect_text_*`
// fails the title assertion; the floor's own column list is pinned by
// `floor_ignores_headings_and_code_a_pre_fix_index_filled_from_a_prompt`.
#[tokio::test]
async fn reader_search_never_matches_markup_inside_a_kb_prompt_and_it_is_never_a_title() {
    let fx = boot(search_opts()).await;
    // Control: the operator search still reaches the prompt column.
    assert_eq!(operator_titles(&fx, "vermilion").await, ["markup-holder"]);
    for q in [
        "vermilion",
        "constraints",
        "vermilion%20constraints",
        "codename",
    ] {
        let resp = reader_search(&fx, q).await;
        assert!(
            !resp.body.contains("markup-holder") && !resp.body.contains("Prompt Title"),
            "`{q}` matched markup inside a kb-prompt: {}",
            resp.body
        );
    }
    let found = reader_search(&fx, "quasar").await;
    assert!(found.body.contains("markup-holder"), "{}", found.body);
    assert!(!found.body.contains("Prompt Title"), "{}", found.body);
    assert!(!found.body.contains("Constraints"), "{}", found.body);
}

// GSEARCH review round 2, V1 — the title of a Markdown document comes from
// the rendered page, so a heading inside a kb-prompt (which a line scan of the
// source takes for the first `# ` line) is neither listed nor searchable.
// Reverting `extract_markdown` to `markdown::first_h1` fails the title and
// the `carmine` assertions.
#[tokio::test]
async fn a_markdown_prompt_that_mentions_its_closing_tag_is_never_a_title_or_a_hit() {
    let fx = boot(search_opts()).await;
    // Control: the operator search still reaches the prompt column.
    assert_eq!(operator_titles(&fx, "carmine").await, ["leaky-prompt"]);
    for q in ["carmine", "constraints", "codename%20carmine"] {
        let resp = reader_search(&fx, q).await;
        assert!(
            !resp.body.contains("leaky-prompt") && !resp.body.contains("Codename Carmine"),
            "`{q}` matched a Markdown kb-prompt: {}",
            resp.body
        );
    }
    let found = reader_search(&fx, "dolphin").await;
    assert!(found.body.contains("leaky-prompt"), "{}", found.body);
    assert!(!found.body.contains("Codename Carmine"), "{}", found.body);
    for p in 1..=5 {
        let page = get(&fx, &r(&fx.good, &format!("/k/pub/?page={p}"))).await;
        assert!(
            !page.body.contains("Codename Carmine"),
            "listed under the prompt's heading: {}",
            page.body
        );
    }
}

// GSEARCH review R4 — the stored excerpt is cut at 400 characters BEFORE any
// rule ran, so `SECRE` (the head of a redacted value) used to be printed. The
// shown excerpt now ends 100 characters short of the cap. The page views also
// print only the first 200 characters of an excerpt, so this end-to-end guard
// passes on two layers; `shown_excerpt_ends_before_the_stored_cap_and_drops_a_
// straddling_fragment` (reader.rs) is the test that fails without the cut.
#[tokio::test]
async fn an_excerpt_never_carries_half_of_a_redacted_value() {
    let fx = boot(search_opts()).await;
    let mut pages = vec![
        reader_search(&fx, "pelican").await,
        get(&fx, &r(&fx.good, "/")).await,
    ];
    for n in 1..=5 {
        pages.push(get(&fx, &r(&fx.good, &format!("/k/pub/?page={n}"))).await);
    }
    let mut seen = false;
    for p in &pages {
        assert_eq!(p.status, 200, "{p:?}");
        if p.body.contains("Straddle Doc") {
            seen = true;
        }
        assert!(
            !p.body.contains("SECRE"),
            "a fragment of a redacted value: {}",
            p.body
        );
    }
    assert!(seen, "the straddling document was never listed");
    let hit = reader_search(&fx, "pelican").await;
    assert!(hit.body.contains("lorem lorem"), "{}", hit.body);
}

#[tokio::test]
async fn reader_search_does_not_confirm_a_redacted_value_in_any_spelling() {
    let fx = boot(search_opts()).await;
    // Control: the raw index matches every one of these on the document that
    // holds `SECRET-123456`, so a reader that did not re-check would list it.
    for q in ["secret-123456", "123456"] {
        assert!(
            operator_titles(&fx, q)
                .await
                .contains(&"Ledger Entry".to_string()),
            "control: the operator search finds `{q}`"
        );
    }
    for q in [
        "secret-123456",
        "SECRET%20123456",
        "123456",
        "secret",
        "Secret%20123456",
    ] {
        let resp = reader_search(&fx, q).await;
        assert!(
            !resp.body.contains("Ledger Entry"),
            "`{q}` confirmed a redacted span: {}",
            resp.body
        );
        // The garden page holds the same value AND the plain word `secret`:
        // only the plain word may return it.
        assert_eq!(
            resp.body.contains("Garden Entry"),
            q == "secret",
            "`{q}` on the garden page: {}",
            resp.body
        );
    }
    // A word outside the span returns the document.
    assert!(reader_search(&fx, "narwhal")
        .await
        .body
        .contains("Ledger Entry"));
}

#[tokio::test]
async fn reader_search_a_word_in_plain_prose_returns_that_document_and_not_the_redacted_one() {
    let fx = boot(search_opts()).await;
    let resp = reader_search(&fx, "secret").await;
    assert!(resp.body.contains("Garden Entry"), "{}", resp.body);
    assert!(!resp.body.contains("Ledger Entry"), "{}", resp.body);
}

#[tokio::test]
async fn reader_search_with_one_term_only_inside_a_redacted_span_returns_nothing() {
    let fx = boot(search_opts()).await;
    let resp = reader_search(&fx, "narwhal%20123456").await;
    assert!(!resp.body.contains("Ledger Entry"), "{}", resp.body);
    assert!(!resp.body.contains("Garden Entry"), "{}", resp.body);
    assert!(resp.body.contains("No matches"), "{}", resp.body);
    // Both terms outside the span: the document is returned.
    assert!(reader_search(&fx, "narwhal%20swims")
        .await
        .body
        .contains("Ledger Entry"));
}

#[tokio::test]
async fn reader_search_uses_the_index_analyzer_so_a_plural_finds_the_singular() {
    let fx = boot(Opts::default()).await;
    // alpha.html is titled "Alpha Report". A raw token comparison of `reports`
    // against `report` would say no.
    let resp = reader_search(&fx, "reports").await;
    assert!(resp.body.contains("Alpha Report"), "{}", resp.body);
}

#[tokio::test]
async fn reader_search_of_only_stop_words_returns_nothing_without_an_error() {
    let fx = boot(Opts::default()).await;
    let resp = reader_search(&fx, "the%20and%20of").await;
    assert!(!resp.body.contains("<ul class=\"l\">"), "{}", resp.body);
    assert!(resp.body.contains("No matches"), "{}", resp.body);
}

#[tokio::test]
async fn reader_search_has_no_typo_tolerance_while_the_operator_search_keeps_it() {
    let fx = boot(Opts {
        typo: true,
        ..search_opts()
    })
    .await;
    // Operator search, unchanged: the exact query (one letter off) finds
    // nothing, the fuzzy fallback supplies the two `narwhal` documents; the prompt column and any
    // term still count; one term of several is enough. The fallback sees a row
    // once the background index update has covered it, so wait for that.
    common::poll_until("the fuzzy fallback to find both documents", || async {
        let titles = operator_titles(&fx, "narwhzl").await;
        (titles == ["Garden Entry", "Ledger Entry"]).then_some(())
    })
    .await;
    assert_eq!(
        operator_titles(&fx, "secret").await,
        // `Straddle Doc` holds `SECRET-123456` too (the R4 fixture).
        [
            "Alpha Report",
            "Garden Entry",
            "Ledger Entry",
            "Straddle Doc"
        ]
    );
    assert_eq!(operator_titles(&fx, "xylophonic").await, ["Prompt Holder"]);
    assert_eq!(
        operator_titles(&fx, "narwhal%20nonexistentword").await,
        ["Garden Entry", "Ledger Entry"]
    );
    // The reader: every term, exact words.
    let typo = reader_search(&fx, "narwhzl").await;
    assert!(
        !typo.body.contains("Garden Entry") && !typo.body.contains("Ledger Entry"),
        "{}",
        typo.body
    );
    let any_term = reader_search(&fx, "narwhal%20nonexistentword").await;
    assert!(!any_term.body.contains("Garden Entry"), "{}", any_term.body);
}

#[test]
fn the_reader_search_does_not_call_the_raw_bm25_query() {
    let src = include_str!("../src/routes/reader.rs");
    assert!(
        !src.contains("bm25_query"),
        "routes/reader.rs must search through boundary::search"
    );
    assert!(src.contains("boundary::search"));
}

#[tokio::test]
async fn security_headers_present() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let ok = [
        get(&fx, &r(&fx.good, "/")).await,
        get(&fx, &r(&fx.good, "/k/pub/")).await,
        get(&fx, &r(&fx.good, "/k/pub/search?q=beta")).await,
        get(&fx, &r(&fx.good, &format!("/k/pub/d/{id}"))).await,
    ];
    let refused = [
        get(&fx, "/r/nope/").await,
        get(&fx, &r(&fx.good, "/k/other/")).await,
        send(fx.addr, "POST", &r(&fx.good, "/"), READER_HOST, &[]).await,
    ];
    for (i, resp) in ok.iter().chain(refused.iter()).enumerate() {
        let csp = resp.header("content-security-policy").unwrap_or("");
        assert!(csp.contains("default-src 'none'"), "#{i}: {resp:?}");
        assert!(csp.contains("style-src 'unsafe-inline'"), "#{i}");
        assert!(csp.contains("img-src data:"), "#{i}");
        assert!(
            csp.contains("base-uri 'none'") && csp.contains("form-action 'self'"),
            "#{i}"
        );
        assert_eq!(
            resp.header("x-content-type-options"),
            Some("nosniff"),
            "#{i}"
        );
        assert_eq!(resp.header("referrer-policy"), Some("no-referrer"), "#{i}");
        assert_eq!(
            resp.header("cache-control"),
            Some("private, no-store"),
            "#{i}"
        );
        assert_eq!(
            resp.header("x-robots-tag"),
            Some("noindex, nofollow"),
            "#{i}"
        );
    }
    for resp in &ok {
        assert!(resp
            .header("content-type")
            .unwrap_or("")
            .starts_with("text/html"));
        assert!(resp.body.contains("noindex"), "robots meta on every page");
        assert!(!resp.body.contains("<script"));
    }
}

#[tokio::test]
async fn rate_limit_429_after_budget() {
    // Per-token budget.
    let fx = boot(Opts {
        rate_per_minute: 5,
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    let mut statuses = Vec::new();
    for _ in 0..8 {
        statuses.push(get(&fx, &r(&fx.good, "/")).await);
    }
    assert!(
        statuses[..5].iter().all(|s| s.status == 200),
        "{statuses:?}"
    );
    assert!(
        statuses[5..].iter().all(|s| s.status == 429),
        "{statuses:?}"
    );
    assert!(statuses[5].header("retry-after").is_some());
    assert!(statuses[5].body.is_empty());
    assert!(statuses[5].header("content-security-policy").is_some());
    // A different token is unaffected (the budget is per token).
    assert_eq!(get(&fx, &r(&fx.expired, "/")).await.status, 404);

    // Per-client failure budget: three well-shaped wrong tokens, then 429 for
    // another wrong one, but a token that VALIDATES is never refused by it.
    let fx = boot(Opts {
        fail_per_minute: 3,
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    let bad = format!("kbr_{}", "E".repeat(43));
    for i in 0..3 {
        assert_eq!(get(&fx, &r(&bad, "/")).await.status, 404, "failure {i}");
    }
    let throttled = get(&fx, &r(&bad, "/")).await;
    assert_eq!(throttled.status, 429, "{throttled:?}");
    assert!(throttled.header("retry-after").is_some());
    assert_eq!(
        get(&fx, &r(&fx.good, "/")).await.status,
        200,
        "the owner is not locked out"
    );
}

#[tokio::test]
async fn stray_paths_do_not_spend_the_failure_budget() {
    let fx = boot(Opts {
        fail_per_minute: 2,
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    for path in [
        "/favicon.ico",
        "/robots.txt",
        "/apple-touch-icon.png",
        "/r/short/",
        "/r/",
        "/",
    ] {
        for _ in 0..4 {
            assert_eq!(get(&fx, path).await.status, 404, "{path}");
        }
    }
    let _ = send(fx.addr, "POST", "/r/x/", READER_HOST, &[]).await;
    // Still not throttled: a wrong-but-well-shaped token gets a plain 404.
    let bad = format!("kbr_{}", "D".repeat(43));
    assert_eq!(get(&fx, &r(&bad, "/")).await.status, 404);
    assert_eq!(get(&fx, &r(&fx.good, "/")).await.status, 200);
}

#[tokio::test]
async fn a_non_get_healthz_off_the_reader_host_is_405_with_allow() {
    let fx = boot(Opts::default()).await;
    for m in ["POST", "PUT", "DELETE", "PATCH"] {
        let resp = send(fx.addr, m, "/healthz", PARENT_HOST, &[]).await;
        assert_eq!(resp.status, 405, "{m} /healthz on the operator host");
        assert_eq!(resp.header("allow"), Some("GET,HEAD"), "{m}");
    }
    let ok = send(fx.addr, "GET", "/healthz", PARENT_HOST, &[]).await;
    assert_eq!(ok.status, 200);
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn healthz_is_the_uniform_404_on_the_reader_host_only() {
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    let resp = get(&fx, "/healthz").await;
    assert_uniform_404(&resp, "/healthz on the reader Host");
    assert!(!resp.body.contains("uptime") && !resp.body.contains("daemon"));
    // Not only GET: any method on the reader Host is the same empty 404.
    // The WHOLE response (status, every header, body) equals the one an
    // unknown path gets for the same method: no `allow`, no 405.
    for m in ["POST", "PUT", "DELETE", "PATCH", "OPTIONS"] {
        let resp = send(fx.addr, m, "/healthz", READER_HOST, &[("Origin", "null")]).await;
        assert_uniform_404(&resp, &format!("{m} /healthz on the reader Host"));
        let baseline = send(
            fx.addr,
            m,
            "/no/such/path",
            READER_HOST,
            &[("Origin", "null")],
        )
        .await;
        assert_eq!(resp, baseline, "{m} /healthz vs an unknown path");
        assert!(resp.header("allow").is_none(), "{m}: {resp:?}");
    }
    let ok = send(fx.addr, "GET", "/healthz", PARENT_HOST, &[]).await;
    assert_eq!(ok.status, 200, "{ok:?}");
    assert!(ok.body.contains("uptime_secs"), "{ok:?}");
}

#[tokio::test]
async fn a_valid_token_with_an_empty_grant_is_a_404_everywhere() {
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    // Issue a live token whose only kb is outside the ceiling.
    let now = chrono::Utc::now().timestamp();
    let (tok, rec) = reader_tokens::issue(
        &reader_tokens::READER,
        "nothing",
        vec!["other".into()],
        now,
        now + 86_400,
        false,
    )
    .unwrap();
    reader_tokens::write_record(&fx.tokens_dir, &rec).unwrap();
    // A second record, written after it, with a grant that works: once this one
    // answers, the store has read both, so the 404s below are the empty grant.
    let (probe, probe_rec) = reader_tokens::issue(
        &reader_tokens::READER,
        "probe",
        vec!["pub".into()],
        now,
        now + 86_400,
        false,
    )
    .unwrap();
    reader_tokens::write_record(&fx.tokens_dir, &probe_rec).unwrap();
    let home = r(&probe, "/");
    let (fxr, home) = (&fx, &home);
    common::poll_until("the store to read the new records", || async move {
        (get(fxr, home).await.status == 200).then_some(())
    })
    .await;
    for tail in ["/", "/k/pub/", "/k/other/", "/k/pub/search?q=a"] {
        assert_uniform_404(&get(&fx, &r(&tok, tail)).await, tail);
    }
}

#[tokio::test]
async fn invalid_reader_config_leaves_the_reader_unmounted_at_boot() {
    // `page_size = 0` is a hard validation error. Validation only gates a
    // RELOAD, so the daemon itself must refuse to mount on first boot: a
    // perfectly valid token gets the same 404 as on an unknown Host.
    let fx = boot(Opts {
        page_size: 0,
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    let resp = get(&fx, &r(&fx.good, "/")).await;
    assert_eq!(resp.status, 404, "{resp:?}");
    assert!(
        resp.header("content-security-policy").is_none() && resp.header("x-robots-tag").is_none(),
        "the reader answered although its config is invalid: {resp:?}"
    );
    let ok = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    assert_eq!(
        get(&ok, &r(&ok.good, "/")).await.status,
        200,
        "the same fixture with a valid config mounts"
    );
}

#[tokio::test]
async fn two_records_with_one_hash_are_honoured_only_when_both_are_live() {
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    assert_eq!(get(&fx, &r(&fx.good, "/")).await.status, 200);
    let now = chrono::Utc::now().timestamp();
    let (_, mut dup) = reader_tokens::issue(
        &reader_tokens::READER,
        "dup",
        vec!["pub".into()],
        now,
        now + 86_400,
        false,
    )
    .unwrap();
    dup.sha256 = reader_tokens::hash_token(&fx.good);
    dup.revoked = true;
    dup.revoked_at = Some(now);
    reader_tokens::write_record(&fx.tokens_dir, &dup).unwrap();
    let fxr = &fx;
    common::poll_until("the store to read the revoked twin", || async move {
        (get(fxr, &r(&fxr.good, "/")).await.status == 404).then_some(())
    })
    .await;
    assert_uniform_404(
        &get(&fx, &r(&fx.good, "/")).await,
        "a revoked twin kills the hash",
    );
}

#[tokio::test]
async fn last_use_is_persisted_and_dead_tokens_are_logged_at_info() {
    let cap = captured_logs();
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    assert_eq!(get(&fx, &r(&fx.good, "/")).await.status, 200);
    let file = fx.state_dir.join(reader_tokens::READER.last_used_file);
    let mut seen = None;
    for _ in 0..50 {
        let m = reader_tokens::read_last_used(&reader_tokens::READER, &fx.state_dir);
        if let Some(t) = m.get(&fx.good_id) {
            seen = Some(*t);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let t = seen.unwrap_or_else(|| panic!("no last-use written to {}", file.display()));
    assert!((chrono::Utc::now().timestamp() - t).abs() < 60);
    // An expired and a revoked token still being tried leave an INFO line
    // naming the token id and why, never the token.
    assert_eq!(get(&fx, &r(&fx.expired, "/")).await.status, 404);
    assert_eq!(get(&fx, &r(&fx.revoked, "/")).await.status, 404);
    let logs = String::from_utf8_lossy(&cap.0.lock().unwrap()).into_owned();
    let dead: Vec<&str> = logs.lines().filter(|l| l.contains("dead token")).collect();
    assert!(
        dead.iter()
            .any(|l| l.contains("expired") && l.contains("INFO")),
        "{dead:?}"
    );
    assert!(
        dead.iter()
            .any(|l| l.contains("revoked") && l.contains("INFO")),
        "{dead:?}"
    );
    assert!(!logs.contains(&fx.expired[4..]) && !logs.contains(&fx.revoked[4..]));
}

#[tokio::test]
async fn reading_view_is_sanitised_and_rewritten() {
    let fx = boot(Opts::default()).await;
    let alpha = fx.pub_ids.get("Alpha Report").unwrap().clone();
    let beta = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let resp = get(&fx, &r(&fx.good, &format!("/k/pub/d/{alpha}"))).await;
    assert_eq!(resp.status, 200, "{resp:?}");
    let b = &resp.body;
    for gone in [
        "PROMPT-LEAK-MARKER",
        "LEAK_SCRIPT",
        "LEAK_ONLOAD",
        "LEAK_CLICK",
        "SVG-LEAK-TEXT",
        "evil.example/t.png",
        "<script",
        "onload",
        "onclick",
        "color:red",
        "SECRET-123",
    ] {
        // The one exception is the printed external URL, checked below.
        assert!(!b.contains(gone), "`{gone}` survived: {b}");
    }
    assert!(
        b.contains("[redacted]"),
        "the kb's own redaction rule applies: {b}"
    );
    assert!(
        b.contains("[figure omitted]") && b.contains("[image omitted]"),
        "{b}"
    );
    // External link: text with the URL printed, never an anchor to it.
    assert!(b.contains("external site"), "{b}");
    assert!(b.contains("(https://evil.example/x)"), "{b}");
    assert!(!b.contains("href=\"https://evil.example"), "{b}");
    // Relative link to a sibling: rewritten to the reader's own document URL,
    // which finds the page of the heading.
    assert!(b.contains(&format!("k/pub/d/{beta}?h=part")), "{b}");
    // Unresolvable link: text, no href.
    assert!(b.contains("gone link") && !b.contains("gone.html"), "{b}");
    // A link to a heading of the same document follows it by its number.
    assert!(
        b.contains("href=\"#r-s0\"") && b.contains("id=\"r-s0\""),
        "{b}"
    );
    // The kb-prompt is gone even though this kb has `strip_kb_prompt = false`.
    // Markdown renders through the same pipeline.
    let gamma = fx.pub_ids.get("Gamma Markdown").unwrap().clone();
    let md = get(&fx, &r(&fx.good, &format!("/k/pub/d/{gamma}"))).await;
    assert_eq!(md.status, 200, "{md:?}");
    assert!(
        md.body.contains("Gamma Markdown") && md.body.contains(&format!("k/pub/d/{beta}")),
        "{}",
        md.body
    );
}

#[tokio::test]
async fn oversize_document_is_a_stub() {
    let fx = boot(Opts::default()).await;
    let big = fx.pub_ids.get("Big Document").unwrap().clone();
    let resp = get(&fx, &r(&fx.good, &format!("/k/pub/d/{big}"))).await;
    assert_eq!(resp.status, 200, "{resp:?}");
    assert!(resp.body.contains("too large"), "{}", resp.body);
    assert!(
        !resp.body.contains("word word word"),
        "the body must not be rendered at all"
    );
}

#[tokio::test]
async fn a_stub_document_shows_no_comments_and_takes_none() {
    let fx = boot(Opts::default()).await;
    let big = fx.pub_ids.get("Big Document").unwrap().clone();
    let page = get(&fx, &r(&fx.commenter, &format!("/k/pub/d/{big}"))).await;
    assert_eq!(page.status, 200, "{page:?}");
    assert!(page.body.contains("too large"), "{}", page.body);
    assert!(!page.body.contains("kbr-comments") && !page.body.contains("method=\"post\""));
    // The text-size strip stays on the stub itself.
    assert!(
        page.body.contains(&format!("d/{big}?fs=1&amp;at=end")),
        "{}",
        page.body
    );
    // ... and the comments page and the POST it does not offer are the
    // uniform 404.
    let baseline = unknown_404(&fx).await;
    let list = get(&fx, &comments_url(&fx.commenter, "pub", &big)).await;
    assert_eq!(list, baseline);
    let resp = send_form(
        fx.addr,
        &comment_path(&fx.commenter, "pub", &big),
        READER_HOST,
        &[("Origin", "null")],
        &form("on-a-stub", ""),
    )
    .await;
    assert_eq!(resp, baseline);
    assert_eq!(stored_count(&fx, "pub", &big).await, 0);
}

#[tokio::test]
async fn corpus_list_pages_and_no_filesystem_path_leaks() {
    let fx = boot(Opts::default()).await; // page_size = 2, five docs
    let p1 = get(&fx, &r(&fx.good, "/k/pub/")).await;
    let p2 = get(&fx, &r(&fx.good, "/k/pub/?page=2")).await;
    let p3 = get(&fx, &r(&fx.good, "/k/pub/?page=3")).await;
    let past = get(&fx, &r(&fx.good, "/k/pub/?page=999999")).await;
    assert!(
        p1.body.contains("page 1 of 3")
            && p1.body.contains("Next")
            && !p1.body.contains("Previous"),
        "{}",
        p1.body
    );
    assert!(
        p2.body.contains("Previous") && p2.body.contains("Next"),
        "{}",
        p2.body
    );
    assert!(
        p3.body.contains("Previous") && !p3.body.contains("Next"),
        "{}",
        p3.body
    );
    assert_eq!(past.status, 200);
    let title_count: usize = [&p1, &p2, &p3]
        .iter()
        .map(|p| {
            [
                "Alpha Report",
                "Beta Notes",
                "Gamma Markdown",
                "Delta Nested",
                "Big Document",
            ]
            .iter()
            .filter(|t| p.body.contains(**t))
            .count()
        })
        .sum();
    assert_eq!(title_count, 5, "every document appears on exactly one page");

    // M4: nothing in any response names a filesystem location.
    let id = fx.pub_ids.get("Alpha Report").unwrap().clone();
    let tmp = fx.tmp.path().to_string_lossy().into_owned();
    // The indexer tags a document without tags with its folders' names.
    let tmp_name = fx.tmp.path().file_name().unwrap().to_string_lossy();
    let tmp_tag = kb_core::parser::slugify_tag(&tmp_name);
    for tail in [
        "/",
        "/k/pub/",
        "/k/pub/?page=2",
        "/k/pub/search?q=zebrafish",
        "/search?q=zebrafish",
        &format!("/k/pub/d/{id}"),
    ] {
        let resp = get(&fx, &r(&fx.good, tail)).await;
        for needle in [
            tmp.as_str(),
            tmp_tag.as_str(),
            "?tag=sub\"",
            "/srv/",
            "pub-src",
            "source_path",
            ".html\"",
        ] {
            assert!(
                !resp.body.contains(needle),
                "{tail}: `{needle}` in {}",
                resp.body
            );
            assert!(
                !resp.raw_headers().contains(needle),
                "{tail}: `{needle}` in headers"
            );
        }
    }

    // Asking for a folder by name is answered like a tag nobody uses.
    let asked = |tag: &str| {
        let url = r(&fx.good, &format!("/k/pub/?tag={tag}"));
        let tag = tag.to_string();
        let fx = &fx;
        async move {
            let resp = get(fx, &url).await;
            assert_eq!(resp.status, 200, "{tag}: {resp:?}");
            resp.body.replace(&tag, "TAG")
        }
    };
    let invented = asked("invented").await;
    assert!(invented.contains("0 documents"), "{invented}");
    for folder in ["pub-src", tmp_tag.as_str()] {
        assert_eq!(asked(folder).await, invented, "{folder}");
    }
    let sub = get(&fx, &r(&fx.good, "/k/pub/?tag=sub")).await;
    assert!(sub.body.contains("0 documents"), "{}", sub.body);
}

// ------------------------------------------------------- log redaction ----

#[derive(Clone)]
struct Capture(Arc<Mutex<Vec<u8>>>);

struct CaptureWriter(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for CaptureWriter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = CaptureWriter;
    fn make_writer(&'a self) -> CaptureWriter {
        CaptureWriter(self.0.clone())
    }
}

fn captured_logs() -> &'static Capture {
    static CAP: OnceLock<Capture> = OnceLock::new();
    CAP.get_or_init(|| {
        let cap = Capture(Arc::new(Mutex::new(Vec::new())));
        let sub = tracing_subscriber::fmt()
            .with_writer(cap.clone())
            .with_ansi(false)
            .with_env_filter(tracing_subscriber::EnvFilter::new(
                "warn,kb_server=debug,tower_http=debug",
            ))
            .with_span_events(
                tracing_subscriber::fmt::format::FmtSpan::NEW
                    | tracing_subscriber::fmt::format::FmtSpan::CLOSE,
            )
            .finish();
        tracing::subscriber::set_global_default(sub)
            .expect("no other global subscriber in this binary");
        cap
    })
}

#[tokio::test]
async fn logs_carry_the_token_id_never_the_token() {
    let cap = captured_logs();
    let fx = boot(Opts {
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    for tail in ["/", "/k/pub/", "/k/pub/search?q=a"] {
        assert_eq!(get(&fx, &r(&fx.good, tail)).await.status, 200);
    }
    // A bad token typed on the reader Host and on the parent Host.
    let typo = format!("kbr_{}", "F".repeat(43));
    let _ = get(&fx, &r(&typo, "/")).await;
    let _ = send(fx.addr, "GET", &r(&typo, "/"), PARENT_HOST, &[]).await;
    let logs = String::from_utf8_lossy(&cap.0.lock().unwrap()).into_owned();
    let secret = &fx.good[reader_tokens::READER.prefix.len()..];
    assert!(
        !logs.contains(secret),
        "the token reached a log line:\n{logs}"
    );
    assert!(
        !logs.contains(&typo[4..]),
        "a mistyped token reached a log line"
    );
    assert!(
        logs.contains("/r/_/"),
        "the span must carry the redacted path:\n{logs}"
    );
    // The audit line: one per authorised request, keyed by the token id.
    let audit: Vec<&str> = logs
        .lines()
        .filter(|l| l.contains("reader request") && l.contains(&fx.good_id))
        .collect();
    assert!(
        audit.len() >= 3,
        "expected an audit line per request, got {audit:?}"
    );
    assert!(audit.iter().all(|l| l.contains("INFO")), "{audit:?}");
}

// ======================================================================
// Display preferences: text size and article view
// ======================================================================

const SET_COOKIE_F5: &str = "kbr_view=f5a0; Path=/r/; Max-Age=31536000; HttpOnly; SameSite=Lax";

async fn get_with_cookie(fx: &Fx, path: &str, cookie: &str) -> Resp {
    send(fx.addr, "GET", path, READER_HOST, &[("Cookie", cookie)]).await
}

#[tokio::test]
async fn text_size_choice_sets_a_cookie_and_redirects_back() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let page = r(&fx.good, &format!("/k/pub/d/{id}"));
    let resp = get(&fx, &format!("{page}?fs=5")).await;
    assert_eq!(resp.status, 303, "{resp:?}");
    assert!(resp.body.is_empty());
    assert_eq!(resp.header("set-cookie"), Some(SET_COOKIE_F5));
    let loc = resp.header("location").unwrap();
    assert!(
        !loc.starts_with('/') && !loc.contains("kbr_") && !loc.contains('?'),
        "{loc}"
    );
    assert_eq!(resolve(&format!("{page}?fs=5"), loc), page);
    assert!(resp.header("content-security-policy").is_some());
    // With the cookie the page is at the largest size, and the size boxes
    // mark it.
    let big = get_with_cookie(&fx, &page, "kbr_view=f5a0").await;
    assert_eq!(big.status, 200);
    assert!(
        big.body.contains("<html lang=\"en\" class=\"f5\">"),
        "{}",
        big.body
    );
    assert!(big
        .body
        .contains("aria-label=\"Text size 5 of 5 (current)\""));
    // Without it, the default.
    let plain = get(&fx, &page).await;
    assert!(plain.body.contains("<html lang=\"en\" class=\"f3\">"));
    assert!(plain.header("set-cookie").is_none());
    // `at=end` returns to the controls after the text.
    let end = get(&fx, &format!("{page}?fs=2&at=end")).await;
    assert!(end.header("location").unwrap().ends_with("#kbr-view"));
    assert!(end
        .header("set-cookie")
        .unwrap()
        .starts_with("kbr_view=f2a0;"));
    // The article toggle keeps the size.
    let am = get_with_cookie(&fx, &format!("{page}?am=1"), "kbr_view=f4a0").await;
    assert_eq!(am.status, 303);
    assert!(am
        .header("set-cookie")
        .unwrap()
        .starts_with("kbr_view=f4a1;"));
}

#[tokio::test]
async fn a_missing_or_garbage_cookie_is_the_default_view() {
    let fx = boot(Opts::default()).await;
    let page = r(&fx.good, "/k/pub/");
    for cookie in [
        "kbr_view=garbage",
        "kbr_view=f9a9",
        "kbr_view=<script>alert(1)</script>",
        "kbr_view=",
        "other=f5a1",
        &format!("kbr_view={}", "x".repeat(3000)),
    ] {
        let resp = get_with_cookie(&fx, &page, cookie).await;
        assert_eq!(resp.status, 200, "{cookie:.40}");
        assert!(
            resp.body.contains("<html lang=\"en\" class=\"f3\">"),
            "{cookie:.40}"
        );
        let value = cookie.split_once('=').unwrap().1;
        if !value.is_empty() {
            assert!(
                !resp.body.contains(value),
                "the cookie value is never echoed"
            );
        }
        assert!(resp.header("set-cookie").is_none());
    }
}

#[tokio::test]
async fn out_of_range_pref_params_change_nothing() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    for tail in [
        "/k/pub/?fs=9".to_string(),
        "/k/pub/?fs=0".to_string(),
        "/k/pub/?am=yes".to_string(),
        "/k/pub/?fs=12&am=2".to_string(),
        format!("/k/pub/d/{id}?fs=-1"),
        "/?fs=abc".to_string(),
    ] {
        let resp = get(&fx, &r(&fx.good, &tail)).await;
        assert_eq!(resp.status, 200, "{tail}: {resp:?}");
        assert!(resp.header("set-cookie").is_none(), "{tail}");
        assert!(resp.header("location").is_none(), "{tail}");
    }
}

#[tokio::test]
async fn article_view_persists_and_strips_the_chrome() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let doc = get_with_cookie(
        &fx,
        &r(&fx.good, &format!("/k/pub/d/{id}")),
        "kbr_view=f3a1",
    )
    .await;
    assert_eq!(doc.status, 200);
    assert!(
        doc.body.contains("<html lang=\"en\" class=\"f3 am\">"),
        "{}",
        doc.body
    );
    assert!(!doc.body.contains("<nav"), "{}", doc.body);
    assert!(doc.body.contains("Exit article view"));
    assert!(doc.body.contains("second doc"), "the text is still there");
    // Article view belongs to the document page only.
    let list = get_with_cookie(&fx, &r(&fx.good, "/k/pub/"), "kbr_view=f3a1").await;
    assert!(list.body.contains("<nav"), "{}", list.body);
    assert!(list.body.contains("class=\"f3\"") && !list.body.contains(" am\""));
    assert!(!list.body.contains("Article view"));
    let home = get_with_cookie(&fx, &r(&fx.good, "/"), "kbr_view=f3a1").await;
    assert!(home.body.contains("<nav") && !home.body.contains(" am\""));
}

#[tokio::test]
async fn pref_redirect_keeps_page_and_query() {
    let fx = boot(Opts::default()).await;
    let list = r(&fx.good, "/k/pub/?page=2&fs=4");
    let resp = get(&fx, &list).await;
    assert_eq!(resp.status, 303, "{resp:?}");
    assert_eq!(
        resolve(&list, resp.header("location").unwrap()),
        r(&fx.good, "/k/pub/?page=2")
    );
    let search = r(&fx.good, "/k/pub/search?q=zebra%20fish&fs=2");
    let resp = get(&fx, &search).await;
    assert_eq!(resp.status, 303, "{resp:?}");
    assert_eq!(
        resolve(&search, resp.header("location").unwrap()),
        r(&fx.good, "/k/pub/search?q=zebra+fish")
    );
    // Page 1 and an empty query leave no parameter behind.
    let resp = get(&fx, &r(&fx.good, "/k/pub/?fs=4")).await;
    assert_eq!(
        resolve(&r(&fx.good, "/k/pub/"), resp.header("location").unwrap()),
        r(&fx.good, "/k/pub/")
    );
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn pref_redirect_never_carries_the_token() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let secret = &fx.good[reader_tokens::READER.prefix.len()..];
    let t = &fx.good;
    for page in [
        format!("/r/{t}/?fs=4"),
        format!("/r/{t}/k/pub?fs=4"),
        format!("/r/{t}/k/pub/?fs=4"),
        format!("/r/{t}/k/pub/search?fs=4"),
        format!("/r/{t}/k/pub/search/?q=a&fs=4"),
        format!("/r/{t}/k/pub/d/{id}?fs=4"),
        format!("/r/{t}/k/pub/d/{id}/?fs=4&at=end"),
    ] {
        let resp = get(&fx, &page).await;
        assert_eq!(resp.status, 303, "{page}");
        let loc = resp.header("location").unwrap();
        assert!(
            !loc.contains(secret) && !loc.contains(t.as_str()),
            "{page}: {loc}"
        );
        assert!(!resp.raw_headers().contains(secret), "{page}");
        let target = resolve(&page, loc);
        assert_eq!(get(&fx, &target).await.status, 200, "{page} -> {target}");
    }
    // The slash-less home would have to name the token segment in a
    // `Location`; it ignores the change and just renders.
    let bare = get(&fx, &format!("/r/{t}?fs=4")).await;
    assert_eq!(bare.status, 200, "{bare:?}");
    assert!(bare.header("set-cookie").is_none() && bare.header("location").is_none());
}

#[tokio::test]
async fn pref_change_needs_a_valid_token_and_grant() {
    let fx = boot(Opts::default()).await;
    let missing = get(&fx, &r(&fx.good, "/k/no-such-kb/")).await;
    assert_uniform_404(&missing, "missing kb");
    for tail in [
        "/k/other/?fs=4",
        "/k/no-such-kb/?fs=4",
        "/k/memory-notes/?am=1",
    ] {
        let resp = get(&fx, &r(&fx.good, tail)).await;
        assert_eq!(resp, missing, "{tail}");
        assert!(resp.header("set-cookie").is_none());
    }
    let unknown = send(fx.addr, "GET", "/nothing/here", READER_HOST, &[]).await;
    for tok in [
        format!("kbr_{}", "A".repeat(43)),
        fx.expired.clone(),
        fx.revoked.clone(),
    ] {
        let resp = get(&fx, &r(&tok, "/?fs=4")).await;
        assert_eq!(resp, unknown);
        assert!(resp.header("set-cookie").is_none());
    }
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn the_view_cookie_is_never_an_authority() {
    let fx = boot(Opts::default()).await;
    let unknown = send(fx.addr, "GET", "/nothing/here", READER_HOST, &[]).await;
    let bad = format!("kbr_{}", "A".repeat(43));
    let resp = get_with_cookie(&fx, &r(&bad, "/"), "kbr_view=f3a0").await;
    assert_eq!(resp, unknown);
    // Nor does it reach `/api` on the reader Host.
    let api = send(
        fx.addr,
        "GET",
        "/api/kbs",
        READER_HOST,
        &[("Cookie", "kbr_view=f3a0")],
    )
    .await;
    assert_eq!(api.status, 403, "{api:?}");
}

#[tokio::test]
async fn reader_pages_stay_script_free_in_every_view_state() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let handler = regex::Regex::new(r"(?i)\son[a-z]+\s*=").unwrap();
    for token in [&fx.good, &fx.commenter] {
        for size in 1..=5 {
            for article in 0..=1 {
                let cookie = format!("kbr_view=f{size}a{article}");
                let resp =
                    get_with_cookie(&fx, &r(token, &format!("/k/pub/d/{id}")), &cookie).await;
                assert_eq!(resp.status, 200, "{cookie}");
                let b = &resp.body;
                assert!(!b.contains("<script"), "{cookie}: {b}");
                assert!(!handler.is_match(b), "{cookie}: an inline handler");
                assert!(!b.contains("style=\""), "{cookie}: inline style");
                assert_eq!(
                    resp.header("content-security-policy"),
                    Some(kb_server::routes::reader::READER_CSP)
                );
            }
        }
    }
}

// ======================================================================
// Comments through a reader link
// ======================================================================

fn form(text: &str, quote: &str) -> String {
    form_urlencoded::Serializer::new(String::new())
        .append_pair("text", text)
        .append_pair("quote", quote)
        .finish()
}

fn comment_path(token: &str, kb: &str, id: &str) -> String {
    r(token, &format!("/k/{kb}/d/{id}/comment"))
}

/// The page with the comments of a document.
fn comments_url(token: &str, kb: &str, id: &str) -> String {
    r(token, &format!("/k/{kb}/d/{id}/comments"))
}

/// Seed a comment the way the SPA or the CLI does: through `/api` from
/// loopback.
async fn seed_comment(
    addr: std::net::SocketAddr,
    kb: &str,
    id: &str,
    body: serde_json::Value,
) -> serde_json::Value {
    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/api/kb/{kb}/review/{id}/comments"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 201);
    resp.json().await.unwrap()
}

fn seed(body: &str) -> serde_json::Value {
    serde_json::json!({"body": body, "anchor": {"kind": "file"}, "author": "you"})
}

/// The stored review file of a document, or `Null` when there is none.
async fn stored(addr: std::net::SocketAddr, kb: &str, id: &str) -> serde_json::Value {
    let resp = reqwest::Client::new()
        .get(format!("http://{addr}/api/kb/{kb}/review/{id}"))
        .send()
        .await
        .unwrap();
    if resp.status().as_u16() == 404 {
        return serde_json::Value::Null;
    }
    resp.json().await.unwrap()
}

async fn stored_count(fx: &Fx, kb: &str, id: &str) -> usize {
    stored(fx.addr, kb, id).await["comments"]
        .as_array()
        .map_or(0, |c| c.len())
}

async fn unknown_404(fx: &Fx) -> Resp {
    let baseline = send(fx.addr, "GET", "/nothing/here", READER_HOST, &[]).await;
    assert_uniform_404(&baseline, "baseline");
    baseline
}

fn sent_id(resp: &Resp) -> String {
    assert_eq!(resp.status, 303, "{resp:?}");
    let loc = resp.header("location").unwrap();
    let re = regex::Regex::new(r"\?sent=(c_[0-9a-f]+)#kbr-c-(c_[0-9a-f]+)$").unwrap();
    let c = re
        .captures(loc)
        .unwrap_or_else(|| panic!("odd Location {loc}"));
    assert_eq!(c[1], c[2]);
    c[1].to_string()
}

#[tokio::test]
async fn comments_are_hidden_without_the_grant() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    seed_comment(fx.addr, "pub", &id, seed("seeded-reviewer-text")).await;
    let plain = get(&fx, &r(&fx.good, &format!("/k/pub/d/{id}"))).await;
    assert_eq!(plain.status, 200);
    for gone in [
        "seeded-reviewer-text",
        "Comments",
        "method=\"post\"",
        "kbr-comments",
        "<textarea",
    ] {
        assert!(
            !plain.body.contains(gone),
            "`{gone}` shown without the grant"
        );
    }
    let hidden = get(&fx, &comments_url(&fx.good, "pub", &id)).await;
    assert_eq!(hidden, unknown_404(&fx).await);
    let doc = get(&fx, &r(&fx.commenter, &format!("/k/pub/d/{id}"))).await;
    assert!(doc.body.contains(">Comments (1)</a>"), "{}", doc.body);
    let granted = get(&fx, &comments_url(&fx.commenter, "pub", &id)).await;
    assert!(
        granted.body.contains("seeded-reviewer-text"),
        "{}",
        granted.body
    );
    assert!(granted.body.contains("Comments (1 open)"));
    assert!(granted.body.contains("method=\"post\""));
}

#[tokio::test]
async fn private_notes_never_reach_the_reader() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let mut note = seed("PRIVATE-NOTE-MARKER");
    note["private"] = serde_json::json!(true);
    seed_comment(fx.addr, "pub", &id, note).await;
    seed_comment(fx.addr, "pub", &id, seed("public-marker")).await;
    let doc = get(&fx, &r(&fx.commenter, &format!("/k/pub/d/{id}"))).await;
    assert!(doc.body.contains(">Comments (1)</a>"), "{}", doc.body);
    let resp = get(&fx, &comments_url(&fx.commenter, "pub", &id)).await;
    assert!(resp.body.contains("public-marker"));
    assert!(!resp.body.contains("PRIVATE-NOTE-MARKER"), "{}", resp.body);
    assert!(
        resp.body.contains("Comments (1 open)"),
        "the count is public-only"
    );
}

#[tokio::test]
async fn comment_post_lands_in_the_shared_store() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let path = comment_path(&fx.commenter, "pub", &id);
    let resp = send_form(
        fx.addr,
        &path,
        READER_HOST,
        &[("Origin", "null")],
        &form("Hello there", "A passage"),
    )
    .await;
    let cid = sent_id(&resp);
    let loc = resp.header("location").unwrap();
    assert!(!loc.starts_with('/') && !loc.contains("kbr_"), "{loc}");
    assert!(resp.body.is_empty());

    let file = stored(fx.addr, "pub", &id).await;
    let c = file["comments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == cid)
        .expect("stored");
    assert_eq!(c["author"], "you");
    let user = c["user"].as_str().unwrap();
    assert_eq!(user, format!("kindle-pw.{}@reader", fx.commenter_id));
    assert_eq!(c["tags"], serde_json::json!(["reader-link"]));
    assert_eq!(c["anchor"]["kind"], "file");
    assert_eq!(c["status"], "open");
    assert_eq!(c["body"], "> A passage\n\nHello there");

    // Listed by the same reads the CLI uses.
    let client = reqwest::Client::new();
    let all = client
        .get(format!("http://{}/api/kb/pub/reviews", fx.addr))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(all.contains(&cid), "{all}");
    let mine = client
        .get(format!(
            "http://{}/api/kb/pub/reviews?user=kindle-pw.{}%40reader",
            fx.addr, fx.commenter_id
        ))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(mine.contains(&cid), "{mine}");
    let hist = client
        .get(format!(
            "http://{}/api/kb/pub/history?kind=comment",
            fx.addr
        ))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(hist.contains(&cid), "a history row of kind comment: {hist}");

    // Following the redirect shows the notice and the card.
    let page = get(&fx, &resolve(&path, loc)).await;
    assert_eq!(page.status, 200);
    assert!(
        page.body.contains("Your comment was saved."),
        "{}",
        page.body
    );
    assert!(page.body.contains("<b>You</b>"));
    assert!(page.body.contains(&format!("id=\"kbr-c-{cid}\"")));
    assert!(page.body.contains("Hello there"));
    assert!(page.body.contains("A passage"));
    // A made-up `sent` is not echoed or believed.
    let fake = get(
        &fx,
        &r(
            &fx.commenter,
            &format!("/k/pub/d/{id}/comments?sent=c_0123456789ab"),
        ),
    )
    .await;
    assert!(!fake.body.contains("Your comment was saved."));
}

#[tokio::test]
async fn a_link_comment_can_be_triaged_and_removed_by_the_operator() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let resp = send_form(
        fx.addr,
        &comment_path(&fx.commenter, "pub", &id),
        READER_HOST,
        &[("Origin", "null")],
        &form("Please check the numbers", ""),
    )
    .await;
    let cid = sent_id(&resp);
    let client = reqwest::Client::new();
    let base = format!("http://{}/api/kb/pub/review/{id}/comments/{cid}", fx.addr);
    let reply = client
        .post(format!("{base}/replies"))
        .json(&serde_json::json!({"author": "claude", "body": "Checked and fixed."}))
        .send()
        .await
        .unwrap();
    assert!(reply.status().is_success(), "{}", reply.status());
    let resolve_resp = client.post(format!("{base}/resolve")).send().await.unwrap();
    assert!(resolve_resp.status().is_success());
    let page = get(&fx, &comments_url(&fx.commenter, "pub", &id)).await;
    assert!(page.body.contains("Resolved (1)"), "{}", page.body);
    assert!(page.body.contains("Checked and fixed."));
    assert!(page.body.contains("<b>Claude</b>"));
    assert!(
        page.body.contains("<h2>Comments (0 open)</h2>"),
        "no open ones left"
    );
    // The operator may delete a row that came through a link.
    let del = client.delete(&base).send().await.unwrap();
    assert_eq!(del.status().as_u16(), 200);
    assert_eq!(stored_count(&fx, "pub", &id).await, 0);
}

#[tokio::test]
async fn comment_post_without_the_token_grant_is_the_uniform_404() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let baseline = unknown_404(&fx).await;
    let resp = send_form(
        fx.addr,
        &comment_path(&fx.good, "pub", &id),
        READER_HOST,
        &[("Origin", "null")],
        &form("no grant", ""),
    )
    .await;
    assert_eq!(resp, baseline, "byte-identical to an unknown path");
    assert_eq!(stored_count(&fx, "pub", &id).await, 0);
}

#[tokio::test]
async fn comment_post_at_the_open_comment_cap_is_a_409_that_keeps_the_text() {
    use kb_core::review::{self, Anchor, Author, NewComment, ReviewFile};
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let kb = KbName::new("pub").unwrap();
    let mut file = ReviewFile::empty_skeleton(&kb, &id, "Beta Notes");
    for i in 0..100 {
        file.add_comment(NewComment {
            file: id.clone(),
            file_label: "main".into(),
            anchor: Anchor::File,
            author: Author::You,
            body: format!("filler {i}"),
            choices: vec![],
            attachments: vec![],
            user: Some("someone.0a0a0a0a@reader".into()),
            tags: vec!["reader-link".into()],
            private: false,
        });
    }
    let path = fx
        .state_dir
        .join("pub")
        .join(".review")
        .join(format!("{id}.json"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    review::save_atomic(&path, &file, None).unwrap();
    assert_eq!(stored_count(&fx, "pub", &id).await, 100);

    let resp = send_form(
        fx.addr,
        &comment_path(&fx.commenter, "pub", &id),
        READER_HOST,
        &[("Origin", "null")],
        &form("one too many", "a passage"),
    )
    .await;
    assert_eq!(resp.status, 409, "{resp:?}");
    assert!(
        resp.body
            .contains("This document already has 100 open comments from reader links."),
        "{}",
        resp.body
    );
    // The typed text is still in the form.
    assert!(
        resp.body.contains(">one too many</textarea>"),
        "{}",
        resp.body
    );
    assert!(resp.body.contains(">a passage</textarea>"), "{}", resp.body);
    assert_eq!(stored_count(&fx, "pub", &id).await, 100);
}

#[tokio::test]
async fn authors_are_shown_by_role_never_by_stored_name() {
    use kb_core::review::{self, Anchor, Author, NewComment, ReviewFile};
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let kb = KbName::new("pub").unwrap();
    let mut file = ReviewFile::empty_skeleton(&kb, &id, "Beta Notes");
    let me = format!("kindle-pw.{}@reader", fx.commenter_id);
    for (author, user, body) in [
        (Author::You, Some(me.as_str()), "mine-body"),
        (Author::You, Some("carol-sso"), "operator-body"),
        (
            Author::You,
            Some("other-label.0a0a0a0a@reader"),
            "other-link-body",
        ),
        (Author::Claude, Some("carol-sso"), "agent-body"),
        (Author::You, None, "legacy-body"),
    ] {
        file.add_comment(NewComment {
            file: id.clone(),
            file_label: "main".into(),
            anchor: Anchor::File,
            author,
            body: body.into(),
            choices: vec![],
            attachments: vec![],
            user: user.map(str::to_string),
            tags: vec![],
            private: false,
        });
    }
    let path = fx
        .state_dir
        .join("pub")
        .join(".review")
        .join(format!("{id}.json"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    review::save_atomic(&path, &file, None).unwrap();
    let page = get(&fx, &comments_url(&fx.commenter, "pub", &id)).await;
    assert_eq!(page.status, 200);
    for who in [
        "<b>You</b>",
        "<b>Reviewer</b>",
        "<b>Another reader</b>",
        "<b>Claude</b>",
    ] {
        assert!(page.body.contains(who), "{who}: {}", page.body);
    }
    assert_eq!(page.body.matches("<b>Reviewer</b>").count(), 2);
    for leaked in ["carol-sso", "other-label", "0a0a0a0a"] {
        assert!(!page.body.contains(leaked), "{leaked}: {}", page.body);
    }
}

#[tokio::test]
async fn comment_post_outside_comment_corpora_is_the_uniform_404() {
    let fx = boot(Opts::default()).await;
    let baseline = unknown_404(&fx).await;
    let resp = send_form(
        fx.addr,
        &comment_path(&fx.commenter, "lib", &fx.lib_id),
        READER_HOST,
        &[("Origin", "null")],
        &form("wrong corpus", ""),
    )
    .await;
    assert_eq!(resp, baseline);
    assert_eq!(stored_count(&fx, "lib", &fx.lib_id).await, 0);
    // Reading works, but no comments section and no form.
    let page = get(&fx, &r(&fx.commenter, &format!("/k/lib/d/{}", fx.lib_id))).await;
    assert_eq!(page.status, 200);
    assert!(page.body.contains("lib body"));
    for gone in ["kbr-comments", "method=\"post\"", "Comments"] {
        assert!(!page.body.contains(gone), "{gone}");
    }
}

#[tokio::test]
async fn comment_post_on_an_ungranted_memory_or_missing_target_is_404() {
    let fx = boot(Opts::default()).await;
    let baseline = unknown_404(&fx).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let targets = [
        comment_path(&fx.commenter, "other", &fx.other_id),
        comment_path(&fx.commenter, "scoped", "abc123"),
        comment_path(&fx.commenter, "memory-notes", "abc123"),
        comment_path(&fx.commenter, "sessions", "abc123"),
        comment_path(&fx.commenter, "pub", "nosuchdocument"),
        comment_path(&fx.commenter_expired, "pub", &id),
        comment_path(&fx.commenter_revoked, "pub", &id),
    ];
    for path in targets {
        let resp = send_form(
            fx.addr,
            &path,
            READER_HOST,
            &[("Origin", "null")],
            &form("nowhere", ""),
        )
        .await;
        assert_eq!(resp, baseline, "{}", path.replace(&fx.commenter, "T"));
    }
    assert_eq!(stored_count(&fx, "pub", &id).await, 0);
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn comment_post_with_a_foreign_origin_is_refused() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let baseline = unknown_404(&fx).await;
    let path = comment_path(&fx.commenter, "pub", &id);
    for extra in [
        vec![("Origin", "https://evil.example")],
        vec![("Origin", "https://reader.example.com.evil.example")],
        vec![("Origin", "null"), ("Sec-Fetch-Site", "cross-site")],
        vec![("Origin", "null"), ("Sec-Fetch-Site", "same-site")],
        vec![("Sec-Fetch-Site", "none")],
    ] {
        let resp = send_form(fx.addr, &path, READER_HOST, &extra, &form("forged", "")).await;
        assert_eq!(resp, baseline, "{extra:?}");
    }
    assert_eq!(
        stored_count(&fx, "pub", &id).await,
        0,
        "a refused origin stores nothing"
    );
    let origin_https = format!("https://{READER_HOST}");
    let origin_http = format!("http://{READER_HOST}");
    let mut n = 0;
    for extra in [
        vec![],
        vec![("Origin", "null")],
        vec![("Origin", origin_https.as_str())],
        vec![("Origin", origin_http.as_str())],
        vec![("Origin", "null"), ("Sec-Fetch-Site", "same-origin")],
    ] {
        n += 1;
        let resp = send_form(
            fx.addr,
            &path,
            READER_HOST,
            &extra,
            &form(&format!("fine {n}"), ""),
        )
        .await;
        assert_eq!(resp.status, 303, "{extra:?}: {resp:?}");
    }
    assert_eq!(stored_count(&fx, "pub", &id).await, 5);
}

#[tokio::test]
async fn invisible_characters_in_a_posted_comment_are_stored_cleaned() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let path = comment_path(&fx.commenter, "pub", &id);
    // soft hyphen, tag-block characters, a Hangul filler and a braille blank
    let text = "nice\u{AD} doc\u{E0069}\u{E0067}\u{3164}\u{2800}";
    let resp = send_form(
        fx.addr,
        &path,
        READER_HOST,
        &[("Origin", "null")],
        &form(text, ""),
    )
    .await;
    let cid = sent_id(&resp);
    let file = stored(fx.addr, "pub", &id).await;
    let c = file["comments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == cid)
        .unwrap();
    assert_eq!(c["body"], "nice doc");
}

#[tokio::test]
async fn comment_text_is_never_markup() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let hostile = "<script>alert(1)</script><img src=x onerror=1> ![p](https://evil.example/p.png)";
    let path = comment_path(&fx.commenter, "pub", &id);
    let resp = send_form(
        fx.addr,
        &path,
        READER_HOST,
        &[("Origin", "null")],
        &form(hostile, hostile),
    )
    .await;
    let cid = sent_id(&resp);
    let page = get(&fx, &resolve(&path, resp.header("location").unwrap())).await;
    let b = &page.body;
    assert!(!b.contains("<script"), "{b}");
    assert!(!b.contains("<img"), "{b}");
    assert!(!regex::Regex::new(r"<[^>]*onerror").unwrap().is_match(b));
    assert!(b.contains("&lt;script&gt;"), "{b}");
    let file = stored(fx.addr, "pub", &id).await;
    let body = file["comments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == cid)
        .unwrap()["body"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        body.contains("<script>alert(1)</script>"),
        "stored as text: {body}"
    );
    assert!(body.contains("!\\[p]"), "image neutralised: {body}");
    assert!(!body.contains("![p]"));
}

#[tokio::test]
async fn comment_limits_keep_the_typed_text() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let path = comment_path(&fx.commenter, "pub", &id);
    let long = format!("<i>{}", "x".repeat(4000));
    let resp = send_form(
        fx.addr,
        &path,
        READER_HOST,
        &[("Origin", "null")],
        &form(&long, ""),
    )
    .await;
    assert_eq!(resp.status, 422, "{resp:?}");
    assert!(
        resp.body.contains("too long: 4003 characters"),
        "{}",
        resp.body
    );
    assert!(
        resp.body.contains("&lt;i&gt;xxxx"),
        "the text is back in the form"
    );
    assert!(resp.body.contains("<textarea"));
    assert!(resp.header("content-security-policy").is_some());

    let empty = send_form(
        fx.addr,
        &path,
        READER_HOST,
        &[("Origin", "null")],
        &form("  ", "kept quote"),
    )
    .await;
    assert_eq!(empty.status, 422);
    assert!(empty.body.contains("Write a comment before sending."));
    assert!(empty.body.contains("kept quote"));

    let quote = send_form(
        fx.addr,
        &path,
        READER_HOST,
        &[("Origin", "null")],
        &form("short", &"q".repeat(501)),
    )
    .await;
    assert_eq!(quote.status, 422);
    assert!(quote
        .body
        .contains("That passage is too long: 501 characters"));

    let huge = send_form(
        fx.addr,
        &path,
        READER_HOST,
        &[("Origin", "null")],
        &format!("text={}", "a".repeat(70 * 1024)),
    )
    .await;
    assert_eq!(huge.status, 413, "{:?}", huge.status);
    assert!(huge.body.contains("too large"));
    assert_eq!(stored_count(&fx, "pub", &id).await, 0, "nothing stored");
}

#[tokio::test]
async fn comment_budget_is_per_token() {
    let fx = boot(Opts {
        comments_per_hour: 2,
        ..Opts::default()
    })
    .await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let path = comment_path(&fx.commenter, "pub", &id);
    for n in 1..=2 {
        let resp = send_form(
            fx.addr,
            &path,
            READER_HOST,
            &[("Origin", "null")],
            &form(&format!("comment {n}"), ""),
        )
        .await;
        assert_eq!(resp.status, 303, "{n}");
    }
    let third = send_form(
        fx.addr,
        &path,
        READER_HOST,
        &[("Origin", "null")],
        &form("third try", ""),
    )
    .await;
    assert_eq!(third.status, 429, "{third:?}");
    assert!(third.header("retry-after").is_some());
    assert!(third.body.contains("third try"), "the text is kept");
    assert!(third.body.contains("Too many comments"));
    let other = send_form(
        fx.addr,
        &comment_path(&fx.commenter2, "pub", &id),
        READER_HOST,
        &[("Origin", "null")],
        &form("from the second device", ""),
    )
    .await;
    assert_eq!(other.status, 303, "{other:?}");
    assert_eq!(stored_count(&fx, "pub", &id).await, 3);
}

#[tokio::test]
async fn a_double_submit_stores_one_comment() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let path = comment_path(&fx.commenter, "pub", &id);
    let body = form("tapped twice", "");
    let a = send_form(fx.addr, &path, READER_HOST, &[("Origin", "null")], &body).await;
    let b = send_form(fx.addr, &path, READER_HOST, &[("Origin", "null")], &body).await;
    assert_eq!(sent_id(&a), sent_id(&b));
    assert_eq!(stored_count(&fx, "pub", &id).await, 1);
}

#[tokio::test]
async fn comment_route_accepts_only_a_form_post() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let baseline = unknown_404(&fx).await;
    let path = comment_path(&fx.commenter, "pub", &id);
    for ct in [
        "multipart/form-data; boundary=x",
        "text/plain",
        "application/json",
    ] {
        let resp = send_raw(
            fx.addr,
            "POST",
            &path,
            READER_HOST,
            &[("Content-Type", ct), ("Origin", "null")],
            b"text=hello",
        )
        .await;
        assert_eq!(resp, baseline, "{ct}");
    }
    let none = send_raw(
        fx.addr,
        "POST",
        &path,
        READER_HOST,
        &[("Origin", "null")],
        b"text=hello",
    )
    .await;
    assert_eq!(none, baseline, "no content type");
    for method in ["GET", "HEAD", "PUT", "PATCH", "DELETE"] {
        let resp = send_raw(
            fx.addr,
            method,
            &path,
            READER_HOST,
            &[("Content-Type", "application/x-www-form-urlencoded")],
            b"text=hello",
        )
        .await;
        assert_eq!(resp.status, 404, "{method}");
        assert!(resp.body.is_empty());
    }
    assert_eq!(stored_count(&fx, "pub", &id).await, 0);
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn the_reader_cannot_reach_any_other_comment_route() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let seeded = seed_comment(fx.addr, "pub", &id, seed("operator comment")).await;
    let cid = seeded["id"].as_str().unwrap().to_string();
    let before = stored(fx.addr, "pub", &id).await;
    let bearer = format!("Bearer {}", fx.commenter);
    for origin in [None, Some("null")] {
        let mut extra = vec![
            ("Authorization", bearer.as_str()),
            ("Content-Type", "application/json"),
        ];
        if let Some(o) = origin {
            extra.push(("Origin", o));
        }
        for (method, path) in [
            ("POST", format!("/api/kb/pub/review/{id}/comments")),
            (
                "POST",
                format!("/api/kb/pub/review/{id}/comments/{cid}/resolve"),
            ),
            ("DELETE", format!("/api/kb/pub/review/{id}/comments/{cid}")),
        ] {
            let resp = send_raw(fx.addr, method, &path, READER_HOST, &extra, b"{}").await;
            assert_eq!(resp.status, 403, "{method} {path}: {resp:?}");
            assert!(resp.body.contains("reader origin"), "{resp:?}");
        }
    }
    let baseline = unknown_404(&fx).await;
    for tail in [
        format!("/k/pub/d/{id}/comment/{cid}/resolve"),
        format!("/k/pub/d/{id}/comment/{cid}/edit"),
        format!("/k/pub/d/{id}/comments/{cid}"),
        format!("/k/pub/d/{id}/review"),
        format!("/k/pub/d/{id}/comment/{cid}"),
    ] {
        for method in ["GET", "POST"] {
            let resp = send_form_or_get(&fx, method, &r(&fx.commenter, &tail)).await;
            assert_eq!(resp, baseline, "{method} {tail}");
        }
    }
    assert_eq!(stored(fx.addr, "pub", &id).await, before, "store unchanged");
}

async fn send_form_or_get(fx: &Fx, method: &str, path: &str) -> Resp {
    if method == "POST" {
        send_form(
            fx.addr,
            path,
            READER_HOST,
            &[("Origin", "null")],
            &form("x", ""),
        )
        .await
    } else {
        get(fx, path).await
    }
}

#[tokio::test]
async fn withdrawing_the_grant_takes_effect_on_reload() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let doc = r(&fx.commenter, &format!("/k/pub/d/{id}"));
    let page = comments_url(&fx.commenter, "pub", &id);
    assert!(get(&fx, &page).await.body.contains("kbr-comments"));
    assert!(get(&fx, &doc).await.body.contains(">Comments ("));
    let now = chrono::Utc::now().timestamp();
    let (_, changed) = reader_tokens::set_comments(
        &reader_tokens::READER,
        &fx.tokens_dir,
        &fx.commenter_id,
        false,
        now,
    )
    .unwrap();
    assert!(changed);
    let fxr = &fx;
    let page2 = page.clone();
    common::poll_until("the withdrawn grant to apply", || {
        let page = page2.clone();
        async move { (!get(fxr, &page).await.body.contains("kbr-comments")).then_some(()) }
    })
    .await;
    let baseline = unknown_404(&fx).await;
    assert_eq!(get(&fx, &page).await, baseline);
    let resp = send_form(
        fx.addr,
        &comment_path(&fx.commenter, "pub", &id),
        READER_HOST,
        &[("Origin", "null")],
        &form("after withdrawal", ""),
    )
    .await;
    assert_eq!(resp, baseline);
    let still = get(&fx, &doc).await;
    assert_eq!(still.status, 200, "reading still works");
    assert!(!still.body.contains(">Comments ("), "{}", still.body);
}

#[tokio::test]
async fn displayed_comments_pass_the_corpus_redaction_rules() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    seed_comment(fx.addr, "pub", &id, seed("see SECRET-123 for the key")).await;
    let page = get(&fx, &comments_url(&fx.commenter, "pub", &id)).await;
    assert!(page.body.contains("[redacted]"), "{}", page.body);
    assert!(!page.body.contains("SECRET-123"));
}

#[tokio::test]
async fn a_secret_straddling_the_snippet_cap_is_redacted_before_it_is_cut() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    // `SECRET-<digits>` starts at character 296, so the 300-character cap
    // would leave `SECR` (no rule match) if the cut ran before redaction.
    // Redact-then-cut leaves the placeholder's first four characters, `[red`.
    let snippet = format!("{}SECRET-123456 and more", "a".repeat(296));
    seed_comment(
        fx.addr,
        "pub",
        &id,
        serde_json::json!({
            "body": "note",
            "anchor": {"kind": "selection", "css_path": "p", "offset": 0, "snippet": snippet},
            "author": "you",
        }),
    )
    .await;
    let page = get(&fx, &comments_url(&fx.commenter, "pub", &id)).await;
    // redacted first, then cut: the quote ends with the first four characters
    // of the placeholder (`[red`), never with a cut half of the secret
    assert!(page.body.contains("[red</blockquote>"), "{}", page.body);
    assert!(!page.body.contains("SECR"), "{}", page.body);
}

#[tokio::test]
async fn a_post_on_the_parent_host_writes_nothing() {
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let path = comment_path(&fx.commenter, "pub", &id);
    for extra in [
        vec![],
        vec![("Origin", "null")],
        vec![("Origin", "https://kb.example.com")],
    ] {
        let resp = send_form(fx.addr, &path, PARENT_HOST, &extra, &form("wrong host", "")).await;
        assert_ne!(resp.status, 303, "{resp:?}");
    }
    assert_eq!(stored_count(&fx, "pub", &id).await, 0);
}

#[tokio::test]
async fn comment_logs_carry_ids_never_the_text() {
    let cap = captured_logs();
    let fx = boot(Opts::default()).await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let resp = send_form(
        fx.addr,
        &comment_path(&fx.commenter, "pub", &id),
        READER_HOST,
        &[("Origin", "null")],
        &form("LOGPROBE-text-xyzzy", "LOGPROBE-quote-plugh"),
    )
    .await;
    let cid = sent_id(&resp);
    let _ = send_form(
        fx.addr,
        &comment_path(&fx.commenter, "pub", &id),
        READER_HOST,
        &[("Origin", "https://logprobe-origin.example")],
        &form("LOGPROBE-refused", ""),
    )
    .await;
    let logs = String::from_utf8_lossy(&cap.0.lock().unwrap()).into_owned();
    let secret = &fx.commenter[reader_tokens::READER.prefix.len()..];
    assert!(!logs.contains(secret), "the token reached a log line");
    // (The capture is process-wide: only this test writes these probes.)
    for probe in ["LOGPROBE", "logprobe-origin"] {
        assert!(!logs.contains(probe), "`{probe}` reached a log line");
    }
    let line = logs
        .lines()
        .find(|l| l.contains("reader comment added") && l.contains(&fx.commenter_id))
        .unwrap_or_else(|| panic!("no 'reader comment added' line"));
    assert!(
        line.contains(&fx.commenter_id) && line.contains(&cid),
        "{line}"
    );
}

// ======================================================================
// Pages and reading state
// ======================================================================

async fn boot_reading() -> Fx {
    boot(Opts {
        reading: true,
        page_size: 30,
        ..Opts::default()
    })
    .await
}

fn doc_url(token: &str, id: &str) -> String {
    r(token, &format!("/k/pub/d/{id}"))
}

/// An answer with the URL it came from, which its relative links and its
/// `Location` start from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct At {
    url: String,
    resp: Resp,
}

/// Press the button `label` of `page` (served at `url`) as a browser would:
/// the form it stands in, with its hidden fields and `typed`.
async fn press(fx: &Fx, url: &str, page: &Resp, label: &str, typed: &[(&str, &str)]) -> At {
    let forms =
        regex::Regex::new(r#"(?s)<form[^>]*method="post" action="([^"]*)"[^>]*>(.*?)</form>"#)
            .unwrap();
    let hidden =
        regex::Regex::new(r#"<input type="hidden" name="([^"]*)" value="([^"]*)">"#).unwrap();
    let button = format!(">{label}</button>");
    let form = forms
        .captures_iter(&page.body)
        .find(|c| c[2].contains(&button))
        .unwrap_or_else(|| panic!("no button `{label}` on {url}: {}", page.body));
    let mut body = form_urlencoded::Serializer::new(String::new());
    for field in hidden.captures_iter(&form[2]) {
        body.append_pair(&field[1], &field[2]);
    }
    for (name, value) in typed {
        body.append_pair(name, value);
    }
    let action = resolve(url, &form[1]);
    let origin = [("Origin", "null")];
    let resp = send_form(fx.addr, &action, READER_HOST, &origin, &body.finish()).await;
    At { url: action, resp }
}

/// Open the page a `303` leads to: its URL and the page itself.
async fn follow(fx: &Fx, from: &At) -> (String, Resp) {
    assert_eq!(from.resp.status, 303, "{from:?}");
    let target = resolve(&from.url, from.resp.header("location").unwrap());
    let page = get(fx, &target).await;
    assert_eq!(page.status, 200, "{target}: {page:?}");
    (target, page)
}

/// Open a document the way a bookmark does, through the 303 to the place.
async fn open(fx: &Fx, url: &str) -> (String, Resp) {
    let url = url.to_string();
    let resp = get(fx, &url).await;
    if resp.status == 303 {
        follow(fx, &At { url, resp }).await
    } else {
        assert_eq!(resp.status, 200, "{resp:?}");
        (url, resp)
    }
}

/// State and percentage of a document as the website lists it for `alice`.
async fn on_the_website(fx: &Fx, id: &str) -> (String, u64) {
    let docs: Vec<serde_json::Value> = reqwest::Client::new()
        .get(format!("http://{}/api/kb/pub/docs?limit=200", fx.addr))
        .header("Remote-User", "alice")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let doc = docs.iter().find(|d| d["id"] == id).expect("listed");
    (
        doc["read_state"].as_str().unwrap_or("").to_string(),
        doc["read_pct"].as_u64().unwrap_or(0),
    )
}

async fn website_post(fx: &Fx, path: &str, body: serde_json::Value) -> serde_json::Value {
    let resp = reqwest::Client::new()
        .post(format!("http://{}{path}", fx.addr))
        .header("Remote-User", "alice")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_success(), "{path}: {}", resp.status());
    resp.json().await.unwrap_or(serde_json::Value::Null)
}

#[tokio::test]
async fn a_document_in_pages_loses_no_text_and_without_the_grant_nothing_is_recorded() {
    let fx = boot_reading().await;
    let id = fx.pub_ids.get("Long Read").unwrap().clone();
    let next = regex::Regex::new(r#"<a class="nx" href="([^"]*)">Next</a>"#).unwrap();
    let mut url = doc_url(&fx.good, &id);
    let mut text = String::new();
    let mut pages = 0;
    loop {
        let page = get(&fx, &url).await;
        assert_eq!(page.status, 200, "{url}: {page:?}");
        pages += 1;
        assert!(page.body.contains(&format!("Page {pages} of 4<")), "{url}");
        for gone in ["method=\"post\"", "Mark as", "Finished", "%<", "Unread"] {
            assert!(!page.body.contains(gone), "{gone}: {}", page.body);
        }
        text.push_str(&page.body);
        match next.captures(&page.body) {
            Some(c) => url = resolve(&url, &c[1]),
            None => break,
        }
    }
    assert_eq!(pages, 4);
    for n in 0..LONG_PARAGRAPHS {
        let word = format!("para-{n:02} ");
        assert_eq!(text.matches(&word).count(), 1, "{word}");
    }
    assert_eq!(on_the_website(&fx, &id).await, ("unread".into(), 0));
    // The bookmark still opens the first page, and lists say nothing either.
    let again = get(&fx, &doc_url(&fx.good, &id)).await;
    assert!(again.body.contains("Page 1 of 4<"), "{}", again.body);
    for tail in ["/", "/k/pub/"] {
        let list = get(&fx, &r(&fx.good, tail)).await;
        for gone in ["class=\"st\"", " unread", "Continue reading"] {
            assert!(!list.body.contains(gone), "{tail} {gone}: {}", list.body);
        }
    }
}

#[tokio::test]
async fn next_marks_the_page_and_only_next_does() {
    let fx = boot_reading().await;
    let id = fx.pub_ids.get("Long Read").unwrap().clone();
    let bookmark = doc_url(&fx.reader, &id);
    // Looking around marks nothing.
    for path in [
        bookmark.clone(),
        format!("{bookmark}?p=3"),
        format!("{bookmark}/contents"),
    ] {
        assert_eq!(get(&fx, &path).await.status, 200, "{path}");
        let head = send(fx.addr, "HEAD", &path, READER_HOST, &[]).await;
        assert_eq!(head.status, 200, "{path}");
    }
    assert_eq!(on_the_website(&fx, &id).await.1, 0);
    let (url, first) = open(&fx, &bookmark).await;
    assert_eq!(
        url, bookmark,
        "no place yet: the document opens at its start"
    );

    let resp = press(&fx, &url, &first, "Next", &[]).await;
    let (second_url, second) = follow(&fx, &resp).await;
    assert!(second.body.contains("Page 2 of 4 - 19%"), "{}", second.body);
    assert!(second.body.contains("para-03 "), "{}", second.body);
    assert_eq!(on_the_website(&fx, &id).await, ("in_progress".into(), 19));
    // A double tap on a slow screen: the same answer, the same state.
    assert_eq!(press(&fx, &url, &first, "Next", &[]).await, resp);
    assert_eq!(on_the_website(&fx, &id).await, ("in_progress".into(), 19));

    // The bookmark opens at the place now.
    let (url, _) = open(&fx, &bookmark).await;
    assert_eq!(url, second_url);
    let resp = press(&fx, &second_url, &second, "Next", &[]).await;
    let (third_url, third) = follow(&fx, &resp).await;
    assert!(third.body.contains("Page 3 of 4 - 56%"), "{}", third.body);

    // Going back does not move the place; reading on from there does, and the
    // furthest page is still offered.
    let back = get(&fx, &format!("{bookmark}?p=1")).await;
    assert!(back.body.contains(">Furthest: page 3</a>"), "{}", back.body);
    assert_eq!(open(&fx, &bookmark).await.0, third_url);
    let first_url = format!("{bookmark}?p=1");
    let resp = press(&fx, &first_url, &back, "Next", &[]).await;
    assert_eq!(follow(&fx, &resp).await.0, second_url);
    assert_eq!(open(&fx, &bookmark).await.0, second_url);
    assert_eq!(on_the_website(&fx, &id).await, ("in_progress".into(), 56));
}

#[tokio::test]
async fn finished_is_read_everywhere_and_mark_as_unread_starts_again() {
    let fx = boot_reading().await;
    let id = fx.pub_ids.get("Long Read").unwrap().clone();
    let bookmark = doc_url(&fx.reader, &id);
    let last_url = format!("{bookmark}?p=4");
    let last = get(&fx, &last_url).await;
    let resp = press(&fx, &last_url, &last, "Finished", &[]).await;
    let (url, done) = follow(&fx, &resp).await;
    assert!(done.body.contains("You have read this document."));
    assert_eq!(on_the_website(&fx, &id).await, ("read".into(), 100));
    let list = get(&fx, &r(&fx.reader, "/k/pub/?show=read")).await;
    assert!(list.body.contains(">Long Read</a>"), "{}", list.body);
    assert!(list.body.contains("1 documents"), "{}", list.body);

    // Opened again later: at the start, with the way to the end.
    let (again_url, again) = open(&fx, &bookmark).await;
    assert_eq!(again_url, bookmark);
    assert!(again.body.contains("Page 1 of 4"), "{}", again.body);
    assert!(
        again.body.contains("You have read this document. <a href="),
        "{}",
        again.body
    );
    assert!(
        again.body.contains("?p=4#kbr-end\">Go to the end</a>"),
        "{}",
        again.body
    );

    let resp = press(&fx, &url, &done, "Mark as unread", &[]).await;
    follow(&fx, &resp).await;
    assert_eq!(on_the_website(&fx, &id).await, ("unread".into(), 0));
    let (url, first) = open(&fx, &bookmark).await;
    assert!(first.body.contains("Page 1 of 4"), "{}", first.body);
    // Reading on clears the mark.
    let resp = press(&fx, &url, &first, "Next", &[]).await;
    follow(&fx, &resp).await;
    assert_eq!(on_the_website(&fx, &id).await, ("in_progress".into(), 19));
    // Marked as read by hand, without turning a page.
    let beta = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let url = doc_url(&fx.reader, &beta);
    let page = get(&fx, &url).await;
    let resp = press(&fx, &url, &page, "Mark as read", &[]).await;
    follow(&fx, &resp).await;
    assert_eq!(on_the_website(&fx, &beta).await, ("read".into(), 100));
}

#[tokio::test]
async fn the_reader_goes_on_where_the_website_stopped() {
    let fx = boot_reading().await;
    let id = fx.pub_ids.get("Long Read").unwrap().clone();
    let open_body = serde_json::json!({"artifact_id": id, "source": "web"});
    let visit = website_post(&fx, "/api/kb/pub/history/open", open_body.clone()).await;
    let section = |id: &str, idx: i64, words: i64, dwell_ms: i64| {
        serde_json::json!({"id": id, "idx": idx, "text": id, "level": 2, "words": words,
            "content_px": words, "dwell_ms": dwell_ms, "enters": i64::from(dwell_ms > 0)})
    };
    website_post(
        &fx,
        "/api/kb/pub/history/reading",
        serde_json::json!({
            "visit_id": visit["visit_id"], "artifact_id": id, "active_ms": 95_000,
            "last_section": "costs",
            "sections": [
                section("kb-h-long-read", 0, 303, 90_000),
                section("costs", 1, 1001, 5_000),
                section("kb-h-key-secret-777-part", 2, 303, 0),
            ],
        }),
    )
    .await;
    let (url, page) = open(&fx, &doc_url(&fx.reader, &id)).await;
    assert!(url.ends_with("?p=2"), "{url}");
    assert!(page.body.contains(">Costs</h2>"), "{}", page.body);
    // Opened again on the website, the percentage stays.
    website_post(&fx, "/api/kb/pub/history/open", open_body).await;
    assert_eq!(on_the_website(&fx, &id).await, ("in_progress".into(), 19));
}

#[tokio::test]
async fn a_changed_document_says_so_when_it_is_opened_and_the_list_agrees() {
    let fx = boot_reading().await;
    let id = fx.pub_ids.get("Long Read").unwrap().clone();
    let bookmark = doc_url(&fx.reader, &id);
    let changed_list = r(&fx.reader, "/k/pub/?show=changed");
    let first = get(&fx, &bookmark).await;
    let notice = "Changed since you read it.";
    assert!(!first.body.contains(notice), "{}", first.body);
    let resp = press(&fx, &bookmark, &first, "Next", &[]).await;
    follow(&fx, &resp).await;
    // The last visit was an hour ago, before the file was written. The page
    // turn is newer than the file and must not count as an opening.
    let db = rusqlite::Connection::open(fx.state_dir.join("pub").join("index.db")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    let aged = db
        .execute(
            "UPDATE history SET started_at = started_at - 3600, updated_at = updated_at - 3600
             WHERE artifact_id = ?1",
            [&id],
        )
        .unwrap();
    assert!(aged > 0, "the opening was recorded");
    let list = get(&fx, &changed_list).await;
    assert!(list.body.contains("1 documents"), "{}", list.body);
    let (_, page) = open(&fx, &bookmark).await;
    assert!(page.body.contains(notice), "{}", page.body);
    // That opening was the first after the change; now both are silent.
    let (_, page) = open(&fx, &bookmark).await;
    assert!(!page.body.contains(notice), "{}", page.body);
    let list = get(&fx, &changed_list).await;
    assert!(list.body.contains("0 documents"), "{}", list.body);
}

#[tokio::test]
async fn a_turn_of_a_page_from_an_older_file_marks_nothing_and_says_so() {
    let fx = boot_reading().await;
    let id = fx.pub_ids.get("Long Read").unwrap().clone();
    let url = doc_url(&fx.reader, &id);
    let old = get(&fx, &url).await;
    let file = fx.tmp.path().join("pub-src").join("long.html");
    std::fs::write(file, long_html("another beginning")).unwrap();
    let resp = press(&fx, &url, &old, "Next", &[]).await;
    let (_, page) = follow(&fx, &resp).await;
    assert!(
        page.body
            .contains("This document changed since the page was opened."),
        "{}",
        page.body
    );
    assert!(page.body.contains("another beginning"), "{}", page.body);
    assert_eq!(on_the_website(&fx, &id).await.1, 0);
    // The page shown now can be turned.
    let resp = press(&fx, &url, &page, "Next", &[]).await;
    follow(&fx, &resp).await;
    assert_eq!(on_the_website(&fx, &id).await, ("in_progress".into(), 19));
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn every_route_without_its_grant_is_the_uniform_404() {
    let cid = "c_0123456789ab";
    let forms = format!("from=1&v=x&to=read&text=hello&cid={cid}");
    let reading_on = boot_reading().await;
    let reading_off = boot(Opts::default()).await;
    for (fx, what, token, kb, tails) in [
        // Neither grant.
        (
            &reading_on,
            "plain link",
            &reading_on.good,
            "pub",
            vec!["turn", "mark", "comment", "comments", "reply", "status"],
        ),
        // The token half of the reading grant is missing.
        (
            &reading_on,
            "link that reads as nobody",
            &reading_on.commenter,
            "pub",
            vec!["turn", "mark"],
        ),
        // The operator's half of it is missing.
        (
            &reading_off,
            "user not listed",
            &reading_off.reader,
            "pub",
            vec!["turn", "mark"],
        ),
        // The corpus records no reading and takes no comments.
        (
            &reading_on,
            "corpus without either",
            &reading_on.reader,
            "lib",
            vec!["turn", "mark", "comment", "comments", "reply", "status"],
        ),
    ] {
        let id = if kb == "lib" {
            fx.lib_id.clone()
        } else {
            fx.pub_ids.get("Beta Notes").unwrap().clone()
        };
        let baseline = unknown_404(fx).await;
        for tail in tails {
            let path = match tail {
                "reply" | "status" => format!("/k/{kb}/d/{id}/comment/{cid}/{tail}"),
                _ => format!("/k/{kb}/d/{id}/{tail}"),
            };
            let origin = [("Origin", "null")];
            let post = send_form(fx.addr, &r(token, &path), READER_HOST, &origin, &forms).await;
            assert_eq!(post, baseline, "{what}: POST {tail}");
            assert_eq!(
                get(fx, &r(token, &path)).await,
                baseline,
                "{what}: GET {tail}"
            );
        }
        let list = format!("/k/{kb}/?show=unread");
        assert_eq!(get(fx, &r(token, &list)).await, baseline, "{what}: filter");
        // The last link holds both grants in another corpus.
        if kb != "lib" {
            let seen = send_form_or_get(fx, "POST", &r(token, "/comments/seen")).await;
            assert_eq!(seen, baseline, "{what}: answers seen");
        }
        assert_eq!(stored_count(fx, kb, &id).await, 0, "{what}");
    }
    let none = get(&reading_on, &r(&reading_on.good, "/comments")).await;
    assert_eq!(none, unknown_404(&reading_on).await);
    let beta = reading_on.pub_ids.get("Beta Notes").unwrap();
    assert_eq!(
        on_the_website(&reading_on, beta).await,
        ("unread".into(), 0)
    );
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn a_foreign_page_cannot_turn_mark_answer_or_resolve() {
    let fx = boot_reading().await;
    let id = fx.pub_ids.get("Long Read").unwrap().clone();
    let mine = send_form(
        fx.addr,
        &comment_path(&fx.reader, "pub", &id),
        READER_HOST,
        &[("Origin", "null")],
        &form("mine", ""),
    )
    .await;
    let cid = sent_id(&mine);
    let before = stored(fx.addr, "pub", &id).await;
    let url = doc_url(&fx.reader, &id);
    let page = get(&fx, &url).await;
    let version = regex::Regex::new(r#"name="v" value="([^"]*)""#).unwrap();
    let v = version.captures(&page.body).unwrap()[1].to_string();
    let baseline = unknown_404(&fx).await;
    for (tail, body) in [
        ("/turn".to_string(), format!("from=1&v={v}")),
        ("/mark".to_string(), "to=read".to_string()),
        (format!("/comment/{cid}/reply"), "text=forged".to_string()),
        (format!("/comment/{cid}/status"), "to=resolved".to_string()),
    ] {
        let path = format!("{url}{tail}");
        for extra in [
            vec![("Origin", "https://evil.example")],
            vec![("Origin", "null"), ("Sec-Fetch-Site", "cross-site")],
        ] {
            let resp = send_form(fx.addr, &path, READER_HOST, &extra, &body).await;
            assert_eq!(resp, baseline, "{tail} {extra:?}");
        }
        let json = [("Content-Type", "application/json"), ("Origin", "null")];
        let resp = send_raw(fx.addr, "POST", &path, READER_HOST, &json, body.as_bytes()).await;
        assert_eq!(resp, baseline, "{tail} not a form");
    }
    assert_eq!(on_the_website(&fx, &id).await.1, 0);
    assert_eq!(stored(fx.addr, "pub", &id).await, before);
}

#[tokio::test]
async fn a_heading_id_with_a_withheld_value_is_on_no_page() {
    let fx = boot_reading().await;
    let id = fx.pub_ids.get("Long Read").unwrap().clone();
    let url = doc_url(&fx.reader, &id);
    let mut shown = Vec::new();
    for page in 1..=4 {
        let path = format!("{url}?p={page}");
        let resp = get(&fx, &path).await;
        let button = if page == 4 { "Finished" } else { "Next" };
        shown.push(press(&fx, &path, &resp, button, &[]).await.resp);
        shown.push(resp);
    }
    for tail in ["", "/contents", "/comments", "/comments?s=3"] {
        shown.push(get(&fx, &format!("{url}{tail}")).await);
    }
    for resp in &shown {
        let all = format!("{}\n{}", resp.raw_headers(), resp.body).to_lowercase();
        assert!(!all.contains("secret-777"), "{all}");
        assert!(
            !all.contains("alice"),
            "the user's name is not shown: {all}"
        );
    }
    let contents = get(&fx, &format!("{url}/contents")).await;
    assert!(
        contents.body.contains("Key [redacted] part"),
        "{contents:?}"
    );
    assert!(contents.body.contains("?p=4#r-s2\""), "{}", contents.body);
    assert!(contents.body.contains("you are here"), "{}", contents.body);
    // Guessing the value in `?h=` tells nothing: the answer is the one for an
    // id the document does not have.
    let known = get(&fx, &format!("{url}?h=costs")).await;
    let to = known.header("location").expect("a redirect");
    assert!(to.ends_with("?p=2#r-s1"), "{to}");
    let unknown = get(&fx, &format!("{url}?h=no-such-heading")).await;
    assert_eq!(unknown.status, 303, "{unknown:?}");
    let to = unknown.header("location").expect("a redirect");
    assert!(to.ends_with("?p=1"), "{to}");
    for guess in ["SECRET-777", "SECRET%2D777", "kb-h-key-secret-777-part"] {
        let resp = get(&fx, &format!("{url}?h={guess}")).await;
        assert_eq!(resp, unknown, "{guess}");
    }
}

#[tokio::test]
async fn home_and_the_lists_show_what_has_been_read() {
    let fx = boot_reading().await;
    let id = fx.pub_ids.get("Long Read").unwrap().clone();
    let url = doc_url(&fx.reader, &id);
    let first = get(&fx, &url).await;
    press(&fx, &url, &first, "Next", &[]).await;
    let home = get(&fx, &r(&fx.reader, "/")).await;
    for text in [
        "<h2>Continue reading</h2>",
        "<span class=\"st\">19%</span>",
        "pub - page 2 of 4 - about 7 min left",
        "6 documents, 5 unread",
    ] {
        assert!(home.body.contains(text), "{text}: {}", home.body);
    }
    // `lib` records no reading, so nothing is said about it.
    assert!(home.body.contains("1 documents</span>"), "{}", home.body);
    assert!(!home.body.contains("<h2>Recent</h2>"), "{}", home.body);
    for (show, count) in [
        ("all", "6 documents"),
        ("unread", "5 documents"),
        ("started", "1 documents"),
        ("read", "0 documents"),
        ("changed", "0 documents"),
    ] {
        let list = get(&fx, &r(&fx.reader, &format!("/k/pub/?show={show}"))).await;
        assert!(list.body.contains(count), "{show}: {}", list.body);
    }
}

#[tokio::test]
async fn home_lists_what_came_in_since_the_last_visit_until_it_is_opened() {
    let fx = boot_reading().await;
    let id = fx.pub_ids.get("Long Read").unwrap().clone();
    let home = get(&fx, &r(&fx.reader, "/")).await;
    assert!(
        !home.body.contains("New since your last visit"),
        "a first visit has nothing to compare with: {}",
        home.body
    );
    // A visit that ended five hours ago.
    let then = chrono::Utc::now().timestamp() - 5 * 3600;
    let db = rusqlite::Connection::open(fx.state_dir.join("pub").join("index.db")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    db.execute(
        "INSERT INTO history (kind, artifact_id, scroll_y, scroll_max, started_at, updated_at, source, \"user\")
         VALUES ('open', 'someotherdoc', 0, 0, ?1, ?1, 'web', 'alice')",
        [then],
    )
    .unwrap();
    let fresh = |body: &str| {
        let from = body.find("New since your last visit").expect("the part");
        let to = body.find("<h2>Collections</h2>").unwrap();
        body[from..to].contains(">Long Read</a>")
    };
    let home = get(&fx, &r(&fx.reader, "/")).await;
    assert!(fresh(&home.body), "{}", home.body);
    get(&fx, &doc_url(&fx.reader, &id)).await;
    let home = get(&fx, &r(&fx.reader, "/")).await;
    assert!(!fresh(&home.body), "{}", home.body);
}

#[tokio::test]
async fn a_comment_on_a_section_is_answered_seen_and_resolved() {
    let fx = boot_reading().await;
    let id = fx.pub_ids.get("Long Read").unwrap().clone();
    let doc = doc_url(&fx.reader, &id);
    let second = get(&fx, &format!("{doc}?p=2")).await;
    let here = regex::Regex::new(r##"href="([^"#]*)#kbr-comment-form">Comment here"##).unwrap();
    let form_url = resolve(&doc, &here.captures(&second.body).expect("a line")[1]);
    let page = get(&fx, &form_url).await;
    assert!(
        page.body.contains("Add a comment on: Costs"),
        "{}",
        page.body
    );
    let typed = [("text", "Is this figure right?")];
    let resp = press(&fx, &form_url, &page, "Send comment", &typed).await;
    let cid = sent_id(&resp.resp);
    let (list_url, list) = follow(&fx, &resp).await;
    assert!(list.body.contains("Your comment was saved."));
    assert!(list.body.contains("On: Costs"), "{}", list.body);
    assert!(list.body.contains(">Back to page 2</a>"), "{}", list.body);
    // Stored as the website stores a comment on a heading.
    let thread = |file: serde_json::Value| {
        let all = file["comments"].as_array().unwrap().clone();
        all.into_iter().find(|c| c["id"] == cid.as_str()).unwrap()
    };
    let c = thread(stored(fx.addr, "pub", &id).await);
    assert_eq!(c["anchor"]["kind"], "chapter");
    assert_eq!(c["anchor"]["path"], "Long Read > Costs");
    let second = get(&fx, &format!("{doc}?p=2")).await;
    assert!(second.body.contains(">1 comment</a>"), "{}", second.body);

    // An answer in a later second than the page above was seen.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let api = format!("/api/kb/pub/review/{id}/comments/{cid}/replies");
    let answer = serde_json::json!({"author": "claude", "body": "Yes, checked."});
    website_post(&fx, &api, answer).await;
    let home = get(&fx, &r(&fx.reader, "/")).await;
    for text in [
        "My comments (1 new)",
        "<h2>New answers</h2>",
        "\"Is this figure right?\"</a><span class=\"sub\">Claude - ",
    ] {
        assert!(home.body.contains(text), "{text}: {}", home.body);
    }
    let mine_url = r(&fx.reader, "/comments");
    let mine = get(&fx, &mine_url).await;
    assert!(mine.body.contains("1 new answer<"), "{}", mine.body);
    assert!(mine.body.contains(">Long Read</a>"), "{}", mine.body);
    // HEAD is not looking at it; opening the comments of the document is.
    send(fx.addr, "HEAD", &list_url, READER_HOST, &[]).await;
    let list = get(&fx, &list_url).await;
    assert!(list.body.contains(">NEW</b>"), "{}", list.body);
    let again = get(&fx, &list_url).await;
    assert!(!again.body.contains(">NEW</b>"), "{}", again.body);
    let home = get(&fx, &r(&fx.reader, "/")).await;
    assert!(!home.body.contains("New answers"), "{}", home.body);

    let typed = [("text", "Thank you.")];
    let resp = press(&fx, &list_url, &list, "Send reply", &typed).await;
    let (list_url, list) = follow(&fx, &resp).await;
    assert!(list.body.contains("Your reply was saved."));
    let resp = press(&fx, &list_url, &list, "Resolve", &[]).await;
    let (_, list) = follow(&fx, &resp).await;
    assert!(list.body.contains(">Reopen</button>"), "{}", list.body);
    let c = thread(stored(fx.addr, "pub", &id).await);
    assert_eq!(c["status"], "resolved");
    assert_eq!(c["replies"][1]["body"], "Thank you.");
    assert_eq!(c["replies"][1]["author"], "you");
    let user = c["replies"][1]["user"].as_str().unwrap();
    assert!(user.starts_with("e-reader.") && user.ends_with("@reader"));
}

#[tokio::test]
async fn the_comments_of_one_section_leave_answers_elsewhere_new() {
    let fx = boot_reading().await;
    let id = fx.pub_ids.get("Long Read").unwrap().clone();
    let api = format!("/api/kb/pub/review/{id}/comments");
    let c = website_post(&fx, &api, seed("On the whole document")).await;
    let cid = c["id"].as_str().unwrap();
    let answer = serde_json::json!({"author": "claude", "body": "Done."});
    website_post(&fx, &format!("{api}/{cid}/replies"), answer).await;
    let all = comments_url(&fx.reader, "pub", &id);
    let home = r(&fx.reader, "/");
    let section = get(&fx, &format!("{all}?s=2")).await;
    assert_eq!(section.status, 200, "{section:?}");
    assert!(!section.body.contains("On the whole document"));
    let page = get(&fx, &home).await;
    assert!(page.body.contains("My comments (1 new)"), "{}", page.body);
    let page = get(&fx, &all).await;
    assert!(page.body.contains(">NEW</b>"), "{}", page.body);
    let page = get(&fx, &home).await;
    assert!(!page.body.contains("New answers"), "{}", page.body);
}

#[tokio::test]
async fn all_answers_can_be_marked_as_seen_at_once() {
    let fx = boot_reading().await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    // Written on the website by the person the link reads as.
    let api = format!("/api/kb/pub/review/{id}/comments");
    let c = website_post(&fx, &api, seed("From the website")).await;
    let cid = c["id"].as_str().unwrap();
    let answer = serde_json::json!({"author": "claude", "body": "Done."});
    website_post(&fx, &format!("{api}/{cid}/replies"), answer).await;
    let url = r(&fx.reader, "/comments");
    let mine = get(&fx, &url).await;
    assert!(mine.body.contains("From the website"), "{}", mine.body);
    assert!(mine.body.contains("<b>You</b>"), "{}", mine.body);
    let resp = press(&fx, &url, &mine, "Mark all as seen", &[]).await;
    let (_, mine) = follow(&fx, &resp).await;
    assert!(mine.body.contains("From the website"), "still listed");
    assert!(!mine.body.contains(">NEW</b>"), "{}", mine.body);
    // Another link sees neither the thread nor the count.
    let other = get(&fx, &r(&fx.commenter, "/comments")).await;
    assert!(!other.body.contains("From the website"), "{}", other.body);
}

#[tokio::test]
async fn somebody_elses_comment_can_be_answered_but_not_resolved() {
    let fx = boot_reading().await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let theirs = seed_comment(fx.addr, "pub", &id, seed("by the operator")).await;
    let cid = theirs["id"].as_str().unwrap().to_string();
    let url = comments_url(&fx.reader, "pub", &id);
    let page = get(&fx, &url).await;
    assert!(page.body.contains(">Send reply</button>"), "{}", page.body);
    assert!(!page.body.contains(">Resolve</button>"), "{}", page.body);
    let status = r(&fx.reader, &format!("/k/pub/d/{id}/comment/{cid}/status"));
    let origin = [("Origin", "null")];
    let resp = send_form(fx.addr, &status, READER_HOST, &origin, "to=resolved").await;
    assert_eq!(resp, unknown_404(&fx).await);
    let file = stored(fx.addr, "pub", &id).await;
    assert_eq!(file["comments"][0]["status"], "open");
}

#[tokio::test]
async fn a_section_comment_on_a_changed_document_keeps_the_text_and_offers_the_whole() {
    let fx = boot_reading().await;
    let id = fx.pub_ids.get("Long Read").unwrap().clone();
    let url = format!("{}?s=2", comments_url(&fx.reader, "pub", &id));
    let page = get(&fx, &url).await;
    let file = fx.tmp.path().join("pub-src").join("long.html");
    std::fs::write(file, long_html("another beginning")).unwrap();
    let typed = [("text", "Kept words"), ("quote", "a passage")];
    let refused = press(&fx, &url, &page, "Send comment", &typed).await;
    assert_eq!(refused.resp.status, 409, "{refused:?}");
    assert!(refused.resp.body.contains(">Kept words</textarea>"));
    assert_eq!(stored_count(&fx, "pub", &id).await, 0);
    let At { url, resp } = refused;
    let again = press(&fx, &url, &resp, "Send comment", &typed).await;
    sent_id(&again.resp);
    let file = stored(fx.addr, "pub", &id).await;
    assert_eq!(file["comments"][0]["anchor"]["kind"], "file");
}

#[tokio::test]
async fn search_over_everything_stays_inside_the_grant_and_a_tag_cuts_the_list() {
    let fx = boot_reading().await;
    let all = get(&fx, &r(&fx.good, "/search?q=zebrafish")).await;
    assert_eq!(all.status, 200, "{all:?}");
    assert!(all.body.contains("<h2>pub</h2>"), "{}", all.body);
    assert!(all.body.contains(">Alpha Report</a>"), "{}", all.body);
    for foreign in ["CORPUS-MARKER", "Secret Doc", "memory-notes", "sessions"] {
        assert!(!all.body.contains(foreign), "{foreign}: {}", all.body);
    }
    // Two granted corpora, each under its own heading.
    let two = get(&fx, &r(&fx.reader, "/search?q=doc")).await;
    assert!(two.body.contains("<h2>lib</h2>"), "{}", two.body);
    assert!(two.body.contains("<h2>pub</h2>"), "{}", two.body);
    let list = get(&fx, &r(&fx.good, "/k/pub/")).await;
    assert!(
        list.body.contains("?tag=ink\">ink (1)</a>"),
        "{}",
        list.body
    );
    let cut = get(&fx, &r(&fx.good, "/k/pub/?tag=ink")).await;
    assert!(cut.body.contains("1 documents"), "{}", cut.body);
    assert!(cut.body.contains(">Long Read</a>"), "{}", cut.body);
}

// ======================================================================
// Copies a device keeps, and what it sends later
// ======================================================================

async fn keep_json(fx: &Fx, path: &str) -> serde_json::Value {
    let resp = get(fx, path).await;
    assert_eq!(resp.status, 200, "{path}: {resp:?}");
    assert_eq!(resp.header("content-type"), Some("application/json"));
    assert_eq!(resp.header("cache-control"), Some("private, no-store"));
    let v: serde_json::Value = serde_json::from_str(&resp.body).unwrap();
    assert_eq!(v["schema"], "kb-reader-keep/1");
    v
}

/// The documents `/keep` lists for a link.
async fn keep_list(fx: &Fx, token: &str) -> Vec<serde_json::Value> {
    let v = keep_json(fx, &r(token, "/keep")).await;
    v["docs"].as_array().unwrap().clone()
}

/// A `pub` document with all its pages.
async fn kept(fx: &Fx, token: &str, id: &str) -> serde_json::Value {
    keep_json(fx, &format!("{}/keep", doc_url(token, id))).await
}

/// The `rev` of a `pub` document, for a link without any grant.
async fn rev(fx: &Fx, title: &str) -> String {
    let copy = kept(fx, &fx.good, &fx.pub_ids[title]).await;
    copy["rev"].as_str().unwrap().to_string()
}

/// Send a form of a document the way a device does that was offline.
async fn send_later(fx: &Fx, token: &str, id: &str, form: &str, body: &str) -> Resp {
    let path = format!("{}/{form}", doc_url(token, id));
    send_form(fx.addr, &path, READER_HOST, &[], body).await
}

fn index_db(fx: &Fx) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(fx.state_dir.join("pub").join("index.db")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    db
}

/// Everything the store of `pub` knows about reading.
fn reading_store(fx: &Fx) -> Vec<String> {
    let db = index_db(fx);
    let mut out = Vec::new();
    for table in ["history", "reading_sections", "reading_places"] {
        let mut stmt = db
            .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
            .unwrap();
        let columns = stmt.column_count();
        let mut rows = stmt.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let values: Vec<String> = (0..columns)
                .map(|i| format!("{:?}", row.get_ref(i).unwrap()))
                .collect();
            out.push(format!("{table}: {}", values.join(" ")));
        }
    }
    out
}

/// `(pct, max_pct, mark, updated_at)` of alice's place as stored.
fn stored_place(fx: &Fx, id: &str) -> (i64, i64, Option<String>, i64) {
    index_db(fx)
        .query_row(
            "SELECT pct, max_pct, mark, updated_at FROM reading_places
             WHERE artifact_id = ?1 AND \"user\" = 'alice'",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
}

/// A visit of alice's that ended five hours ago.
fn visit_five_hours_ago(fx: &Fx) {
    let then = chrono::Utc::now().timestamp() - 5 * 3600;
    index_db(fx)
        .execute(
            "INSERT INTO history (kind, artifact_id, scroll_y, scroll_max, started_at, updated_at, source, \"user\")
             VALUES ('open', 'someotherdoc', 0, 0, ?1, ?1, 'web', 'alice')",
            [then],
        )
        .unwrap();
}

#[tokio::test]
async fn the_list_to_keep_has_what_is_being_read_and_then_what_is_new() {
    let fx = boot(Opts {
        reading: true,
        tales: 17,
        ..Opts::default()
    })
    .await;
    let tale = |n: usize| {
        let title = format!("Tale {n:02}");
        let found = fx.pub_ids.iter().find(|(t, _)| t.starts_with(&title));
        found.unwrap_or_else(|| panic!("{title}")).1.clone()
    };
    assert!(
        keep_list(&fx, &fx.reader).await.is_empty(),
        "nothing begun, and no visit to compare with"
    );
    // Twelve tales begun one after the other; the large document is read.
    let now = chrono::Utc::now().timestamp();
    let db = index_db(&fx);
    for n in 0..12 {
        db.execute(
            "INSERT INTO reading_places (artifact_id, \"user\", pct, max_pct, source, moved_at, updated_at)
             VALUES (?1, 'alice', 40, 40, 'web', ?2, ?2)",
            rusqlite::params![tale(n), now - 1000 + n as i64],
        )
        .unwrap();
    }
    db.execute(
        "INSERT INTO reading_places (artifact_id, \"user\", mark, source, updated_at)
         VALUES (?1, 'alice', 'read', 'web', ?2)",
        rusqlite::params![fx.pub_ids["Big Document"], now],
    )
    .unwrap();
    visit_five_hours_ago(&fx);
    let docs = keep_list(&fx, &fx.reader).await;
    let ids: Vec<String> = docs
        .iter()
        .map(|d| d["id"].as_str().unwrap().to_string())
        .collect();
    let begun: Vec<String> = (0..12).rev().map(tale).collect();
    assert_eq!(ids[..10], begun[..10], "the last one read first");
    assert_eq!(ids.len(), 15, "and five new ones: {docs:?}");
    assert!(ids[10..].iter().all(|id| !begun.contains(id)), "{docs:?}");
    for d in &docs {
        assert_eq!(d["kb"], "pub");
        assert_eq!(d["page"], 1);
        assert!(d["pages"].as_u64().unwrap() > 0, "{d}");
        assert_eq!(d["read"], false);
        assert!(d["bytes"].as_u64().unwrap() > 0, "{d}");
        assert!(!d["title"].as_str().unwrap().contains("SECRET"), "{d}");
    }

    // Without the grant: the ten newest, as Home lists them, but not one the
    // reader does not show.
    let home = get(&fx, &r(&fx.good, "/")).await;
    let link = regex::Regex::new(r#"k/pub/d/([0-9A-Za-z-]+)""#).unwrap();
    let mut recent: Vec<String> = link
        .captures_iter(&home.body)
        .map(|c| c[1].to_string())
        .collect();
    recent.dedup();
    recent.truncate(10);
    recent.retain(|id| *id != fx.pub_ids["Big Document"]);
    let docs = keep_list(&fx, &fx.good).await;
    let ids: Vec<&str> = docs.iter().map(|d| d["id"].as_str().unwrap()).collect();
    assert_eq!(ids, recent);
    assert!(docs.iter().all(|d| d["page"] == 1 && d["read"] == false));
}

#[tokio::test]
async fn a_kept_document_is_its_pages_as_the_reader_shows_them() {
    let fx = boot_reading().await;
    let id = fx.pub_ids["Long Read"].clone();
    let url = doc_url(&fx.reader, &id);
    let on_costs = serde_json::json!({"body": "Is this right?", "author": "you",
        "anchor": {"kind": "chapter", "path": "Long Read > Costs"}});
    seed_comment(fx.addr, "pub", &id, on_costs).await;
    let first = get(&fx, &url).await;
    press(&fx, &url, &first, "Next", &[]).await;
    for token in [&fx.reader, &fx.commenter, &fx.good] {
        let url = doc_url(token, &id);
        let copy = kept(&fx, token, &id).await;
        assert_eq!(copy["kb"], "pub");
        assert_eq!(copy["id"], id.as_str());
        assert_eq!(copy["title"], "Long Read");
        let html = copy["html"].as_array().unwrap();
        assert_eq!(html.len(), 4);
        for (n, page) in html.iter().enumerate() {
            let shown = get(&fx, &format!("{url}?p={}", n + 1)).await;
            assert_eq!(page.as_str(), Some(shown.body.as_str()), "page {}", n + 1);
        }
        let contents = get(&fx, &format!("{url}/contents")).await;
        assert_eq!(copy["contents"].as_str(), Some(contents.body.as_str()));
        let place = if token == &fx.reader { 2 } else { 1 };
        assert_eq!(copy["page"], place);
        let v = format!("name=\"v\" value=\"{}\"", copy["v"].as_str().unwrap());
        assert!(first.body.contains(&v), "one version for every link");
    }
    let listed = keep_list(&fx, &fx.reader).await;
    let copy = kept(&fx, &fx.reader, &id).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["rev"], copy["rev"]);
    assert_eq!(listed[0]["page"], 2);
    assert_eq!(listed[0]["pages"], 4);
    let head = send(fx.addr, "HEAD", &format!("{url}/keep"), READER_HOST, &[]).await;
    assert_eq!((head.status, head.body.as_str()), (200, ""));
}

// invariant:4 what a page withholds, a kept copy withholds
#[tokio::test]
async fn a_kept_copy_holds_nothing_the_pages_withhold() {
    let fx = boot(Opts {
        reading: true,
        tales: 1,
        ..Opts::default()
    })
    .await;
    for (title, id) in &fx.pub_ids {
        if title == "Big Document" {
            continue;
        }
        for token in [&fx.reader, &fx.good] {
            let copy = kept(&fx, token, id).await;
            for withheld in ["SECRET-", "PROMPT-LEAK-MARKER", "LEAK_", "alice", &fx.good] {
                assert!(
                    !copy.to_string().contains(withheld),
                    "{title}: {withheld}: {copy}"
                );
            }
        }
    }
    let docs = keep_list(&fx, &fx.good).await;
    assert!(
        docs.iter().any(|d| d["title"] == "Tale 00 of [redacted]"),
        "{docs:?}"
    );
}

// invariant:8 fetching ahead is not reading
#[tokio::test]
async fn keeping_a_copy_records_nothing() {
    let fx = boot_reading().await;
    let id = fx.pub_ids["Long Read"].clone();
    let beta = fx.pub_ids["Beta Notes"].clone();
    let api = format!("/api/kb/pub/review/{id}/comments");
    let c = website_post(&fx, &api, seed("From the website")).await;
    let cid = c["id"].as_str().unwrap();
    let answer = serde_json::json!({"author": "claude", "body": "Done."});
    website_post(&fx, &format!("{api}/{cid}/replies"), answer).await;
    visit_five_hours_ago(&fx);
    let url = doc_url(&fx.reader, &id);
    let first = get(&fx, &url).await;
    let home_before = get(&fx, &r(&fx.reader, "/")).await;
    assert!(home_before.body.contains("My comments (1 new)"));
    let before = reading_store(&fx);

    tokio::time::sleep(std::time::Duration::from_millis(60)).await;
    assert!(!keep_list(&fx, &fx.reader).await.is_empty());
    for id in [&id, &beta] {
        kept(&fx, &fx.reader, id).await;
    }
    assert_eq!(reading_store(&fx), before);
    let home = get(&fx, &r(&fx.reader, "/")).await;
    assert_eq!(home, home_before, "still new, unread and unanswered");
    assert_eq!(on_the_website(&fx, &beta).await, ("unread".into(), 0));
    // The time on the page he is reading goes on.
    press(&fx, &url, &first, "Next", &[]).await;
    let ms: i64 = index_db(&fx)
        .query_row("SELECT max(active_ms) FROM history", [], |r| r.get(0))
        .unwrap();
    assert!(ms >= 60, "{ms}");
}

#[tokio::test]
async fn the_revision_follows_what_a_copy_looks_like_and_not_the_date_of_the_file() {
    let fx = boot_reading().await;
    let id = fx.pub_ids["Long Read"].clone();
    let file = fx.tmp.path().join("pub-src").join("long.html");
    let old = rev(&fx, "Long Read").await;
    let copy = kept(&fx, &fx.reader, &id).await;
    let touched = std::fs::File::options().write(true).open(&file).unwrap();
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    touched.set_modified(later).unwrap();
    assert_eq!(rev(&fx, "Long Read").await, old, "only touched");
    // And the copy from before can still turn its pages.
    let body = format!("from=1&v={}", copy["v"].as_str().unwrap());
    let turned = send_later(&fx, &fx.reader, &id, "turn", &body).await;
    assert!(
        turned.header("location").unwrap().ends_with("?p=2"),
        "{turned:?}"
    );

    let with_comments = kept(&fx, &fx.commenter, &id).await["rev"].clone();
    seed_comment(fx.addr, "pub", &id, seed("A new comment")).await;
    assert_ne!(kept(&fx, &fx.commenter, &id).await["rev"], with_comments);
    assert_eq!(
        rev(&fx, "Long Read").await,
        old,
        "this link shows no comments"
    );

    std::fs::write(&file, long_html("another beginning")).unwrap();
    assert_ne!(rev(&fx, "Long Read").await, old, "edited");
}

#[tokio::test]
async fn a_new_redaction_rule_changes_the_revision_of_the_documents_it_touches() {
    let before = boot_reading().await;
    let after = boot(Opts {
        reading: true,
        extra_rule: Some("para-05"),
        ..Opts::default()
    })
    .await;
    assert_ne!(
        rev(&after, "Long Read").await,
        rev(&before, "Long Read").await
    );
    assert_eq!(
        rev(&after, "Beta Notes").await,
        rev(&before, "Beta Notes").await
    );
}

// invariant:4 the reader surface is a separate token-gated boundary: no operator authority
#[tokio::test]
async fn a_copy_is_refused_like_every_other_page() {
    let fx = boot(Opts::default()).await;
    let beta = fx.pub_ids["Beta Notes"].clone();
    let big = fx.pub_ids["Big Document"].clone();
    let baseline = unknown_404(&fx).await;
    for token in [&fx.revoked, &fx.expired, &fx.commenter_revoked] {
        for path in ["/keep".to_string(), format!("/k/pub/d/{beta}/keep")] {
            assert_eq!(get(&fx, &r(token, &path)).await, baseline, "{path}");
        }
    }
    for path in [
        format!("/k/pub/d/{big}/keep"),
        "/k/pub/d/0123456789ab/keep".to_string(),
        format!("/k/other/d/{}/keep", fx.other_id),
        "/k/pub/keep".to_string(),
    ] {
        assert_eq!(get(&fx, &r(&fx.good, &path)).await, baseline, "{path}");
    }
}

#[tokio::test]
async fn a_document_with_too_many_pages_is_read_page_by_page_but_not_kept() {
    let fx = boot(Opts {
        max_doc_bytes: 5_000_000,
        ..Opts::default()
    })
    .await;
    let id = fx.pub_ids["Big Document"].clone();
    // 1300 chapters, each on a page of its own.
    let chapter = format!("<h2>Chapter</h2><p>{}</p>", "word ".repeat(260));
    let html = format!(
        "<html><head><title>Big Document</title></head><body>{}</body></html>",
        chapter.repeat(1300)
    );
    std::fs::write(fx.tmp.path().join("pub-src").join("big.html"), html).unwrap();
    let url = doc_url(&fx.good, &id);
    assert_eq!(get(&fx, &format!("{url}?p=1300")).await.status, 200);
    let refused = get(&fx, &format!("{url}/keep")).await;
    assert_eq!((refused.status, refused.body.as_str()), (413, ""));
}

// invariant:19 the newest real time wins, not the last arrival
#[tokio::test]
async fn a_page_turned_without_a_network_counts_from_when_it_was_turned() {
    let fx = boot_reading().await;
    let id = fx.pub_ids["Long Read"].clone();
    let url = doc_url(&fx.reader, &id);
    let copy = kept(&fx, &fx.reader, &id).await;
    let v = copy["v"].as_str().unwrap().to_string();
    let now = chrono::Utc::now().timestamp();
    let turn = |from: usize, at: i64| format!("from={from}&v={v}&at={at}");
    let first = get(&fx, &url).await;
    press(&fx, &url, &first, "Next", &[]).await;

    // Turned an hour before that, sent now: only the furthest point grows.
    let resp = send_later(&fx, &fx.reader, &id, "turn", &turn(3, now - 3600)).await;
    assert!(
        resp.header("location").unwrap().ends_with("?p=4"),
        "{resp:?}"
    );
    let (pct, furthest, mark, _) = stored_place(&fx, &id);
    assert_eq!((pct, mark), (19, None));
    assert_eq!(
        on_the_website(&fx, &id).await,
        ("in_progress".into(), furthest as u64)
    );
    assert!(furthest > 56, "{furthest}");
    let (place, _) = open(&fx, &url).await;
    assert!(place.ends_with("?p=2"), "{place}");

    // The last thing that happened: the place moves, dated when it did.
    index_db(&fx)
        .execute_batch(
            "UPDATE reading_places SET updated_at = updated_at - 7200, moved_at = moved_at - 7200;
             UPDATE history SET started_at = started_at - 7200, updated_at = updated_at - 7200;",
        )
        .unwrap();
    send_later(&fx, &fx.reader, &id, "turn", &turn(2, now - 3600)).await;
    let (pct, same, _, at) = stored_place(&fx, &id);
    assert_eq!((pct, same, at), (56, furthest, now - 3600));
    let visits: i64 = index_db(&fx)
        .query_row(
            "SELECT count(*) FROM history WHERE started_at = ?1 AND source = 'reader'",
            [now - 3600],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(visits, 1);

    // A clock that is ahead means now, and a time long ago means nothing.
    for (from, at, pct) in [(3, now + 9_999, furthest), (1, now - 61 * 86_400, 19)] {
        send_later(&fx, &fx.reader, &id, "turn", &turn(from, at)).await;
        let stored = stored_place(&fx, &id);
        assert_eq!(stored.0, pct, "{at}");
        assert!(stored.3 >= now && stored.3 <= chrono::Utc::now().timestamp());
    }
}

#[tokio::test]
async fn a_late_mark_does_not_undo_a_newer_one() {
    let fx = boot_reading().await;
    let id = fx.pub_ids["Beta Notes"].clone();
    let now = chrono::Utc::now().timestamp();
    let mark = |body: String| {
        let (fx, id) = (&fx, &id);
        async move {
            let resp = send_later(fx, &fx.reader, id, "mark", &body).await;
            assert_eq!(resp.status, 303, "{resp:?}");
            on_the_website(fx, id).await.0
        }
    };
    assert_eq!(mark("to=unread".into()).await, "unread");
    assert_eq!(mark(format!("to=read&at={}", now - 600)).await, "unread");
    assert_eq!(mark(format!("to=read&at={}", now + 600)).await, "read");
}

#[tokio::test]
async fn the_same_action_sent_twice_is_answered_twice_and_done_once() {
    let fx = boot_reading().await;
    let id = fx.pub_ids["Long Read"].clone();
    let url = doc_url(&fx.reader, &id);
    let first = get(&fx, &url).await;
    let v = kept(&fx, &fx.reader, &id).await["v"]
        .as_str()
        .unwrap()
        .to_string();
    let body = format!("from=1&v={v}&ref=turn00000001");
    let turned = send_later(&fx, &fx.reader, &id, "turn", &body).await;
    let (second_url, second) = follow(&fx, &press(&fx, &url, &first, "Next", &[]).await).await;
    press(&fx, &second_url, &second, "Next", &[]).await;
    assert_eq!(
        send_later(&fx, &fx.reader, &id, "turn", &body).await,
        turned
    );
    let (place, _) = open(&fx, &url).await;
    assert!(place.ends_with("?p=3"), "read on since: {place}");

    // The text differs, so that it is the name that tells them apart.
    let written = chrono::Utc::now().timestamp() - 5 * 3600;
    let form = |text: &str| format!("text={text}&at={written}&ref=comment00001");
    let sent = send_later(&fx, &fx.reader, &id, "comment", &form("Beautiful")).await;
    let cid = sent_id(&sent);
    assert_eq!(
        send_later(&fx, &fx.reader, &id, "comment", &form("Again")).await,
        sent
    );
    let reply = format!("comment/{cid}/reply");
    let answer = |text: &str| format!("text={text}&at={}&ref=reply0000001", written + 60);
    let replied = send_later(&fx, &fx.reader, &id, &reply, &answer("More")).await;
    assert_eq!(replied.status, 303, "{replied:?}");
    assert_eq!(
        send_later(&fx, &fx.reader, &id, &reply, &answer("Again")).await,
        replied
    );
    let file = stored(fx.addr, "pub", &id).await;
    let date = |v: &serde_json::Value| {
        let text = v["createdAt"].as_str().unwrap();
        chrono::DateTime::parse_from_rfc3339(text)
            .unwrap()
            .timestamp()
    };
    let comments = file["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0]["body"], "Beautiful");
    assert_eq!(date(&comments[0]), written);
    let replies = comments[0]["replies"].as_array().unwrap();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["body"], "More");
    assert_eq!(date(&replies[0]), written + 60);

    // The names belong to one link.
    let other = send_later(&fx, &fx.commenter, &id, "comment", &form("Mine")).await;
    assert_ne!(sent_id(&other), cid);
    assert_eq!(stored_count(&fx, "pub", &id).await, 2);
}

#[tokio::test]
async fn a_kept_section_comment_goes_on_the_whole_document_when_that_has_changed() {
    let fx = boot_reading().await;
    let id = fx.pub_ids["Long Read"].clone();
    let v = kept(&fx, &fx.reader, &id).await["v"]
        .as_str()
        .unwrap()
        .to_string();
    let form = |name: &str| format!("text=About+{name}&s=2&v={v}&ref={name}");
    sent_id(&send_later(&fx, &fx.reader, &id, "comment", &form("before000001")).await);
    let file = fx.tmp.path().join("pub-src").join("long.html");
    std::fs::write(file, long_html("another beginning")).unwrap();
    sent_id(&send_later(&fx, &fx.reader, &id, "comment", &form("after0000001")).await);
    let file = stored(fx.addr, "pub", &id).await;
    assert_eq!(file["comments"][0]["anchor"]["path"], "Long Read > Costs");
    assert_eq!(file["comments"][1]["anchor"]["kind"], "file");
}

// ======================================================================
// The reader inside another page's frame
// ======================================================================

/// The origin of an e-reader's own page that shows the reader in a frame.
const FRAMING_PAGE: &str = "http://reader.local:8765";

/// Budgets small enough for [`one_answer_of_every_kind`] to run into them.
fn framing_opts(frame_ancestors: Vec<&'static str>) -> Opts {
    Opts {
        frame_ancestors,
        fail_per_minute: 1,
        comments_per_hour: 1,
        spa: true,
        ..Opts::default()
    }
}

/// One answer of each common kind the reader gives, each with the status that
/// proves it is that kind.
async fn one_answer_of_every_kind(fx: &Fx) -> Vec<(&'static str, Resp)> {
    let beta = fx.pub_ids.get("Beta Notes").unwrap();
    let big = fx.pub_ids.get("Big Document").unwrap();
    let doc = r(&fx.commenter, &format!("/k/pub/d/{beta}"));
    let comment = comment_path(&fx.commenter, "pub", beta);
    let bad = r(&format!("kbr_{}", "E".repeat(43)), "/");
    let huge = format!("text={}", "a".repeat(70 * 1024));
    let mut out = Vec::new();
    for (what, status, path) in [
        ("home", 200, r(&fx.good, "/")),
        ("list", 200, r(&fx.good, "/k/pub/")),
        ("search", 200, r(&fx.good, "/k/pub/search?q=beta")),
        ("document", 200, doc.clone()),
        ("stub", 200, r(&fx.good, &format!("/k/pub/d/{big}"))),
        ("documents to keep", 200, r(&fx.good, "/keep")),
        ("kept document", 200, format!("{doc}/keep")),
        (
            "document that cannot be kept",
            404,
            r(&fx.good, &format!("/k/pub/d/{big}/keep")),
        ),
        ("view change", 303, format!("{doc}?fs=5")),
        ("unknown path", 404, "/nothing/here".to_string()),
        ("health probe", 404, "/healthz".to_string()),
        ("corpus outside the grant", 404, r(&fx.good, "/k/other/")),
        ("bad token", 404, bad.clone()),
        ("bad token over budget", 429, bad),
    ] {
        let resp = get(fx, &path).await;
        assert_eq!(resp.status, status, "{what}: {resp:?}");
        out.push((what, resp));
    }
    for (what, status, origin, body) in [
        ("foreign post", 404, "https://evil.example", form("x", "")),
        ("comment too large", 413, "null", huge),
        ("empty comment", 422, "null", form("", "")),
        ("saved comment", 303, "null", form("first", "")),
        ("comment over budget", 429, "null", form("second", "")),
    ] {
        let origin = [("Origin", origin)];
        let resp = send_form(fx.addr, &comment, READER_HOST, &origin, &body).await;
        assert_eq!(resp.status, status, "{what}: {resp:?}");
        out.push((what, resp));
    }
    for (what, method, path) in [
        ("wrong method", "DELETE", doc.as_str()),
        ("health probe by post", "POST", "/healthz"),
    ] {
        let resp = send(fx.addr, method, path, READER_HOST, &[]).await;
        assert_eq!(resp.status, 404, "{what}: {resp:?}");
        out.push((what, resp));
    }
    out
}

fn all_values<'a>(resp: &'a Resp, name: &str) -> Vec<&'a str> {
    resp.headers
        .iter()
        .filter(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
        .collect()
}

#[tokio::test]
async fn without_frame_ancestors_no_page_may_frame_any_reader_answer() {
    let fx = boot(framing_opts(vec![])).await;
    let policy = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; \
                  form-action 'self'; base-uri 'none'; frame-ancestors 'none'";
    for (what, resp) in one_answer_of_every_kind(&fx).await {
        assert_eq!(
            all_values(&resp, "content-security-policy"),
            [policy],
            "{what}"
        );
        assert_eq!(all_values(&resp, "x-frame-options"), ["DENY"], "{what}");
    }
}

#[tokio::test]
async fn with_frame_ancestors_every_reader_answer_names_them_and_nothing_else_changes() {
    let origins = vec![FRAMING_PAGE, "https://pages.example.com"];
    let fx = boot(framing_opts(origins)).await;
    let policy = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; \
                  form-action 'self'; base-uri 'none'; \
                  frame-ancestors http://reader.local:8765 https://pages.example.com";
    for (what, resp) in one_answer_of_every_kind(&fx).await {
        assert_eq!(
            all_values(&resp, "content-security-policy"),
            [policy],
            "{what}"
        );
        // It knows no origins: left in place it would still forbid the frame.
        assert!(all_values(&resp, "x-frame-options").is_empty(), "{what}");
        for (name, value) in [
            ("x-content-type-options", "nosniff"),
            ("referrer-policy", "no-referrer"),
            ("cache-control", "private, no-store"),
            ("x-robots-tag", "noindex, nofollow"),
        ] {
            assert_eq!(all_values(&resp, name), [value], "{what}: {name}");
        }
    }
    // The operator's web app is not the reader: it still cannot be framed.
    let app = send(fx.addr, "GET", "/", PARENT_HOST, &[]).await;
    assert!(app.body.contains(SPA_MARKER), "{app:?}");
    assert_eq!(
        app.header("content-security-policy"),
        Some("frame-ancestors 'none'")
    );
    assert_eq!(app.header("x-frame-options"), Some("DENY"));
}

#[tokio::test]
async fn with_frame_ancestors_every_refusal_is_still_the_same_404() {
    let fx = boot(framing_opts(vec![FRAMING_PAGE])).await;
    let answers = one_answer_of_every_kind(&fx).await;
    let baseline = unknown_404(&fx).await;
    for (what, resp) in answers.iter().filter(|(_, resp)| resp.status == 404) {
        assert_eq!(resp, &baseline, "{what}");
    }
}

#[tokio::test]
async fn with_frame_ancestors_the_text_size_is_a_cookie_a_browser_keeps_inside_a_frame() {
    let fx = boot(framing_opts(vec![FRAMING_PAGE])).await;
    let list = r(&fx.good, "/k/pub/");
    let resp = get(&fx, &format!("{list}?fs=5")).await;
    assert_eq!(resp.status, 303, "{resp:?}");
    assert_eq!(
        resp.header("set-cookie"),
        Some("kbr_view=f5a0; Path=/r/; Max-Age=31536000; HttpOnly; Secure; SameSite=None")
    );
    let big = get_with_cookie(&fx, &list, "kbr_view=f5a0").await;
    assert!(big.body.contains("class=\"f5\""), "{}", big.body);
}

#[tokio::test]
async fn a_comment_sent_from_the_reader_inside_a_frame_is_saved() {
    let fx = boot(Opts {
        frame_ancestors: vec![FRAMING_PAGE],
        ..Opts::default()
    })
    .await;
    let id = fx.pub_ids.get("Beta Notes").unwrap().clone();
    let path = comment_path(&fx.commenter, "pub", &id);
    // The form belongs to the reader's page in the frame, so a browser calls
    // the post same-origin, whatever page is around it.
    let own = format!("https://{READER_HOST}");
    let from_the_frame = [
        vec![("Origin", "null")],
        vec![
            ("Origin", "null"),
            ("Sec-Fetch-Site", "same-origin"),
            ("Sec-Fetch-Mode", "navigate"),
            ("Sec-Fetch-Dest", "iframe"),
        ],
        vec![
            ("Origin", own.as_str()),
            ("Sec-Fetch-Site", "same-origin"),
            ("Sec-Fetch-Dest", "iframe"),
        ],
    ];
    for (n, extra) in from_the_frame.iter().enumerate() {
        let body = form(&format!("from the frame {n}"), "");
        let resp = send_form(fx.addr, &path, READER_HOST, extra, &body).await;
        let cid = sent_id(&resp);
        let list = r(&fx.commenter, &format!("/k/pub/d/{id}/comments?sent={cid}"));
        let page = get(&fx, &list).await;
        assert!(page.body.contains(&format!("from the frame {n}")));
    }
    // A post that names a foreign origin or says cross-site is refused.
    for extra in [
        vec![("Origin", FRAMING_PAGE)],
        vec![("Origin", "null"), ("Sec-Fetch-Site", "cross-site")],
    ] {
        let resp = send_form(fx.addr, &path, READER_HOST, &extra, &form("forged", "")).await;
        assert_uniform_404(&resp, "a post by the framing page itself");
    }
    assert_eq!(stored_count(&fx, "pub", &id).await, from_the_frame.len());
}

#[tokio::test]
async fn an_invalid_frame_ancestors_entry_leaves_the_reader_unmounted() {
    for bad in [
        vec!["http://reader.local:8765/"],
        vec![FRAMING_PAGE, "https://*.example.com"],
        vec!["http://reader.local; script-src http://evil.example"],
        vec![FRAMING_PAGE; 5],
    ] {
        let fx = boot(Opts {
            frame_ancestors: bad.clone(),
            wait_for_index: false,
            ..Opts::default()
        })
        .await;
        let resp = get(&fx, &r(&fx.good, "/")).await;
        assert_eq!(resp.status, 404, "{bad:?}: {resp:?}");
        assert!(
            resp.header("content-security-policy").is_none(),
            "{bad:?}: the reader answered although its config is invalid: {resp:?}"
        );
    }
}

#[tokio::test]
async fn an_invalid_comment_corpora_entry_leaves_the_reader_unmounted() {
    // `other` is not in `[reader] corpora`: a hard config error, fatal at boot.
    let fx = boot(Opts {
        comment_corpora: vec!["pub", "other"],
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    let resp = get(&fx, &r(&fx.good, "/")).await;
    assert_eq!(resp.status, 404, "{resp:?}");
    assert!(
        resp.header("content-security-policy").is_none(),
        "the reader answered although its config is invalid: {resp:?}"
    );
    let bad_rate = boot(Opts {
        comments_per_hour: 0,
        wait_for_index: false,
        ..Opts::default()
    })
    .await;
    assert!(get(&bad_rate, &r(&bad_rate.good, "/"))
        .await
        .header("content-security-policy")
        .is_none());
}
