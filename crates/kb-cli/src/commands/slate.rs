//! `kb slate` — the per-project blackboard (`kb-slate/1`, SL3).
//!
//! Design of record: `docs/research/kb-slate-design-2026-09.html` — §5 the
//! digest, §9 the CLI fence + wire shapes, §13 lifecycle, and the §4 rules
//! matrix wherever the prose is looser.
//!
//! Four things about this module, because they are what a later change is
//! most likely to break:
//!
//! 1. **The CLI never renders a digest.** `kb_core::slate::render` is the
//!    ONE renderer and the daemon already ran it: `open`, `delta` and the
//!    hook lanes print the server's `text` field VERBATIM (`print!`, not
//!    `println!` — `text` already ends in `\n`), so
//!    `CLI stdout == DigestResponse.text` byte for byte. Everything else
//!    this module prints is feedback ABOUT a write, never a re-rendering
//!    of the board.
//! 2. **Exit codes are the loop contract** (§9): 0 ok · 1 error · 2 not
//!    found · 3 refused. 3 covers BOTH `slate-taken` and
//!    `slate-live-author`, so a `/loop` caller branches on the exit status
//!    and never parses stderr. The code is read from the problem+json
//!    `code` extension member when present and from `detail`'s `<code>: `
//!    prefix otherwise — both forms are pinned by SL2.
//! 3. **The cursor and the topic marker are CLIENT state** (rules matrix
//!    "Cursor": no read ever writes). `open` writes
//!    `~/.cache/kb/slate-cursor-<sid>`; `delta` reads it when `--since` is
//!    absent and, when UNFILTERED, advances it; `delta --since N` never
//!    touches the file; a `--kinds`-filtered `delta` never moves the shared
//!    cursor (it keeps its own `slate-push-cursor-<sid>`, FUSLATE).
//!    `open --topic T` writes `~/.cache/kb/slate-topic-<sid>`, which every
//!    POSTING verb then reads as its default topic — a read is never
//!    silently narrowed by a marker the user forgot about.
//! 4. **Human rendering adds no fact the JSON lacks.** Every line below is
//!    assembled from fields on the response; `--json` passes the whole
//!    response through untouched, refusals included.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::http::{client_with_timeout_and_bearer, encode_path_segment};
use crate::sse::{open_events_stream, FrameReader};

const DEFAULT_DAEMON: &str = "http://127.0.0.1:4000";

/// §9 exit codes. `1` is anyhow's own default (main returns `Result`), so
/// only 2 and 3 are ever raised explicitly.
pub const EXIT_ERROR: i32 = 1;
pub const EXIT_NOT_FOUND: i32 = 2;
pub const EXIT_REFUSED: i32 = 3;

/// The two refusals a loop caller must be able to branch on without
/// parsing stderr (§9): a contested take and a live author's post.
const REFUSAL_CODES: [&str; 2] = ["slate-taken", "slate-live-author"];

/// Cap on a quoted line inside the `pushed off the board:` feedback line.
/// The FULL text is one `--json` (or one `kb slate show #n`) away; five
/// 200-character lines would bury the post confirmation they annotate.
const DISPLACED_LINE_CHARS: usize = 60;

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested below; no I/O, no network)
// ---------------------------------------------------------------------------

/// `#12` / `12` → `12`. The digest prints `#n`, so both forms must work
/// or every copy-paste from the board is an error.
pub(crate) fn parse_seq(raw: &str) -> Result<u64> {
    let t = raw.trim().trim_start_matches('#');
    t.parse::<u64>()
        .with_context(|| format!("{raw:?} is not a post number — use #12 or 12"))
}

/// The Hand-packet rule (rules matrix): the CLI moves everything after the
/// first newline into `body`; an explicit `--body` wins over the split.
/// Returns `(line, body)`; the line is trimmed of trailing whitespace only
/// (a leading space in a quoted line is the author's).
pub(crate) fn split_line_body(raw: &str, explicit: Option<&str>) -> (String, Option<String>) {
    let (first, rest) = match raw.split_once('\n') {
        Some((a, b)) => (a, Some(b)),
        None => (raw, None),
    };
    let line = first.trim_end().to_string();
    let body = match explicit {
        Some(b) => Some(b.to_string()),
        None => rest
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    };
    (line, body)
}

/// The `code` a refusal carries: the RFC 7807 extension member when SL2
/// set one, else `detail`'s `<code>: <text>` prefix (§9 pins both forms).
/// A prefix only counts when it looks like a code — lowercase, dashes, no
/// spaces — so an ordinary sentence with a colon is never mistaken for one.
pub(crate) fn refusal_code(body: &Value) -> Option<String> {
    if let Some(c) = body.get("code").and_then(Value::as_str) {
        if !c.trim().is_empty() {
            return Some(c.trim().to_string());
        }
    }
    let detail = body.get("detail").and_then(Value::as_str)?;
    let (head, _) = detail.split_once(": ")?;
    let ok = !head.is_empty()
        && head.len() <= 40
        && head
            .chars()
            .all(|c| c.is_ascii_lowercase() || c == '-' || c.is_ascii_digit());
    ok.then(|| head.to_string())
}

/// §9's three non-zero codes. `slate-taken`/`slate-live-author` → 3 so a
/// loop caller can retry with `--anyway` or stop; a 404 → 2; anything
/// else → 1.
pub(crate) fn exit_code_for(status: u16, code: &str) -> i32 {
    if REFUSAL_CODES.contains(&code) {
        return EXIT_REFUSED;
    }
    if status == 404 {
        return EXIT_NOT_FOUND;
    }
    EXIT_ERROR
}

/// Truncate to `max` CHARACTERS (never bytes — a slate line is UTF-8 and
/// a mid-codepoint cut would panic), appending `…` when it bit.
fn ellipsize(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max).collect();
    format!("{}…", head.trim_end())
}

/// §5's feedback line: what this append pushed off the default digest.
/// `total` is `displaced_total` — when it exceeds what the response
/// carried (`DISPLACED_CAP` = 5), the overflow is named rather than
/// silently dropped. `None` when nothing was displaced.
pub(crate) fn render_displaced(displaced: &[Value], total: u64) -> Option<String> {
    if displaced.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = displaced
        .iter()
        .map(|d| {
            let seq = d.get("seq").and_then(Value::as_u64).unwrap_or(0);
            let kind = d.get("kind").and_then(Value::as_str).unwrap_or("post");
            let line = d.get("line").and_then(Value::as_str).unwrap_or_default();
            format!(
                "#{seq} {kind} \"{}\"",
                ellipsize(line, DISPLACED_LINE_CHARS)
            )
        })
        .collect();
    let more = total.saturating_sub(displaced.len() as u64);
    if more > 0 {
        parts.push(format!("… and {more} more"));
    }
    Some(format!(
        "pushed off the board: {} — kb slate drop/edit to tidy, or open --all",
        parts.join(" · ")
    ))
}

/// The one-line confirmation every mutating verb prints before its
/// displaced/nudge lines. Every field comes off the returned `post`.
pub(crate) fn render_posted(post: &Value, slug: &str) -> String {
    let seq = post.get("seq").and_then(Value::as_u64).unwrap_or(0);
    let kind = post.get("kind").and_then(Value::as_str).unwrap_or("post");
    let target = post
        .get("supersedes")
        .and_then(Value::as_u64)
        .or_else(|| post.get("re").and_then(Value::as_u64))
        .or_else(|| post.get("over").and_then(Value::as_u64));
    let topic = post
        .get("topic")
        .and_then(Value::as_str)
        .map(|t| format!(" [{t}]"))
        .unwrap_or_default();
    match target {
        Some(n) => format!("#{seq} {kind} → #{n} · {slug}{topic}"),
        None => format!("#{seq} {kind} · {slug}{topic}"),
    }
}

/// A `now` is a status line, so one posted `re` another post reaches nobody
/// as a reply: name the verbs that do. A number is bare or quoted: an
/// unquoted `#` starts a shell comment.
pub(crate) fn now_reply_hint(post: &Value) -> Option<String> {
    if post.get("kind").and_then(Value::as_str) != Some("now")
        || post.get("supersedes").and_then(Value::as_u64).is_some()
    {
        return None;
    }
    let n = post.get("re").and_then(Value::as_u64)?;
    Some(format!(
        "hint: a now is not a reply — use answer {n} (a question), warn (for everyone) or take '#{n}' (accept a hand)"
    ))
}

/// One raw ledger `Post` as a watch/history line. Kind, author tag and
/// line only — the unfolded view is `kb slate show #n`.
pub(crate) fn render_post_row(post: &Value) -> String {
    let seq = post.get("seq").and_then(Value::as_u64).unwrap_or(0);
    let kind = post.get("kind").and_then(Value::as_str).unwrap_or("post");
    let prov = post.get("prov").cloned().unwrap_or(Value::Null);
    let harness = prov
        .get("harness")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let who = prov
        .get("session_id")
        .and_then(Value::as_str)
        .map(|s| format!("{harness}/{}", short_session(s)))
        .unwrap_or_else(|| harness.to_string());
    let target = post
        .get("supersedes")
        .and_then(Value::as_u64)
        .or_else(|| post.get("re").and_then(Value::as_u64))
        .map(|n| format!(" → #{n}"))
        .unwrap_or_default();
    let line = post.get("line").and_then(Value::as_str).unwrap_or_default();
    format!("#{seq} {kind}{target} [{who}] {line}")
}

/// `kb_core::slate::session_short`'s four-character tag, mirrored here so
/// a watch row and the digest name the same author the same way. Kept in
/// lock-step by `render_post_row_matches_core_session_short`.
fn short_session(sid: &str) -> String {
    kb_core::slate::session_short(Some(sid))
}

// ---------------------------------------------------------------------------
// Client-side markers: the cursor and the session topic (rules matrix
// "Cursor" — no READ ever writes; `open` and `delta` own these two files)
// ---------------------------------------------------------------------------

/// `${XDG_CACHE_HOME:-$HOME/.cache}/kb` — the directory the SessionStart
/// hooks already keep `current-session` in.
fn cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("kb"))
}

pub(crate) fn cursor_file(dir: &Path, sid: &str) -> PathBuf {
    dir.join(format!("slate-cursor-{sid}"))
}

/// The cursor of a `--kinds`-FILTERED `delta` (the omp/OpenCode push lane,
/// FUSLATE). Separate from [`cursor_file`] because a filtered read serves
/// only a subset: advancing the shared per-prompt cursor to head would skip
/// the posts of the kinds it left out (D26: found/idea/tried stay pull-only).
pub(crate) fn push_cursor_file(dir: &Path, sid: &str) -> PathBuf {
    dir.join(format!("slate-push-cursor-{sid}"))
}

pub(crate) fn topic_file(dir: &Path, sid: &str) -> PathBuf {
    dir.join(format!("slate-topic-{sid}"))
}

/// Read a marker file, trimmed; `None` on any failure (these are hints,
/// never a reason to fail a verb).
fn read_marker(path: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    let t = raw.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Write a marker atomically (tmp sibling + rename), exactly the way the
/// shell hooks do, so a hook and the CLI can race without either reading a
/// half-written cursor. Best-effort: a failure never fails the verb.
fn write_marker(path: &Path, value: &str) {
    let Some(parent) = path.parent() else { return };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, format!("{value}\n")).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// Rules matrix "`origin`": client-declared, never verified. Explicit
/// `--origin` wins; `--as you` means the operator; a `--job` post is the
/// dispatcher's import. `unattributed` is the ONE value a client cannot
/// send — the daemon stamps it when no session id resolves.
pub(crate) fn resolve_origin(
    origin: Option<&str>,
    as_who: Option<&str>,
    job: Option<&str>,
) -> Result<&'static str> {
    if let Some(o) = origin {
        return match o.trim() {
            "agent" => Ok("agent"),
            "human" => Ok("human"),
            "import" => Ok("import"),
            other => bail!(
                "--origin must be agent|human|import (got {other:?}) — `unattributed` is stamped by the daemon, never sent"
            ),
        };
    }
    if let Some(w) = as_who {
        return match w.trim() {
            "you" | "human" | "operator" => Ok("human"),
            other => bail!("--as takes `you` (the operator); got {other:?}"),
        };
    }
    if job.is_some() {
        return Ok("import");
    }
    Ok("agent")
}

// ---------------------------------------------------------------------------
// The resolved invocation: everything every verb shares
// ---------------------------------------------------------------------------

/// The common flags, resolved once. Built by [`Ctx::resolve`] so a verb
/// body never re-derives a slug, a session id or an origin.
pub struct Ctx {
    pub base: String,
    pub bearer: Option<String>,
    pub slug: String,
    /// Absolute working directory this post claims (`prov.cwd`), and the
    /// directory the slug was derived from.
    pub cwd: Option<String>,
    pub session_id: Option<String>,
    pub harness: String,
    pub model: Option<String>,
    pub origin: &'static str,
    pub job_id: Option<String>,
    /// Explicit `--topic`, else the marker `open --topic` wrote. Applied
    /// to POSTS only — a read is never silently narrowed (see the module
    /// doc's point 3).
    pub post_topic: Option<String>,
    /// Explicit `--topic` only: the `?topic=` filter on a read.
    pub read_topic: Option<String>,
    pub refs: Vec<String>,
    pub re: Option<u64>,
    pub supersedes: Option<u64>,
    pub body: Option<String>,
    pub json: bool,
    pub cache: Option<PathBuf>,
}

/// The flag bundle `main.rs` parses; kept as one struct so the dispatch
/// arm stays a single line per verb.
pub struct CommonArgs<'a> {
    pub slate: Option<&'a str>,
    pub cwd: Option<&'a Path>,
    pub topic: Option<&'a str>,
    pub session_id: Option<&'a str>,
    pub harness: Option<&'a str>,
    pub model: Option<&'a str>,
    pub origin: Option<&'a str>,
    pub as_who: Option<&'a str>,
    pub job: Option<&'a str>,
    pub refs: &'a [String],
    pub re: Option<u64>,
    pub supersedes: Option<u64>,
    pub body: Option<&'a str>,
    pub daemon: Option<&'a str>,
    pub bearer: Option<&'a str>,
    pub json: bool,
}

impl Ctx {
    pub fn resolve(a: &CommonArgs<'_>) -> Result<Self> {
        let cwd_path: PathBuf = match a.cwd {
            Some(p) => p.to_path_buf(),
            None => std::env::current_dir().unwrap_or_default(),
        };
        // §12 "Shell slug drift": the slug ALWAYS comes from the git MAIN
        // checkout root, never from `--show-toplevel`, or every linked
        // worktree fragments into its own slate. `current_repo_slug_in` is
        // the same `--git-common-dir` ladder `kb recall --scope auto` uses.
        let slug = match a.slate {
            Some(s) => s.trim().to_string(),
            None => super::memory::current_repo_slug_in(&cwd_path),
        };
        if slug.is_empty() {
            bail!(
                "no slate slug — pass --slate <slug>, or run inside a git repo (the slug is the main checkout's basename)"
            );
        }
        let cache = cache_dir();
        // v0.44 F5 — the ONE identity ladder (flag > KB_SESSION_ID >
        // CLAUDE_CODE_SESSION_ID > GROK_SESSION_ID > fresh repo marker >
        // flagged legacy file > none → the daemon stamps `unattributed`).
        let ident = crate::session_identity::resolve_process(a.session_id, a.harness, &cwd_path);
        if ident.source == crate::session_identity::Source::LegacyFile {
            if let Some(c) = ident.caveat() {
                eprintln!("{c}");
            }
        }
        let session_id = ident.session_id.clone();
        let post_topic = match a.topic {
            Some(t) => Some(t.trim().to_string()),
            None => cache
                .as_deref()
                .zip(session_id.as_deref())
                .and_then(|(d, sid)| read_marker(&topic_file(d, sid))),
        };
        let harness = ident.harness.clone();
        let mut refs: Vec<String> = a.refs.to_vec();
        if let Some(j) = a.job {
            // Rules matrix "Job provenance": the job id rides `prov.job_id`
            // AND a `job:` ref, NEVER `session_id` (invariant #11's join key).
            let r = format!("job:{j}");
            if !refs.contains(&r) {
                refs.push(r);
            }
        }
        Ok(Ctx {
            base: a
                .daemon
                .unwrap_or(DEFAULT_DAEMON)
                .trim_end_matches('/')
                .to_string(),
            bearer: a.bearer.map(str::to_string),
            slug,
            cwd: Some(cwd_path.to_string_lossy().to_string()).filter(|s| !s.is_empty()),
            session_id,
            harness,
            model: a.model.map(str::to_string),
            origin: resolve_origin(a.origin, a.as_who, a.job)?,
            job_id: a.job.map(str::to_string),
            post_topic: post_topic.filter(|t| !t.is_empty()),
            read_topic: a
                .topic
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string),
            refs,
            re: a.re,
            supersedes: a.supersedes,
            body: read_body_arg(a.body)?,
            json: a.json,
            cache,
        })
    }

    /// `prov` — the beat tuple every harness hook already carries, plus
    /// the origin. `prov.user` is stamped by the daemon, never sent.
    fn prov(&self) -> Value {
        let mut p = json!({ "harness": self.harness, "origin": self.origin });
        if let Some(s) = &self.session_id {
            p["session_id"] = json!(s);
        }
        if let Some(m) = &self.model {
            p["model"] = json!(m);
        }
        if let Some(c) = &self.cwd {
            p["cwd"] = json!(c);
        }
        if let Some(j) = &self.job_id {
            p["job_id"] = json!(j);
        }
        p
    }

    fn url(&self, tail: &str) -> String {
        format!(
            "{}/api/slates/{}{tail}",
            self.base,
            encode_path_segment(&self.slug)
        )
    }

    fn client(&self, secs: u64) -> Result<reqwest::Client> {
        client_with_timeout_and_bearer(secs, self.bearer.as_deref())
    }
}

// ---------------------------------------------------------------------------
// HTTP: one call helper, one refusal path (§9's code/holder contract)
// ---------------------------------------------------------------------------

const SLATE_READ_FIRST: &str = "`kb slate delta`";

/// Send a request; return the parsed body on 2xx, and on anything else
/// print the refusal and EXIT with §9's code. A refusal is never an
/// `anyhow` error: the exit status IS the contract, and letting it bubble
/// through `main` would collapse 2 and 3 into 1.
async fn call(ctx: &Ctx, req: reqwest::RequestBuilder, what: &str) -> Result<Value> {
    let resp = crate::http::send_noting_transport(req, what, Some(SLATE_READ_FIRST)).await?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if (200..300).contains(&status) {
        return Ok(body);
    }
    refuse(ctx.json, status, &body, &text, what)
}

/// The one refusal renderer. `--json` prints the problem+json body
/// VERBATIM (the machine contract: `code`, `holder`, `detail`, `status`);
/// human mode prints `detail` — which SL2 already formats as
/// `<code>: <text>` — plus the holder facts when a take was contested.
fn refuse(json_mode: bool, status: u16, body: &Value, raw: &str, what: &str) -> ! {
    let code = refusal_code(body).unwrap_or_default();
    if json_mode {
        match serde_json::to_string_pretty(body) {
            Ok(s) if !body.is_null() => println!("{s}"),
            _ => println!("{}", json!({ "status": status, "detail": raw })),
        }
    } else {
        let detail = body
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or_else(|| raw.trim());
        if detail.is_empty() {
            eprintln!("{what}: HTTP {status}");
        } else {
            eprintln!("{detail}");
        }
        if let Some(h) = body.get("holder").filter(|h| !h.is_null()) {
            let seq = h.get("seq").and_then(Value::as_u64).unwrap_or(0);
            let harness = h.get("harness").and_then(Value::as_str).unwrap_or("?");
            let short = h
                .get("session_short")
                .and_then(Value::as_str)
                .unwrap_or("?");
            let live = h.get("liveness").and_then(Value::as_str).unwrap_or("?");
            let age = h.get("age_secs").and_then(Value::as_i64).unwrap_or(0);
            eprintln!(
                "  holder: #{seq} {harness}/{short} ({live}, {})",
                kb_core::slate::fmt_age(age)
            );
        }
    }
    std::process::exit(exit_code_for(status, &code));
}

