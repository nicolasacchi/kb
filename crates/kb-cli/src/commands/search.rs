//! `kb search <q>`: which of the two searches it is, and the older one.
//!
//! Plain words are looked for in the four kinds ([`super::search_groups`]).
//! `--kb`, `--scope`, `--mode`, `--category`, `--offline`, `--read-from` and
//! `--read-to` name the search over documents that was here before; with one of
//! them everything is as it was. That one tries the daemon first and falls back
//! to a lance read-only open if the daemon isn't reachable. `--offline` forces
//! lance, `--daemon URL` or `KB_DAEMON_URL` forces HTTP.

use super::search_groups::{self, quoted, Kind, Question, Since};
use super::search_words::{self, AboutWords, Searched, FEW};
use super::{load_config_or_default, resolve_config_path};
use crate::http;
use anyhow::{anyhow, Result};
use kb_core::paths::KbPaths;
use kb_core::storage::lance::Storage;
use kb_core::types::KbName;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Mirrors `routes/search.rs`'s `FILTERED_POOL` deepen: the daemon
/// fetches `limit.max(FILTERED_POOL)` whenever a filter will thin the
/// pool before truncation, so `--offline --category` must fetch the
/// same depth or it silently under-returns relative to the online path
/// it substitutes for (a narrow category's hits may rank far down the
/// raw BM25 pool).
const OFFLINE_FILTER_POOL: u32 = 400;

/// What the search over documents uses when nothing is said.
const MODE: &str = "hybrid";
const LIMIT: u32 = 20;
/// Longest wait for one answer of the daemon.
const WAIT_SECS: u64 = 10;

/// The choices of the search over the four kinds.
#[derive(Default)]
pub struct Choices {
    pub also: Vec<String>,
    pub kind: Option<Kind>,
    pub runs: bool,
    pub project: Option<String>,
    pub since: Option<String>,
    pub tool: Option<String>,
}

impl Choices {
    /// The flags that were given and cannot go with the search over documents.
    /// `--kind documents` says what that search is.
    fn apart(&self) -> Vec<&'static str> {
        let kind = self.kind.is_some_and(|k| k != Kind::Documents);
        given(&[
            ("--kind", kind),
            ("--runs", self.runs),
            ("--also", !self.also.is_empty()),
            ("--project", self.project.is_some()),
            ("--since", self.since.is_some()),
            ("--tool", self.tool.is_some()),
        ])
    }
}