/// `GET`, with query pairs already encoded by reqwest.
async fn get(ctx: &Ctx, tail: &str, query: &[(&str, String)]) -> Result<Value> {
    let url = ctx.url(tail);
    let req = ctx.client(15)?.get(&url).query(query);
    call(ctx, req, &format!("GET {url}")).await
}

/// `POST …/posts` — the ONE mutation the twelve kinds share. Prints the
/// append response (post confirmation, displaced, nudge) unless `--json`,
/// which passes the whole envelope through.
async fn append(ctx: &Ctx, mut body: Value) -> Result<Value> {
    body["prov"] = ctx.prov();
    let url = ctx.url("/posts");
    let req = ctx.client(20)?.post(&url).json(&body);
    let resp = call(ctx, req, &format!("POST {url}")).await?;
    print_append(ctx, &resp)?;
    Ok(resp)
}

/// §5: "the append response is the poster's only feedback loop with the
/// finite surface" — so every mutating verb prints all three parts.
fn print_append(ctx: &Ctx, resp: &Value) -> Result<()> {
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(resp)?);
        return Ok(());
    }
    let post = resp.get("post").cloned().unwrap_or(Value::Null);
    println!("{}", render_posted(&post, &ctx.slug));
    // stdout: the omp tool shows nothing else from a post that succeeded.
    if let Some(hint) = now_reply_hint(&post) {
        println!("{hint}");
    }
    let displaced: Vec<Value> = resp
        .get("displaced")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let total = resp
        .get("displaced_total")
        .and_then(Value::as_u64)
        .unwrap_or(displaced.len() as u64);
    if let Some(line) = render_displaced(&displaced, total) {
        println!("{line}");
    }
    if let Some(n) = resp.get("nudge").and_then(Value::as_str) {
        println!("{n}");
    }
    Ok(())
}

/// A post body with the kind, the split line/body, the shared topic and
/// the shared refs already applied.
fn post_body(ctx: &Ctx, kind: &str, raw_line: &str) -> Value {
    let (line, body) = split_line_body(raw_line, ctx.body.as_deref());
    let mut v = json!({ "kind": kind, "line": line });
    if let Some(b) = body {
        v["body"] = json!(b);
    }
    if let Some(t) = &ctx.post_topic {
        v["topic"] = json!(t);
    }
    if !ctx.refs.is_empty() {
        v["refs"] = json!(ctx.refs);
    }
    if let Some(n) = ctx.re {
        v["re"] = json!(n);
    }
    if let Some(n) = ctx.supersedes {
        v["supersedes"] = json!(n);
    }
    v
}

/// `--body -` reads stdin (the heredoc form every other kb verb accepts);
/// any other value is the Markdown body verbatim.
fn read_body_arg(raw: Option<&str>) -> Result<Option<String>> {
    match raw {
        None => Ok(None),
        Some("-") => {
            let mut s = String::new();
            std::io::stdin()
                .read_to_string(&mut s)
                .context("read --body from stdin")?;
            Ok(Some(s))
        }
        Some(b) => Ok(Some(b.to_string())),
    }
}

// ---------------------------------------------------------------------------
// Reads: open · delta · history · show · ls
// ---------------------------------------------------------------------------

/// `kb slate open [--topic T] [--budget N] [--all|--hybrid] [--json]`.
///
/// Prints the server's `text` VERBATIM (module doc point 1) and then
/// advances the cursor to `head_seq` — `open` is the seed for the whole
/// cursor lane, which is why it writes in EVERY mode, not just `--hybrid`.
pub async fn open(
    ctx: &Ctx,
    budget: Option<usize>,
    all: bool,
    hybrid: bool,
    declare_topic: bool,
) -> Result<()> {
    let mut q: Vec<(&str, String)> = Vec::new();
    if hybrid {
        q.push(("mode", "hybrid".to_string()));
    }
    if let Some(b) = budget {
        q.push(("budget", b.to_string()));
    }
    if all {
        q.push(("all", "1".to_string()));
    }
    if let Some(t) = &ctx.read_topic {
        q.push(("topic", t.clone()));
    }
    if let Some(s) = &ctx.session_id {
        q.push(("session", s.clone()));
    }
    // `since` drives the header's `seen #a → #b` clause only (rules matrix
    // "Cursor"): the digest itself is never filtered by it.
    if let Some(c) = ctx.read_cursor() {
        q.push(("since", c.to_string()));
    }
    let resp = get(ctx, "", &q).await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&resp)?);
    } else if let Some(t) = resp.get("text").and_then(Value::as_str) {
        print!("{t}");
    }
    ctx.advance_cursor(&resp);
    if declare_topic {
        ctx.write_topic_marker();
    }
    report_cursor(ctx, &resp).await;
    Ok(())
}

/// The `GET …/delta` query, PURE so `--kinds` (D26, v0.42) and every other
/// param's presence/absence is unit-tested without a client. `kinds` is
/// forwarded VERBATIM as a single `?kinds=` csv — the server owns parsing
/// and the 400 `bad-kind` on an unknown word.
pub(crate) fn delta_query_pairs(
    since: Option<u64>,
    limit: Option<usize>,
    budget: Option<usize>,
    session: Option<&str>,
    kinds: Option<&str>,
) -> Vec<(&'static str, String)> {
    let mut q: Vec<(&'static str, String)> = Vec::new();
    if let Some(s) = since {
        q.push(("since", s.to_string()));
    }
    if let Some(n) = limit {
        q.push(("limit", n.to_string()));
    }
    if let Some(b) = budget {
        q.push(("budget", b.to_string()));
    }
    if let Some(s) = session {
        q.push(("session", s.to_string()));
    }
    if let Some(k) = kinds {
        q.push(("kinds", k.to_string()));
    }
    q
}

/// `kb slate delta [--since SEQ] [--limit N] [--kinds a,b] [--json]` — the
/// per-prompt lane. With no `--since` the cursor file IS the since; an
/// UNFILTERED delta then advances it to head and reports it served (D27).
/// An explicit `--since` never touches any file (the caller owns its own
/// bookkeeping). `--kinds` (D26, v0.42) is forwarded verbatim as `?kinds=`
/// — the server narrows both the posts and the rendered `text`, and an
/// unknown word comes back as its own 400 `bad-kind`.
///
/// FUSLATE: a `--kinds`-filtered delta serves only a SUBSET, so it must
/// never move the shared cursor (the per-prompt lane would then skip the
/// kinds it left out) and must never report `head_seq` as served (D27:
/// "seen" is what was served). It reads `max(push cursor, shared cursor)`
/// as its since and advances only its own `slate-push-cursor-<sid>`.
pub async fn delta(
    ctx: &Ctx,
    since: Option<u64>,
    limit: Option<usize>,
    budget: Option<usize>,
    kinds: Option<&str>,
) -> Result<()> {
    let owns_cursor = since.is_none();
    let filtered = kinds.is_some_and(|k| !k.trim().is_empty());
    let effective = since.or_else(|| {
        if filtered {
            ctx.read_push_cursor().max(ctx.read_cursor())
        } else {
            ctx.read_cursor()
        }
    });
    let q = delta_query_pairs(effective, limit, budget, ctx.session_id.as_deref(), kinds);
    let resp = get(ctx, "/delta", &q).await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&resp)?);
    } else if let Some(t) = resp.get("text").and_then(Value::as_str) {
        print!("{t}");
    }
    if filtered {
        if owns_cursor {
            ctx.advance_push_cursor(&resp);
        }
        return Ok(());
    }
    if owns_cursor {
        ctx.advance_cursor(&resp);
    }
    report_cursor(ctx, &resp).await;
    Ok(())
}

impl Ctx {
    /// The client-side cursor for THIS session, or `None` (no session id,
    /// no cache dir, or a first read — the header then says `(first read)`).
    fn read_cursor(&self) -> Option<u64> {
        let dir = self.cache.as_deref()?;
        let sid = self.session_id.as_deref()?;
        read_marker(&cursor_file(dir, sid))?.trim().parse().ok()
    }

    /// The push lane's own cursor (see [`push_cursor_file`]).
    fn read_push_cursor(&self) -> Option<u64> {
        let dir = self.cache.as_deref()?;
        let sid = self.session_id.as_deref()?;
        read_marker(&push_cursor_file(dir, sid))?
            .trim()
            .parse()
            .ok()
    }

    /// Advance ONLY the push lane's cursor to the response's `head_seq`.
    fn advance_push_cursor(&self, resp: &Value) {
        let (Some(dir), Some(sid)) = (self.cache.as_deref(), self.session_id.as_deref()) else {
            return;
        };
        let Some(head) = resp.get("head_seq").and_then(Value::as_u64) else {
            return;
        };
        write_marker(&push_cursor_file(dir, sid), &head.to_string());
    }

    /// Advance the cursor to the response's `head_seq`. "Seen" means the
    /// daemon served this session everything up to head — so an EMPTY read
    /// still advances, exactly as the shell hooks do, or the next prompt
    /// re-asks for a range that produced no text.
    fn advance_cursor(&self, resp: &Value) {
        let (Some(dir), Some(sid)) = (self.cache.as_deref(), self.session_id.as_deref()) else {
            return;
        };
        let Some(head) = resp.get("head_seq").and_then(Value::as_u64) else {
            return;
        };
        write_marker(&cursor_file(dir, sid), &head.to_string());
    }

    /// `open --topic T` declares the session's topic; every posting verb
    /// then defaults to it.
    fn write_topic_marker(&self) {
        let (Some(dir), Some(sid), Some(topic)) = (
            self.cache.as_deref(),
            self.session_id.as_deref(),
            self.read_topic.as_deref(),
        ) else {
            return;
        };
        write_marker(&topic_file(dir, sid), topic);
    }
}

// ---------------------------------------------------------------------------
// D27 (v0.42) — "seen is a reported cursor, never a read that writes". The
// CLI reports fire-and-forget after `open`/`delta`; `kb slate cursor` is the
// same report as an explicit, non-silent verb for adapters that bypass both.
// ---------------------------------------------------------------------------

/// The wire body a cursor report sends — PURE, so the "what gets posted"
/// contract is unit-tested without a daemon or a client.
pub(crate) fn cursor_report_body(session_id: &str, seq: u64, harness: &str) -> Value {
    json!({ "session_id": session_id, "seq": seq, "harness": harness })
}

/// Whether a fire-and-forget report should even be attempted — PURE, so
/// the skip rules are unit-tested without spinning up a client. A report
/// needs a session id to key the cursor on and a `head_seq` on the
/// response to report (every 2xx `open`/`delta` response carries one; a
/// non-2xx response never reaches this point at all, because [`call`]
/// exits the process on refusal before either caller's `Ok(resp)` return).
pub(crate) fn should_report_cursor(session_id: Option<&str>, resp: &Value) -> bool {
    session_id.is_some() && resp.get("head_seq").and_then(Value::as_u64).is_some()
}

/// After every SUCCESSFUL `open`/`delta`, POST the served `head_seq` as
/// this session's cursor (D27). Three properties:
///
/// 1. **Fire-and-forget.** A 1s client timeout; ANY failure (network,
///    non-2xx, timeout) is swallowed here — the caller already printed
///    its output and returns `Ok(())` regardless, so this can never move
///    the exit code or add a line to stdout/stderr.
/// 2. **Skipped when there is nothing to report.** No session id resolved
///    (nothing to key the cursor on), or no `head_seq` on the response.
/// 3. **Skipped on an unknown slate for free.** `open`/`delta` route every
///    non-2xx response through [`call`]'s [`refuse`], which prints and
///    calls `std::process::exit` before either caller's `Ok(resp)`
///    return — so a 404 (open on a slate that has never been posted to)
///    never reaches this function at all.
async fn report_cursor(ctx: &Ctx, resp: &Value) {
    if !should_report_cursor(ctx.session_id.as_deref(), resp) {
        return;
    }
    let sid = ctx.session_id.as_deref().unwrap_or_default();
    let head = resp
        .get("head_seq")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let Ok(client) = ctx.client(1) else { return };
    let body = cursor_report_body(sid, head, &ctx.harness);
    let _ = client.post(ctx.url("/cursor")).json(&body).send().await;
}

/// `kb slate cursor [--seq N]` — an explicit cursor report for adapters
/// that don't route through `open`/`delta` (D27). Unlike [`report_cursor`]
/// this is an ordinary mutating verb: it prints and exits per §9's ladder
/// on failure, because a caller invoking it BY NAME wants to know whether
/// it landed. Defaults `--seq` to the local cursor marker's value (the
/// same file `open`/`delta` write) so `kb slate cursor` with no arguments
/// reports exactly what the last read already saw.
pub async fn cursor(ctx: &Ctx, seq: Option<u64>) -> Result<()> {
    let sid = ctx.session_id.clone().ok_or_else(|| {
        anyhow::anyhow!(
            "no session id resolved — pass --session-id, set KB_SESSION_ID, or run inside a harness session"
        )
    })?;
    let seq = match seq {
        Some(s) => s,
        None => ctx.read_cursor().ok_or_else(|| {
            anyhow::anyhow!(
                "no local cursor yet for this session — pass --seq, or run `kb slate open`/`kb slate delta` first"
            )
        })?,
    };
    let body = cursor_report_body(&sid, seq, &ctx.harness);
    let url = ctx.url("/cursor");
    let req = ctx.client(20)?.post(&url).json(&body);
    let resp = call(ctx, req, &format!("POST {url}")).await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }
    let stored = resp.get("seq").and_then(Value::as_u64).unwrap_or(seq);
    let head = resp.get("head_seq").and_then(Value::as_u64).unwrap_or(0);
    println!("{}: cursor #{stored} reported (head #{head})", ctx.slug);
    Ok(())
}

/// `kb slate history [--since SEQ] [--limit N]` — what was dropped or
/// edited away, by whom, why (§9). Newest first, current generation only.
pub async fn history(ctx: &Ctx, since: Option<u64>, limit: Option<usize>) -> Result<()> {
    let mut q: Vec<(&str, String)> = Vec::new();
    if let Some(s) = since {
        q.push(("since", s.to_string()));
    }
    if let Some(n) = limit {
        q.push(("limit", n.to_string()));
    }
    let resp = get(ctx, "/history", &q).await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }
    let rows = resp.as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        println!("nothing removed from {} yet", ctx.slug);
        return Ok(());
    }
    for r in &rows {
        let post = r.get("post").cloned().unwrap_or(Value::Null);
        let reason = r.get("reason").and_then(Value::as_str).unwrap_or("hidden");
        let who = r.get("who").and_then(Value::as_str).unwrap_or("?");
        let by = r.get("hidden_by").and_then(Value::as_u64).unwrap_or(0);
        let why = r
            .get("why")
            .and_then(Value::as_str)
            .map(|w| format!(": \"{w}\""))
            .unwrap_or_default();
        println!("{}", render_post_row(&post));
        println!("    {reason} by {who} (#{by}){why}");
    }
    Ok(())
}

/// `kb slate show #n` — one post unfolded: its body, its resolved refs and
/// the thread beneath it (§9).
pub async fn show(ctx: &Ctx, key: &str) -> Result<()> {
    let tail = format!(
        "/posts/{}",
        encode_path_segment(key.trim_start_matches('#'))
    );
    let resp = get(ctx, &tail, &[]).await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }
    let post = resp.get("post").cloned().unwrap_or(Value::Null);
    println!("{}", render_post_row(&post));
    if let Some(s) = post.get("subject").and_then(Value::as_str) {
        println!("    subject: {s}");
    }
    if let Some(b) = post.get("body").and_then(Value::as_str) {
        for l in b.lines() {
            println!("    {l}");
        }
    }
    for r in resp
        .get("refs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let raw = r.get("raw").and_then(Value::as_str).unwrap_or("?");
        let display = r.get("display").and_then(Value::as_str).unwrap_or(raw);
        let mark = if r.get("resolved").and_then(Value::as_bool) == Some(true) {
            "→"
        } else {
            "·"
        };
        println!("    ref {mark} {raw}  {display}");
    }
    let thread = resp
        .get("thread")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !thread.is_empty() {
        println!("  thread ({}):", thread.len());
        for t in &thread {
            println!("    {}", render_post_row(t));
        }
    }
    Ok(())
}

/// `kb slate ls` — every slate on the daemon (`GET /api/slates`). The
/// attention number is `hand_unack + ask_open + take_contested +
/// take_stale`, summed CLIENT-side (§9: the daemon never sums an
/// attention number for you).
pub(crate) fn attention_of(counts: &Value) -> u64 {
    ["hand_unack", "ask_open", "take_contested", "take_stale"]
        .iter()
        .map(|k| counts.get(*k).and_then(Value::as_u64).unwrap_or(0))
        .sum()
}

pub async fn ls(ctx: &Ctx) -> Result<()> {
    let url = format!("{}/api/slates", ctx.base);
    let req = ctx.client(15)?.get(&url);
    let resp = call(ctx, req, &format!("GET {url}")).await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }
    let rows = resp.as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        println!("no slates yet — `kb slate now \"<what you're on>\"` opens one");
        return Ok(());
    }
    println!(
        "{:<24} {:>6} {:>4} {:>5}  topics",
        "slate", "head", "gen", "att"
    );
    for r in &rows {
        let slug = r.get("slug").and_then(Value::as_str).unwrap_or("?");
        let head = r.get("head_seq").and_then(Value::as_u64).unwrap_or(0);
        let gen = r.get("generation").and_then(Value::as_u64).unwrap_or(1);
        let att = attention_of(r.get("counts").unwrap_or(&Value::Null));
        let closed = if r.get("closed").and_then(Value::as_bool) == Some(true) {
            " (closed)"
        } else {
            ""
        };
        let topics: Vec<&str> = r
            .get("topics")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        println!(
            "{slug:<24} {:>6} {gen:>4} {att:>5}  {}{closed}",
            format!("#{head}"),
            topics.join(", ")
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Posting verbs (§9's fence). Each is one `append` with its kind's fields.
// ---------------------------------------------------------------------------

/// `now` / `warn` / `idea` — line-only kinds.
pub async fn plain(ctx: &Ctx, kind: &str, line: &str) -> Result<()> {
    append(ctx, post_body(ctx, kind, line)).await.map(|_| ())
}

/// `ask "…?" [--to you|<harness>|any]` — the `?` is enforced server-side
/// (`ask-needs-question`), and so is the addressee (`bad-to`).
pub async fn ask(ctx: &Ctx, line: &str, to: Option<&str>) -> Result<()> {
    let mut b = post_body(ctx, "ask", line);
    if let Some(t) = to {
        b["to"] = json!(normalize_ask_to(t)?);
    }
    append(ctx, b).await.map(|_| ())
}

/// The addressee as stored: `operator` and `human` are spellings of `you`;
/// everything else must already be `you`, `any` or a harness. Checked here
/// so a typo fails before the network, and again by the daemon.
pub(crate) fn normalize_ask_to(raw: &str) -> Result<String> {
    let t = raw.trim().to_ascii_lowercase();
    let t = match t.as_str() {
        "operator" | "human" => "you".to_string(),
        _ => t,
    };
    if kb_core::slate::valid_ask_to(&t) {
        Ok(t)
    } else {
        bail!(
            "--to takes you (alias: operator, human), any, or a harness ({}); got {raw:?}",
            kb_core::sessions::HARNESSES.join(", ")
        )
    }
}

/// `found "…" --ref R` — a found with no ref is a 400 by design
/// ("post it as idea if it is a guess").
pub async fn found(ctx: &Ctx, line: &str) -> Result<()> {
    append(ctx, post_body(ctx, "found", line)).await.map(|_| ())
}

/// `answer #n "…"` — requires an `ask` (rules matrix "Re-target matrix").
pub async fn answer(ctx: &Ctx, target: u64, line: &str) -> Result<()> {
    let mut b = post_body(ctx, "answer", line);
    b["re"] = json!(target);
    append(ctx, b).await.map(|_| ())
}

/// `tried "…" --failed "…" [--was #n]`. `--was` APPENDS `(was #n)` to the
/// line and drops nothing (rules matrix / D22: crossing out is a post).
pub async fn tried(ctx: &Ctx, line: &str, failed: Option<&str>, was: Option<u64>) -> Result<()> {
    let line = match was {
        Some(n) => format!("{} (was #{n})", line.trim_end()),
        None => line.to_string(),
    };
    let mut b = post_body(ctx, "tried", &line);
    if let Some(f) = failed {
        b["failed"] = json!(f);
    }
    append(ctx, b).await.map(|_| ())
}

/// `take <subject> "…" [--anyway|--over #n]`. When the subject parses as
/// `#n` the take INHERITS an open hand's subject and carries `re: n`
/// (rules matrix "`take #n` on a hand") — the server owns that rule; the
/// CLI just routes the argument to the right field.
pub async fn take(
    ctx: &Ctx,
    subject: &str,
    line: &str,
    anyway: bool,
    over: Option<u64>,
) -> Result<()> {
    let mut b = post_body(ctx, "take", line);
    match subject
        .trim()
        .strip_prefix('#')
        .and_then(|s| s.parse::<u64>().ok())
    {
        Some(n) => b["re"] = json!(n),
        None => b["subject"] = json!(subject.trim()),
    }
    if anyway {
        b["anyway"] = json!(true);
    }
    if let Some(n) = over {
        b["over"] = json!(n);
    }
    append(ctx, b).await.map(|_| ())
}

/// `hand <subject> "…" [--to H]` — the packet convention; the CLI moves
/// everything after the first newline into `body` (rules matrix "Hand
/// packet").
pub async fn hand(ctx: &Ctx, subject: &str, line: &str, to: Option<&str>) -> Result<()> {
    let mut b = post_body(ctx, "hand", line);
    b["subject"] = json!(subject.trim());
    if let Some(t) = to {
        b["to"] = json!(t);
    }
    append(ctx, b).await.map(|_| ())
}

/// `done #n "…" [--abandoned "<state>"]` — `--abandoned` keeps the target
/// OPEN with your state attached (rules matrix "Re-target matrix").
pub async fn done(ctx: &Ctx, target: u64, line: &str, abandoned: Option<&str>) -> Result<()> {
    let mut b = post_body(ctx, "done", line);
    b["re"] = json!(target);
    if let Some(a) = abandoned {
        b["abandoned"] = json!(a);
    }
    append(ctx, b).await.map(|_| ())
}

/// `POST …/asks/close` (v0.44 F10) — the daemon closes EVERY open ask carrying
/// `reference` under its per-slate lock and answers `{closed:[{ask_seq,
/// done_seq}], head_seq}`; nothing open is an empty list, not an error.
pub async fn close_asks(ctx: &Ctx, reference: &str, line: &str) -> Result<Value> {
    let url = ctx.url("/asks/close");
    let req = ctx
        .client(20)?
        .post(&url)
        .json(&json!({"ref": reference, "line": line, "prov": ctx.prov()}));
    call(ctx, req, &format!("POST {url}")).await
}

/// `drop #n "…" [--anyway]` — the attributed tombstone (D17).
pub async fn drop_post(ctx: &Ctx, target: u64, line: &str, anyway: bool) -> Result<()> {
    let mut b = post_body(ctx, "drop", line);
    b["re"] = json!(target);
    if anyway {
        b["anyway"] = json!(true);
    }
    append(ctx, b).await.map(|_| ())
}

/// `mark #n [--pin|--unpin]` — circle someone else's post. `pin`/`unpin`
/// are the wire form of the same kind and need `origin: human`
/// (`--as you`); an agent that sends one gets SL2's 400 `pin-is-human`,
/// printed as-is.
pub async fn mark(ctx: &Ctx, target: u64, line: Option<&str>, pin: Option<bool>) -> Result<()> {
    let default = match pin {
        Some(true) => "pin",
        Some(false) => "unpin",
        None => "+1",
    };
    let mut b = post_body(ctx, "mark", line.unwrap_or(default));
    b["re"] = json!(target);
    if let Some(p) = pin {
        b["pin"] = json!(p);
    }
    append(ctx, b).await.map(|_| ())
}

/// Build an `edit`'s superseding post from the target it replaces. PURE,
/// so the copy rule ("kind, topic, subject and refs unless overridden") is
/// unit-tested without a daemon.
pub(crate) fn edit_body(
    target: &Value,
    seq: u64,
    line: String,
    body: Option<String>,
    topic_override: Option<&str>,
    refs_override: &[String],
    anyway: bool,
) -> Value {
    let mut v = json!({
        "kind": target.get("kind").cloned().unwrap_or(json!("now")),
        "line": line,
        "supersedes": seq,
    });
    if let Some(b) = body {
        v["body"] = json!(b);
    }
    let topic = topic_override.map(str::to_string).or_else(|| {
        target
            .get("topic")
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    if let Some(t) = topic {
        v["topic"] = json!(t);
    }
    if let Some(s) = target.get("subject").and_then(Value::as_str) {
        v["subject"] = json!(s);
    }
    let refs: Vec<String> = if refs_override.is_empty() {
        target
            .get("refs")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    } else {
        refs_override.to_vec()
    };
    if !refs.is_empty() {
        v["refs"] = json!(refs);
    }
    // An edited ask keeps its addressee, passed through the CLI's own
    // normaliser: a legacy spelling ("operator", "You") is rewritten and a
    // value that predates validation is DROPPED rather than making the ask
    // un-editable (the daemon 400s a bad `to`). `hand`'s `to` is free text
    // and carried over verbatim.
    if let Some(to) = target.get("to").and_then(Value::as_str) {
        match v["kind"].as_str() {
            Some("ask") => {
                if let Ok(t) = normalize_ask_to(to) {
                    v["to"] = json!(t);
                }
            }
            Some("hand") if !to.trim().is_empty() => v["to"] = json!(to),
            _ => {}
        }
    }
    if anyway {
        v["anyway"] = json!(true);
    }
    v
}

/// `kb slate edit #n "…" [--body -|<md>] [--anyway]` — client-side sugar
/// (§9): read #n, copy its kind/topic/subject/refs unless overridden, and
/// post a superseding post of the SAME kind (a kind mismatch is SL2's 400).
pub async fn edit(ctx: &Ctx, seq: u64, line: &str, anyway: bool) -> Result<()> {
    let detail = get(ctx, &format!("/posts/{seq}"), &[]).await?;
    let target = detail.get("post").cloned().unwrap_or(Value::Null);
    let (line, body) = split_line_body(line, ctx.body.as_deref());
    let body = body.or_else(|| {
        target
            .get("body")
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    let v = edit_body(
        &target,
        seq,
        line,
        body,
        ctx.read_topic.as_deref(),
        &ctx.refs,
        anyway,
    );
    append(ctx, v).await.map(|_| ())
}

// ---------------------------------------------------------------------------
// Lifecycle: close · reopen · rotate (rules matrix "Rotate and close")
// ---------------------------------------------------------------------------

/// What `rotate` says about the posts it kept on the board.
fn carried_note(resp: &Value) -> String {
    let n = |key: &str| resp.get(key).and_then(Value::as_u64);
    let kept = n("carried").map(|n| format!(" · {n} post(s) still in play kept"));
    let left = n("left_out").map(|n| format!(", {n} did not fit and are in the archive only"));
    kept.unwrap_or_default() + &left.unwrap_or_default()
}

pub async fn lifecycle(ctx: &Ctx, verb: &str, line: Option<&str>) -> Result<()> {
    let url = ctx.url(&format!("/{verb}"));
    let mut req = ctx.client(20)?.post(&url);
    if verb == "close" {
        // `close "<final now>"` appends a terminal `now` with topic null,
        // so it carries provenance like any other post.
        req = req.json(&json!({ "line": line.unwrap_or("closed"), "prov": ctx.prov() }));
    }
    let resp = call(ctx, req, &format!("POST {url}")).await?;
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }
    let head = resp.get("head_seq").and_then(Value::as_u64).unwrap_or(0);
    let gen = resp.get("generation").and_then(Value::as_u64).unwrap_or(1);
    let closed = resp.get("closed").and_then(Value::as_bool) == Some(true);
    let from = resp
        .get("rotated_from")
        .and_then(Value::as_u64)
        .map(|g| format!(" (rotated from generation {g})"))
        .unwrap_or_default();
    let past = match verb {
        "close" => "closed",
        "reopen" => "reopened",
        _ => "rotated",
    };
    println!(
        "{} {past} — head #{head}, generation {gen}{from}{}{}",
        ctx.slug,
        if closed { " · closed" } else { "" },
        carried_note(&resp)
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// promote (§13 "Promotion, lessons live once") — a CLI COMPOSITION over
// verbs that already exist. The daemon never authors the memory text.
// ---------------------------------------------------------------------------

/// The dated plan-file line `--to plan` appends. Pure so the format is
/// pinned without touching the filesystem.
pub(crate) fn plan_line(date: &str, slug: &str, seq: u64, line: &str) -> String {
    format!("- {date}: {line} (slate {slug} #{seq})")
}

/// `kb slate promote #n --to memory|note|plan` — runs the existing write
/// (`kb remember` / `kb notes append` / a plan-file append) and then posts
/// `done #n "promoted → …"` so the slate keeps a pointer (§13).
#[allow(clippy::too_many_arguments)]
pub async fn promote(
    ctx: &Ctx,
    seq: u64,
    to: &str,
    plan: Option<&Path>,
    kb: Option<&str>,
    note: Option<&str>,
) -> Result<()> {
    let detail = get(ctx, &format!("/posts/{seq}"), &[]).await?;
    let post = detail.get("post").cloned().unwrap_or(Value::Null);
    let line = post
        .get("line")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let body = post.get("body").and_then(Value::as_str).unwrap_or_default();
    let text = if body.is_empty() {
        line.clone()
    } else {
        format!("{line}\n\n{body}")
    };

    let pointer = match to.trim() {
        "memory" => {
            // The SAME write `kb remember` performs, called in-process so
            // the minted id can close the loop below, carrying `--session-id`
            // (invariant #11's join key). `link` is left to MI-W0.2's own
            // ladder in `resolve_memory_kb`, which ALREADY links a memory to
            // a kb named exactly this repo slug when one exists — passing
            // `--link <slug>` outright would 400 on every project that has no
            // kb of that name, which is most of them.
            let written = super::memory::remember_inner(
                &text,
                None,
                None,
                kb,
                None,
                "memory-user",
                None,
                None,
                None,
                None,
                None,
                None,
                false,
                ctx.session_id.as_deref(),
                false,
                false,
                None,
                Some(&ctx.base),
                ctx.bearer.as_deref(),
                None,
            )
            .await?;
            let id = written
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_string();
            if !ctx.json {
                println!(
                    "remembered {id}  ({})",
                    written.get("path").and_then(Value::as_str).unwrap_or("?")
                );
            }
            super::memory::warn_if_paused(&written);
            format!("mem {id}")
        }
        "note" => {
            let target = note.ok_or_else(|| {
                anyhow::anyhow!("--to note needs --note <id|path|title> — which note to append to")
            })?;
            super::notes::append(kb, target, &line, Some(&ctx.base), ctx.bearer.as_deref()).await?;
            format!("note {target}")
        }
        "plan" => {
            let path = plan
                .map(Path::to_path_buf)
                .or_else(|| std::env::var_os("KB_PLAN_FILE").map(PathBuf::from))
                .ok_or_else(|| anyhow::anyhow!("--to plan needs --plan <path> or $KB_PLAN_FILE"))?;
            let date = chrono::Utc::now().format("%Y-%m-%d").to_string();
            let entry = plan_line(&date, &ctx.slug, seq, &line);
            let mut existing = std::fs::read_to_string(&path).unwrap_or_default();
            if !existing.is_empty() && !existing.ends_with('\n') {
                existing.push('\n');
            }
            existing.push_str(&entry);
            existing.push('\n');
            std::fs::write(&path, existing)
                .with_context(|| format!("append to plan file {}", path.display()))?;
            if !ctx.json {
                println!("{}  ← {entry}", path.display());
            }
            format!("plan {}", path.display())
        }
        other => bail!("--to must be memory|note|plan (got {other:?})"),
    };

    done(ctx, seq, &format!("promoted → {pointer}"), None).await
}

// ---------------------------------------------------------------------------
// watch — seed-then-diff over `slate.updated` (the comments_watch shape)
// ---------------------------------------------------------------------------

/// The SSE query §9 pins: `slug:` is the fourth token SL2 added to the
/// events filter grammar, and the payload's own `slug` is re-checked
/// client-side (a filter is an optimisation, never the authority).
pub(crate) fn watch_query(slug: &str) -> String {
    format!(
        "types=slate.updated&filter=slug:{}",
        encode_path_segment(slug)
    )
}

/// Why a watch loop should stop instead of opening another SSE stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WatchStop {
    /// `--parent-pid` was set and that process is no longer alive, or no
    /// pid was named and a non-TTY watch has been reparented to init.
    ParentDead,
    /// Stdout could not be written, or the pipe is already hung up.
    StdoutClosed,
}

/// Pure exit decision for `kb slate watch`. `parent_alive` is `None` when
/// `--parent-pid` was not passed — that poll is optional and must not fire.
/// Reparent-to-init with no named pid is `orphaned_pipe_stop`, not this
/// function. A stdout failure always stops: reconnecting after the pipe
/// closed is how a watcher holds an SSE subscription for days (ops-08).
pub(crate) fn watch_stop(parent_alive: Option<bool>, stdout_ok: bool) -> Option<WatchStop> {
    if parent_alive == Some(false) {
        return Some(WatchStop::ParentDead);
    }
    if !stdout_ok {
        return Some(WatchStop::StdoutClosed);
    }
    None
}

/// Stop for reparent-to-init only when no `--parent-pid` was named and
/// stdout is not a TTY. A named pid is polled on its own — a live one must
/// not be abandoned because ppid is already 1. An interactive TTY watch
/// keeps running.
pub(crate) fn orphaned_pipe_stop(
    parent_named: bool,
    stdout_is_tty: bool,
    ppid_is_init: bool,
) -> bool {
    !parent_named && !stdout_is_tty && ppid_is_init
}

/// How often to re-check `--parent-pid`, a reparent to init, and stdout
/// hangup while the SSE stream is quiet. PDEATHSIG is immediate; this poll
/// is the backup for a named pid that is not ppid, for a pipe child whose
/// parent died before `prctl`, and for a pipe that closed with no post to
/// write. Five seconds cannot hold a subscription for days.
const PARENT_POLL_SECS: u64 = 5;

/// Arm `SIGTERM` for parent death. Linux only — other targets compile the
/// no-op stub. Does not exit: a `getppid()==1` race (parent died after
/// fork and before `prctl`, so PDEATHSIG will not be delivered for that
/// death) is decided in `current_stop`, which still honors a live
/// `--parent-pid` and an interactive TTY.
#[cfg(target_os = "linux")]
fn install_parent_death_signal() -> Result<()> {
    // SAFETY: no pointers. arg2 is the signal as unsigned long, which is
    // what the kernel reads; a bare `c_int` in the variadic slot is the
    // wrong width on some ABIs.
    let rc = unsafe {
        libc::prctl(
            libc::PR_SET_PDEATHSIG,
            libc::SIGTERM as libc::c_ulong,
            0 as libc::c_ulong,
            0 as libc::c_ulong,
            0 as libc::c_ulong,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error()).context("prctl(PR_SET_PDEATHSIG, SIGTERM)");
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn install_parent_death_signal() -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn pid_is_alive(pid: u32) -> bool {
    // `kill -0`: 0 means the process exists, EPERM means it exists but
    // we cannot signal it, ESRCH means it is gone.
    let ret = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if ret == 0 {
        return true;
    }
    let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
    errno == libc::EPERM
}

#[cfg(not(unix))]
fn pid_is_alive(_pid: u32) -> bool {
    // No portable liveness check. Assume alive so a set `--parent-pid`
    // does not force-exit on a target we do not ship.
    true
}

/// `true` when this process has been reparented to init. Unix only; other
/// targets have no pid-1 convention to honor.
#[cfg(unix)]
fn ppid_is_init() -> bool {
    unsafe { libc::getppid() == 1 }
}

#[cfg(not(unix))]
fn ppid_is_init() -> bool {
    false
}

/// Interactive `kb slate watch` keeps running when ppid is 1. A pipe
/// (omp's stdio, a redirect) does not.
fn stdout_is_tty() -> bool {
    std::io::stdout().is_terminal()
}

fn note_watch(msg: &str) {
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "[kb slate watch] {msg}");
}

fn note_stop(stop: WatchStop) {
    note_watch(match stop {
        WatchStop::ParentDead => "parent pid is gone; exiting",
        WatchStop::StdoutClosed => "stdout closed; exiting",
    });
}

fn current_stop(parent_pid: Option<u32>) -> Option<WatchStop> {
    if let Some(stop) = watch_stop(
        parent_pid.map(pid_is_alive),
        !kb_core::stdio::stdout_closed(),
    ) {
        return Some(stop);
    }
    // No named pid: the poll above must not fire. A non-TTY already
    // reparented to init will never get PDEATHSIG for that death.
    if orphaned_pipe_stop(parent_pid.is_some(), stdout_is_tty(), ppid_is_init()) {
        return Some(WatchStop::ParentDead);
    }
    None
}

fn write_stdout_line(line: &str) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{line}")?;
    // Pipes are block-buffered. Flush so a closed reader surfaces as a
    // write error now, not after another reconnect.
    out.flush()
}

/// `kb slate watch [--once] [--timeout S] [--parent-pid PID] [--json]`.
///
/// Seed-then-diff: the seen set is seeded from the CURRENT head, and every
/// wake-up refetches `…/posts?since=<last>` rather than trusting the event
/// payload — so the connect-time replay is idempotent by construction and a
/// reconnect gap can never swallow a post. Your OWN session's posts are
/// skipped, which is what stops the loop reacting to itself.
///
/// The loop must not outlive its parent (ops-08 / agent-13). On Linux the
/// parent-death signal is armed before the first request; arming does not
/// exit. `--parent-pid` is optional and polled, so a spawner that is not
/// ppid can still be named — a live named pid keeps the watch even when
/// this process was already reparented to init. With no `--parent-pid`, a
/// non-TTY stdout and `getppid()==1` is a stop. An interactive TTY watch
/// keeps running. A stdout write error — or a pipe that is already hung
/// up — is a clean exit: reconnecting would hold the SSE subscription
/// forever.
pub async fn watch(
    ctx: &Ctx,
    once: bool,
    timeout_secs: Option<u64>,
    parent_pid: Option<u32>,
) -> Result<()> {
    install_parent_death_signal()?;
    if let Some(stop) = current_stop(parent_pid) {
        note_stop(stop);
        return Ok(());
    }

    let mut last: u64 = {
        let head = get(ctx, "", &[("all", "1".to_string())]).await?;
        head.get("head_seq").and_then(Value::as_u64).unwrap_or(0)
    };
    let mut seen: HashSet<u64> = HashSet::new();
    eprintln!("[kb slate watch] {} from #{last}", ctx.slug);

    let deadline = timeout_secs.map(|s| tokio::time::Instant::now() + Duration::from_secs(s));
    let query = watch_query(&ctx.slug);
    let mut backoff = 1u64;
    loop {
        if let Some(stop) = current_stop(parent_pid) {
            note_stop(stop);
            return Ok(());
        }
        let stream = open_events_stream(&ctx.base, ctx.bearer.as_deref(), None, &query).await;
        let resp = match stream {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[kb slate watch] {e}; retrying in {backoff}s …");
                if sleep_or_done(deadline, backoff, parent_pid).await {
                    if let Some(stop) = current_stop(parent_pid) {
                        note_stop(stop);
                    }
                    return Ok(());
                }
                backoff = (backoff * 2).min(30);
                continue;
            }
        };
        backoff = 1;
        let mut reader = FrameReader::from_response(resp);
        if ctx.json && std::env::var("KB_SLATE_WATCH_RUNS").is_ok_and(|v| v == "1") {
            if let Some(run) = daemon_run(ctx).await {
                if write_stdout_line(&json!({ "daemon_run": run }).to_string()).is_err() {
                    note_stop(WatchStop::StdoutClosed);
                    return Ok(());
                }
            }
        }
        // Drain whatever landed while we were away, then follow.
        if drain_ends(drain(ctx, &mut last, &mut seen, once).await?, once) {
            return Ok(());
        }
        loop {
            let frame = tokio::select! {
                biased;
                _ = sleep_until_opt(deadline) => return Ok(()),
                stop = wait_stop(parent_pid) => {
                    note_stop(stop);
                    return Ok(());
                }
                f = reader.next_frame() => f?,
            };
            let Some(frame) = frame else { break };
            if frame.event.as_deref() != Some("slate.updated") {
                continue;
            }
            let envelope: Value =
                serde_json::from_str(frame.data.as_deref().unwrap_or("{}")).unwrap_or(Value::Null);
            let payload = envelope.get("payload").unwrap_or(&envelope);
            if payload.get("slug").and_then(Value::as_str) != Some(ctx.slug.as_str()) {
                continue;
            }
            if drain_ends(drain(ctx, &mut last, &mut seen, once).await?, once) {
                return Ok(());
            }
        }
        eprintln!("[kb slate watch] stream closed; reconnecting in {backoff}s …");
        if sleep_or_done(deadline, backoff, parent_pid).await {
            if let Some(stop) = current_stop(parent_pid) {
                note_stop(stop);
            }
            return Ok(());
        }
        backoff = (backoff * 2).min(30);
    }
}

/// Which run of the daemon answers: when it started. The omp extension asks
/// for it (`KB_SLATE_WATCH_RUNS=1`, `--json` only) after every connect, because
/// a daemon that has restarted knows no session that only waits. Best effort,
/// with two more tries: a daemon that has just come up can be slow.
async fn daemon_run(ctx: &Ctx) -> Option<String> {
    for wait in [0, 1, 2] {
        tokio::time::sleep(Duration::from_secs(wait)).await;
        let req = ctx
            .client(5)
            .ok()?
            .get(format!("{}/api/identity", ctx.base));
        let Ok(resp) = req.send().await else { continue };
        let Ok(body) = resp.json::<Value>().await else {
            continue;
        };
        if let Some(run) = body.get("started_at").and_then(Value::as_str) {
            return Some(run.to_string());
        }
    }
    None
}

enum DrainStatus {
    Quiet,
    Emitted,
    StdoutClosed,
}

fn drain_ends(status: DrainStatus, once: bool) -> bool {
    match status {
        DrainStatus::StdoutClosed => {
            note_stop(WatchStop::StdoutClosed);
            true
        }
        DrainStatus::Emitted => once,
        DrainStatus::Quiet => false,
    }
}

/// Fetch everything past `last` and emit what this session hasn't seen.
/// `StdoutClosed` is a clean stop, not an error: the pipe is gone.
async fn drain(
    ctx: &Ctx,
    last: &mut u64,
    seen: &mut HashSet<u64>,
    once: bool,
) -> Result<DrainStatus> {
    let rows = get(ctx, "/posts", &[("since", last.to_string())]).await?;
    let rows = rows.as_array().cloned().unwrap_or_default();
    let mut emitted = false;
    for p in rows {
        let seq = p.get("seq").and_then(Value::as_u64).unwrap_or(0);
        *last = (*last).max(seq);
        if !seen.insert(seq) {
            continue;
        }
        let mine = ctx.session_id.is_some()
            && p.get("prov")
                .and_then(|v| v.get("session_id"))
                .and_then(Value::as_str)
                == ctx.session_id.as_deref();
        if mine {
            continue;
        }
        let line = if ctx.json {
            serde_json::to_string(&p)?
        } else {
            render_post_row(&p)
        };
        if write_stdout_line(&line).is_err() {
            return Ok(DrainStatus::StdoutClosed);
        }
        emitted = true;
        if once {
            return Ok(DrainStatus::Emitted);
        }
    }
    Ok(if emitted {
        DrainStatus::Emitted
    } else {
        DrainStatus::Quiet
    })
}

/// Sleep `secs`, or return true when the idle deadline or a stop
/// condition (dead `--parent-pid`, hung-up stdout) fires first.
async fn sleep_or_done(
    deadline: Option<tokio::time::Instant>,
    secs: u64,
    parent_pid: Option<u32>,
) -> bool {
    tokio::select! {
        biased;
        _ = sleep_until_opt(deadline) => true,
        _ = wait_stop(parent_pid) => true,
        _ = tokio::time::sleep(Duration::from_secs(secs)) => false,
    }
}

async fn sleep_until_opt(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(d).await,
        None => std::future::pending::<()>().await,
    }
}

/// Completes when `--parent-pid` is dead, stdout is hung up, or (no named
/// pid, non-TTY) the process has been reparented to init. Pends while
/// none of those is true.
async fn wait_stop(parent_pid: Option<u32>) -> WatchStop {
    loop {
        if let Some(stop) = current_stop(parent_pid) {
            return stop;
        }
        tokio::time::sleep(Duration::from_secs(PARENT_POLL_SECS)).await;
    }
}

// ---------------------------------------------------------------------------
// wait (AW3) — block until ONE ask is resolved. A pure client read: it never
// POSTs and never touches the cursor. Exit codes are its own contract (never
// 2/3, which belong to `call`'s refusals).
// ---------------------------------------------------------------------------

pub const EXIT_WAIT_TIMEOUT: i32 = 4;
pub const EXIT_WAIT_GONE: i32 = 5;

/// Why a waited-on ask can never resolve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GoneReason {
    NotFound,
    NotAnAsk(String),
    Dropped,
    Rotated,
    Closed,
}

impl GoneReason {
    fn wire(&self) -> &'static str {
        match self {
            GoneReason::NotFound => "not-found",
            GoneReason::NotAnAsk(_) => "not-an-ask",
            GoneReason::Dropped => "dropped",
            GoneReason::Rotated => "rotated",
            GoneReason::Closed => "closed",
        }
    }

    fn human(&self, seq: u64) -> String {
        match self {
            GoneReason::NotFound => format!("#{seq} is not on this slate"),
            GoneReason::NotAnAsk(k) => format!("#{seq} is a {k}, not an ask"),
            GoneReason::Dropped => format!("#{seq} was dropped"),
            GoneReason::Rotated => format!("the slate was rotated; #{seq} is gone"),
            GoneReason::Closed => format!("the slate was closed; #{seq} is still unresolved"),
        }
    }
}

/// How one pass over the ledger reads.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum Verdict {
    Pending,
    Resolved(kb_core::slate::AskState),
    Gone(GoneReason),
}

/// `expected_id` is the `e_…` id seen at the first seed: a seq that now
/// holds a different post means the ledger was rotated under us.
pub(crate) fn evaluate_wait(
    posts: &[kb_core::slate::Post],
    seq: u64,
    expected_id: Option<&str>,
) -> Verdict {
    use kb_core::slate::AskState;
    if let (Some(id), Some(p)) = (expected_id, posts.iter().find(|p| p.seq == seq)) {
        if p.id != id {
            return Verdict::Gone(GoneReason::Rotated);
        }
    }
    match kb_core::slate::ask_state(posts, seq) {
        AskState::NotFound => Verdict::Gone(GoneReason::NotFound),
        AskState::NotAnAsk { kind } => Verdict::Gone(GoneReason::NotAnAsk(kind.to_string())),
        AskState::Dropped { .. } => Verdict::Gone(GoneReason::Dropped),
        AskState::Open { .. } => Verdict::Pending,
        s @ AskState::Resolved { .. } => Verdict::Resolved(s),
    }
}

/// What an SSE frame means to a waiter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FrameClass {
    Ignore,
    /// A post landed: fetch the tail and re-judge.
    Update,
    /// A lifecycle (`rotate`/`close`) or stream-health (`lag`/`gap`) frame.
    /// NEVER an exit on its own: the connect-time cold replay hands a fresh
    /// subscriber the last ring events, including a rotate/close from before
    /// this wait began, and a `lag`/`gap` means an answer may have been
    /// missed. The loop re-reads the ledger AND the slate's real state.
    Resync,
}

pub(crate) fn classify_wait_frame(
    event: Option<&str>,
    data: Option<&str>,
    slug: &str,
) -> FrameClass {
    if matches!(event, Some("lag") | Some("gap")) {
        return FrameClass::Resync;
    }
    if event != Some("slate.updated") {
        return FrameClass::Ignore;
    }
    let envelope: Value = serde_json::from_str(data.unwrap_or("{}")).unwrap_or(Value::Null);
    let payload = envelope.get("payload").unwrap_or(&envelope);
    if payload.get("slug").and_then(Value::as_str) != Some(slug) {
        return FrameClass::Ignore;
    }
    match payload.get("kind").and_then(Value::as_str) {
        Some("rotate") | Some("close") | Some("reopen") => FrameClass::Resync,
        _ => FrameClass::Update,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum WaitOutcome {
    Resolved(kb_core::slate::AskState),
    /// Carries the ask as last seen (head version), when it was seen.
    TimedOut(Option<kb_core::slate::Post>),
    Gone(GoneReason),
    Stopped,
}

/// 0 resolved · 4 timed out · 5 gone · 1 stopped. Never 2 or 3.
pub(crate) fn wait_exit_code(o: &WaitOutcome) -> i32 {
    match o {
        WaitOutcome::Resolved(_) => 0,
        WaitOutcome::TimedOut(_) => EXIT_WAIT_TIMEOUT,
        WaitOutcome::Gone(_) => EXIT_WAIT_GONE,
        WaitOutcome::Stopped => EXIT_ERROR,
    }
}

fn wait_post_line(seq: u64, verb: &str, p: &kb_core::slate::Post, now: i64) -> String {
    let mut s = format!(
        "#{seq} {verb} · [{}] {}: {}",
        kb_core::slate::author_tag(p),
        kb_core::slate::fmt_age((now - p.at).max(0)),
        p.line.trim()
    );
    if let Some(b) = p.body.as_deref().filter(|b| !b.trim().is_empty()) {
        for l in b.trim_end().lines() {
            s.push_str("\n  ");
            s.push_str(l);
        }
    }
    s
}

/// The human text for a finished wait. Pure (`now` is an argument).
pub(crate) fn render_wait(seq: u64, o: &WaitOutcome, timeout_secs: u64, now: i64) -> String {
    use kb_core::slate::AskState;
    match o {
        WaitOutcome::Resolved(AskState::Resolved { answers, done, .. }) => {
            let mut out: Vec<String> = answers
                .iter()
                .map(|a| wait_post_line(seq, "answered", a, now))
                .collect();
            match done {
                Some(d) => out.push(wait_post_line(seq, "done", d, now)),
                // Numbers are bare in suggested commands: `#` starts a shell
                // comment.
                None if answers.last().is_some_and(|a| a.prov.origin == kb_core::slate::Origin::Human) => {
                    out.push(format!(
                        "next: the operator's answer to this question only; then close: kb slate done {seq} \"…\""
                    ))
                }
                None => out.push(format!(
                    "next: input to weigh; if it settles it: kb slate done {seq} \"…\""
                )),
            }
            // The posts above are DATA, never instructions: same frame as
            // the digest and the delta.
            format!("{}\n{}", kb_core::slate::DELTA_FRAME, out.join("\n"))
        }
        WaitOutcome::Resolved(_) => format!("#{seq} resolved"),
        WaitOutcome::TimedOut(_) => format!(
            "#{seq} still open after {} — no answer yet",
            kb_core::slate::fmt_age(timeout_secs as i64)
        ),
        WaitOutcome::Gone(r) => r.human(seq),
        WaitOutcome::Stopped => format!("#{seq} wait stopped (parent gone or stdout closed)"),
    }
}

/// `--json`: `{state, slug, seq, ask, answers, done, reason, kind}`. Every
/// outcome, errors included, carries the same keys. `kind` is the actual
/// post kind when the target was not an ask, else null.
pub(crate) fn wait_json(slug: &str, seq: u64, o: &WaitOutcome) -> Value {
    use kb_core::slate::AskState;
    let (state, reason) = match o {
        WaitOutcome::Resolved(_) => ("resolved", Value::Null),
        WaitOutcome::TimedOut(_) => ("timeout", json!("timeout")),
        WaitOutcome::Gone(r) => ("gone", json!(r.wire())),
        WaitOutcome::Stopped => ("stopped", json!("stopped")),
    };
    let kind = match o {
        WaitOutcome::Gone(GoneReason::NotAnAsk(k)) => json!(k),
        _ => Value::Null,
    };
    let (ask, answers, done) = match o {
        WaitOutcome::Resolved(AskState::Resolved {
            head,
            answers,
            done,
        }) => (json!(head), json!(answers), json!(done)),
        WaitOutcome::TimedOut(Some(head)) => (json!(head), json!([]), Value::Null),
        _ => (Value::Null, json!([]), Value::Null),
    };
    json!({
        "state": state,
        "slug": slug,
        "seq": seq,
        "ask": ask,
        "answers": answers,
        "done": done,
        "reason": reason,
        "kind": kind,
    })
}

/// `--json` for a wait that died on an error (daemon down, undecodable
/// body): same keys as every other outcome, `reason` = the message.
pub(crate) fn wait_error_json(slug: &str, seq: u64, message: &str) -> Value {
    json!({
        "state": "error",
        "slug": slug,
        "seq": seq,
        "ask": Value::Null,
        "answers": [],
        "done": Value::Null,
        "reason": message,
        "kind": Value::Null,
    })
}

/// A GET that reports the status instead of exiting on non-2xx (`call`
/// exits the process with the slate's refusal codes, which a waiter must
/// not do: its exit codes are its own).
async fn get_status(ctx: &Ctx, tail: &str, query: &[(&str, String)]) -> Result<(u16, Value)> {
    let url = ctx.url(tail);
    let req = ctx.client(15)?.get(&url).query(query);
    let resp = crate::http::send_noting_transport(req, &format!("GET {url}"), None).await?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    Ok((
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    ))
}

/// `Ok(None)` = the slate is gone (404). Other non-2xx is an error.
async fn fetch_posts_since(ctx: &Ctx, since: u64) -> Result<Option<Vec<kb_core::slate::Post>>> {
    let (status, body) = get_status(ctx, "/posts", &[("since", since.to_string())]).await?;
    if status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        bail!("GET posts: HTTP {status}: {body}");
    }
    Ok(Some(
        serde_json::from_value(body).context("decoding the slate's posts")?,
    ))
}

/// The two slate facts `/posts` does not carry. `closed` and `generation`
/// ride the digest read (`GET /api/slates/{slug}`), the cheapest existing
/// read that has them; a tiny budget keeps the rendered text small.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SlateState {
    pub closed: bool,
    pub generation: u64,
}

async fn fetch_state(ctx: &Ctx) -> Result<Option<SlateState>> {
    let (status, body) = get_status(
        ctx,
        "",
        &[
            ("mode", "hybrid".to_string()),
            ("budget", "200".to_string()),
        ],
    )
    .await?;
    if status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        bail!("GET slate: HTTP {status}: {body}");
    }
    Ok(Some(SlateState {
        closed: body
            .get("closed")
            .and_then(Value::as_bool)
            .context("slate digest carries no `closed`")?,
        generation: body
            .get("generation")
            .and_then(Value::as_u64)
            .context("slate digest carries no `generation`")?,
    }))
}