fn given(flags: &[(&'static str, bool)]) -> Vec<&'static str> {
    let given = flags.iter().filter(|(_, given)| *given);
    given.map(|(flag, _)| *flag).collect()
}

/// Whether this is the search over documents alone. `old`: its flags that were
/// given.
fn documents_only(old: &[&str], q: &str, choices: &Choices) -> Result<bool> {
    let apart = choices.apart();
    match (old.first(), apart.first()) {
        (Some(old), Some(new)) => Err(anyhow!(
            "{old} searches documents only and cannot go with {new}; leave one of them out"
        )),
        (Some(_), None) => Ok(true),
        // An empty search lists the documents of a corpus.
        (None, None) => Ok(q.trim().is_empty() && choices.kind.is_none()),
        (None, Some(_)) => Ok(false),
    }
}

#[derive(Debug, Deserialize)]
struct SearchResp {
    hits: Vec<Hit>,
    ms: u64,
}

#[derive(Debug, Deserialize, Serialize)]
struct Hit {
    id: String,
    title: String,
    path: String,
    #[serde(default)]
    kb_category: Option<String>,
    /// Corpus the hit came from — present only on federated
    /// (`scope=all`) responses; absent keeps single-kb `--json`
    /// output byte-identical.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kb: Option<String>,
    /// No word of the search is in it. Read, never printed.
    #[serde(default, skip_serializing)]
    by_meaning: Option<bool>,
    /// The owner took this memory from the agents.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    set_aside: bool,
}

/// What the CLI asks the daemon for: the `scope=` query value (None =
/// omit the param, the pre-existing single-kb request) and whether the
/// scope was widened implicitly (so a one-line stderr note is printed).
#[derive(Debug, PartialEq, Eq)]
struct ResolvedScope {
    param: Option<&'static str>,
    widened: bool,
}

/// Pure scope decision (mirrors `kb recall`'s auto scope). `--kb` pins a
/// single corpus; with neither flag, a daemon serving more than one kb
/// is searched federated instead of failing with a 400. `kb_count` is
/// only consulted when it matters (None = unknown/not fetched).
fn resolve_scope(
    scope: Option<&str>,
    kb: Option<&str>,
    kb_count: Option<usize>,
) -> Result<ResolvedScope> {
    match (scope, kb) {
        (Some("all"), Some(_)) => Err(anyhow!(
            "--scope all searches every kb; drop --kb (or use --scope one --kb <name>)"
        )),
        (Some("all"), None) => Ok(ResolvedScope {
            param: Some("all"),
            widened: false,
        }),
        (Some("one"), _) | (None, Some(_)) => Ok(ResolvedScope {
            param: None,
            widened: false,
        }),
        (None, None) => Ok(if kb_count.is_some_and(|n| n > 1) {
            ResolvedScope {
                param: Some("all"),
                widened: true,
            }
        } else {
            ResolvedScope {
                param: None,
                widened: false,
            }
        }),
        (Some(other), _) => Err(anyhow!(
            "unsupported --scope {other:?}; expected one of: one, all"
        )),
    }
}

/// How many kbs the daemon serves (config-only listing). An error only when it
/// did not answer in time: the search would then ask for one kb by mistake.
async fn daemon_kb_count(daemon: &str, bearer: Option<&str>) -> Result<Option<usize>> {
    let base = daemon.trim_end_matches('/');
    let client = http::client_with_timeout_and_bearer(WAIT_SECS, bearer)?;
    let asked = client.get(format!("{base}/api/kbs?counts=false"));
    let listed = async {
        asked
            .send()
            .await?
            .error_for_status()?
            .json::<serde_json::Value>()
            .await
    };
    match listed.await {
        Ok(serde_json::Value::Array(kbs)) => Ok(Some(kbs.len())),
        Err(e) if e.is_timeout() => Err(anyhow!(http::no_answer(&e, base, WAIT_SECS))),
        _ => Ok(None),
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn run(
    config_path: Option<&PathBuf>,
    q: &str,
    kb: Option<&str>,
    scope: Option<&str>,
    mode: Option<&str>,
    limit: Option<u32>,
    category: Option<&str>,
    offline: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
    read_from: Option<&str>,
    read_to: Option<&str>,
    choices: Choices,
) -> Result<()> {
    let address = if offline {
        // No daemon is asked.
        http::Address {
            daemon: daemon.map(str::to_string),
            bearer: None,
            withheld: false,
        }
    } else {
        http::daemon_address(daemon, bearer)
    };
    if address.withheld {
        eprintln!(
            "note: KB_DAEMON_URL is not an address of this host and is not the one in the file \
             daemon-url beside the kb token, so the token is not sent to it, and the \
             commands printed here do not name it"
        );
    }
    let result = run_inner(
        config_path,
        q,
        kb,
        scope,
        mode,
        limit,
        category,
        offline,
        &address,
        json,
        read_from,
        read_to,
        choices,
    )
    .await;
    // When --json is set, ANY error path must emit a JSON envelope on
    // stdout so `kb search --json | jq` pipelines parse cleanly.
    // Pre-fix the anyhow error bubbled up to main()'s stderr printer,
    // breaking automation. Deep-review M-cli.
    if json {
        if let Err(ref e) = result {
            let envelope = serde_json::json!({
                "error": e.to_string(),
                "source": address.daemon.as_deref().unwrap_or("(auto-detect)"),
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&envelope).unwrap_or_default()
            );
            // Still exit non-zero so the shell knows it failed.
            std::process::exit(1);
        }
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn run_inner(
    config_path: Option<&PathBuf>,
    q: &str,
    kb: Option<&str>,
    scope: Option<&str>,
    mode: Option<&str>,
    limit: Option<u32>,
    category: Option<&str>,
    offline: bool,
    address: &http::Address,
    json: bool,
    read_from: Option<&str>,
    read_to: Option<&str>,
    choices: Choices,
) -> Result<()> {
    let (daemon, bearer) = (address.daemon.as_deref(), address.bearer.as_deref());
    let old = given(&[
        ("--kb", kb.is_some()),
        ("--scope", scope.is_some()),
        ("--mode", mode.is_some()),
        ("--category", category.is_some()),
        ("--offline", offline),
        ("--read-from", read_from.is_some()),
        ("--read-to", read_to.is_some()),
    ]);
    if !documents_only(&old, q, &choices)? {
        return search_kinds(config_path, q, limit, choices, address, json).await;
    }
    let mode = mode.unwrap_or(MODE);
    let limit = limit.unwrap_or(LIMIT);
    if offline && mode != "keyword" {
        return Err(anyhow!(
            "--offline implies --mode=keyword (got {mode}); offline read has no embedder. \
             Drop --offline to use the daemon for hybrid/semantic."
        ));
    }
    // Q-track (board B1) — the read-during window needs the daemon's
    // reading-history table; `--offline` opens lance read-only with no
    // sqlite access at all.
    if offline && (read_from.is_some() || read_to.is_some()) {
        return Err(anyhow!(
            "--offline has no access to reading history; drop --offline to use \
             --read-from/--read-to"
        ));
    }
    let read_from_unix = read_from.map(parse_time_bound).transpose()?;
    let read_to_unix = read_to.map(parse_time_bound).transpose()?;

    if offline && scope == Some("all") {
        return Err(anyhow!(
            "--scope all needs the daemon; drop --offline or pass --kb"
        ));
    }
    if !offline {
        let why = match http::find_daemon(daemon, bearer).await {
            Ok(url) => {
                return search_via_http(
                    &url,
                    q,
                    kb,
                    scope,
                    mode,
                    limit,
                    category,
                    read_from_unix,
                    read_to_unix,
                    bearer,
                    json,
                    address.in_commands(),
                )
                .await;
            }
            Err(why) => why,
        };
        if daemon.is_some() {
            return Err(anyhow!(why));
        }
        eprintln!("{why} — falling back to offline lance read");
    }

    search_offline(config_path, q, kb, limit, category, json).await
}

/// The search over the four kinds. Without a daemon only plain words can be
/// looked for, and only in documents, as before.
async fn search_kinds(
    config_path: Option<&PathBuf>,
    q: &str,
    limit: Option<u32>,
    choices: Choices,
    address: &http::Address,
    json: bool,
) -> Result<()> {
    let (daemon, bearer) = (address.daemon.as_deref(), address.bearer.as_deref());
    let now = chrono::Utc::now().timestamp();
    let since = choices.since.as_deref().map(|s| Since::parse(s, now));
    let project = choices.project.map(|p| p.trim().to_string());
    if project.as_deref() == Some("") {
        return Err(anyhow!("--project is empty; give a name or leave it out"));
    }
    let question = Question {
        text: q.to_string(),
        also: choices.also,
        kind: choices.kind.or(choices.runs.then_some(Kind::Conversations)),
        runs: choices.runs,
        project,
        since: since.transpose()?,
        until_unix: None,
        tool: choices.tool,
        limit,
    };
    let plain = question.is_plain();
    let url = match http::find_daemon(daemon, bearer).await {
        Ok(url) => url,
        Err(why) if daemon.is_some() || !plain => return Err(anyhow!(why)),
        Err(why) => {
            eprintln!("{why} — falling back to offline lance read");
            return search_offline(config_path, q, None, limit.unwrap_or(LIMIT), None, json).await;
        }
    };
    let hits = (json && plain).then(|| hits_as_before(&url, q, limit, bearer));
    search_groups::run(question, &url, address.in_commands(), bearer, hits, json).await
}

/// `hits`, `ms` and `source` as `--json` had them before there were kinds.
async fn hits_as_before(
    url: &str,
    q: &str,
    limit: Option<u32>,
    bearer: Option<&str>,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    let limit = limit.unwrap_or(LIMIT);
    let found = fetch_hits(url, q, None, None, MODE, limit, None, None, None, bearer).await?;
    let mut out = serde_json::Map::new();
    out.insert("hits".into(), serde_json::to_value(&found.hits)?);
    out.insert("ms".into(), found.ms.into());
    out.insert("source".into(), url.into());
    Ok(out)
}

/// Parse a `--read-from`/`--read-to` bound: either a bare unix-seconds
/// integer or a `YYYY-MM-DD` calendar date (midnight UTC). Pure so both
/// accepted shapes are unit-testable without a daemon.
fn parse_time_bound(s: &str) -> Result<i64> {
    if let Ok(secs) = s.parse::<i64>() {
        return Ok(secs);
    }
    let date = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|e| {
        anyhow!("invalid --read-from/--read-to {s:?}: expected unix seconds or YYYY-MM-DD ({e})")
    })?;
    let dt = date
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| anyhow!("invalid date {s:?}"))?;
    Ok(dt.and_utc().timestamp())
}

/// Pure URL builder for `GET /api/search` — kept separate from the
/// network call so the query string (esp. `category`, the R0 escape
/// hatch) is unit-testable without a live daemon.
#[allow(clippy::too_many_arguments)]
fn build_search_url(
    daemon: &str,
    q: &str,
    kb: Option<&str>,
    scope_param: Option<&str>,
    mode: &str,
    limit: u32,
    category: Option<&str>,
    read_from: Option<i64>,
    read_to: Option<i64>,
) -> String {
    // Use the shared `encode_path_segment` for the query string
    // values too — the RFC 3986 unreserved set is the same, and
    // we get one source of truth (LOW: deep-review urlencoding
    // duplication).
    let mut url = format!(
        "{daemon}/api/search?q={}&mode={mode}&limit={limit}",
        http::encode_path_segment(q)
    );
    if let Some(k) = kb {
        url.push_str(&format!("&kb={}", http::encode_path_segment(k)));
    }
    if let Some(sc) = scope_param {
        url.push_str(&format!("&scope={sc}"));
    }
    if let Some(c) = category {
        url.push_str(&format!("&category={}", http::encode_path_segment(c)));
    }
    // Q-track (board B1) — read-during window, already resolved to unix
    // seconds by `parse_time_bound` before this URL is built.
    if let Some(f) = read_from {
        url.push_str(&format!("&read_from={f}"));
    }
    if let Some(t) = read_to {
        url.push_str(&format!("&read_to={t}"));
    }
    url
}

/// Raw `bm25_query` fetch size for `--offline` — widened when a
/// client-side `--category` filter is about to run, so the post-filter
/// result isn't silently short of `--limit`. Pure so it's unit-testable
/// without a lance dataset.
fn offline_fetch_limit(limit: u32, filtering: bool) -> u32 {
    if !filtering {
        return limit;
    }
    limit.max(OFFLINE_FILTER_POOL)
}

/// Exact-match `kb_category` gate — the client-side stand-in for the
/// daemon's R0 filter (`routes/search.rs`'s `Filters::keep`) applied to
/// `--offline` rows, which carry no R0 filter of their own.
fn category_matches(wanted: Option<&str>, actual: Option<&str>) -> bool {
    match wanted {
        Some(c) => actual == Some(c),
        None => true,
    }
}

/// The one-line stderr note a bare `kb search` prints when it widens to
/// every kb on a multi-kb daemon. The federated path keeps R0's default
/// exclusion of `memory-session` transcripts, so the note says how to reach
/// them rather than letting "all of them" read as literally every document.
fn widened_note(kb_count: usize) -> String {
    format!(
        "note: daemon serves {kb_count} kbs; searching all of them, except session transcripts \
         (memory-session is excluded by default: add --category memory-session for those; \
         pass --kb <name> or --scope one to narrow)"
    )
}
#[allow(clippy::too_many_arguments)]
async fn search_via_http(
    daemon: &str,
    q: &str,
    kb: Option<&str>,
    scope: Option<&str>,
    mode: &str,
    limit: u32,
    category: Option<&str>,
    read_from: Option<i64>,
    read_to: Option<i64>,
    bearer: Option<&str>,
    json: bool,
    // The `--daemon` of the printed commands.
    forced: Option<&str>,
) -> Result<()> {
    let body = fetch_hits(
        daemon, q, kb, scope, mode, limit, category, read_from, read_to, bearer,
    )
    .await?;
    // A search by meaning has no words, and a category or the time of a reading
    // can be why nothing is there.
    let by_words = mode != "semantic" && category.is_none() && read_from.is_none();
    let with_words = with_words(&body.hits);
    let about = if by_words && read_to.is_none() && with_words <= FEW && !q.trim().is_empty() {
        about_words(daemon, q, kb, bearer).await
    } else {
        None
    };
    let again = |text: &str| older_command(text, kb, scope, mode, limit, forced);
    if json {
        let about = about.map(|a| a.json(again));
        print_hits_json(&body.hits, body.ms, daemon, about)?;
    } else {
        print_hits(&body.hits, body.ms, daemon);
        if let Some(line) = about.and_then(|a| a.line(q, with_words == 0, true, again)) {
            println!("{line}");
        }
    }
    Ok(())
}

/// How many of `hits` have a word of the search.
fn with_words(hits: &[Hit]) -> usize {
    let has = hits.iter().filter(|h| h.by_meaning != Some(true));
    has.count()
}

/// This search names no kind: without `--kb` it is over every corpus.
async fn about_words(
    daemon: &str,
    q: &str,
    kb: Option<&str>,
    bearer: Option<&str>,
) -> Option<AboutWords> {
    let client = http::client_with_timeout_and_bearer(10, bearer).ok()?;
    let searched = match kb {
        Some(kb) => Searched::Corpus(kb),
        None => Searched::Kinds(vec!["corpora"]),
    };
    search_words::ask(&client, daemon, q, &searched).await
}

/// The search over documents for `text`, with the flags that were given.
fn older_command(
    text: &str,
    kb: Option<&str>,
    scope: Option<&str>,
    mode: &str,
    limit: u32,
    daemon: Option<&str>,
) -> String {
    // Without any of its flags the command would be the search over four kinds.
    let bare = kb.is_none() && scope.is_none();
    let mut flags = String::new();
    for (flag, value) in [
        ("--kb", kb),
        ("--scope", scope),
        ("--mode", Some(mode).filter(|m| bare || *m != MODE)),
        ("--daemon", daemon),
    ] {
        if let Some(value) = value {
            flags.push_str(&format!(" {flag} {}", quoted(value)));
        }
    }
    if limit != LIMIT {
        flags.push_str(&format!(" --limit {limit}"));
    }
    search_words::command(text, &flags)
}

#[allow(clippy::too_many_arguments)]
async fn fetch_hits(
    daemon: &str,
    q: &str,
    kb: Option<&str>,
    scope: Option<&str>,
    mode: &str,
    limit: u32,
    category: Option<&str>,
    read_from: Option<i64>,
    read_to: Option<i64>,
    bearer: Option<&str>,
) -> Result<SearchResp> {
    // Only probe the kb count when the answer can change the request.
    let kb_count = if scope.is_none() && kb.is_none() {
        daemon_kb_count(daemon, bearer).await?
    } else {
        None
    };
    let resolved = resolve_scope(scope, kb, kb_count)?;
    if resolved.widened {
        eprintln!("{}", widened_note(kb_count.unwrap_or(0)));
    }
    let url = build_search_url(
        daemon,
        q,
        kb,
        resolved.param,
        mode,
        limit,
        category,
        read_from,
        read_to,
    );
    let client = http::client_with_timeout_and_bearer(WAIT_SECS, bearer)?;
    // The address has the words in it; an error does not repeat them.
    let failed = |e: reqwest::Error| {
        if e.is_timeout() || e.is_connect() {
            anyhow!(http::no_answer(&e, daemon, WAIT_SECS))
        } else {
            anyhow!(e.without_url())
        }
    };
    let resp = client.get(&url).send().await.map_err(failed)?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(anyhow!("daemon returned {status}: {body}"));
    }
    resp.json().await.map_err(failed)
}

async fn search_offline(
    config_path: Option<&PathBuf>,
    q: &str,
    kb: Option<&str>,
    limit: u32,
    category: Option<&str>,
    json: bool,
) -> Result<()> {
    let cfg_path = resolve_config_path(config_path)?;
    let cfg = load_config_or_default(&cfg_path)?;
    if cfg.kb.is_empty() {
        return Err(anyhow!("no kbs configured in {}", cfg_path.display()));
    }

    let kb_name = match kb {
        Some(k) => KbName::new(k).map_err(|e| anyhow!("invalid kb {k:?}: {e}"))?,
        None if cfg.kb.len() == 1 => cfg.kb.keys().next().unwrap().clone(),
        None => {
            return Err(anyhow!(
                "must specify --kb when multiple kbs are configured"
            ))
        }
    };

    let paths = KbPaths::new(cfg.daemon.name.as_deref().unwrap_or("default"))?;
    let lance_path = paths.kb_lance(&kb_name);
    if !lance_path.exists() {
        return Err(anyhow!(
            "no lance dataset at {}; run the daemon first",
            lance_path.display()
        ));
    }

    let config_dim = cfg
        .kb
        .get(&kb_name)
        .and_then(|s| s.embedding_model.as_deref())
        .and_then(kb_core::embed::model_info)
        .map(|m| m.dim as i32);
    let storage = Storage::open(&lance_path, config_dim).await?;
    // Offline lance reads carry no R0 filter (unlike `/api/search`, which
    // hides `memory-session` docs unless `?category=` is set — see
    // routes/search.rs), so `--category` is applied client-side below.
    // `bm25_query`'s `limit` truncates BEFORE that filter runs, so
    // deepen the raw fetch when filtering — same idea as the daemon's
    // own `deepen`/`FILTERED_POOL` widening — or a narrow category would
    // silently return fewer than `--limit` hits.
    let fetch_limit = offline_fetch_limit(limit, category.is_some());
    let started = std::time::Instant::now();
    let rows = storage.bm25_query(q, fetch_limit, false).await?;
    let ms = started.elapsed().as_millis() as u64;

    let hits: Vec<Hit> = rows
        .into_iter()
        .map(|r| Hit {
            id: r.id,
            title: r.title,
            path: r.path,
            kb_category: r.kb_category,
            kb: None,
            by_meaning: None,
            set_aside: false,
        })
        .filter(|h| category_matches(category, h.kb_category.as_deref()))
        .take(limit as usize)
        .collect();

    if json {
        print_hits_json(&hits, ms, "(offline)", None)?;
    } else {
        print_hits(&hits, ms, "(offline)");
    }
    Ok(())
}

fn print_hits(hits: &[Hit], ms: u64, source: &str) {
    println!("{} hits in {} ms ({})", hits.len(), ms, source);
    for hit in hits {
        let cat = hit.kb_category.as_deref().unwrap_or("-");
        // Federated hits name their corpus: `[kb/category]`.
        let tag = match hit.kb.as_deref() {
            Some(k) => format!("{k}/{cat}"),
            None => cat.to_string(),
        };
        println!("{}", hit_lines(hit, &tag));
    }
}

fn hit_lines(hit: &Hit, tag: &str) -> String {
    let aside = if hit.set_aside {
        format!("{}: ", super::search_groups::SET_ASIDE)
    } else {
        String::new()
    };
    format!(
        "  {}  {aside}{}  [{tag}]\n        {}",
        hit.id, hit.title, hit.path
    )
}

fn print_hits_json(
    hits: &[Hit],
    ms: u64,
    source: &str,
    words: Option<serde_json::Value>,
) -> Result<()> {
    let mut value = serde_json::json!({
        "hits": hits,
        "ms": ms,
        "source": source,
    });
    if let Some(words) = words {
        value["words"] = words;
    }
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

// urlencoding helper moved to `crate::http::encode_path_segment` —
// same Crockford-RFC3986 unreserved set, one source of truth across
// the CLI verbs (LOW: deep-review urlencoding duplication).

#[cfg(test)]
mod tests {

    /// v044-D1 — the bare-search stderr note must not claim "all kbs" without
    /// the R0 caveat: the federated path keeps the default exclusion of
    /// memory-session transcripts.
    #[test]
    fn widened_note_names_the_transcript_exclusion() {
        let n = widened_note(3);
        assert!(n.contains("3 kbs"), "{n}");
        assert!(n.contains("memory-session"), "{n}");
        assert!(n.contains("--category memory-session"), "{n}");
        assert!(n.contains("--scope one"), "{n}");
    }
    use super::*;

    #[test]
    fn a_hit_that_was_set_aside_says_so_before_its_title() {
        let hit = |aside: bool| -> Hit {
            serde_json::from_value(serde_json::json!({
                "id": "a1b2c3d4e5f6", "title": "Paint", "path": "/m/paint.html",
                "set_aside": aside,
            }))
            .unwrap()
        };
        assert_eq!(
            hit_lines(&hit(true), "memory/-"),
            "  a1b2c3d4e5f6  set aside by the owner: Paint  [memory/-]\n        /m/paint.html"
        );
        assert_eq!(
            hit_lines(&hit(false), "memory/-"),
            "  a1b2c3d4e5f6  Paint  [memory/-]\n        /m/paint.html"
        );
        let plain = serde_json::to_value(hit(false)).unwrap();
        assert!(plain.get("set_aside").is_none());
    }

    #[test]
    fn an_older_flag_keeps_the_search_over_documents() {
        let plain = Choices::default();
        assert!(!documents_only(&[], "words", &plain).unwrap());
        // An empty search lists documents, as before.
        assert!(documents_only(&[], " ", &plain).unwrap());
        for old in ["--kb", "--scope", "--mode", "--category", "--offline"] {
            assert!(documents_only(&[old], "words", &plain).unwrap(), "{old}");
        }
        let documents = Choices {
            kind: Some(Kind::Documents),
            ..Choices::default()
        };
        assert!(documents_only(&["--kb"], "words", &documents).unwrap());
        assert!(!documents_only(&[], "words", &documents).unwrap());
    }

    #[test]
    fn the_command_for_other_words_is_the_same_search() {
        assert_eq!(
            older_command("jam", Some("notes"), None, MODE, LIMIT, None),
            "kb search 'jam' --kb 'notes'"
        );
        assert_eq!(
            older_command("jam", None, None, MODE, LIMIT, None),
            "kb search 'jam' --mode 'hybrid'"
        );
        let url = "http://127.0.0.1:4100";
        assert_eq!(
            older_command("jam", None, Some("all"), "keyword", 5, Some(url)),
            format!("kb search 'jam' --scope 'all' --mode 'keyword' --daemon '{url}' --limit 5")
        );
    }

    #[test]
    fn a_hit_by_meaning_only_does_not_have_the_words() {
        let hits: Vec<Hit> = serde_json::from_value(serde_json::json!([
            {"id": "a", "title": "A", "path": "/a"},
            {"id": "b", "title": "B", "path": "/b", "by_meaning": true},
        ]))
        .unwrap();
        assert_eq!(with_words(&hits), 1);
        let printed = serde_json::to_value(&hits).unwrap();
        assert!(printed[1].get("by_meaning").is_none(), "{printed}");
    }

    #[test]
    fn an_older_flag_with_a_newer_one_is_refused_and_both_are_named() {
        let choices = Choices {
            project: Some("notes".into()),
            ..Choices::default()
        };
        let said = documents_only(&["--kb"], "words", &choices).unwrap_err();
        let said = said.to_string();
        assert!(
            said.contains("--kb") && said.contains("--project"),
            "{said}"
        );
    }

    #[test]
    fn build_search_url_omits_category_when_unset() {
        let url = build_search_url(
            "http://127.0.0.1:4000",
            "borrow checker",
            None,
            None,
            "hybrid",
            20,
            None,
            None,
            None,
        );
        assert_eq!(
            url,
            "http://127.0.0.1:4000/api/search?q=borrow%20checker&mode=hybrid&limit=20"
        );
    }

    #[test]
    fn build_search_url_appends_category_after_kb() {
        let url = build_search_url(
            "http://127.0.0.1:4000",
            "DD_TRACE_PARTIAL_FLUSH_ENABLED",
            Some("sessions"),
            None,
            "keyword",
            20,
            Some("memory-session"),
            None,
            None,
        );
        assert_eq!(
            url,
            "http://127.0.0.1:4000/api/search?q=DD_TRACE_PARTIAL_FLUSH_ENABLED&mode=keyword&limit=20&kb=sessions&category=memory-session"
        );
    }

    #[test]
    fn build_search_url_encodes_category_value() {
        // Categories are single tokens in practice, but the encoder is
        // shared with every other query param — confirm it actually runs
        // on `category` rather than being interpolated raw.
        let url = build_search_url(
            "http://d",
            "q",
            None,
            None,
            "hybrid",
            5,
            Some("a b"),
            None,
            None,
        );
        assert!(url.ends_with("&category=a%20b"), "{url}");
    }

    // Q-track (board B1) — read-during window params.
    #[test]
    fn build_search_url_appends_read_from_and_read_to() {
        let url = build_search_url(
            "http://d",
            "q",
            None,
            None,
            "hybrid",
            5,
            None,
            Some(1_700_000_000),
            Some(1_800_000_000),
        );
        assert_eq!(
            url,
            "http://d/api/search?q=q&mode=hybrid&limit=5&read_from=1700000000&read_to=1800000000"
        );
    }

    #[test]
    fn build_search_url_omits_read_window_when_unset() {
        let url = build_search_url("http://d", "q", None, None, "hybrid", 5, None, None, None);
        assert!(!url.contains("read_from"));
        assert!(!url.contains("read_to"));
    }

    #[test]
    fn build_search_url_appends_scope_all() {
        let url = build_search_url(
            "http://d",
            "q",
            None,
            Some("all"),
            "hybrid",
            5,
            None,
            None,
            None,
        );
        assert_eq!(url, "http://d/api/search?q=q&mode=hybrid&limit=5&scope=all");
    }

    #[test]
    fn resolve_scope_widens_only_when_multi_kb_and_unpinned() {
        let wide = resolve_scope(None, None, Some(2)).unwrap();
        assert_eq!(wide.param, Some("all"));
        assert!(wide.widened);
        // Single kb / unknown count: the pre-existing request, no note.
        for n in [Some(1), Some(0), None] {
            let r = resolve_scope(None, None, n).unwrap();
            assert_eq!((r.param, r.widened), (None, false));
        }
        // --kb pins one corpus regardless of how many the daemon serves.
        let pinned = resolve_scope(None, Some("a"), Some(5)).unwrap();
        assert_eq!((pinned.param, pinned.widened), (None, false));
        // Explicit one never widens.
        let one = resolve_scope(Some("one"), None, Some(5)).unwrap();
        assert_eq!((one.param, one.widened), (None, false));
    }

    #[test]
    fn resolve_scope_rejects_contradictions_and_unknown_values() {
        assert!(resolve_scope(Some("all"), Some("a"), None).is_err());
        assert!(resolve_scope(Some("bogus"), None, None).is_err());
        let all = resolve_scope(Some("all"), None, None).unwrap();
        assert_eq!((all.param, all.widened), (Some("all"), false));
    }

    #[test]
    fn parse_time_bound_accepts_unix_seconds() {
        assert_eq!(parse_time_bound("1700000000").unwrap(), 1_700_000_000);
        // A leading '-' still parses as a plain i64 (pre-epoch, allowed).
        assert_eq!(parse_time_bound("-5").unwrap(), -5);
    }

    #[test]
    fn parse_time_bound_accepts_calendar_date_at_utc_midnight() {
        // 2024-01-01T00:00:00Z.
        assert_eq!(parse_time_bound("2024-01-01").unwrap(), 1_704_067_200);
    }

    #[test]
    fn parse_time_bound_rejects_garbage() {
        assert!(parse_time_bound("not-a-date").is_err());
        assert!(parse_time_bound("2024-13-99").is_err());
    }

    #[test]
    fn offline_fetch_limit_unchanged_without_category() {
        assert_eq!(offline_fetch_limit(20, false), 20);
        assert_eq!(offline_fetch_limit(1000, false), 1000);
    }

    #[test]
    fn offline_fetch_limit_matches_the_daemon_filtered_pool_depth() {
        // The daemon fetches limit.max(FILTERED_POOL)=400 whenever a
        // filter is set (routes/search.rs) — offline must match that
        // depth, not a shallower heuristic, or it under-returns.
        assert_eq!(offline_fetch_limit(20, true), 400);
        assert_eq!(offline_fetch_limit(5, true), 400);
    }

    #[test]
    fn offline_fetch_limit_never_shrinks_below_requested_limit() {
        // A --limit above the pool size must still fetch at least that
        // many rows — the widening never narrows the caller's ask.
        assert_eq!(offline_fetch_limit(1000, true), 1000);
    }

    #[test]
    fn category_matches_none_wanted_passes_everything() {
        assert!(category_matches(None, Some("memory-session")));
        assert!(category_matches(None, None));
    }

    #[test]
    fn category_matches_exact_only() {
        assert!(category_matches(
            Some("memory-session"),
            Some("memory-session")
        ));
        assert!(!category_matches(Some("memory-session"), Some("note")));
        assert!(!category_matches(Some("memory-session"), None));
    }
}