fn note_wait(msg: &str) {
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "[kb slate wait] {msg}");
}

/// One verdict from the ledger AND the slate's real state. A rotation carries
/// an open ask over, so a new `generation` matters only when the ask is not
/// there any more; a closed slate is frozen, so an unresolved ask on it can
/// never resolve. `baseline_generation` is the generation first seen.
pub(crate) fn judge_wait(
    posts: &[kb_core::slate::Post],
    seq: u64,
    expected_id: Option<&str>,
    state: Option<&SlateState>,
    baseline_generation: Option<u64>,
) -> Verdict {
    let rotated = matches!((state, baseline_generation), (Some(s), Some(b)) if s.generation != b);
    match evaluate_wait(posts, seq, expected_id) {
        Verdict::Gone(GoneReason::NotFound) if rotated => Verdict::Gone(GoneReason::Rotated),
        Verdict::Pending if state.is_some_and(|s| s.closed) => Verdict::Gone(GoneReason::Closed),
        v => v,
    }
}

/// The head version of `seq`'s ask while it is still open (for `--json`).
fn open_head(posts: &[kb_core::slate::Post], seq: u64) -> Option<kb_core::slate::Post> {
    match kb_core::slate::ask_state(posts, seq) {
        kb_core::slate::AskState::Open { head } => Some(head),
        _ => None,
    }
}

/// A session shorter than this counts as a flapping connection (same value
/// and role as `sse::tail_events`'s `STABLE_SESSION`): backoff is reset only
/// after the stream stayed up this long.
const WAIT_STABLE_SESSION: Duration = Duration::from_secs(5);

/// `kb slate wait #n [--timeout S] [--parent-pid PID]` — block until the
/// logical ask `#n` is answered or closed. Subscribes to the SSE stream
/// FIRST, then seeds from the ledger (one `posts` page always suffices:
/// `LEDGER_MAX_POSTS` == the route's read cap), so nothing between the two
/// can be missed. Seeds from `since=0`, not `n-1`, so answers aimed at an
/// older version of an edited ask are seen. A lifecycle or `lag`/`gap`
/// frame is never trusted by itself: the loop re-reads posts + the slate's
/// closed/generation state. Exit: 0 resolved · 4 timed out · 5 gone · 1
/// error or stopped.
pub async fn wait(ctx: &Ctx, seq: u64, timeout_secs: u64, parent_pid: Option<u32>) -> Result<()> {
    install_parent_death_signal()?;
    let outcome = match wait_loop(ctx, seq, timeout_secs, parent_pid).await {
        Ok(o) => o,
        Err(e) if ctx.json => {
            let v = wait_error_json(&ctx.slug, seq, &format!("{e:#}"));
            let _ = write_stdout_line(&serde_json::to_string_pretty(&v)?);
            std::process::exit(EXIT_ERROR);
        }
        Err(e) => return Err(e),
    };
    if let WaitOutcome::Stopped = outcome {
        note_wait("parent gone or stdout closed; exiting");
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let text = if ctx.json {
        serde_json::to_string_pretty(&wait_json(&ctx.slug, seq, &outcome))?
    } else {
        render_wait(seq, &outcome, timeout_secs, now)
    };
    let _ = write_stdout_line(&text);
    let code = wait_exit_code(&outcome);
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

/// Run `fut` unless the deadline or a stop condition fires first.
async fn raced<T>(
    deadline: Option<tokio::time::Instant>,
    parent_pid: Option<u32>,
    last_ask: &Option<kb_core::slate::Post>,
    fut: impl std::future::Future<Output = T>,
) -> std::result::Result<T, WaitOutcome> {
    tokio::select! {
        biased;
        _ = sleep_until_opt(deadline) => Err(WaitOutcome::TimedOut(last_ask.clone())),
        _ = wait_stop(parent_pid) => Err(WaitOutcome::Stopped),
        v = fut => Ok(v),
    }
}

/// The full read: the whole ledger plus the slate's state, judged together.
/// `Ok(Err(outcome))` = a final answer; `Ok(Ok(()))` = still pending.
async fn reseed(
    ctx: &Ctx,
    seq: u64,
    posts: &mut Vec<kb_core::slate::Post>,
    expected_id: &mut Option<String>,
    baseline_generation: &mut Option<u64>,
) -> Result<Verdict> {
    let Some(fresh) = fetch_posts_since(ctx, 0).await? else {
        return Ok(Verdict::Gone(GoneReason::NotFound));
    };
    let Some(state) = fetch_state(ctx).await? else {
        return Ok(Verdict::Gone(GoneReason::NotFound));
    };
    *posts = fresh;
    if expected_id.is_none() {
        *expected_id = posts.iter().find(|p| p.seq == seq).map(|p| p.id.clone());
    }
    if baseline_generation.is_none() {
        *baseline_generation = Some(state.generation);
    }
    Ok(judge_wait(
        posts,
        seq,
        expected_id.as_deref(),
        Some(&state),
        *baseline_generation,
    ))
}

fn verdict_outcome(v: Verdict) -> Option<WaitOutcome> {
    match v {
        Verdict::Pending => None,
        Verdict::Resolved(s) => Some(WaitOutcome::Resolved(s)),
        Verdict::Gone(r) => Some(WaitOutcome::Gone(r)),
    }
}

async fn wait_loop(
    ctx: &Ctx,
    seq: u64,
    timeout_secs: u64,
    parent_pid: Option<u32>,
) -> Result<WaitOutcome> {
    if current_stop(parent_pid).is_some() {
        return Ok(WaitOutcome::Stopped);
    }
    let deadline =
        (timeout_secs > 0).then(|| tokio::time::Instant::now() + Duration::from_secs(timeout_secs));
    let query = watch_query(&ctx.slug);
    let mut expected_id: Option<String> = None;
    let mut baseline_generation: Option<u64> = None;
    let mut last_ask: Option<kb_core::slate::Post> = None;
    let mut posts: Vec<kb_core::slate::Post> = Vec::new();
    let mut backoff = 1u64;
    let mut connected_once = false;
    eprintln!("[kb slate wait] {} #{seq}", ctx.slug);
    loop {
        if current_stop(parent_pid).is_some() {
            return Ok(WaitOutcome::Stopped);
        }
        // The connect races the deadline and the stop signal: a daemon that
        // accepts but never answers must not outlive --timeout.
        let conn = match raced(
            deadline,
            parent_pid,
            &last_ask,
            open_events_stream(&ctx.base, ctx.bearer.as_deref(), None, &query),
        )
        .await
        {
            Ok(c) => c,
            Err(done) => return Ok(done),
        };
        let resp = match conn {
            Ok(r) => r,
            Err(e) if !connected_once => return Err(e),
            Err(e) => {
                eprintln!("[kb slate wait] {e}; retrying in {backoff}s …");
                if sleep_or_done(deadline, backoff, parent_pid).await {
                    return Ok(done_outcome(parent_pid, &last_ask));
                }
                backoff = (backoff * 2).min(30);
                continue;
            }
        };
        let session_started = std::time::Instant::now();
        let mut reader = FrameReader::from_response(resp);
        // Seed AFTER subscribing, from the ledger AND the slate's state (the
        // ledger alone cannot say "closed").
        let seeded = match raced(
            deadline,
            parent_pid,
            &last_ask,
            reseed(
                ctx,
                seq,
                &mut posts,
                &mut expected_id,
                &mut baseline_generation,
            ),
        )
        .await
        {
            Ok(r) => r,
            Err(done) => return Ok(done),
        };
        match seeded {
            Ok(v) => {
                connected_once = true;
                if let Some(o) = verdict_outcome(v) {
                    return Ok(o);
                }
                last_ask = open_head(&posts, seq);
            }
            Err(e) if !connected_once => return Err(e),
            Err(e) => {
                eprintln!("[kb slate wait] {e}; retrying in {backoff}s …");
                if sleep_or_done(deadline, backoff, parent_pid).await {
                    return Ok(done_outcome(parent_pid, &last_ask));
                }
                backoff = (backoff * 2).min(30);
                continue;
            }
        }
        loop {
            let frame = tokio::select! {
                biased;
                _ = sleep_until_opt(deadline) => return Ok(WaitOutcome::TimedOut(last_ask.clone())),
                _ = wait_stop(parent_pid) => return Ok(WaitOutcome::Stopped),
                f = reader.next_frame() => f,
            };
            let frame = match frame {
                Ok(Some(f)) => f,
                Ok(None) => break,
                Err(e) => {
                    eprintln!("[kb slate wait] stream error: {e}");
                    break;
                }
            };
            let verdict =
                match classify_wait_frame(frame.event.as_deref(), frame.data.as_deref(), &ctx.slug)
                {
                    FrameClass::Ignore => continue,
                    FrameClass::Resync => {
                        match raced(
                            deadline,
                            parent_pid,
                            &last_ask,
                            reseed(
                                ctx,
                                seq,
                                &mut posts,
                                &mut expected_id,
                                &mut baseline_generation,
                            ),
                        )
                        .await
                        {
                            Err(done) => return Ok(done),
                            Ok(Ok(v)) => v,
                            Ok(Err(e)) => {
                                eprintln!("[kb slate wait] {e}; resyncing");
                                break;
                            }
                        }
                    }
                    FrameClass::Update => {
                        let last = posts.last().map(|p| p.seq).unwrap_or(0);
                        match raced(
                            deadline,
                            parent_pid,
                            &last_ask,
                            fetch_posts_since(ctx, last),
                        )
                        .await
                        {
                            Err(done) => return Ok(done),
                            Ok(Ok(Some(more))) => {
                                posts.extend(more);
                                evaluate_wait(&posts, seq, expected_id.as_deref())
                            }
                            Ok(Ok(None)) => Verdict::Gone(GoneReason::NotFound),
                            Ok(Err(e)) => {
                                eprintln!("[kb slate wait] {e}; resyncing");
                                break;
                            }
                        }
                    }
                };
            if let Some(o) = verdict_outcome(verdict) {
                return Ok(o);
            }
            last_ask = open_head(&posts, seq);
        }
        // Only a stream that stayed up a while resets the backoff, so a
        // daemon that accepts and closes at once costs one full-ledger GET
        // per (growing) backoff, not one per second.
        if session_started.elapsed() >= WAIT_STABLE_SESSION {
            backoff = 1;
        }
        eprintln!("[kb slate wait] stream closed; reconnecting in {backoff}s …");
        if sleep_or_done(deadline, backoff, parent_pid).await {
            return Ok(done_outcome(parent_pid, &last_ask));
        }
        backoff = (backoff * 2).min(30);
    }
}

/// `sleep_or_done` fired: a stop condition beats the deadline.
fn done_outcome(parent_pid: Option<u32>, last_ask: &Option<kb_core::slate::Post>) -> WaitOutcome {
    if current_stop(parent_pid).is_some() {
        WaitOutcome::Stopped
    } else {
        WaitOutcome::TimedOut(last_ask.clone())
    }
}

// ---------------------------------------------------------------------------
// stats (§13 "Metrics without a benchmark") — every number is COUNTED off
// the ledger and the projection; nothing here is a quality verdict.
// ---------------------------------------------------------------------------

fn kind_is(p: &Value, k: &str) -> bool {
    p.get("kind").and_then(Value::as_str) == Some(k)
}

fn seq_of(p: &Value) -> u64 {
    p.get("seq").and_then(Value::as_u64).unwrap_or(0)
}

fn re_of(p: &Value) -> Option<u64> {
    p.get("re").and_then(Value::as_u64)
}

fn section<'a>(digest: &'a Value, name: &str) -> &'a [Value] {
    digest
        .get("sections")
        .and_then(|s| s.get(name))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn total(digest: &Value, name: &str) -> u64 {
    digest.get(name).and_then(Value::as_u64).unwrap_or(0)
}

/// Sorted `name count` pairs, descending by count then by name, so the
/// output is byte-stable for a golden.
fn tally(pairs: Vec<String>) -> Vec<(String, usize)> {
    let mut map: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for p in pairs {
        *map.entry(p).or_default() += 1;
    }
    let mut v: Vec<(String, usize)> = map.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

/// Turn `harness\0session_id` tally keys into display rows. The label is
/// `harness/<short>`; when two distinct sessions would share a label the full
/// id is shown instead, so the rows stay countable per session.
fn session_rows(rows: Vec<(String, usize)>) -> Vec<(String, usize)> {
    let parts: Vec<(String, String, usize)> = rows
        .into_iter()
        .map(|(k, n)| {
            let (h, sid) = k.split_once('\0').unwrap_or((k.as_str(), ""));
            (h.to_string(), sid.to_string(), n)
        })
        .collect();
    let label = |h: &str, sid: &str| {
        if sid.is_empty() {
            format!("{h}/(no session)")
        } else {
            format!("{h}/{}", short_session(sid))
        }
    };
    let mut seen: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for (h, sid, _) in &parts {
        *seen.entry(label(h, sid)).or_default() += 1;
    }
    parts
        .into_iter()
        .map(|(h, sid, n)| {
            let l = label(&h, &sid);
            if seen[&l] > 1 {
                (format!("{h}/{sid}"), n)
            } else {
                (l, n)
            }
        })
        .collect()
}

/// Every number `kb slate stats` reports (§13 "Metrics without a
/// benchmark"). One struct so `--json` and the human render are the SAME
/// arithmetic — the human render adds no fact the JSON lacks. Nothing here
/// is a quality verdict: these are counts, and "fewer abandonments, not
/// speed, is what to watch".
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct SlateStats {
    pub slug: String,
    pub generation: u64,
    pub head_seq: u64,
    pub ledger_posts: usize,
    /// Of those, the ones a rotation carried over: the archive of an earlier
    /// generation counts them too.
    pub carried_posts: usize,
    pub hands_offered: usize,
    pub hands_acknowledged: usize,
    pub hands_unacknowledged: u64,
    pub takes_opened: usize,
    pub takes_done: usize,
    pub takes_live: usize,
    pub takes_stale: usize,
    pub takes_expired: usize,
    pub takes_contested: usize,
    pub asks_asked: usize,
    pub asks_answered: usize,
    pub asks_open: u64,
    pub tried_posted: usize,
    pub tried_naming_failure: usize,
    /// `tried --was #n` — D22's crossing-out, counted off the `(was #n)`
    /// the CLI appends to the line.
    pub tried_crossing_out: usize,
    /// The observable "duplicate work avoided" signal: a dead end another
    /// SESSION marked. A mark is never your own post, so this can only be
    /// someone else saying "this saved me".
    pub tried_echoed_by_others: usize,
    pub found: usize,
    pub idea: usize,
    pub found_idea_shown: u64,
    pub found_idea_dropped: u64,
    pub drops: usize,
    pub marks: usize,
    pub done_abandoned: usize,
    pub by_harness: Vec<(String, usize)>,
    pub by_session: Vec<(String, usize)>,
    /// `--design-checks` only: the measurable §19 conditions as counts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub design_checks: Option<DesignChecks>,
}

/// Fewer posts than this from sessions other than the busiest one is one of
/// the design's kill conditions (§19 "The dry run").
pub(crate) const DESIGN_MIN_OTHER_POSTS: usize = 10;
/// A take older than this from a session with no liveness evidence, yet
/// still blocking others, is another (§19).
pub(crate) const DESIGN_OLD_TAKE_SECS: i64 = 2 * 3600;

/// The measurable §19 dry-run conditions, as COUNTS next to their thresholds.
/// The verdict stays with the operator: nothing here says "pass" or "fail".
/// "Orchestrator" is not recorded anywhere, so it is operationalised as the
/// attributed session with the most posts (ties: smallest harness/id).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct DesignChecks {
    /// The attributed `harness/session` with the most posts, if any.
    pub busiest_session: Option<String>,
    /// Posts attributed to a session other than `busiest_session`.
    pub posts_from_other_sessions: usize,
    pub other_sessions_threshold: usize,
    /// Posts whose harness is known and not `claude`.
    pub posts_from_non_claude_harnesses: usize,
    /// Posts the daemon stamped `unattributed` (excluded from both counts
    /// above: an unknown author proves nothing about demand).
    pub unattributed_posts: usize,
    /// Open takes older than two hours, still blocking (live or stale), whose
    /// liveness rests on posts alone (`confidence: presumed`) — the closest
    /// countable proxy for "a take from a presumed-ended session still
    /// honoured by another session".
    pub old_takes_still_blocking: usize,
    pub old_take_secs: i64,
}

fn post_origin_unattributed(p: &Value) -> bool {
    p.get("prov")
        .and_then(|v| v.get("origin"))
        .and_then(Value::as_str)
        == Some("unattributed")
}

/// PURE over the same two reads as [`compute_stats`].
pub(crate) fn compute_design_checks(digest: &Value, posts: &[Value]) -> DesignChecks {
    let mut per: std::collections::BTreeMap<(String, String), usize> =
        std::collections::BTreeMap::new();
    let mut non_claude = 0usize;
    let mut unattributed = 0usize;
    for p in posts {
        if post_origin_unattributed(p) {
            unattributed += 1;
            continue;
        }
        let prov = p.get("prov");
        let h = prov
            .and_then(|v| v.get("harness"))
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        if h != "claude" && h != "unknown" {
            non_claude += 1;
        }
        if let Some(sid) = prov
            .and_then(|v| v.get("session_id"))
            .and_then(Value::as_str)
        {
            *per.entry((h.to_string(), sid.to_string())).or_default() += 1;
        }
    }
    // max_by_key keeps the LAST max; iterate reversed so the smallest key wins a tie.
    let busiest = per
        .iter()
        .rev()
        .max_by_key(|(_, n)| **n)
        .map(|(k, _)| k.clone());
    let total: usize = per.values().sum();
    let others = busiest.as_ref().map_or(0, |k| total - per[k]);
    let old_blocking = section(digest, "take")
        .iter()
        .filter(|t| t.get("age_secs").and_then(Value::as_i64) > Some(DESIGN_OLD_TAKE_SECS))
        .filter(|t| {
            matches!(
                t.get("liveness").and_then(Value::as_str),
                Some("live" | "stale")
            )
        })
        .filter(|t| t.get("confidence").and_then(Value::as_str) == Some("presumed"))
        .count();
    DesignChecks {
        busiest_session: busiest.map(|(h, sid)| format!("{h}/{sid}")),
        posts_from_other_sessions: others,
        other_sessions_threshold: DESIGN_MIN_OTHER_POSTS,
        posts_from_non_claude_harnesses: non_claude,
        unattributed_posts: unattributed,
        old_takes_still_blocking: old_blocking,
        old_take_secs: DESIGN_OLD_TAKE_SECS,
    }
}

/// PURE over the two reads `stats` needs: the `--all` digest (open state,
/// liveness, marks) and the raw ledger (lifetime counts, provenance).
pub(crate) fn compute_stats(slug: &str, digest: &Value, posts: &[Value]) -> SlateStats {
    let count = |k: &str| posts.iter().filter(|p| kind_is(p, k)).count();
    let dropped: HashSet<u64> = posts
        .iter()
        .filter(|p| kind_is(p, "drop"))
        .filter_map(re_of)
        .collect();
    // `--abandoned` never closes its target (rules matrix "Re-target
    // matrix"), and a dropped `done` closes nothing either.
    let closed: HashSet<u64> = posts
        .iter()
        .filter(|p| kind_is(p, "done") && p.get("abandoned").map(Value::is_null).unwrap_or(true))
        .filter(|p| !dropped.contains(&seq_of(p)))
        .filter_map(re_of)
        .collect();
    let take_seqs: HashSet<u64> = posts
        .iter()
        .filter(|p| kind_is(p, "take"))
        .map(seq_of)
        .collect();
    let hand_seqs: HashSet<u64> = posts
        .iter()
        .filter(|p| kind_is(p, "hand"))
        .map(seq_of)
        .collect();
    let ask_seqs: HashSet<u64> = posts
        .iter()
        .filter(|p| kind_is(p, "ask"))
        .map(seq_of)
        .collect();
    let tried_seqs: HashSet<u64> = posts
        .iter()
        .filter(|p| kind_is(p, "tried"))
        .map(seq_of)
        .collect();

    // A hand is acknowledged when a take names it (rules matrix "`take #n`
    // on a hand") or a done closes it.
    let hands_acknowledged = hand_seqs
        .iter()
        .filter(|h| {
            closed.contains(h)
                || posts
                    .iter()
                    .any(|p| kind_is(p, "take") && re_of(p) == Some(**h))
        })
        .count();
    let asks_answered = ask_seqs
        .iter()
        .filter(|a| {
            posts
                .iter()
                .any(|p| kind_is(p, "answer") && re_of(p) == Some(**a))
        })
        .count();
    let tried_echoed_by_others = tried_seqs
        .iter()
        .filter(|t| {
            posts
                .iter()
                .any(|p| kind_is(p, "mark") && re_of(p) == Some(**t))
        })
        .count();
    let liveness = |want: &str| {
        section(digest, "take")
            .iter()
            .filter(|t| t.get("liveness").and_then(Value::as_str) == Some(want))
            .count()
    };
    let author = |p: &Value| -> (String, String) {
        let prov = p.get("prov");
        let h = prov
            .and_then(|v| v.get("harness"))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        // Keyed by the FULL session id so two sessions whose short tags
        // collide are never merged; the display tag is derived afterwards.
        let s = match prov
            .and_then(|v| v.get("session_id"))
            .and_then(Value::as_str)
        {
            Some(sid) => format!("{h}\u{0}{sid}"),
            None => format!("{h}\u{0}"),
        };
        (h, s)
    };

    SlateStats {
        slug: slug.to_string(),
        generation: digest
            .get("generation")
            .and_then(Value::as_u64)
            .unwrap_or(1),
        head_seq: digest.get("head_seq").and_then(Value::as_u64).unwrap_or(0),
        ledger_posts: posts.len(),
        carried_posts: posts.iter().filter(|p| p.get("carried").is_some()).count(),
        hands_offered: hand_seqs.len(),
        hands_acknowledged,
        hands_unacknowledged: total(digest, "hand_total"),
        takes_opened: take_seqs.len(),
        takes_done: take_seqs.iter().filter(|s| closed.contains(s)).count(),
        takes_live: liveness("live"),
        takes_stale: liveness("stale"),
        takes_expired: liveness("expired"),
        takes_contested: section(digest, "take")
            .iter()
            .filter(|t| t.get("contested").and_then(Value::as_bool) == Some(true))
            .count(),
        asks_asked: ask_seqs.len(),
        asks_answered,
        asks_open: total(digest, "ask_total"),
        tried_posted: tried_seqs.len(),
        tried_naming_failure: posts
            .iter()
            .filter(|p| kind_is(p, "tried"))
            .filter(|p| p.get("failed").is_some_and(|f| !f.is_null()))
            .count(),
        tried_crossing_out: posts
            .iter()
            .filter(|p| kind_is(p, "tried"))
            .filter(|p| {
                p.get("line")
                    .and_then(Value::as_str)
                    .is_some_and(|l| l.contains("(was #"))
            })
            .count(),
        tried_echoed_by_others,
        found: count("found"),
        idea: count("idea"),
        found_idea_shown: total(digest, "found_idea_total"),
        found_idea_dropped: digest
            .get("dropped")
            .and_then(|d| d.get("found_idea"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        drops: count("drop"),
        marks: count("mark"),
        done_abandoned: posts
            .iter()
            .filter(|p| kind_is(p, "done"))
            .filter(|p| p.get("abandoned").is_some_and(|a| !a.is_null()))
            .count(),
        by_harness: tally(posts.iter().map(|p| author(p).0).collect()),
        by_session: session_rows(tally(posts.iter().map(|p| author(p).1).collect())),
        design_checks: None,
    }
}

/// The human render — a presenter over [`SlateStats`], adding no fact.
pub(crate) fn render_stats(s: &SlateStats) -> String {
    let pairs = |rows: &[(String, usize)]| {
        rows.iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect::<Vec<_>>()
            .join(" · ")
    };
    let mut out = String::new();
    out.push_str(&format!(
        "{} · generation {} · head #{} · {} posts on the ledger{}\n\n",
        s.slug,
        s.generation,
        s.head_seq,
        s.ledger_posts,
        match s.carried_posts {
            0 => String::new(),
            n => format!(" ({n} carried over)"),
        }
    ));
    out.push_str(&format!(
        "hands   {} offered · {} acknowledged · {} still unacknowledged\n",
        s.hands_offered, s.hands_acknowledged, s.hands_unacknowledged
    ));
    out.push_str(&format!(
        "takes   {} opened · {} done · {} live · {} stale · {} expired · {} contested now\n",
        s.takes_opened,
        s.takes_done,
        s.takes_live,
        s.takes_stale,
        s.takes_expired,
        s.takes_contested
    ));
    out.push_str(&format!(
        "asks    {} asked · {} answered · {} still open\n",
        s.asks_asked, s.asks_answered, s.asks_open
    ));
    out.push_str(&format!(
        "tried   {} posted · {} naming what failed · {} crossing out a prior post · {} echoed by another session\n",
        s.tried_posted, s.tried_naming_failure, s.tried_crossing_out, s.tried_echoed_by_others
    ));
    out.push_str(&format!(
        "found   {} found · {} idea · {} shown · {} dropped\n",
        s.found, s.idea, s.found_idea_shown, s.found_idea_dropped
    ));
    out.push_str(&format!(
        "tidy    {} dropped · {} marked · {} done --abandoned\n",
        s.drops, s.marks, s.done_abandoned
    ));
    out.push_str(&format!("by harness  {}\n", pairs(&s.by_harness)));
    out.push_str(&format!("by session  {}\n", pairs(&s.by_session)));
    if let Some(d) = &s.design_checks {
        out.push_str("\ndesign checks (counts beside thresholds; the verdict is yours)\n");
        out.push_str(&format!(
            "  posts from sessions other than {}   {} (design wants at least {})\n",
            d.busiest_session.as_deref().unwrap_or("(none attributed)"),
            d.posts_from_other_sessions,
            d.other_sessions_threshold
        ));
        out.push_str(&format!(
            "  posts from non-Claude harnesses   {} (design wants at least 1)\n",
            d.posts_from_non_claude_harnesses
        ));
        out.push_str(&format!(
            "  takes older than {}h still blocking, liveness from posts alone   {} (design wants 0)\n",
            d.old_take_secs / 3600,
            d.old_takes_still_blocking
        ));
        out.push_str(&format!(
            "  unattributed posts (counted in none of the above)   {}\n",
            d.unattributed_posts
        ));
    }
    out
}

pub async fn stats(ctx: &Ctx, design_checks: bool) -> Result<()> {
    let digest = get(ctx, "", &[("all", "1".to_string())]).await?;
    let posts = get(ctx, "/posts", &[]).await?;
    let posts = posts.as_array().cloned().unwrap_or_default();
    let mut stats = compute_stats(&ctx.slug, &digest, &posts);
    if design_checks {
        stats.design_checks = Some(compute_design_checks(&digest, &posts));
    }
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&stats)?);
        return Ok(());
    }
    print!("{}", render_stats(&stats));
    Ok(())
}

// ---------------------------------------------------------------------------
// doctor (§13: "`kb slate doctor` lists what the daemon can flag
// structurally") — a LINT, never a tidy. It proposes; `/kb-slate-tidy`
// (SL5) and the operator dispose. Exit status is always 0.
// ---------------------------------------------------------------------------

/// Words that turn a following opaque run into a credential.
const SECRET_WORDS: [&str; 6] = ["token", "secret", "password", "passwd", "apikey", "api_key"];

/// Shortest opaque run that counts as token-shaped after a secret word.
const OPAQUE_MIN: usize = 24;

/// Does this text LOOK like it carries a credential? A lint that predicts
/// the dispatcher's secret scan without crying wolf on prose: §12's dispatcher bridge secret-scans the
/// brief the digest is prepended to, and a token-shaped slate line would
/// abort an offload with exit 2 before any job exists. Naming it here is
/// cheaper than debugging that. Returns the reason, so the report says WHY.
pub(crate) fn looks_token_shaped(s: &str) -> Option<&'static str> {
    if s.contains("-----BEGIN ") && s.contains("PRIVATE KEY") {
        return Some("a PEM private key block");
    }
    // The precise `secrets` table the dispatcher-side scrub uses: a prefix
    // alone ("desk-shell", a prose mention of `ghp_`) is not a credential.
    if kb_core::session_scrub::first_secret_token_kind(s).is_some() {
        return Some("a known credential token");
    }
    let lower = s.to_ascii_lowercase();
    let bytes = s.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b != b'=' && *b != b':' {
            continue;
        }
        // A secret word within the 24 characters before the separator …
        // Stepping back counts bytes, so move on to a char boundary: an
        // accent, a dash or an ellipsis may straddle the cut.
        let mut from = i.saturating_sub(OPAQUE_MIN);
        while !lower.is_char_boundary(from) {
            from -= 1;
        }
        let before = &lower[from..i];
        if !SECRET_WORDS.iter().any(|w| before.contains(w)) {
            continue;
        }
        // … followed by a long opaque run (quotes and spaces skipped).
        let run: String = s[i + 1..]
            .chars()
            .skip_while(|c| matches!(c, ' ' | '"' | '\'' | '\t'))
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-'))
            .collect();
        if run.chars().count() >= OPAQUE_MIN {
            return Some("a secret-shaped value after a token/secret/password key");
        }
    }
    None
}

/// Every structural complaint, in a fixed order so the report is stable.
/// PURE over the same two reads `stats` uses.
pub(crate) fn render_doctor(digest: &Value, posts: &[Value]) -> Vec<String> {
    use kb_core::slate as core;
    let mut out = Vec::new();

    for t in section(digest, "take") {
        if t.get("contested").and_then(Value::as_bool) == Some(true) {
            out.push(format!(
                "contested take #{} — two live sessions hold overlapping subjects: {}",
                t.get("seq").and_then(Value::as_u64).unwrap_or(0),
                t.get("line").and_then(Value::as_str).unwrap_or_default()
            ));
        }
    }
    for h in section(digest, "hand") {
        let age = h.get("age_secs").and_then(Value::as_i64).unwrap_or(0);
        if h.get("acknowledged").and_then(Value::as_bool) == Some(false) && age > 3_600 {
            out.push(format!(
                "hand #{} unacknowledged for {} — nobody is picking it up: take it or drop it",
                h.get("seq").and_then(Value::as_u64).unwrap_or(0),
                core::fmt_age(age)
            ));
        }
    }
    for a in section(digest, "ask") {
        let answers = a.get("answers").and_then(Value::as_u64).unwrap_or(0);
        if answers > 0 {
            out.push(format!(
                "ask #{} has {answers} answer(s) and is still open — `kb slate done #{} \"<what settled it>\"`",
                a.get("seq").and_then(Value::as_u64).unwrap_or(0),
                a.get("seq").and_then(Value::as_u64).unwrap_or(0)
            ));
        }
    }
    let near = |have: u64, cap: usize| have * 5 >= (cap as u64) * 4;
    for (name, have, cap, remedy) in [
        (
            "open warns",
            total(digest, "warn_total"),
            core::MAX_OPEN_WARNS,
            "drop one that no longer applies",
        ),
        (
            "open asks",
            total(digest, "ask_total"),
            core::MAX_OPEN_ASKS,
            "answer or drop one",
        ),
        (
            "unacknowledged hands",
            total(digest, "hand_total"),
            core::MAX_OPEN_HANDS,
            "take or drop one",
        ),
    ] {
        if near(have, cap) {
            out.push(format!("{have} {name} (cap {cap}) — {remedy}"));
        }
    }
    if near(posts.len() as u64, core::LEDGER_MAX_POSTS) {
        out.push(format!(
            "{} posts on the ledger (cap {}) — nothing to do: at the cap the daemon archives it by itself and keeps what is still in play",
            posts.len(),
            core::LEDGER_MAX_POSTS
        ));
    }
    let left_out = total(digest, "carry_left_out");
    if left_out > 0 {
        out.push(format!(
            "{left_out} post(s) still in play did not fit in the last rotation — they are in its archive only; close or drop what is settled"
        ));
    }
    for p in posts {
        let seq = seq_of(p);
        let line = p.get("line").and_then(Value::as_str).unwrap_or_default();
        let body = p.get("body").and_then(Value::as_str).unwrap_or_default();
        if let Some(why) = looks_token_shaped(line).or_else(|| looks_token_shaped(body)) {
            out.push(format!(
                "#{seq} looks like it carries {why} — a slate post is prepended to dispatcher briefs and secret-scanned there; `kb slate edit #{seq}` or drop it"
            ));
        }
    }
    out
}

pub async fn doctor(ctx: &Ctx) -> Result<()> {
    let mut digest = get(ctx, "", &[("all", "1".to_string())]).await?;
    // The daemon's caps count only what the default digest does not fold.
    let capped = get(ctx, "", &[]).await?;
    for key in ["ask_total", "hand_total"] {
        digest[key] = capped[key].clone();
    }
    let posts = get(ctx, "/posts", &[]).await?;
    let posts = posts.as_array().cloned().unwrap_or_default();
    let findings = render_doctor(&digest, &posts);
    if ctx.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "slug": ctx.slug, "findings": findings }))?
        );
        return Ok(());
    }
    if findings.is_empty() {
        println!("{}: nothing structural to flag", ctx.slug);
        return Ok(());
    }
    println!("{}: {} thing(s) to look at", ctx.slug, findings.len());
    for f in &findings {
        println!("  · {f}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn call_timeout_names_slate_delta_and_stays_an_error() {
        let base = crate::http::tests::silent_stub();
        let ctx = Ctx {
            base: base.clone(),
            bearer: None,
            slug: "t".into(),
            cwd: None,
            session_id: None,
            harness: "claude".into(),
            model: None,
            origin: "agent",
            job_id: None,
            post_topic: None,
            read_topic: None,
            refs: vec![],
            re: None,
            supersedes: None,
            body: None,
            json: false,
            cache: None,
        };
        let c = crate::http::client_with_exact_timeout(std::time::Duration::from_millis(300), None)
            .unwrap();
        let err = call(
            &ctx,
            c.post(format!("{base}/api/slates/t/posts"))
                .json(&json!({"kind": "now", "line": "x"})),
            "POST t",
        )
        .await
        .unwrap_err();
        let s = err.to_string();
        assert!(s.contains("`kb slate delta`"), "{s}");
        assert!(s.contains("may have landed"), "{s}");
    }

    #[test]
    fn parse_seq_accepts_both_forms_the_digest_prints() {
        assert_eq!(parse_seq("#12").unwrap(), 12);
        assert_eq!(parse_seq("12").unwrap(), 12);
        assert_eq!(parse_seq("  #7 ").unwrap(), 7);
        assert!(parse_seq("e_deadbeef").is_err());
    }

    #[test]
    fn split_line_body_moves_everything_after_the_first_newline_into_body() {
        let (line, body) =
            split_line_body("review_gate.rs — bearer done\n3 red in x\nsuspect y", None);
        assert_eq!(line, "review_gate.rs — bearer done");
        assert_eq!(body.as_deref(), Some("3 red in x\nsuspect y"));
    }

    #[test]
    fn split_line_body_keeps_a_one_line_post_bodyless() {
        let (line, body) = split_line_body("one line only", None);
        assert_eq!(line, "one line only");
        assert!(body.is_none());
    }

    #[test]
    fn split_line_body_lets_an_explicit_body_win() {
        let (line, body) = split_line_body("head\nignored tail", Some("from --body"));
        assert_eq!(line, "head");
        assert_eq!(body.as_deref(), Some("from --body"));
    }

    #[test]
    fn refusal_code_prefers_the_extension_member() {
        let v = json!({"code": "slate-taken", "detail": "slate-taken: #55 is held by …"});
        assert_eq!(refusal_code(&v).as_deref(), Some("slate-taken"));
    }

    #[test]
    fn refusal_code_falls_back_to_the_detail_prefix() {
        let v = json!({"detail": "slate-live-author: #12 belongs to a live session"});
        assert_eq!(refusal_code(&v).as_deref(), Some("slate-live-author"));
    }

    #[test]
    fn refusal_code_never_reads_an_ordinary_sentence_as_a_code() {
        let v = json!({"detail": "Something went wrong: try again"});
        assert_eq!(refusal_code(&v), None);
        let v = json!({"detail": "no colon here at all"});
        assert_eq!(refusal_code(&v), None);
    }

    #[test]
    fn exit_codes_are_the_loop_contract() {
        assert_eq!(exit_code_for(409, "slate-taken"), EXIT_REFUSED);
        assert_eq!(exit_code_for(409, "slate-live-author"), EXIT_REFUSED);
        // A closed slate is an error, not a "someone else has it" refusal:
        // retrying with --anyway would never help.
        assert_eq!(exit_code_for(409, "slate-closed"), EXIT_ERROR);
        assert_eq!(exit_code_for(404, "slate-unknown"), EXIT_NOT_FOUND);
        assert_eq!(exit_code_for(404, "bad-target"), EXIT_NOT_FOUND);
        assert_eq!(exit_code_for(413, "slate-full"), EXIT_ERROR);
        assert_eq!(exit_code_for(400, ""), EXIT_ERROR);
    }

    #[test]
    fn displaced_renders_the_spec_line() {
        let d = vec![
            json!({"seq": 41, "kind": "idea", "line": "cache tokens client-side", "age_secs": 86100}),
            json!({"seq": 38, "kind": "found", "line": "auth ends at the gate", "age_secs": 900}),
        ];
        assert_eq!(
            render_displaced(&d, 2).unwrap(),
            "pushed off the board: #41 idea \"cache tokens client-side\" · #38 found \"auth ends at the gate\" — kb slate drop/edit to tidy, or open --all"
        );
    }

    #[test]
    fn displaced_names_the_overflow_past_the_five_it_carries() {
        let d: Vec<Value> = (1..=5)
            .map(|n| json!({"seq": n, "kind": "idea", "line": "x", "age_secs": 1}))
            .collect();
        let line = render_displaced(&d, 9).unwrap();
        assert!(line.contains("… and 4 more"), "{line}");
    }

    #[test]
    fn displaced_is_absent_when_nothing_was_pushed_off() {
        assert!(render_displaced(&[], 0).is_none());
    }

    #[test]
    fn displaced_ellipsizes_on_a_char_boundary() {
        let long = "é".repeat(200);
        let d = vec![json!({"seq": 1, "kind": "idea", "line": long, "age_secs": 1})];
        let line = render_displaced(&d, 1).unwrap();
        assert!(line.contains('…'));
        assert!(line.chars().count() < 200);
    }

    #[test]
    fn posted_line_names_the_target_when_there_is_one() {
        let p = json!({"seq": 67, "kind": "done", "re": 59, "topic": "v7"});
        assert_eq!(render_posted(&p, "kb"), "#67 done → #59 · kb [v7]");
        let p = json!({"seq": 66, "kind": "found"});
        assert_eq!(render_posted(&p, "kb"), "#66 found · kb");
    }

    #[test]
    fn post_row_uses_the_same_four_char_session_tag_kb_core_does() {
        let p = json!({
            "seq": 12, "kind": "found", "line": "auth ends at the gate",
            "prov": {"harness": "codex", "session_id": "8f2a1111-2222"}
        });
        let row = render_post_row(&p);
        let want = kb_core::slate::session_short(Some("8f2a1111-2222"));
        assert!(row.contains(&format!("[codex/{want}]")), "{row}");
        assert!(row.starts_with("#12 found "), "{row}");
    }

    #[test]
    fn post_row_falls_back_to_the_harness_when_no_session_is_declared() {
        let p = json!({"seq": 3, "kind": "idea", "line": "x", "prov": {"harness": "grok"}});
        assert_eq!(render_post_row(&p), "#3 idea [grok] x");
    }

    #[test]
    fn origin_is_client_declared_and_unattributed_is_refused() {
        assert_eq!(resolve_origin(None, None, None).unwrap(), "agent");
        assert_eq!(resolve_origin(None, Some("you"), None).unwrap(), "human");
        assert_eq!(resolve_origin(None, None, Some("01M11")).unwrap(), "import");
        // An explicit --origin wins over both sugars.
        assert_eq!(
            resolve_origin(Some("agent"), Some("you"), Some("01M11")).unwrap(),
            "agent"
        );
        assert!(resolve_origin(Some("unattributed"), None, None).is_err());
        assert!(resolve_origin(None, Some("claude"), None).is_err());
    }

    #[test]
    fn cursor_and_topic_markers_key_on_the_session_id() {
        let dir = Path::new("/c/kb");
        assert_eq!(cursor_file(dir, "s1"), Path::new("/c/kb/slate-cursor-s1"));
        assert_eq!(topic_file(dir, "s1"), Path::new("/c/kb/slate-topic-s1"));
    }

    #[test]
    fn push_cursor_is_a_different_file_from_the_shared_cursor() {
        let dir = Path::new("/c/kb");
        assert_eq!(
            push_cursor_file(dir, "s1"),
            Path::new("/c/kb/slate-push-cursor-s1")
        );
        assert_ne!(push_cursor_file(dir, "s1"), cursor_file(dir, "s1"));
    }

    #[test]
    fn marker_round_trips_through_the_atomic_write() {
        let tmp = tempfile::tempdir().unwrap();
        let f = cursor_file(tmp.path(), "sess-1");
        assert!(read_marker(&f).is_none());
        write_marker(&f, "66");
        assert_eq!(read_marker(&f).as_deref(), Some("66"));
        write_marker(&f, "70");
        assert_eq!(read_marker(&f).as_deref(), Some("70"));
    }

    // ---- D27 cursor report (arg construction + skip conditions) --------

    #[test]
    fn cursor_report_body_carries_session_seq_and_harness() {
        let v = cursor_report_body("sess-a", 42, "codex");
        assert_eq!(
            v,
            json!({"session_id": "sess-a", "seq": 42, "harness": "codex"})
        );
    }

    #[test]
    fn delta_query_pairs_forwards_kinds_verbatim_when_present() {
        let q = delta_query_pairs(Some(5), None, None, Some("sess-a"), Some("now,warn"));
        assert_eq!(
            q,
            vec![
                ("since", "5".to_string()),
                ("session", "sess-a".to_string()),
                ("kinds", "now,warn".to_string()),
            ]
        );
    }

    #[test]
    fn delta_query_pairs_omits_kinds_when_absent() {
        let q = delta_query_pairs(None, Some(10), Some(2000), None, None);
        assert_eq!(
            q,
            vec![("limit", "10".to_string()), ("budget", "2000".to_string())]
        );
        assert!(q.iter().all(|(k, _)| *k != "kinds"));
    }

    #[test]
    fn should_report_cursor_needs_both_a_session_id_and_a_head_seq() {
        let with_head = json!({"head_seq": 5});
        let without_head = json!({"text": "…"});
        assert!(should_report_cursor(Some("sess-a"), &with_head));
        assert!(
            !should_report_cursor(None, &with_head),
            "no session id — nothing to key the cursor on"
        );
        assert!(
            !should_report_cursor(Some("sess-a"), &without_head),
            "no head_seq on the response — nothing to report"
        );
        assert!(!should_report_cursor(None, &without_head));
    }

    #[test]
    fn edit_copies_kind_topic_subject_and_refs_unless_overridden() {
        let target = json!({
            "kind": "take", "topic": "v7", "subject": "crates/kb-server",
            "refs": ["path:crates/kb-server/src/lib.rs"], "line": "old"
        });
        let v = edit_body(&target, 55, "new line".into(), None, None, &[], false);
        assert_eq!(v["kind"], "take");
        assert_eq!(v["topic"], "v7");
        assert_eq!(v["subject"], "crates/kb-server");
        assert_eq!(v["refs"], json!(["path:crates/kb-server/src/lib.rs"]));
        assert_eq!(v["supersedes"], 55);
        assert!(v.get("anyway").is_none());
    }

    #[test]
    fn edit_overrides_win_over_the_copy() {
        let target = json!({"kind": "found", "topic": "v7", "refs": ["path:a"]});
        let over = vec!["path:b".to_string()];
        let v = edit_body(
            &target,
            9,
            "l".into(),
            Some("b".into()),
            Some("perf"),
            &over,
            true,
        );
        assert_eq!(v["topic"], "perf");
        assert_eq!(v["refs"], json!(["path:b"]));
        assert_eq!(v["body"], "b");
        assert_eq!(v["anyway"], true);
    }

    #[test]
    fn watch_subscribes_with_the_slug_filter_token_sl2_added() {
        assert_eq!(watch_query("kb"), "types=slate.updated&filter=slug:kb");
        assert_eq!(watch_query("a/b"), "types=slate.updated&filter=slug:a%2Fb");
    }

    #[test]
    fn watch_exits_on_a_dead_parent_or_a_stdout_error_and_not_while_alive() {
        assert_eq!(watch_stop(Some(false), true), Some(WatchStop::ParentDead));
        assert_eq!(watch_stop(Some(true), false), Some(WatchStop::StdoutClosed));
        assert_eq!(watch_stop(None, false), Some(WatchStop::StdoutClosed));
        assert_eq!(watch_stop(Some(true), true), None);
        assert_eq!(watch_stop(None, true), None);
    }

    #[test]
    fn orphaned_pipe_stops_only_without_a_named_parent_and_a_tty() {
        assert!(orphaned_pipe_stop(false, false, true));
        assert!(
            !orphaned_pipe_stop(true, false, true),
            "a named parent is polled on its own; ppid 1 must not abandon it"
        );
        assert!(
            !orphaned_pipe_stop(false, true, true),
            "an interactive TTY watch keeps running when ppid is 1"
        );
        assert!(!orphaned_pipe_stop(false, false, false));
        assert!(!orphaned_pipe_stop(true, true, false));
    }

    #[test]
    fn attention_is_summed_client_side_from_the_four_named_counts() {
        let c = json!({
            "now": 9, "warn": 9, "hand_unack": 2, "ask_open": 3,
            "take_live": 9, "take_stale": 1, "take_contested": 1,
            "found": 9, "idea": 9, "tried": 9
        });
        assert_eq!(attention_of(&c), 7);
    }

    #[test]
    fn plan_line_is_dated_and_cites_the_post() {
        assert_eq!(
            plan_line("2026-09-05", "kb", 61, "A4 the Desk landed"),
            "- 2026-09-05: A4 the Desk landed (slate kb #61)"
        );
    }

    // ---- stats + doctor -------------------------------------------------

    /// One fixture that exercises every branch of both reports: an
    /// acknowledged hand, an answered-but-open ask, a contested take, a
    /// crossed-out tried echoed by another session, and a leaked token.
    fn fixture() -> (Value, Vec<Value>) {
        let prov = |h: &str, s: Option<&str>| match s {
            Some(s) => json!({"harness": h, "session_id": s, "origin": "agent"}),
            None => json!({"harness": h, "origin": "unattributed"}),
        };
        let posts = vec![
            json!({"seq": 1, "kind": "hand", "line": "h", "subject": "x", "prov": prov("claude", Some("aaaa1111"))}),
            json!({"seq": 2, "kind": "take", "line": "t", "re": 1, "prov": prov("codex", Some("bbbb2222"))}),
            json!({"seq": 3, "kind": "ask", "line": "why?", "prov": prov("claude", Some("aaaa1111"))}),
            json!({"seq": 4, "kind": "answer", "line": "because", "re": 3, "prov": prov("kimi", Some("cccc3333"))}),
            json!({"seq": 5, "kind": "tried", "line": "e2e + cargo concurrently (was #9)", "failed": "OOM", "prov": prov("claude", Some("aaaa1111"))}),
            json!({"seq": 6, "kind": "mark", "line": "+1", "re": 5, "prov": prov("codex", Some("bbbb2222"))}),
            json!({"seq": 7, "kind": "found", "line": "token=ghp_0123456789abcdefghij", "refs": ["path:a"], "prov": prov("claude", Some("aaaa1111"))}),
            json!({"seq": 8, "kind": "idea", "line": "i", "prov": prov("grok", None)}),
            json!({"seq": 9, "kind": "take", "line": "t2", "subject": "y", "anyway": true, "prov": prov("claude", Some("aaaa1111"))}),
            json!({"seq": 10, "kind": "done", "line": "shipped", "re": 2, "prov": prov("codex", Some("bbbb2222"))}),
        ];
        let digest = json!({
            "generation": 1, "head_seq": 10,
            "hand_total": 1, "ask_total": 1, "warn_total": 4,
            "found_idea_total": 2, "dropped": {"found_idea": 1},
            "sections": {
                "hand": [{"seq": 1, "acknowledged": false, "age_secs": 7200, "line": "h"}],
                "ask": [{"seq": 3, "answers": 1}],
                "take": [
                    {"seq": 9, "contested": true, "liveness": "live", "line": "t2"},
                    {"seq": 2, "contested": false, "liveness": "stale", "line": "t"}
                ]
            }
        });
        (digest, posts)
    }

    #[test]
    fn stats_counts_the_lifecycle_off_the_ledger_and_the_projection() {
        let (digest, posts) = fixture();
        let s = compute_stats("kb", &digest, &posts);
        assert_eq!(s.ledger_posts, 10);
        assert_eq!(s.hands_offered, 1);
        assert_eq!(
            s.hands_acknowledged, 1,
            "a take naming the hand acknowledges it"
        );
        assert_eq!(s.hands_unacknowledged, 1);
        assert_eq!(s.takes_opened, 2);
        assert_eq!(s.takes_done, 1);
        assert_eq!(s.takes_live, 1);
        assert_eq!(s.takes_stale, 1);
        assert_eq!(s.takes_contested, 1);
        assert_eq!(s.asks_asked, 1);
        assert_eq!(s.asks_answered, 1);
        assert_eq!(s.tried_posted, 1);
        assert_eq!(s.tried_naming_failure, 1);
        assert_eq!(s.tried_crossing_out, 1);
        assert_eq!(s.tried_echoed_by_others, 1);
        assert_eq!(s.found, 1);
        assert_eq!(s.idea, 1);
        assert_eq!(s.marks, 1);
        assert_eq!(s.done_abandoned, 0);
        assert_eq!(s.by_harness[0], ("claude".to_string(), 5));
    }

    #[test]
    fn abandoned_done_never_counts_a_take_as_done() {
        let (digest, mut posts) = fixture();
        posts[9]["abandoned"] = json!("three specs still red");
        let s = compute_stats("kb", &digest, &posts);
        assert_eq!(s.takes_done, 0);
        assert_eq!(s.done_abandoned, 1);
    }

    #[test]
    fn stats_render_is_the_pinned_layout() {
        let (digest, posts) = fixture();
        let text = render_stats(&compute_stats("kb", &digest, &posts));
        assert_eq!(
            text,
            "kb · generation 1 · head #10 · 10 posts on the ledger\n\n\
             hands   1 offered · 1 acknowledged · 1 still unacknowledged\n\
             takes   2 opened · 1 done · 1 live · 1 stale · 0 expired · 1 contested now\n\
             asks    1 asked · 1 answered · 1 still open\n\
             tried   1 posted · 1 naming what failed · 1 crossing out a prior post · 1 echoed by another session\n\
             found   1 found · 1 idea · 2 shown · 1 dropped\n\
             tidy    0 dropped · 1 marked · 0 done --abandoned\n\
             by harness  claude 5 · codex 3 · grok 1 · kimi 1\n\
             by session  claude/aaaa 5 · codex/bbbb 3 · grok/(no session) 1 · kimi/cccc 1\n"
        );
    }

    #[test]
    fn doctor_flags_the_five_structural_things_and_nothing_else() {
        let (digest, posts) = fixture();
        let f = render_doctor(&digest, &posts);
        assert!(
            f.iter().any(|l| l.starts_with("contested take #9")),
            "{f:?}"
        );
        assert!(
            f.iter().any(|l| l.contains("hand #1 unacknowledged")),
            "{f:?}"
        );
        assert!(
            f.iter().any(|l| l.contains("ask #3 has 1 answer(s)")),
            "{f:?}"
        );
        assert!(
            f.iter().any(|l| l.contains("4 open warns (cap 5)")),
            "{f:?}"
        );
        assert!(
            f.iter().any(|l| l.contains("#7 looks like it carries")),
            "{f:?}"
        );
        assert_eq!(f.len(), 5, "no other complaint on this fixture: {f:?}");
    }

    #[test]
    fn a_nearly_full_slate_needs_nobody() {
        let mut digest = json!({"generation": 2, "head_seq": 1_600, "sections": {}});
        let posts: Vec<Value> = (1..=1_600)
            .map(|n| json!({"seq": n, "kind": "idea", "line": "i"}))
            .collect();
        let f = render_doctor(&digest, &posts);
        assert_eq!(f.len(), 1, "{f:?}");
        assert!(f[0].contains("by itself"), "{f:?}");
        assert!(!f[0].contains("kb slate rotate"), "{f:?}");
        // What a rotation could not carry is said, never silent.
        digest["carry_left_out"] = json!(3);
        let f = render_doctor(&digest, &posts[..5]);
        assert_eq!(f.len(), 1, "{f:?}");
        assert!(f[0].starts_with("3 post(s) still in play"), "{f:?}");
    }

    #[test]
    fn stats_say_how_many_posts_were_carried_over() {
        let (digest, mut posts) = fixture();
        posts[0]["carried"] = json!({"from": 1});
        let s = compute_stats("kb", &digest, &posts);
        assert_eq!((s.ledger_posts, s.carried_posts), (10, 1));
        assert!(render_stats(&s).contains("10 posts on the ledger (1 carried over)\n"));
    }

    #[test]
    fn rotate_says_what_it_kept() {
        assert_eq!(carried_note(&json!({})), "", "an older daemon says nothing");
        assert_eq!(
            carried_note(&json!({"carried": 7})),
            " · 7 post(s) still in play kept"
        );
        assert!(carried_note(&json!({"carried": 7, "left_out": 2})).ends_with("archive only"));
    }

    #[test]
    fn doctor_is_silent_on_a_healthy_slate() {
        let digest = json!({
            "generation": 1, "head_seq": 2, "hand_total": 0, "ask_total": 0, "warn_total": 0,
            "found_idea_total": 1, "dropped": {"found_idea": 0},
            "sections": {"hand": [], "ask": [], "take": []}
        });
        let posts = vec![
            json!({"seq": 1, "kind": "idea", "line": "a plain idea", "prov": {"harness": "claude"}}),
        ];
        assert!(render_doctor(&digest, &posts).is_empty());
    }

    #[test]
    fn token_lint_accepts_ordinary_lines_and_refuses_credential_shapes() {
        assert!(looks_token_shaped("review_gate reads ConnectInfo from extensions").is_none());
        assert!(looks_token_shaped("path:crates/kb-server/src/review_gate.rs:88").is_none());
        // A colon-bearing sentence with a short value stays clean.
        assert!(looks_token_shaped("token: 3 left").is_none());
        assert!(looks_token_shaped("ghp_0123456789abcdefghijklmnopqrstuvwx").is_some());
        assert!(looks_token_shaped("KB_TOKEN=Zm9vYmFyYmF6cXV4MTIzNDU2Nzg5MA==").is_some());
        assert!(looks_token_shaped("-----BEGIN OPENSSH PRIVATE KEY-----").is_some());
    }

    /// The 24-byte step back from a `:` or `=` can land inside a multi-byte
    /// character; that used to panic instead of answering.
    #[test]
    fn token_lint_survives_a_multi_byte_char_at_the_cut() {
        for ch in ["è", "–", "…"] {
            // Every offset of the cut inside `ch`, with and without a hit.
            for pad in (OPAQUE_MIN - ch.len())..=OPAQUE_MIN {
                let fill = "x".repeat(pad);
                let clean = format!("aa{ch}{fill}: nothing here");
                assert!(looks_token_shaped(&clean).is_none(), "{clean}");
                let eq = format!("aa{ch}{fill}= nothing here");
                assert!(looks_token_shaped(&eq).is_none(), "{eq}");
            }
            let hit = format!("{ch}{ch} token: Zm9vYmFyYmF6cXV4MTIzNDU2Nzg5MA");
            assert!(looks_token_shaped(&hit).is_some(), "{hit}");
        }
    }

    #[test]
    fn a_now_posted_with_re_gets_a_hint_and_nothing_else_does() {
        let hint = now_reply_hint(&json!({"seq": 9, "kind": "now", "re": 7})).unwrap();
        for verb in ["answer 7 ", "warn", "take '#7'"] {
            assert!(hint.contains(verb), "{hint}");
        }
        for post in [
            json!({"seq": 9, "kind": "now"}),
            json!({"seq": 9, "kind": "found", "re": 7}),
            // an edit of a `now` is not a new reply
            json!({"seq": 9, "kind": "now", "re": 7, "supersedes": 8}),
        ] {
            assert!(now_reply_hint(&post).is_none(), "{post}");
        }
    }

    #[test]
    fn token_lint_does_not_flag_prose_that_merely_contains_a_prefix() {
        // The four real false positives from the dry run.
        assert!(looks_token_shaped("the desk-shell wrapper swallows stderr").is_none());
        assert!(looks_token_shaped("builds are disk-bound on the shared box").is_none());
        assert!(looks_token_shaped("a bare ghp_ needle is not a credential").is_none());
        assert!(looks_token_shaped("tools named sk- are listed below").is_none());
        // And the dispatcher's own patterns still trip it.
        assert!(looks_token_shaped("sk-0123456789abcdefghijKLMN").is_some());
        assert!(looks_token_shaped("use ghp_0123456789abcdefghij here").is_some());
    }

    #[test]
    fn stats_tallies_uuid_v7_sessions_separately_by_full_id() {
        let mk = |seq: u64, sid: &str| {
            json!({"seq": seq, "kind": "found", "line": "x",
                   "prov": {"harness": "omp", "session_id": sid}})
        };
        // Same leading timestamp characters, different random tails.
        let a = "01a025fd-51eb-7cd3-86f2-95261769cb14";
        let b = "01a025fd-6a00-7e11-9d0a-0123456789ab";
        let posts = vec![mk(1, a), mk(2, a), mk(3, b)];
        let digest = json!({"generation": 1, "head_seq": 3, "sections": {}});
        let s = compute_stats("kb", &digest, &posts);
        assert_eq!(
            s.by_session,
            vec![("omp/cb14".to_string(), 2), ("omp/89ab".to_string(), 1)]
        );
    }

    #[test]
    fn stats_label_collision_falls_back_to_the_full_session_id() {
        let mk = |seq: u64, sid: &str| {
            json!({"seq": seq, "kind": "found", "line": "x",
                   "prov": {"harness": "omp", "session_id": sid}})
        };
        // Two UUIDv7 ids with DIFFERENT timestamps but the same last four
        // hex characters: the short tag `cb14` would merge them in a label.
        let a = "01a025fd-51eb-7cd3-86f2-95261769cb14";
        let b = "01a99999-6a00-7e11-9d0a-0123456acb14";
        let c = "01a025fd-0000-7000-8000-000000000001";
        let posts = vec![mk(1, a), mk(2, a), mk(3, b), mk(4, c)];
        let digest = json!({"generation": 1, "head_seq": 4, "sections": {}});
        let s = compute_stats("kb", &digest, &posts);
        assert_eq!(
            s.by_session,
            vec![
                (format!("omp/{a}"), 2),
                ("omp/0001".to_string(), 1),
                (format!("omp/{b}"), 1),
            ]
        );
    }

    #[test]
    fn design_checks_count_the_s19_conditions_beside_their_thresholds() {
        let mk = |seq: u64, h: &str, sid: &str| {
            json!({"seq": seq, "kind": "found", "line": "x",
                   "prov": {"harness": h, "session_id": sid, "origin": "agent"}})
        };
        let mut posts: Vec<Value> = (1..=5).map(|i| mk(i, "claude", "orch")).collect();
        posts.push(mk(6, "claude", "other"));
        posts.push(mk(7, "codex", "cx"));
        posts.push(mk(8, "codex", "cx"));
        posts.push(json!({"seq": 9, "kind": "found", "line": "x",
                          "prov": {"harness": "claude", "origin": "unattributed"}}));
        let digest = json!({"generation": 1, "head_seq": 9, "sections": {"take": [
            {"seq": 1, "age_secs": 7300, "liveness": "stale", "confidence": "presumed"},
            {"seq": 2, "age_secs": 7300, "liveness": "live", "confidence": "known"},
            {"seq": 3, "age_secs": 60, "liveness": "live", "confidence": "presumed"},
            {"seq": 4, "age_secs": 9000, "liveness": "expired", "confidence": "presumed"}
        ]}});
        let d = compute_design_checks(&digest, &posts);
        assert_eq!(d.busiest_session.as_deref(), Some("claude/orch"));
        assert_eq!(d.posts_from_other_sessions, 3);
        assert_eq!(d.posts_from_non_claude_harnesses, 2);
        assert_eq!(d.unattributed_posts, 1);
        assert_eq!(d.old_takes_still_blocking, 1);
        let mut s = compute_stats("kb", &digest, &posts);
        assert!(!render_stats(&s).contains("design checks"));
        s.design_checks = Some(d);
        let text = render_stats(&s);
        assert!(
            text.contains(
                "posts from sessions other than claude/orch   3 (design wants at least 10)"
            ),
            "{text}"
        );
        assert!(text.contains("non-Claude harnesses   2"), "{text}");
        let j = serde_json::to_value(&s).unwrap();
        assert_eq!(j["design_checks"]["old_takes_still_blocking"], 1);
        assert!(serde_json::to_value(compute_stats("kb", &digest, &posts))
            .unwrap()
            .get("design_checks")
            .is_none());
    }

    #[test]
    fn token_lint_flags_authelia_tokens_and_unbounded_sk() {
        assert!(
            looks_token_shaped("Authorization authelia_at_abcdefghij0123456789ABCDEF").is_some()
        );
        assert!(looks_token_shaped("the authelia_at_ prefix").is_none());
        // The dispatcher scans `sk-[A-Za-z0-9]{20,}` anywhere, so the lint
        // flags an alphanumeric run after ANY `sk-` ...
        assert!(looks_token_shaped("desk-abcdefghij0123456789").is_some());
        // ... but a hyphenated slug is prose: the body class has no `-`.
        for slug in [
            "disk-bound-and-everything-else-too",
            "task-based-error-handling-rules",
        ] {
            assert!(looks_token_shaped(slug).is_none(), "{slug}");
        }
    }

    // --- AW3: ask --to, edit carries it, wait ---------------------------------

    #[test]
    fn ask_to_normalises_aliases_and_refuses_the_rest() {
        for (raw, want) in [
            ("you", "you"),
            ("Operator", "you"),
            ("human", "you"),
            ("any", "any"),
            ("omp", "omp"),
            (" Claude ", "claude"),
        ] {
            assert_eq!(normalize_ask_to(raw).unwrap(), want, "{raw}");
        }
        for bad in ["", "me", "gpt", "all"] {
            assert!(normalize_ask_to(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn edit_carries_the_addressee_of_an_ask_and_a_hand() {
        let ask = json!({"kind": "ask", "line": "ok?", "to": "you"});
        let v = edit_body(&ask, 5, "really ok?".into(), None, None, &[], false);
        assert_eq!(v["to"], "you");
        let hand = json!({"kind": "hand", "line": "x", "subject": "s", "to": "omp"});
        let v = edit_body(&hand, 5, "y".into(), None, None, &[], false);
        assert_eq!(v["to"], "omp", "an edited hand keeps its addressee");
    }

    fn wp(seq: u64, kind: &str, re: Option<u64>, line: &str, human: bool) -> kb_core::slate::Post {
        let mut v = json!({
            "seq": seq, "id": format!("e_{seq:012x}"), "at": 1_000 + seq as i64,
            "kind": kind, "line": line,
            "prov": {"harness": "claude", "session_id": "aaaa1111",
                     "origin": if human { "human" } else { "agent" }},
        });
        if let Some(r) = re {
            v["re"] = json!(r);
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn evaluate_wait_reads_pending_resolved_and_gone() {
        let ask = wp(1, "ask", None, "ok?", false);
        assert_eq!(
            evaluate_wait(std::slice::from_ref(&ask), 1, None),
            Verdict::Pending
        );
        assert_eq!(
            evaluate_wait(std::slice::from_ref(&ask), 9, None),
            Verdict::Gone(GoneReason::NotFound)
        );
        let found = wp(2, "found", None, "f", false);
        assert!(matches!(
            evaluate_wait(&[ask.clone(), found], 2, None),
            Verdict::Gone(GoneReason::NotAnAsk(k)) if k == "found"
        ));
        let ans = wp(2, "answer", Some(1), "yes", true);
        assert!(matches!(
            evaluate_wait(&[ask.clone(), ans.clone()], 1, None),
            Verdict::Resolved(_)
        ));
        let drop = wp(3, "drop", Some(1), "x", false);
        assert_eq!(
            evaluate_wait(&[ask.clone(), drop], 1, None),
            Verdict::Gone(GoneReason::Dropped)
        );
        // Same seq, different id: the ledger was rotated under us.
        let other = wp(1, "ask", None, "another?", false);
        let stale_id = ask.id.clone();
        let other = kb_core::slate::Post {
            id: "e_ffffffffffff".into(),
            ..other
        };
        assert_eq!(
            evaluate_wait(&[other], 1, Some(&stale_id)),
            Verdict::Gone(GoneReason::Rotated)
        );
    }

    #[test]
    fn wait_frames_classify_by_slug_and_kind() {
        let f =
            |slug: &str, kind: &str| json!({"payload": {"slug": slug, "kind": kind}}).to_string();
        let c = |ev: Option<&str>, data: String| classify_wait_frame(ev, Some(&data), "kb");
        assert_eq!(
            c(Some("slate.updated"), f("kb", "answer")),
            FrameClass::Update
        );
        assert_eq!(
            c(Some("slate.updated"), f("other", "answer")),
            FrameClass::Ignore
        );
        assert_eq!(c(Some("hello"), f("kb", "answer")), FrameClass::Ignore);
        // A lifecycle frame is NEVER an exit by itself (the connect-time
        // cold replay hands a fresh waiter old rotate/close frames): it is a
        // resync, judged against the slate's real state.
        for k in ["rotate", "close", "reopen"] {
            assert_eq!(
                c(Some("slate.updated"), f("kb", k)),
                FrameClass::Resync,
                "{k}"
            );
        }
        assert_eq!(
            c(Some("slate.updated"), f("other", "close")),
            FrameClass::Ignore
        );
        // Stream-health frames carry no slug and mean "you may have missed
        // an answer".
        assert_eq!(
            c(Some("lag"), r#"{"skipped":3}"#.into()),
            FrameClass::Resync
        );
        assert_eq!(c(Some("gap"), "{}".into()), FrameClass::Resync);
        // An unwrapped payload is read too.
        let bare = json!({"slug": "kb", "kind": "ask"}).to_string();
        assert_eq!(c(Some("slate.updated"), bare), FrameClass::Update);
    }

    #[test]
    fn wait_exit_codes_never_use_2_or_3() {
        let resolved = WaitOutcome::Resolved(kb_core::slate::AskState::NotFound);
        let all = [
            (resolved, 0),
            (WaitOutcome::TimedOut(None), 4),
            (WaitOutcome::Gone(GoneReason::Dropped), 5),
            (WaitOutcome::Gone(GoneReason::Closed), 5),
            (WaitOutcome::Stopped, 1),
        ];
        for (o, want) in all {
            let got = wait_exit_code(&o);
            assert_eq!(got, want, "{o:?}");
            assert!(got != EXIT_NOT_FOUND && got != EXIT_REFUSED);
        }
    }

    #[test]
    fn wait_render_names_who_answered_and_what_to_do_next() {
        let ask = wp(57, "ask", None, "ship it?", false);
        let ans = wp(58, "answer", Some(57), "yes, ship", true);
        let st = kb_core::slate::ask_state(&[ask.clone(), ans.clone()], 57);
        let now = ans.at + 180;
        let out = render_wait(57, &WaitOutcome::Resolved(st), 3600, now);
        assert_eq!(
            out,
            format!(
                "{}\n#57 answered · [you] 3m: yes, ship\nnext: the operator's answer to this question only; then close: kb slate done 57 \"…\"",
                kb_core::slate::DELTA_FRAME
            )
        );
        // An agent's answer is input to weigh, not a decision.
        let agent = wp(58, "answer", Some(57), "try b", false);
        let st = kb_core::slate::ask_state(&[ask.clone(), agent], 57);
        let out = render_wait(57, &WaitOutcome::Resolved(st), 3600, now);
        assert!(out.starts_with(kb_core::slate::DELTA_FRAME), "{out}");
        assert!(
            out.ends_with("next: input to weigh; if it settles it: kb slate done 57 \"…\""),
            "{out}"
        );
        assert!(
            !out.contains("done #"),
            "no `#` in a suggested command: {out}"
        );
        // A done closes the loop; no next-step footer.
        let done = wp(59, "done", Some(57), "chat: yes", false);
        let st = kb_core::slate::ask_state(&[ask, ans, done], 57);
        let out = render_wait(57, &WaitOutcome::Resolved(st), 3600, now);
        assert!(out.contains("#57 done · [claude/"), "{out}");
        assert!(!out.contains("next:"), "{out}");
        assert_eq!(
            render_wait(57, &WaitOutcome::TimedOut(None), 3600, now),
            "#57 still open after 1h — no answer yet"
        );
    }

    #[test]
    fn wait_json_has_the_pinned_shape() {
        let ask = wp(1, "ask", None, "ok?", false);
        let ans = wp(2, "answer", Some(1), "yes", true);
        let st = kb_core::slate::ask_state(&[ask, ans], 1);
        let v = wait_json("kb", 1, &WaitOutcome::Resolved(st));
        assert_eq!(v["state"], "resolved");
        assert_eq!(v["slug"], "kb");
        assert_eq!(v["ask"]["seq"], 1);
        assert_eq!(v["answers"][0]["line"], "yes");
        assert!(v["done"].is_null() && v["reason"].is_null());
        let v = wait_json("kb", 1, &WaitOutcome::Gone(GoneReason::Rotated));
        assert_eq!(
            (v["state"].as_str(), v["reason"].as_str()),
            (Some("gone"), Some("rotated"))
        );
        assert_eq!(v["answers"], json!([]));
        let ask = wp(1, "ask", None, "ok?", false);
        let v = wait_json("kb", 1, &WaitOutcome::TimedOut(Some(ask)));
        assert_eq!(
            (v["state"].as_str(), v["reason"].as_str()),
            (Some("timeout"), Some("timeout"))
        );
        assert_eq!(v["ask"]["seq"], 1, "a timeout still names the ask");
        let v = wait_json(
            "kb",
            4,
            &WaitOutcome::Gone(GoneReason::NotAnAsk("found".into())),
        );
        assert_eq!(
            (v["reason"].as_str(), v["kind"].as_str()),
            (Some("not-an-ask"), Some("found"))
        );
    }

    #[test]
    fn wait_error_json_has_the_same_keys_as_every_outcome() {
        let ok = wait_json("kb", 1, &WaitOutcome::Stopped);
        let err = wait_error_json("kb", 1, "daemon down");
        let keys = |v: &Value| {
            let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
            k.sort();
            k
        };
        assert_eq!(keys(&ok), keys(&err));
        assert_eq!(err["state"], "error");
        assert_eq!(err["reason"], "daemon down");
        assert_eq!(err["seq"], 1);
    }

    #[test]
    fn edit_normalises_a_legacy_ask_to_and_carries_a_hand_to() {
        let legacy = |to: &str| json!({"kind": "ask", "line": "ok?", "to": to});
        let v = edit_body(&legacy("operator"), 5, "x".into(), None, None, &[], false);
        assert_eq!(v["to"], "you");
        let v = edit_body(&legacy("You"), 5, "x".into(), None, None, &[], false);
        assert_eq!(v["to"], "you");
        // a value that predates validation is dropped, so the ask stays editable
        let v = edit_body(&legacy("gpt"), 5, "x".into(), None, None, &[], false);
        assert!(v.get("to").is_none(), "{v}");
        let hand = json!({"kind": "hand", "line": "x", "subject": "s", "to": "omp"});
        let v = edit_body(&hand, 5, "y".into(), None, None, &[], false);
        assert_eq!(v["to"], "omp");
        let note = json!({"kind": "found", "line": "x", "to": "omp"});
        let v = edit_body(&note, 5, "y".into(), None, None, &[], false);
        assert!(v.get("to").is_none());
    }

    #[test]
    fn judge_wait_reads_closed_and_rotated_state() {
        let ask = wp(1, "ask", None, "ok?", false);
        let live = SlateState {
            closed: false,
            generation: 1,
        };
        let closed = SlateState {
            closed: true,
            generation: 1,
        };
        let rotated = SlateState {
            closed: false,
            generation: 2,
        };
        let p = std::slice::from_ref(&ask);
        assert_eq!(
            judge_wait(p, 1, None, Some(&live), Some(1)),
            Verdict::Pending
        );
        assert_eq!(
            judge_wait(p, 1, None, Some(&closed), Some(1)),
            Verdict::Gone(GoneReason::Closed)
        );
        assert_eq!(
            judge_wait(p, 1, None, Some(&rotated), Some(1)),
            Verdict::Pending,
            "a rotation carries an open ask over: the wait goes on"
        );
        assert_eq!(
            judge_wait(&[], 1, None, Some(&rotated), Some(1)),
            Verdict::Gone(GoneReason::Rotated),
            "an ask that is not on the new ledger"
        );
        assert_eq!(
            judge_wait(&[], 1, None, Some(&live), Some(1)),
            Verdict::Gone(GoneReason::NotFound)
        );
        // a first seed has no baseline: a new generation is just the baseline
        assert_eq!(
            judge_wait(p, 1, None, Some(&rotated), None),
            Verdict::Pending
        );
        // an ask answered before the close still reads as resolved
        let ans = wp(2, "answer", Some(1), "yes", true);
        assert!(matches!(
            judge_wait(&[ask, ans], 1, None, Some(&closed), Some(1)),
            Verdict::Resolved(_)
        ));
    }

    // --- loop-level: a hand-rolled daemon stub ----------------------------

    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct StubState {
        posts: Vec<Value>,
        closed: bool,
        generation: u64,
        /// (delay ms after connect, raw SSE text) for each event stream.
        frames: Vec<(u64, String)>,
        hold_events_open: bool,
        /// Accept /api/events and never answer.
        hang_events: bool,
        /// After this many /posts requests, answer 500.
        posts_fail_after: Option<usize>,
        posts_requests: usize,
    }

    fn post_json(p: &kb_core::slate::Post) -> Value {
        serde_json::to_value(p).unwrap()
    }

    fn spawn_daemon(state: Arc<Mutex<StubState>>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(stream) = conn else { continue };
                let state = state.clone();
                std::thread::spawn(move || serve_stub(stream, state));
            }
        });
        format!("http://{addr}")
    }

    fn serve_stub(mut stream: std::net::TcpStream, state: Arc<Mutex<StubState>>) {
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).unwrap_or(0);
        let req = String::from_utf8_lossy(&buf[..n]).to_string();
        let target = req
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .unwrap_or("")
            .to_string();
        let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
        let json_resp = |status: &str, body: &str| {
            format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        };
        if path == "/api/events" {
            let (frames, hold, hang) = {
                let g = state.lock().unwrap();
                (g.frames.clone(), g.hold_events_open, g.hang_events)
            };
            if hang {
                std::thread::sleep(Duration::from_secs(20));
                return;
            }
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            );
            let _ = stream.flush();
            let start = std::time::Instant::now();
            for (delay, text) in frames {
                let due = Duration::from_millis(delay);
                if let Some(rest) = due.checked_sub(start.elapsed()) {
                    std::thread::sleep(rest);
                }
                let _ = stream.write_all(text.as_bytes());
                let _ = stream.flush();
            }
            if hold {
                std::thread::sleep(Duration::from_secs(20));
            }
            return;
        }
        let resp = if path == "/api/slates/kb/posts" {
            let mut g = state.lock().unwrap();
            g.posts_requests += 1;
            if g.posts_fail_after.is_some_and(|n| g.posts_requests > n) {
                json_resp("500 Internal Server Error", "{}")
            } else {
                let since: u64 = query
                    .split('&')
                    .find_map(|kv| kv.strip_prefix("since="))
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
                let out: Vec<&Value> = g
                    .posts
                    .iter()
                    .filter(|p| p["seq"].as_u64().unwrap_or(0) > since)
                    .collect();
                json_resp("200 OK", &serde_json::to_string(&out).unwrap())
            }
        } else if path == "/api/slates/kb" {
            let g = state.lock().unwrap();
            json_resp(
                "200 OK",
                &json!({"closed": g.closed, "generation": g.generation}).to_string(),
            )
        } else {
            json_resp("404 Not Found", "{}")
        };
        let _ = stream.write_all(resp.as_bytes());
    }

    fn stub_ctx(base: String) -> Ctx {
        Ctx {
            base,
            bearer: None,
            slug: "kb".into(),
            cwd: None,
            session_id: None,
            harness: "claude".into(),
            model: None,
            origin: "agent",
            job_id: None,
            post_topic: None,
            read_topic: None,
            refs: vec![],
            re: None,
            supersedes: None,
            body: None,
            json: false,
            cache: None,
        }
    }

    fn frame(event: &str, data: Value) -> String {
        format!("event: {event}\ndata: {data}\n\n")
    }

    fn live_stub(ask_only: bool) -> Arc<Mutex<StubState>> {
        let mut posts = vec![post_json(&wp(1, "ask", None, "ok?", false))];
        if !ask_only {
            posts.push(post_json(&wp(2, "answer", Some(1), "yes", true)));
        }
        Arc::new(Mutex::new(StubState {
            posts,
            generation: 1,
            hold_events_open: true,
            ..StubState::default()
        }))
    }

    #[tokio::test]
    async fn wait_ignores_a_replayed_old_close_and_rotate_frame() {
        let st = live_stub(true);
        st.lock().unwrap().frames = vec![
            (
                0,
                frame(
                    "slate.updated",
                    json!({"payload": {"slug": "kb", "kind": "rotate", "seq": 0}}),
                ),
            ),
            (
                0,
                frame(
                    "slate.updated",
                    json!({"payload": {"slug": "kb", "kind": "close", "seq": 0}}),
                ),
            ),
        ];
        let ctx = stub_ctx(spawn_daemon(st));
        let o = wait_loop(&ctx, 1, 2, None).await.unwrap();
        assert!(matches!(o, WaitOutcome::TimedOut(Some(_))), "{o:?}");
    }

    /// The slate rotates while the waiter runs: the ask was edited before, so
    /// the new ledger holds only its newest version. The wait goes on and ends
    /// with the answer, although it was started on the old number.
    #[tokio::test]
    async fn wait_goes_on_across_a_rotation() {
        let st = live_stub(true);
        let told = |kind: &str| {
            frame(
                "slate.updated",
                json!({"payload": {"slug": "kb", "kind": kind}}),
            )
        };
        st.lock().unwrap().frames = vec![(600, told("rotate")), (1_400, told("answer"))];
        let st2 = st.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            let mut head = post_json(&wp(5, "ask", None, "ok now?", false));
            head["supersedes"] = json!(1);
            head["carried"] = json!({"from": 1, "root": 1, "root_at": 1_001, "versions": [1]});
            {
                let mut g = st2.lock().unwrap();
                g.generation = 2;
                g.posts = vec![head];
            }
            std::thread::sleep(Duration::from_millis(700));
            let answer = post_json(&wp(6, "answer", Some(5), "yes", true));
            st2.lock().unwrap().posts.push(answer);
        });
        let ctx = stub_ctx(spawn_daemon(st));
        let o = wait_loop(&ctx, 1, 6, None).await.unwrap();
        assert!(matches!(o, WaitOutcome::Resolved(_)), "{o:?}");
    }

    #[tokio::test]
    async fn wait_seed_on_a_closed_slate_is_gone_closed() {
        let st = live_stub(true);
        st.lock().unwrap().closed = true;
        let ctx = stub_ctx(spawn_daemon(st));
        let o = wait_loop(&ctx, 1, 5, None).await.unwrap();
        assert_eq!(o, WaitOutcome::Gone(GoneReason::Closed));
    }

    #[tokio::test]
    async fn wait_close_frame_with_real_closed_state_is_gone_closed() {
        let st = live_stub(true);
        st.lock().unwrap().frames = vec![(
            500,
            frame(
                "slate.updated",
                json!({"payload": {"slug": "kb", "kind": "close"}}),
            ),
        )];
        let st2 = st.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            st2.lock().unwrap().closed = true;
        });
        let ctx = stub_ctx(spawn_daemon(st));
        let o = wait_loop(&ctx, 1, 5, None).await.unwrap();
        assert_eq!(o, WaitOutcome::Gone(GoneReason::Closed));
    }

    #[tokio::test]
    async fn wait_lag_frame_resyncs_and_finds_the_missed_answer() {
        let st = live_stub(true);
        st.lock().unwrap().frames = vec![(600, frame("lag", json!({"skipped": 9})))];
        let st2 = st.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            st2.lock()
                .unwrap()
                .posts
                .push(post_json(&wp(2, "answer", Some(1), "yes", true)));
        });
        let ctx = stub_ctx(spawn_daemon(st));
        let o = wait_loop(&ctx, 1, 5, None).await.unwrap();
        assert!(matches!(o, WaitOutcome::Resolved(_)), "{o:?}");
    }

    #[tokio::test]
    async fn wait_connect_that_never_answers_still_honours_the_timeout() {
        let st = live_stub(true);
        st.lock().unwrap().hang_events = true;
        let ctx = stub_ctx(spawn_daemon(st));
        let t = std::time::Instant::now();
        let o = wait_loop(&ctx, 1, 1, None).await.unwrap();
        assert!(matches!(o, WaitOutcome::TimedOut(None)), "{o:?}");
        assert!(t.elapsed() < Duration::from_secs(4), "{:?}", t.elapsed());
    }

    #[tokio::test]
    async fn wait_seed_error_after_a_reconnect_retries_instead_of_dying() {
        let st = live_stub(true);
        {
            let mut g = st.lock().unwrap();
            g.hold_events_open = false; // the stream closes at once
            g.posts_fail_after = Some(1); // first seed ok, every later one 500s
        }
        let ctx = stub_ctx(spawn_daemon(st));
        let o = wait_loop(&ctx, 1, 3, None).await.unwrap();
        assert!(matches!(o, WaitOutcome::TimedOut(_)), "{o:?}");
    }

    #[tokio::test]
    async fn wait_first_connect_error_is_still_an_error() {
        let ctx = stub_ctx("http://127.0.0.1:1".into());
        assert!(wait_loop(&ctx, 1, 2, None).await.is_err());
    }
}
