//! `kb sessions` — read captured Claude Code transcripts via the
//! daemon's /api/sessions/* surface. v0.14 Track S.
//!
//! Mirrors the `kb comments` verb pattern: the read verbs require a
//! reachable daemon (the data lives in the per-kb V0008 sessions
//! sqlite table + the cross-kb fan-out HTTP routes).
//! `backfill-project-key` goes through the daemon's
//! `POST /api/sessions/backfill-project-key` (its storage actor stays the
//! single writer); only with NO daemon running does it open each configured
//! kb's `index.db` and call `Db::sessions_backfill_project_key` itself.
//! W0.6 adds three offline-git + daemon probes
//! (`by_commit`, `provenance_report`, `why_line`) for kb-code's
//! wave-0 sha→session wedge instrument.

use crate::http;
use anyhow::{anyhow, bail, Context, Result};
use kb_core::paths::KbPaths;
use kb_core::storage::sqlite::Db;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[allow(clippy::too_many_arguments)]
pub async fn list(
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
    limit: usize,
    folder: Option<&str>,
    q: Option<&str>,
    project: Option<&str>,
    substance: Option<&str>,
    harness: Option<&str>,
    undistilled: bool,
    since: Option<&str>,
    collapse: Option<&str>,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(10, bearer)?;
    // W0.6 — forward `--limit` to the server: this call previously fetched
    // the server's DEFAULT_LIMIT (50) rows unconditionally and only
    // truncated CLIENT-side, so `kb sessions list --limit 500` silently
    // capped at 50. The server clamps to its own MAX_LIMIT independently.
    let limit_s = limit.to_string();
    let mut req = client
        .get(format!("{url}/api/sessions"))
        .query(&[("limit", limit_s.as_str())]);
    if let Some(f) = folder {
        req = req.query(&[("folder", f)]);
    }
    if let Some(query) = q {
        req = req.query(&[("q", query)]);
    }
    // W4/W3.A — the P1-derived-key project axis + the substance triage
    // filter, mirroring the server params `list`/`gallery` already ship.
    if let Some(p) = project {
        req = req.query(&[("project", p)]);
    }
    if let Some(s) = substance {
        req = req.query(&[("substance", s)]);
    }
    // W5/I — the harness facet.
    if let Some(h) = harness {
        req = req.query(&[("harness", h)]);
    }
    // v0.44 F10 — the distill-debt queue and its window.
    if undistilled {
        req = req.query(&[("undistilled", "1")]);
    }
    if let Some(sn) = since {
        let at = parse_since(sn, now_unix())?;
        req = req.query(&[("since", at.to_string())]);
    }
    // V0045/seg1 — opt-in `--collapse logical` (one row per segmented
    // session); absent = every part is listed.
    if let Some(c) = collapse {
        req = req.query(&[("collapse", c)]);
    }
    let body: serde_json::Value = req.send().await?.error_for_status()?.json().await?;
    let empty: Vec<serde_json::Value> = Vec::new();
    let rows = body["sessions"].as_array().unwrap_or(&empty);
    if json {
        let truncated: Vec<&serde_json::Value> = rows.iter().take(limit).collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "sessions": truncated,
            }))?
        );
        return Ok(());
    }
    if rows.is_empty() {
        let filtered = [folder, q, project, substance, harness, since]
            .iter()
            .any(Option::is_some);
        println!("{}", empty_list_message(undistilled, filtered));
        return Ok(());
    }
    if undistilled {
        println!(
            "{} undistilled session(s) (committed, no memory) — /kb-distill --pending",
            rows.len().min(limit)
        );
    }
    // A2/A3 — two-line rows: the readable display_name + a dimmed first
    // prompt, with a folder badge (A1) and the file-activity counts (A4/A6).
    for r in rows.iter().take(limit) {
        let name = r["display_name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| r["first_user_prompt"].as_str())
            .unwrap_or(r["session_id"].as_str().unwrap_or("-"));
        let started = r["started_at"].as_i64().unwrap_or(0);
        let kb = r["kb"].as_str().unwrap_or("-");
        let folder_label = r["folder"].as_str().unwrap_or("");
        let mc = r["message_count"].as_i64().unwrap_or(0);
        let mem = r["memory_count"].as_i64().unwrap_or(0);
        let fr = r["files_read_count"].as_i64().unwrap_or(0);
        let fe = r["files_edited_count"].as_i64().unwrap_or(0);
        let prompt = r["first_user_prompt"].as_str().unwrap_or("");
        let where_ = if folder_label.is_empty() {
            format!("[{kb}]")
        } else {
            format!("[{kb}/{folder_label}]")
        };
        // W5/I — harness name, dimmed by omission in the common all-claude
        // case (Proposal 5: "CLI uses the NAME, dimmed — glyph fonts are
        // unreliable in terminals"; quiet unless mixed, same rule
        // folders/rollup's per-harness suffix already uses).
        let harness = r["harness"].as_str().unwrap_or("claude");
        let harness_suffix = if harness == "claude" {
            String::new()
        } else {
            format!(" ({harness})")
        };
        println!(
            "  {ts}  {where_}  {name}{harness_suffix}{chip}{run}",
            ts = format_started(started),
            name = truncate(name, 72),
            chip = segment_chip(r),
            run = run_chip(r),
        );
        println!(
            "      {mc:>4} msg  {mem:>2} mem  {fr:>3} read  {fe:>3} edited  {prompt}{ev}",
            prompt = truncate(prompt, 60),
            ev = evidence_list_suffix(r),
        );
    }
    Ok(())
}

/// What an empty list says. "Nothing captured" is only true when nothing
/// narrowed the list.
fn empty_list_message(undistilled: bool, filtered: bool) -> &'static str {
    match (undistilled, filtered) {
        (true, false) => "no undistilled sessions",
        (true, true) => "no undistilled session matches these filters",
        (false, true) => "no session matches these filters",
        (false, false) => "no sessions captured yet",
    }
}

/// OL IDEA3 -- the list row's trailing `  . {phrase}` (the server's own
/// sentence about the checks after the last edit); empty when the row has no
/// phrase (`no_edits`, `not_extracted`, an older daemon). Pure over the wire
/// row.
pub(crate) fn evidence_list_suffix(row: &serde_json::Value) -> String {
    match row["evidence"]["phrase"].as_str().filter(|p| !p.is_empty()) {
        Some(p) => format!("  \u{b7} {p}"),
        None => String::new(),
    }
}

/// OL IDEA3 -- the `show` evidence lines: `checked` (the phrase, plus the
/// deciding command), `not named` (counted edits the closing text never
/// names) and `commit` (edited files, no commit detected). Pure over the
/// session detail wire; prints what the server derived, never re-derives it.
pub(crate) fn evidence_lines(detail: &serde_json::Value) -> Vec<String> {
    let ev = &detail["evidence"];
    let mut out = Vec::new();
    match ev["verdict"].as_str() {
        Some("not_extracted") => out.push(format!(
            "checked   not extracted for this capture (predates it; kb reindex {} fills it)",
            detail["kb"].as_str().unwrap_or("<kb>")
        )),
        Some("no_edits") | None => {}
        Some(_) => {
            if let Some(p) = ev["phrase"].as_str().filter(|p| !p.is_empty()) {
                out.push(format!("checked   {p}"));
                if let Some(c) = ev["deciding"]["cmd"].as_str() {
                    out.push(format!("          $ {c}"));
                }
            }
        }
    }
    let names: Vec<&str> = detail["unnamed_edits"]
        .as_array()
        .map(|a| a.iter().filter_map(|n| n.as_str()).collect())
        .unwrap_or_default();
    if !names.is_empty() {
        let total = detail["unnamed_edits_total"]
            .as_u64()
            .unwrap_or(names.len() as u64);
        let more = total.saturating_sub(names.len() as u64);
        let mut line = format!("not named  {}", names.join(", "));
        if more > 0 {
            line.push_str(&format!(" (+{more} more)"));
        }
        out.push(line);
    }
    if ev["uncommitted"].as_bool().unwrap_or(false) {
        out.push("commit    none detected in this session".to_string());
    }
    out
}

/// OL IDEA3 -- the `checks (N of total)` block of `show`: per check its text,
/// label and whether it ran before or after the last edit, with `$ cmd` on
/// the next line. Empty when the capture kept no checks.
pub(crate) fn checks_block_lines(detail: &serde_json::Value) -> Vec<String> {
    let Some(checks) = detail["checks"].as_array().filter(|c| !c.is_empty()) else {
        return Vec::new();
    };
    let total = detail["evidence"]["checks_total"]
        .as_u64()
        .unwrap_or(checks.len() as u64);
    let mut out = vec![format!("checks ({} of {})", checks.len(), total)];
    for c in checks {
        let when = match c["after_last_edit"].as_bool() {
            Some(true) => "after the last edit",
            Some(false) => "before the last edit",
            None => "",
        };
        out.push(format!(
            "  {}  {}  {}",
            c["text"].as_str().unwrap_or("-"),
            c["label"].as_str().unwrap_or("-"),
            when
        ));
        if let Some(cmd) = c["cmd"].as_str() {
            out.push(format!("      $ {cmd}"));
        }
    }
    out
}

/// OL IDEA3 -- what scoped `show --section checks --json` prints: the detail
/// wire's own evidence fields, no extra fetch.
pub(crate) fn checks_section_json(detail: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "evidence": detail["evidence"],
        "checks": detail.get("checks").cloned().unwrap_or_else(|| serde_json::json!([])),
        "unnamed_edits": detail.get("unnamed_edits").cloned().unwrap_or_else(|| serde_json::json!([])),
        "unnamed_edits_total": detail.get("unnamed_edits_total").cloned().unwrap_or_else(|| serde_json::json!(0)),
    })
}

/// OL IDEA3 -- the `resume` block's evidence lines: `Checks:` with the
/// deciding command, and `Not committed:` when files were edited and no
/// commit was detected.
pub(crate) fn resume_evidence_lines(detail: &serde_json::Value) -> Vec<String> {
    let ev = &detail["evidence"];
    let mut out = Vec::new();
    if !matches!(ev["verdict"].as_str(), None | Some("no_edits")) {
        if let Some(p) = ev["phrase"].as_str().filter(|p| !p.is_empty()) {
            out.push(format!("Checks: {p}"));
            if let Some(c) = ev["deciding"]["cmd"].as_str() {
                out.push(format!("  $ {c}"));
            }
        } else if ev["verdict"].as_str() == Some("not_extracted") {
            out.push("Checks: not extracted for this capture".to_string());
        }
    }
    if ev["uncommitted"].as_bool().unwrap_or(false) {
        out.push("Not committed: no commit detected in this session".to_string());
    }
    out
}

/// V0045/seg1 — the `part k/N` chip for a segmented session's row (empty for
/// an ordinary session). Pure over the wire row so the list renderer and its
/// test share one reading of `segment_idx`/`segment_count`.
pub(crate) fn segment_chip(row: &serde_json::Value) -> String {
    match (row["segment_idx"].as_i64(), row["segment_count"].as_u64()) {
        (Some(k), Some(n)) => format!("  [part {k}/{n}]"),
        (Some(k), None) => format!("  [part {k}]"),
        _ => String::new(),
    }
}

/// The mark of a row that is often no conversation of the person: a run whose
/// starter is recorded, or, by the Worklog's own rule, one that is short. A
/// helper has a root; a part of a long conversation is not short.
pub(crate) fn run_chip(row: &serde_json::Value) -> String {
    if row["root_session_id"].is_string() {
        return String::new();
    }
    if row["parent_session_id"].is_string() {
        return "  [started by an agent]".to_string();
    }
    let part = !row["segment_of"].is_null() || !row["segment_idx"].is_null();
    match row["user_turns"].as_u64() {
        Some(n) if !part && kb_core::sessions::is_short_run(n) => {
            format!("  [short, {n} request{}]", if n == 1 { "" } else { "s" })
        }
        _ => String::new(),
    }
}

/// V0045/seg1 — join a chain's raw transcripts (in chain order) into ONE
/// JSONL body. Part 1 is kept verbatim; every continuation part drops its
/// own leading adapter-meta line (the one carrying `segmentOf`) so the result
/// reads as a single transcript with a single header, and every part ends on
/// a newline so lines never fuse across a seam. All other bytes are verbatim:
/// nothing is re-interpreted, re-numbered or re-attributed.
pub(crate) fn join_chain_bodies(parts: &[String]) -> String {
    let mut out = String::new();
    for (i, body) in parts.iter().enumerate() {
        append_chain_body(&mut out, body, i > 0);
    }
    out
}

/// One step of [`join_chain_bodies`], for a caller that reads the parts one
/// after the other and does not want to hold them all.
pub(crate) fn append_chain_body(out: &mut String, body: &str, continuation: bool) {
    for line in body.split_inclusive('\n') {
        if continuation && is_continuation_meta(line) {
            continue;
        }
        out.push_str(line);
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn is_continuation_meta(line: &str) -> bool {
    let t = line.trim();
    if !t.starts_with('{') || !t.contains("segmentOf") {
        return false;
    }
    serde_json::from_str::<serde_json::Value>(t)
        .map(|v| v["type"] == "adapter-meta" && v.get("segmentOf").is_some())
        .unwrap_or(false)
}

/// `kb sessions recover <sid> [--chain] [--out FILE]` — the decoded
/// transcript JSONL of one session (`GET /{sid}/raw`), or with `--chain` the
/// whole segmented chain concatenated in part order (the chain ids come from
/// `GET /{sid}`'s derived `segment_chain`; any member id resolves the full
/// chain). An unsegmented session with `--chain` is just itself.
pub async fn recover(
    session_id: &str,
    chain: bool,
    out: Option<&Path>,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(60, bearer)?;
    let mut ids: Vec<String> = vec![session_id.to_string()];
    if chain {
        let detail: serde_json::Value = client
            .get(format!(
                "{url}/api/sessions/{}",
                http::encode_path_segment(session_id)
            ))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        if let Some(parts) = detail["segment_chain"].as_array() {
            let got: Vec<String> = parts
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
            if !got.is_empty() {
                ids = got;
            }
        }
    }
    let mut bodies: Vec<String> = Vec::with_capacity(ids.len());
    for id in &ids {
        let text = client
            .get(format!(
                "{url}/api/sessions/{}/raw",
                http::encode_path_segment(id)
            ))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await
            .with_context(|| format!("reading raw transcript of part {id}"))?;
        bodies.push(text);
    }
    let joined = if bodies.len() == 1 {
        bodies.remove(0)
    } else {
        join_chain_bodies(&bodies)
    };
    match out {
        Some(path) => {
            kb_core::fsx::write_private(path, joined.as_bytes())
                .with_context(|| format!("writing {}", path.display()))?;
            eprintln!("wrote {} part(s) to {}", ids.len(), path.display());
        }
        None => print!("{joined}"),
    }
    Ok(())
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Parse a `--since` bound into unix seconds: bare unix seconds, a UTC
/// `YYYY-MM-DD` date (midnight), or a relative `<N>d` / `<N>h` ago.
pub(crate) fn parse_since(s: &str, now: i64) -> Result<i64> {
    let s = s.trim();
    if let Ok(secs) = s.parse::<i64>() {
        return Ok(secs);
    }
    if let Some(n) = s.strip_suffix('d').and_then(|n| n.parse::<i64>().ok()) {
        return Ok(now - n.max(0) * 86_400);
    }
    if let Some(n) = s.strip_suffix('h').and_then(|n| n.parse::<i64>().ok()) {
        return Ok(now - n.max(0) * 3_600);
    }
    let date = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|e| {
        anyhow!("invalid --since {s:?}: expected unix seconds, YYYY-MM-DD, <N>d or <N>h ({e})")
    })?;
    Ok(date
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| anyhow!("invalid date {s:?}"))?
        .and_utc()
        .timestamp())
}

/// `kb sessions coverage [--days N]` (v0.44 F10) — per harness: user turns vs
/// turns where a memory injection landed vs serves that never landed.
/// Renders what `GET /api/sessions/recall-coverage` returns; no arithmetic of
/// its own.
pub async fn coverage(
    days: Option<u32>,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(15, bearer)?;
    let mut req = client.get(format!("{url}/api/sessions/recall-coverage"));
    if let Some(d) = days {
        req = req.query(&[("days", d.to_string())]);
    }
    let body: serde_json::Value = req.send().await?.error_for_status()?.json().await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }
    print!("{}", render_coverage(&body));
    Ok(())
}

pub(crate) fn render_coverage(body: &serde_json::Value) -> String {
    let pct = |v: &serde_json::Value| -> String {
        v.as_f64()
            .map(|p| format!("{p:.1}%"))
            .unwrap_or_else(|| "-".to_string())
    };
    let n = |v: &serde_json::Value| v.as_u64().unwrap_or(0);
    let mut out = format!(
        "recall coverage · last {} day(s) · {} live session(s) excluded\n",
        n(&body["days"]),
        n(&body["excluded_live"])
    );
    out.push_str("  harness      sessions  user_turns  landed   lost  landed%  lost%  subagents\n");
    let mut rows: Vec<&serde_json::Value> = body["harnesses"]
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    rows.push(&body["total"]);
    for r in rows {
        out.push_str(&format!(
            "  {:<12} {:>8}  {:>10}  {:>6}  {:>5}  {:>7}  {:>5}  {:>9}\n",
            r["harness"].as_str().unwrap_or("?"),
            n(&r["sessions"]),
            n(&r["user_turns"]),
            n(&r["landed_turns"]),
            n(&r["lost_turns"]),
            pct(&r["landed_pct"]),
            pct(&r["lost_pct"]),
            // `-` against a daemon that does not split them out.
            r["subagents"]
                .as_u64()
                .map_or_else(|| "-".to_string(), |n| n.to_string()),
        ));
    }
    out.push_str(
        "  landed = turns with a captured injection (a floor, not 100%: no relevant memory \
         lands nothing) · lost = serves no capture covers · sessions and turns are main sessions only; \
         subagents are counted apart\n",
    );
    out
}

/// `kb sessions distilled <sid> [--note ..] [--slate ..]` (v0.44 F10, the H1
/// carry-over) — the idempotent close for a session's slate distill ask.
/// Asks the daemon to `done` every open ask whose ref is `session:<sid>`; a
/// second run (or a session with no ask) finds nothing open and exits 0
/// without posting. The slate is the one derived from the session's
/// own working directory unless `--slate` names it.
pub async fn distilled(
    sid: &str,
    note: &str,
    slate: Option<&str>,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(15, bearer)?;
    let cwd: Option<PathBuf> = if slate.is_some() {
        None
    } else {
        let detail: serde_json::Value = client
            .get(format!(
                "{url}/api/sessions/{}",
                http::encode_path_segment(sid)
            ))
            .send()
            .await?
            .error_for_status()
            .with_context(|| format!("session {sid} not found"))?
            .json()
            .await?;
        let c = detail["cwd"]
            .as_str()
            .filter(|c| !c.is_empty())
            .ok_or_else(|| anyhow!("session {sid} has no recorded cwd — pass --slate <slug>"))?;
        Some(PathBuf::from(c))
    };
    let args = super::slate::CommonArgs {
        slate,
        cwd: cwd.as_deref(),
        topic: None,
        session_id: None,
        harness: None,
        model: None,
        origin: None,
        as_who: None,
        job: None,
        refs: &[],
        re: None,
        supersedes: None,
        body: None,
        daemon,
        bearer,
        json,
    };
    let ctx = super::slate::Ctx::resolve(&args)?;
    // The DAEMON decides which asks are open, inside its per-slate lock
    // (`POST /api/slates/{slug}/asks/close`): a client-side read-then-post
    // raced — two concurrent runs both saw the ask open and one failed
    // `already-done` (or minted a `done` on top of a late `answer`).
    let resp = super::slate::close_asks(&ctx, &format!("session:{sid}"), note).await?;
    let closed = resp["closed"].as_array().cloned().unwrap_or_default();
    if json {
        println!("{}", serde_json::to_string_pretty(&resp)?);
    } else if closed.is_empty() {
        println!(
            "no open distill ask for session {sid} on slate {} — nothing to close",
            ctx.slug
        );
    } else {
        for c in &closed {
            println!(
                "closed distill ask #{} (done #{}) on slate {}",
                c["ask_seq"], c["done_seq"], ctx.slug
            );
        }
    }
    Ok(())
}

/// `kb sessions folders` — the A1 folder facet (working directories with
/// session counts), newest-active first.
pub async fn folders(daemon: Option<&str>, bearer: Option<&str>, json: bool) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(10, bearer)?;
    let body: serde_json::Value = client
        .get(format!("{url}/api/sessions/folders"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let empty: Vec<serde_json::Value> = Vec::new();
    let rows = body["folders"].as_array().unwrap_or(&empty);
    if json {
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }
    if rows.is_empty() {
        println!("no session folders yet");
        return Ok(());
    }
    for r in rows {
        let folder = r["folder"].as_str().unwrap_or("-");
        let count = r["count"].as_i64().unwrap_or(0);
        let latest = r["latest"].as_i64().unwrap_or(0);
        println!("  {count:>4}  {ts}  {folder}", ts = format_started(latest),);
    }
    Ok(())
}

/// `kb sessions rollup` (R9) — top research queries per project folder.
pub async fn rollup(
    folder: Option<&str>,
    project: Option<&str>,
    substance: Option<&str>,
    limit: u32,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(10, bearer)?;
    let limit_s = limit.to_string();
    let mut params: Vec<(&str, &str)> = vec![("limit", &limit_s)];
    if let Some(f) = folder {
        params.push(("folder", f));
    }
    // W4/W3.A — the server already accepts `?project=` on this route.
    if let Some(p) = project {
        params.push(("project", p));
    }
    // L1/F1 — the server accepts `?substance=` on this route.
    if let Some(s) = substance {
        params.push(("substance", s));
    }
    let body: serde_json::Value = client
        .get(format!("{url}/api/sessions/research-rollup"))
        .query(&params)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }
    let empty: Vec<serde_json::Value> = Vec::new();
    let folders = body["folders"].as_array().unwrap_or(&empty);
    if folders.is_empty() {
        println!("no research recorded yet");
        return Ok(());
    }
    for f in folders {
        let label = f["label"].as_str().unwrap_or("-");
        let latest = f["latest"].as_i64().unwrap_or(0);
        println!("\n▣ {label}  ({ts})", ts = format_started(latest));
        if let Some(qs) = f["queries"].as_array() {
            for q in qs {
                let count = q["count"].as_i64().unwrap_or(0);
                let kind = q["kind"].as_str().unwrap_or("?");
                let query = q["query"].as_str().unwrap_or("");
                println!("  {count:>4}×  {kind:<10}  {}", truncate(query, 56));
            }
        }
    }
    Ok(())
}

/// `kb sessions funnel` (R9) — searched → opened → edited → committed → commented.
pub async fn funnel(
    folder: Option<&str>,
    project: Option<&str>,
    substance: Option<&str>,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(10, bearer)?;
    let mut params: Vec<(&str, &str)> = Vec::new();
    if let Some(f) = folder {
        params.push(("folder", f));
    }
    // W4/W3.A — the server already accepts `?project=` on this route.
    if let Some(p) = project {
        params.push(("project", p));
    }
    // L1/F1 — the server accepts `?substance=` on this route.
    if let Some(s) = substance {
        params.push(("substance", s));
    }
    let mut req = client.get(format!("{url}/api/sessions/funnel"));
    if !params.is_empty() {
        req = req.query(&params);
    }
    let body: serde_json::Value = req.send().await?.error_for_status()?.json().await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }
    let empty: Vec<serde_json::Value> = Vec::new();
    let stages = body["stages"].as_array().unwrap_or(&empty);
    if let Some(f) = folder {
        println!("funnel · {f}");
    } else {
        println!("funnel · all projects");
    }
    let line: String = stages
        .iter()
        .map(|s| {
            format!(
                "{} {}",
                s["stage"].as_str().unwrap_or("?"),
                s["events"].as_i64().unwrap_or(0)
            )
        })
        .collect::<Vec<_>>()
        .join("  →  ");
    println!("  {line}");
    for s in stages {
        let stage = s["stage"].as_str().unwrap_or("?");
        let events = s["events"].as_i64().unwrap_or(0);
        let sessions = s["sessions"].as_i64().unwrap_or(0);
        println!("  {stage:<10}  {events:>5} events  {sessions:>4} sessions");
    }
    Ok(())
}

/// Human-readable `Nh Nm` (or `Nm`, or `<1m`) for a seconds count — the
/// same shape `kb sessions read`'s header uses (`session_read.rs::
/// fmt_duration`), duplicated here rather than cross-module-exported since
/// it's three lines and this is the only other call site.
fn fmt_secs(secs: i64) -> String {
    let secs = secs.max(0);
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    if h > 0 {
        format!("{h}h{m:02}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        "<1m".to_string()
    }
}

/// `kb sessions ledger` (moonshots M4) — a project's sessions/commits/
/// decisions/research grouped by UTC day over a trailing window. Thin CLI
/// presenter over `GET /api/sessions/ledger`; `--json` prints the wire
/// verbatim (the same object `/kb-weekly` reads).
pub async fn ledger(
    project: Option<&str>,
    days: Option<u32>,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(10, bearer)?;
    let mut params: Vec<(&str, String)> = Vec::new();
    if let Some(p) = project {
        params.push(("project", p.to_string()));
    }
    if let Some(d) = days {
        params.push(("days", d.to_string()));
    }
    let body: serde_json::Value = client
        .get(format!("{url}/api/sessions/ledger"))
        .query(&params)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }

    let label = project.unwrap_or("all projects");
    let window_days = body["days"].as_u64().unwrap_or(0);
    println!("ledger · {label} · last {window_days}d");

    let empty: Vec<serde_json::Value> = Vec::new();
    let days_out = body["days_out"].as_array().unwrap_or(&empty);
    let mut any_activity = false;
    for d in days_out {
        let sessions = d["sessions"].as_array().unwrap_or(&empty);
        let commits = d["commits"].as_array().unwrap_or(&empty);
        let decisions = d["decisions_count"].as_u64().unwrap_or(0);
        if sessions.is_empty() && commits.is_empty() && decisions == 0 {
            continue; // quiet days stay out of the printed view (still in --json)
        }
        any_activity = true;
        let date = d["date"].as_str().unwrap_or("-");
        println!("\n{date}");
        for s in sessions {
            let name = s["display_name"].as_str().unwrap_or("-");
            let active = fmt_secs(s["active_secs"].as_i64().unwrap_or(0));
            println!("  · {} ({active})", truncate(name, 72));
            if let Some(outcome) = s["outcome"].as_str().filter(|s| !s.is_empty()) {
                println!("      closed  {}", truncate(outcome, 80));
            }
        }
        if !commits.is_empty() {
            println!("  commits:");
            for c in commits {
                let sha = c["sha"].as_str().unwrap_or("-------");
                let sha7: String = sha.chars().take(7).collect();
                let subject = c["subject"].as_str().unwrap_or("");
                println!("    {sha7}  {}", truncate(subject, 72));
            }
        }
        if decisions > 0 {
            println!("  decisions: {decisions}");
        }
        if let Some(topics) = d["research_topics"].as_array() {
            let names: Vec<&str> = topics.iter().filter_map(|t| t.as_str()).collect();
            if !names.is_empty() {
                println!("  researched: {}", names.join("; "));
            }
        }
    }
    if !any_activity {
        println!("\n(no captures in this window)");
    }
    let t = &body["totals"];
    println!(
        "\ntotals: {} sessions · {} commits · {} decisions · {} active",
        t["sessions"].as_u64().unwrap_or(0),
        t["commits"].as_u64().unwrap_or(0),
        t["decisions"].as_u64().unwrap_or(0),
        fmt_secs(t["active_secs"].as_i64().unwrap_or(0))
    );
    Ok(())
}

/// `kb sessions threads` — sessions clustered into continued-effort threads
/// (P7), newest thread first.
pub async fn threads(daemon: Option<&str>, bearer: Option<&str>, json: bool) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(10, bearer)?;
    let body: serde_json::Value = client
        .get(format!("{url}/api/sessions/threads"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }
    let empty: Vec<serde_json::Value> = Vec::new();
    let rows = body["threads"].as_array().unwrap_or(&empty);
    if rows.is_empty() {
        println!("no threads yet");
        return Ok(());
    }
    for t in rows {
        let title = t["title"].as_str().unwrap_or("-");
        let label = t["label"].as_str().unwrap_or("-");
        let count = t["count"].as_i64().unwrap_or(0);
        let started = t["started_at"].as_i64().unwrap_or(0);
        let ended = t["ended_at"].as_i64().unwrap_or(0);
        println!(
            "\n▣ {title}\n  {label} · {count} session{} · {} – {}",
            if count == 1 { "" } else { "s" },
            format_started(started),
            format_started(ended),
        );
        if let Some(sessions) = t["sessions"].as_array() {
            for s in sessions {
                println!(
                    "    {}  {}",
                    format_started(s["started_at"].as_i64().unwrap_or(0)),
                    truncate(
                        s["display_name"]
                            .as_str()
                            .unwrap_or(s["session_id"].as_str().unwrap_or("-")),
                        64
                    ),
                );
            }
        }
    }
    Ok(())
}

/// `kb sessions save-thread <folder>` — materialise a folder's most-recent
/// thread into an editable kb-list/1 list (P8).
///
/// CT-E5 — `narrative` asks the daemon for the session's STORY (capture →
/// files touched → memories produced → memories recalled) instead of one
/// entry per transcript, and flips the thread's sessions to OLDEST-first: the
/// `/threads` payload is newest-first for a feed, but a story runs forwards.
/// Without the flag the daemon takes the unchanged pre-CT-E5 path (the body
/// carries `"narrative": false`, which is the route's `serde` default).
pub async fn save_thread(
    folder: &str,
    title: Option<&str>,
    narrative: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(10, bearer)?;
    let body: serde_json::Value = client
        .get(format!("{url}/api/sessions/threads"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let empty: Vec<serde_json::Value> = Vec::new();
    // The most-recent thread whose folder basename or path matches `folder`.
    let thread = body["threads"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .find(|t| t["folder"].as_str() == Some(folder) || t["label"].as_str() == Some(folder));
    let Some(t) = thread else {
        return Err(anyhow!("no thread found for folder '{folder}'"));
    };
    let sessions = t["sessions"].as_array().cloned().unwrap_or_default();
    let kb = sessions
        .first()
        .and_then(|s| s["kb"].as_str())
        .ok_or_else(|| anyhow!("thread has no sessions"))?;
    let mut artifact_ids: Vec<&str> = sessions
        .iter()
        .filter_map(|s| s["artifact_id"].as_str())
        .collect();
    if narrative {
        artifact_ids.reverse(); // newest-first feed → oldest-first story
    }
    let list_title = title.unwrap_or_else(|| t["title"].as_str().unwrap_or("thread"));
    let resp: serde_json::Value = client
        .post(format!("{url}/api/sessions/threads/save"))
        .json(&serde_json::json!({
            "kb": kb,
            "title": list_title,
            "artifact_ids": artifact_ids,
            "narrative": narrative,
        }))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    println!(
        "saved {} sessions as {} list '{}'  (kb={} id={})",
        artifact_ids.len(),
        if narrative { "narrative" } else { "flat" },
        list_title,
        resp["kb"].as_str().unwrap_or("-"),
        resp["list_id"].as_str().unwrap_or("-"),
    );
    Ok(())
}

/// The `--section` csv vocabulary (cli-grok Proposal 2 #4). `outcome` is the
/// one entry with no dedicated `/sessions/{id}/<sub>` route — it rides
/// `GET /sessions/{id}/view?fields=header` (`ViewHeader.opening`/`.outcome`).
/// `checks` (OL IDEA3) needs no fetch at all: the evidence fields ride the
/// detail wire `show` always reads.
pub const SHOW_SECTIONS: &[&str] = &[
    "files",
    "decisions",
    "commits",
    "research",
    "memories",
    "touches",
    "comments",
    "readings",
    "outcome",
    "checks",
];

/// `kb sessions show <sid> [--section a,b,...]` — session detail report.
/// `sections` empty = bare `show`, byte-compatible with pre-W4 behaviour
/// (every section, unconditional fetch). Non-empty = ONLY the named
/// sub-resources are fetched — kills the unconditional 8-round-trip for a
/// caller that wants one fact (cli.md §c); `--section X --json` prints just
/// that subresource's wire (an object of `{section: wire}` when >1 named).
pub async fn show(
    session_id: &str,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
    sections: &[String],
) -> Result<()> {
    for s in sections {
        if !SHOW_SECTIONS.contains(&s.as_str()) {
            return Err(anyhow!(
                "unknown --section {s:?} — expected one of {}",
                SHOW_SECTIONS.join(",")
            ));
        }
    }
    let url = require_daemon(daemon, bearer).await?;
    let session_id: &str =
        &super::session_terminal::session_id_for(session_id, daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(10, bearer)?;
    let all = sections.is_empty();
    let want = |s: &str| all || sections.iter().any(|x| x == s);
    let seg = http::encode_path_segment(session_id);

    let detail: serde_json::Value = client
        .get(format!("{url}/api/sessions/{seg}"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let null = || serde_json::Value::Null;
    let fetch = |suffix: &'static str| {
        let client = client.clone();
        let url = format!("{url}/api/sessions/{seg}/{suffix}");
        async move {
            client
                .get(url)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await
        }
    };
    let memories: serde_json::Value = if want("memories") {
        fetch("memories").await?
    } else {
        null()
    };
    // TOUCHFIX — the touched-artifact scan can outlast the client on a large
    // capture: a failed or `pending` fetch is a caption, never a failed
    // command (the other sections keep `?`).
    let touches: serde_json::Value = if want("touches") {
        let fetched: Result<serde_json::Value, reqwest::Error> = fetch("touches").await;
        fetched.unwrap_or_else(|_| serde_json::json!({ "pending": true }))
    } else {
        null()
    };
    let readings: serde_json::Value = if want("readings") {
        fetch("readings").await?
    } else {
        null()
    };
    // A4/A6 — the file-activity manifest (read/edit/write, in-corpus links +
    // out-of-corpus plain paths).
    let files: serde_json::Value = if want("files") {
        fetch("files").await?
    } else {
        null()
    };
    // S9 — the decisions log.
    let decisions: serde_json::Value = if want("decisions") {
        fetch("decisions").await?
    } else {
        null()
    };
    // P5 — the commits the session produced.
    let commits: serde_json::Value = if want("commits") {
        fetch("commits").await?
    } else {
        null()
    };
    // R4 — the research / tool-usage signals the session produced.
    let research: serde_json::Value = if want("research") {
        fetch("research").await?
    } else {
        null()
    };
    // R5 — open comments on the in-corpus artifacts the session touched.
    let comments: serde_json::Value = if want("comments") {
        fetch("comments").await?
    } else {
        null()
    };
    // R3/V0029 — the closure quintuple, live via the view engine (no
    // dedicated sub-route — Outcome lives on `ViewHeader`, not a V0008 table).
    let outcome_header: serde_json::Value = if want("outcome") {
        let v: serde_json::Value = client
            .get(format!("{url}/api/sessions/{seg}/view"))
            .query(&[("fields", "header")])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        v["header"].clone()
    } else {
        null()
    };

    if json {
        if all {
            let combined = serde_json::json!({
                "session": detail,
                "memories": memories["memories"],
                "touches": touches,
                "readings": readings["readings"],
                "files": files["files"],
                "decisions": decisions["decisions"],
                "commits": commits["commits"],
                "research": research["research"],
                "comments": comments["artifacts"],
            });
            println!("{}", serde_json::to_string_pretty(&combined)?);
            return Ok(());
        }
        // `--section` scoped JSON: verbatim wire per requested subresource,
        // one entry per name (mirrors what a direct `GET .../{section}` call
        // returns — `outcome`'s IS the raw `ViewHeader`, not re-shaped).
        let mut scoped = serde_json::Map::new();
        let raw = |v: &serde_json::Value, key: &str| v.get(key).cloned().unwrap_or(v.clone());
        for s in sections {
            let v = match s.as_str() {
                "memories" => raw(&memories, "memories"),
                "touches" => touches.clone(),
                "readings" => raw(&readings, "readings"),
                "files" => raw(&files, "files"),
                "decisions" => raw(&decisions, "decisions"),
                "commits" => raw(&commits, "commits"),
                "research" => raw(&research, "research"),
                "comments" => raw(&comments, "artifacts"),
                "outcome" => outcome_header.clone(),
                "checks" => checks_section_json(&detail),
                other => {
                    return Err(anyhow!(
                        "unknown --section {other:?} — expected one of {}",
                        SHOW_SECTIONS.join(",")
                    ))
                }
            };
            scoped.insert(s.clone(), v);
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::Value::Object(scoped))?
        );
        return Ok(());
    }
    if let Some(name) = detail["display_name"].as_str() {
        println!("session   {name}");
        println!("id        {}", detail["session_id"].as_str().unwrap_or("-"));
    } else {
        println!("session   {}", detail["session_id"].as_str().unwrap_or("-"));
    }
    println!(
        "started   {}",
        format_started(detail["started_at"].as_i64().unwrap_or(0))
    );
    // W4/R13 — the `ended:` line: the A3 fix at the `show` grain (V0029
    // `ended_at`, always present — a session that never closed cleanly still
    // has SOME last-event timestamp).
    println!(
        "ended     {}",
        format_started(detail["ended_at"].as_i64().unwrap_or(0))
    );
    println!("kb        {}", detail["kb"].as_str().unwrap_or("-"));
    if let Some(cwd) = detail["cwd"].as_str() {
        println!("folder    {cwd}");
    }
    if let Some(branch) = detail["git_branch"].as_str() {
        println!("branch    {branch}");
    }
    // W4/R13/Proposal-5 — harness only printed when non-default (quiet in
    // the common all-claude case, per the memo's facet-quiet policy).
    match detail["harness"].as_str() {
        Some(h) if h != "claude" && !h.is_empty() => println!("harness   {h}"),
        _ => {}
    }
    if let Some(project) = project_of(&detail) {
        println!("project   {project}");
    }
    let links = super::session_link::lines_of(&detail);
    for (i, line) in links.iter().enumerate() {
        println!("{:<10}{line}", if i == 0 { "linked" } else { "" });
    }
    println!(
        "messages  {}",
        detail["message_count"].as_i64().unwrap_or(0)
    );
    println!(
        "files     {} read, {} edited",
        detail["files_read_count"].as_i64().unwrap_or(0),
        detail["files_edited_count"].as_i64().unwrap_or(0),
    );
    // S9 — effort + error stats.
    let tools = detail["tool_calls"].as_i64().unwrap_or(0);
    let tokens = detail["token_total"].as_i64().unwrap_or(0);
    let errs = detail["error_count"].as_i64().unwrap_or(0);
    if tools > 0 || tokens > 0 || errs > 0 {
        let model = detail["model"].as_str().unwrap_or("-");
        println!("effort    {tools} tools · {tokens} tok · {errs} errors · {model}");
    }
    // W0.2 — subagent aggregate stats: the parent-transcript SYNCHRONOUS
    // fallback. A main-only session (no Agent/Task delegations) omits this
    // line entirely; a session that delegated prints the completed-with-
    // stats totals plus a separate launched-but-unstatted count so a zero
    // never reads as "no subagents ran" (their real numbers live in the
    // per-agent sidecar files).
    let sub_count = detail["subagent_count"].as_i64().unwrap_or(0);
    let sub_unstatted = detail["subagent_launched_unstatted"].as_i64().unwrap_or(0);
    if sub_count > 0 || sub_unstatted > 0 {
        let sub_tokens = detail["subagent_tokens"].as_i64().unwrap_or(0);
        let sub_tools = detail["subagent_tool_calls"].as_i64().unwrap_or(0);
        let sub_edited = detail["subagent_files_edited"].as_i64().unwrap_or(0);
        print!(
            "subagents {sub_count} agent{} · {sub_tokens} tok · {sub_tools} tools · {sub_edited} edited",
            if sub_count == 1 { "" } else { "s" },
        );
        if sub_unstatted > 0 {
            print!(" · {sub_unstatted} launched (no stats)");
        }
        println!();
    }
    if let Some(preview) = detail["first_user_prompt"].as_str() {
        println!("first     {}", truncate(preview, 200));
    }
    // R3/W4/R13 — the closure, immediately under the opening ask (memo:
    // "sections reordered outcome-first" — this is the highest-value line in
    // the whole redesign, the A3 fix). `detail.outcome` is the already-capped
    // 240-char wire preview (V0029 `last_assistant_text`); no extra fetch.
    if let Some(closed) = detail["outcome"].as_str().filter(|s| !s.is_empty()) {
        println!("closed    {}", truncate(closed, 200));
    }
    // OL IDEA3 -- was the code checked after it was last edited: the
    // server's own phrase and deciding command, the edits the closing text
    // never names, and a missing commit.
    if want("checks") {
        for line in evidence_lines(&detail) {
            println!("{line}");
        }
    }
    // S9 — the decisions log.
    let decision_rows = decisions["decisions"].as_array();
    if let Some(arr) = decision_rows {
        if !arr.is_empty() {
            println!("\ndecisions ({})", arr.len());
            for d in arr {
                let kind = d["kind"].as_str().unwrap_or("?");
                if kind == "plan" {
                    println!("  ✓ plan approved");
                } else {
                    println!(
                        "  ◆ {}\n      → {}",
                        truncate(d["prompt"].as_str().unwrap_or("-"), 72),
                        truncate(d["answer"].as_str().unwrap_or("-"), 72),
                    );
                }
            }
        }
    }
    // P5 — the commits the session produced.
    if let Some(arr) = commits["commits"].as_array() {
        if !arr.is_empty() {
            println!("\ncommits ({})", arr.len());
            for c in arr {
                let kind = c["kind"].as_str().unwrap_or("?");
                let sha = c["sha"].as_str().unwrap_or("-------");
                let subject = c["subject"].as_str().unwrap_or("");
                println!("  {sha:>8}  {kind:<6}  {}", truncate(subject, 60));
            }
        }
    }
    // W4/R13 — the structured outcome (only when explicitly fetched: bare
    // `show` already surfaced the plain 240-char `closed:` line above from
    // `detail` at zero extra cost; `--section outcome` pulls the richer
    // view-engine object — stop_reason + per-commit resolution).
    if want("outcome") && !all {
        if let Some(text) = outcome_header["outcome"]["text"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            println!("\noutcome");
            println!("  {}", truncate(text, 200));
            if let Some(sr) = outcome_header["outcome"]["stop_reason"].as_str() {
                println!("  stop_reason: {sr}");
            }
            if let Some(commits) = outcome_header["outcome"]["commits"].as_array() {
                for c in commits {
                    let resolved = if c["resolved"].as_bool().unwrap_or(false) {
                        "resolved"
                    } else {
                        "unresolved"
                    };
                    println!(
                        "  commit: {} {} ({resolved})",
                        c["sha"].as_str().unwrap_or("-------"),
                        truncate(c["subject"].as_str().unwrap_or(""), 60),
                    );
                }
            }
        }
    }
    // OL IDEA3 -- the checks the capture ran, newest 16, each flagged before
    // or after the last edit.
    if want("checks") {
        let block = checks_block_lines(&detail);
        if !block.is_empty() {
            println!();
            for line in block {
                println!("{line}");
            }
        }
    }
    // R4 — what the session researched / explored (kb & web searches,
    // subagents, skills, plan presentations).
    if let Some(arr) = research["research"].as_array() {
        if !arr.is_empty() {
            println!("\nresearched ({})", arr.len());
            for r in arr {
                let kind = r["kind"].as_str().unwrap_or("?");
                let query = r["query"].as_str().unwrap_or("");
                println!("  {kind:<10}  {}", truncate(query, 60));
            }
        }
    }
    // R5 — open comments raised on the artifacts this session touched.
    if let Some(arr) = comments["artifacts"].as_array() {
        let total = comments["total"].as_i64().unwrap_or(0);
        if total > 0 {
            println!(
                "\ncomments ({total} open on {} artifact{})",
                arr.len(),
                if arr.len() == 1 { "" } else { "s" }
            );
            for a in arr {
                let title = a["title"].as_str().unwrap_or("-");
                let kb = a["kb"].as_str().unwrap_or("?");
                println!("  {} [{kb}]", truncate(title, 56));
                if let Some(cl) = a["comments"].as_array() {
                    for c in cl {
                        println!("{}", session_comment_line(c));
                    }
                }
            }
        }
    }
    // W4/R13 — `want()`-gated: an unrequested `--section` must OMIT its
    // header entirely rather than print a misleading "(0)" (it was never
    // fetched, not genuinely empty).
    if want("memories") {
        let mem_list = memories["memories"].as_array();
        println!("\nmemories ({})", mem_list.map(|a| a.len()).unwrap_or(0));
        if let Some(arr) = mem_list {
            for m in arr {
                println!(
                    "  {}  {}",
                    m["id"].as_str().unwrap_or("-"),
                    m["title"].as_str().unwrap_or("-"),
                );
            }
        }
    }
    if want("touches") && touches["pending"].as_bool().unwrap_or(false) {
        println!("\ntouched artifacts: still being computed (run again shortly)");
    } else if want("touches") {
        let touched = touches["artifact_ids"].as_array();
        println!(
            "\ntouched artifacts ({}, {})",
            touched.map(|a| a.len()).unwrap_or(0),
            touches["confidence"].as_str().unwrap_or("?"),
        );
        if let Some(arr) = touched {
            for id in arr {
                println!("  {}", id.as_str().unwrap_or("-"));
            }
        }
    }
    // A4/A6 — files the session read/edited/wrote. In-corpus files show
    // their kb + artifact id; out-of-corpus files show the plain path.
    if want("files") {
        let file_rows = files["files"].as_array();
        println!(
            "\nfiles touched ({})",
            file_rows.map(|a| a.len()).unwrap_or(0)
        );
        if let Some(arr) = file_rows {
            for f in arr {
                let action = f["action"].as_str().unwrap_or("?");
                let path = f["path"].as_str().unwrap_or("-");
                let link = if f["in_corpus"].as_bool().unwrap_or(false) {
                    let kb = f["kb"].as_str().unwrap_or("?");
                    let id = f["target_artifact_id"].as_str().unwrap_or("?");
                    format!("  → {kb}/{id}")
                } else {
                    String::new()
                };
                println!("  {action:>5}  {}{link}", truncate(path, 60));
            }
        }
    }
    if !want("readings") {
        return Ok(());
    }
    // RP-track — what the human READ in the SPA during the session window
    // (distinct from "touched" = referenced by the agent in the transcript).
    let read = readings["readings"].as_array();
    println!(
        "\nread during session ({})",
        read.map(|a| a.len()).unwrap_or(0)
    );
    if let Some(arr) = read {
        for r in arr {
            let title = r["title"]
                .as_str()
                .or_else(|| r["source_relative"].as_str())
                .unwrap_or("-");
            let pct = r["read_pct"]
                .as_i64()
                .map(|p| format!("{p}%"))
                .unwrap_or_else(|| "—".into());
            println!("  {pct:>4}  {}", truncate(title, 64));
        }
    }
    Ok(())
}

/// `kb sessions of <artifact-id-or-path> [--kb]` (cli-grok Proposal 2 #2) —
/// the reverse link: which sessions touched this artifact, and how
/// (`GET /artifacts/{kb}/{artifact_id}/sessions`, previously unreachable from
/// the CLI at all). Resolves the target the SAME way every other
/// id-or-path-taking verb does (`http::resolve_artifact_target` — 12-hex
/// short-circuits, else the daemon's fuzzy `/lookup`).
pub async fn of(
    target: &str,
    kb: Option<&str>,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(15, bearer)?;
    let (resolved_kb, artifact_id) =
        http::resolve_artifact_target(kb, target, daemon, bearer).await?;
    let body: serde_json::Value = client
        .get(format!(
            "{url}/api/artifacts/{}/{}/sessions",
            http::encode_path_segment(&resolved_kb),
            http::encode_path_segment(&artifact_id)
        ))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }
    if let Some(line) = written_by_line(&body) {
        println!("{line}");
    }
    let empty: Vec<serde_json::Value> = Vec::new();
    let rows = body["sessions"].as_array().unwrap_or(&empty);
    if rows.is_empty() {
        println!("no captured session has touched {resolved_kb}/{artifact_id}");
        return Ok(());
    }
    println!(
        "{resolved_kb}/{artifact_id} — touched by {n} session(s):",
        n = rows.len()
    );
    for s in rows {
        let name = s["display_name"].as_str().unwrap_or("-");
        let kb_ = s["kb"].as_str().unwrap_or("-");
        let started = s["started_at"].as_i64().unwrap_or(0);
        let action = s["action"].as_str().unwrap_or("read");
        let authored = s["authored"].as_bool().unwrap_or(false);
        let badge = if authored { "  (authored here)" } else { "" };
        println!();
        println!(
            "  {ts}  [{kb_}]  {action:<5}  {name}{badge}",
            ts = format_started(started),
            name = truncate(name, 64),
        );
        if let Some(p) = s["first_user_prompt"].as_str().filter(|p| !p.is_empty()) {
            println!("      asked:   {}", truncate(p, 74));
        }
        if let Some(decisions) = s["decisions"].as_array() {
            for d in decisions {
                let prompt = d["prompt"].as_str().unwrap_or("");
                match d["answer"].as_str().filter(|a| !a.is_empty()) {
                    Some(a) => println!(
                        "      decided: {} → {}",
                        truncate(prompt, 46),
                        truncate(a, 24)
                    ),
                    None => println!("      decided: {}", truncate(prompt, 74)),
                }
            }
        }
        if let Some(commits) = s["commits"].as_array() {
            for c in commits {
                let kind = c["kind"].as_str().unwrap_or("commit");
                let sha = c["sha"]
                    .as_str()
                    .map(|s| format!("{s} "))
                    .unwrap_or_default();
                let subject = c["subject"].as_str().unwrap_or("");
                println!("      {kind}:  {sha}{}", truncate(subject, 66));
            }
        }
    }
    Ok(())
}

/// The first line of `kb sessions of` (PURE): the one session the daemon named
/// for the document, `None` when it named none. The daemon decides, so the web
/// says the same.
fn written_by_line(body: &serde_json::Value) -> Option<String> {
    let by = body.get("written_by")?;
    let sid = by["session_id"].as_str()?;
    let verb = match by["how"].as_str() {
        Some("edited") => "Edited by",
        _ => "Written by",
    };
    let name = by["display_name"]
        .as_str()
        .filter(|n| !n.is_empty())
        .unwrap_or(sid);
    let date = format_started(by["at"].as_i64().unwrap_or(0));
    let others = match by["others"].as_u64() {
        Some(n) if n > 0 => format!(" +{n} edited"),
        _ => String::new(),
    };
    Some(format!(
        "{verb} {}, {}{others}  [{sid}]",
        truncate(name, 64),
        date.split(' ').next().unwrap_or(&date),
    ))
}

/// `kb sessions relink-files [--apply]`: have the daemon recompute which
/// document every stored session file leads to. Only the daemon knows the
/// folders it is served, so there is no offline path. Prints counts and corpus
/// names, never a file path.
pub async fn relink_files(apply: bool, daemon: Option<&str>, bearer: Option<&str>) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    // One pass over every stored file of every capture.
    let client = http::client_with_timeout_and_bearer(3600, bearer)?;
    let body: serde_json::Value = client
        .post(format!("{url}{}", relink_files_path(apply)))
        .send()
        .await
        .with_context(|| format!("POST {url}/api/sessions/relink-files"))?
        .error_for_status()?
        .json()
        .await?;
    print!("{}", relink_files_report(&body));
    let mut stopped = false;
    for lane in body["degraded"].as_array().into_iter().flatten() {
        stopped = true;
        eprintln!(
            "warning: stopped early for kb {} ({})",
            lane["kb"].as_str().unwrap_or("?"),
            lane["error_class"].as_str().unwrap_or("other")
        );
    }
    if stopped {
        bail!("not every kb was finished; run it again");
    }
    Ok(())
}

/// The route + query for one run (PURE: pinned by a unit test).
fn relink_files_path(apply: bool) -> String {
    format!("/api/sessions/relink-files?apply={apply}")
}

/// What `kb sessions relink-files` prints (PURE).
fn relink_files_report(body: &serde_json::Value) -> String {
    let n = |v: &serde_json::Value, key: &str| v[key].as_u64().unwrap_or(0);
    let mut out = format!(
        "would_change={} changed={} scanned={}\n",
        n(body, "would_change"),
        n(body, "changed"),
        n(body, "scanned")
    );
    for t in body["targets"].as_array().into_iter().flatten() {
        out.push_str(&format!(
            "  {}: {} linked ({} on disk), {} unlinked, {} in all\n",
            t["kb"].as_str().unwrap_or("?"),
            n(t, "linked"),
            n(t, "on_disk"),
            n(t, "unlinked"),
            n(t, "rows")
        ));
    }
    let without: Vec<&str> = body["without_files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|kb| kb.as_str())
        .collect();
    if !without.is_empty() {
        out.push_str(&format!(
            "no session file leads to: {}\n",
            without.join(", ")
        ));
    }
    if body["apply"] != serde_json::json!(true) && n(body, "would_change") > 0 {
        out.push_str("nothing was written; repeat with --apply\n");
    }
    out
}

/// `kb sessions commit-map [--since] [--limit] [--offset]` (cli-grok
/// Proposal 2 #3) — the flat bulk commit↔session feed
/// (`GET /sessions/commit-map`), previously reachable only as an internal
/// paging helper for `provenance-report`. Human output = fixed-column
/// `sha · kind · resolved · sid · subject`.
pub async fn commit_map(
    since: Option<i64>,
    limit: u32,
    offset: u32,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(15, bearer)?;
    let limit_s = limit.to_string();
    let offset_s = offset.to_string();
    let mut params: Vec<(&str, &str)> = vec![("limit", &limit_s), ("offset", &offset_s)];
    let since_s;
    if let Some(s) = since {
        since_s = s.to_string();
        params.push(("since", &since_s));
    }
    let body: serde_json::Value = client
        .get(format!("{url}/api/sessions/commit-map"))
        .query(&params)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }
    let empty: Vec<serde_json::Value> = Vec::new();
    let rows = body["commits"].as_array().unwrap_or(&empty);
    if rows.is_empty() {
        println!("no commits recorded yet");
        return Ok(());
    }
    println!(
        "{} commit(s) · offset {offset}{}",
        rows.len(),
        body["next_offset"]
            .as_u64()
            .map(|n| format!(" · next-offset {n}"))
            .unwrap_or_default(),
    );
    for r in rows {
        let kind = r["kind"].as_str().unwrap_or("commit");
        let sha = r["sha_full"]
            .as_str()
            .or_else(|| r["sha"].as_str())
            .unwrap_or("-------");
        let resolved = if r["resolved"].as_bool().unwrap_or(false) {
            "✓"
        } else {
            " "
        };
        let sid = r["session_id"].as_str().unwrap_or("-");
        let sid8: String = sid.chars().take(8).collect();
        let subject = r["subject"].as_str().unwrap_or("");
        println!(
            "  {sha:<12}  {resolved}  {kind:<6}  {sid8}  [{kb}]  {}",
            truncate(subject, 60),
            kb = r["kb"].as_str().unwrap_or("-"),
        );
    }
    Ok(())
}

/// `kb sessions by-job <ulid>` (memo R8/ADD-2) — the grokclaude job join:
/// every session whose transcript recorded a `session_research` row
/// `kind="grok_job"` for this ulid (`GET /sessions/by-job/{ulid}`). Today
/// exclusively `driver` matches (a Claude Code session that INVOKED the
/// job); `child` matches (the grokclaude job's own capture) arrive in W5 —
/// the wire shape and this presenter already carry the distinction.
pub async fn by_job(
    ulid: &str,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(10, bearer)?;
    let body: serde_json::Value = client
        .get(format!(
            "{url}/api/sessions/by-job/{}",
            http::encode_path_segment(ulid)
        ))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }
    let empty: Vec<serde_json::Value> = Vec::new();
    let matches = body["matches"].as_array().unwrap_or(&empty);
    if matches.is_empty() {
        println!("no session recorded invoking grokclaude job {ulid}");
        return Ok(());
    }
    println!("grokclaude job {ulid} — {} link(s):", matches.len());
    for m in matches {
        let role = m["role"].as_str().unwrap_or("driver");
        let name = m["display_name"].as_str().unwrap_or("-");
        let kb = m["kb"].as_str().unwrap_or("-");
        let started = m["started_at"].as_i64().unwrap_or(0);
        println!(
            "  {ts}  [{kb}]  {role:<6}  {}",
            truncate(name, 64),
            ts = format_started(started),
        );
    }
    Ok(())
}

/// `kb sessions resume <id>` — print a deterministic, LLM-free resume-context
/// block (goal + branch + edited files + decisions) you can paste into a fresh
/// session to pick up where this one left off. S10.
///
/// W4/Proposal-2#5 — `--json` (the one sessions verb that had none) emits the
/// SAME combined payload `show --json` shapes its `session`/`files`/
/// `decisions`/`commits` keys from, plus the computed `resume_command`.
pub async fn resume(
    session_id: &str,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(10, bearer)?;
    let seg = http::encode_path_segment(session_id);
    let detail: serde_json::Value = client
        .get(format!("{url}/api/sessions/{seg}"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let files: serde_json::Value = client
        .get(format!("{url}/api/sessions/{seg}/files"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let decisions: serde_json::Value = client
        .get(format!("{url}/api/sessions/{seg}/decisions"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let commits: serde_json::Value = client
        .get(format!("{url}/api/sessions/{seg}/commits"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    if json {
        let resume_command = resume_command_for_detail(&detail, session_id);
        let combined = serde_json::json!({
            "session": detail,
            "files": files["files"],
            "decisions": decisions["decisions"],
            "commits": commits["commits"],
            "resume_command": resume_command,
        });
        println!("{}", serde_json::to_string_pretty(&combined)?);
        return Ok(());
    }

    let name = detail["display_name"]
        .as_str()
        .or_else(|| detail["session_id"].as_str())
        .unwrap_or("-");
    println!("Resuming: {name}");
    if let Some(goal) = detail["first_user_prompt"].as_str() {
        println!("Goal: {goal}");
    }
    let mut where_ = Vec::new();
    if let Some(c) = detail["cwd"].as_str() {
        where_.push(c.to_string());
    }
    if let Some(b) = detail["git_branch"].as_str() {
        where_.push(format!("branch {b}"));
    }
    if !where_.is_empty() {
        println!("{}", where_.join(" · "));
    }
    for line in super::session_link::lines_of(&detail) {
        println!("{line}");
    }
    if let Some(arr) = files["files"].as_array() {
        let edited: Vec<&serde_json::Value> = arr
            .iter()
            .filter(|f| f["action"].as_str() != Some("read"))
            .collect();
        if !edited.is_empty() {
            println!("\nEdited ({}):", edited.len());
            for f in edited.iter().take(30) {
                println!("  - {}", f["path"].as_str().unwrap_or("-"));
            }
        }
    }
    if let Some(arr) = decisions["decisions"].as_array() {
        if !arr.is_empty() {
            println!("\nDecisions:");
            for d in arr {
                if d["kind"].as_str() == Some("plan") {
                    println!("  - plan approved");
                } else {
                    println!(
                        "  - {} → {}",
                        d["prompt"].as_str().unwrap_or("-"),
                        d["answer"].as_str().unwrap_or("?"),
                    );
                }
            }
        }
    }
    if let Some(arr) = commits["commits"].as_array() {
        if !arr.is_empty() {
            println!("\nCommitted ({}):", arr.len());
            for c in arr {
                println!(
                    "  - {} {}",
                    c["sha"].as_str().unwrap_or("-------"),
                    c["subject"]
                        .as_str()
                        .unwrap_or(c["kind"].as_str().unwrap_or("")),
                );
            }
        }
    }
    // OL IDEA3 -- the checks line and the missing-commit line, before the
    // resume command.
    let evidence = resume_evidence_lines(&detail);
    if !evidence.is_empty() {
        println!();
        for line in evidence {
            println!("{line}");
        }
    }
    // W4/R13/O4 — the resume hint is harness-aware: `SessionOut.harness`
    // rides the wire (V0029) for every online read, so `resume` never has to
    // guess or re-parse the transcript the way the offline export/rehydrate
    // verbs do.
    println!(
        "\nResume: {}",
        resume_command_for_detail(&detail, session_id)
    );
    Ok(())
}

/// The project a session counts to. A daemon from before the field knows only
/// the key of its folder.
fn project_of(session: &serde_json::Value) -> Option<&str> {
    let named = |field: &str| session[field].as_str().filter(|p| !p.is_empty());
    named("project").or_else(|| named("project_key"))
}

/// AH3 — the resume command for a daemon session detail. A segment part
/// resumes under the chain's raw id (`segment_of`), the only id its harness
/// knows; the same rule `SessionOut.resume` and live-status use.
fn resume_command_for_detail(detail: &serde_json::Value, session_id: &str) -> String {
    let harness = detail["harness"]
        .as_str()
        .unwrap_or(kb_core::sessions::HARNESS_DEFAULT);
    let id = detail["segment_of"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(session_id);
    super::session_bundle::resume_hint(harness, id, detail["cwd"].as_str())
}

/// `kb why <file>` (R2) — the past sessions that touched a file and the
/// reasoning (prompt / decisions / commits) that produced it. Episodic-memory
/// retrieval, recall-shaped output.
pub async fn why(path: &str, daemon: Option<&str>, bearer: Option<&str>, json: bool) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(10, bearer)?;
    let body: serde_json::Value = client
        .get(format!("{url}/api/why"))
        .query(&[("path", path)])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }
    let empty: Vec<serde_json::Value> = Vec::new();
    let sessions = body["sessions"].as_array().unwrap_or(&empty);
    let basename = body["basename"].as_str().unwrap_or(path);
    if sessions.is_empty() {
        println!("no captured session has touched {basename}");
        return Ok(());
    }
    println!(
        "why {basename} — {n} session(s), newest first",
        n = sessions.len()
    );
    for s in sessions {
        let name = s["display_name"].as_str().unwrap_or("-");
        let kb = s["kb"].as_str().unwrap_or("-");
        let started = s["started_at"].as_i64().unwrap_or(0);
        let action = s["action"].as_str().unwrap_or("");
        let fuzzy = s["confidence"].as_str() == Some("fuzzy");
        let badge = if fuzzy {
            "  [~basename match]"
        } else {
            "  [exact]"
        };
        // W4/R13/Proposal-3 — harness + project header (quiet default-claude
        // policy: only printed when non-empty/non-default).
        let harness = s["harness"].as_str().unwrap_or("claude");
        let harness_bit = if harness != "claude" {
            format!(" · {harness}")
        } else {
            String::new()
        };
        let project_bit = project_of(s).map(|p| format!(" · {p}")).unwrap_or_default();
        println!();
        println!(
            "◆ {ts}  [{kb}]{project_bit}{harness_bit}  {action:<5}  {name}{badge}",
            ts = format_started(started),
            name = truncate(name, 60),
        );
        if let Some(p) = s["first_user_prompt"].as_str().filter(|p| !p.is_empty()) {
            println!("  asked   {}", truncate(p, 74));
        }
        // R3/W4 — the closure: the single highest-value line in the redesign.
        if let Some(closed) = s["outcome"].as_str().filter(|p| !p.is_empty()) {
            println!("  ended   {}", truncate(closed, 74));
        }
        if let Some(decisions) = s["decisions"].as_array() {
            let bits: Vec<String> = decisions
                .iter()
                .map(|d| {
                    let prompt = d["prompt"].as_str().unwrap_or("");
                    match d["answer"].as_str().filter(|a| !a.is_empty()) {
                        Some(a) => format!("{} → {}", truncate(prompt, 30), truncate(a, 16)),
                        None => truncate(prompt, 40),
                    }
                })
                .collect();
            if !bits.is_empty() {
                println!("  decided {}", bits.join(" · "));
            }
        }
        // W4/R13 — commit resolution status (V0025 `resolved`).
        if let Some(commits) = s["commits"].as_array() {
            if let Some(first) = commits.first() {
                let sha = first["sha"].as_str().unwrap_or("-------");
                let subject = first["subject"].as_str().unwrap_or("");
                let resolved = if first["resolved"].as_bool().unwrap_or(false) {
                    "✓resolved"
                } else {
                    "unresolved"
                };
                let more = if commits.len() > 1 {
                    format!(" (+{})", commits.len() - 1)
                } else {
                    String::new()
                };
                println!("  commits {sha} {} {resolved}{more}", truncate(subject, 46));
            }
        }
        // W4/R13 — a deterministic drill-down hint (discoverable, zero magic).
        let sid8: String = s["session_id"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(8)
            .collect();
        if !sid8.is_empty() {
            println!("  next    kb sessions read {sid8}");
        }
    }
    Ok(())
}

/// `kb recollect <q>` (R3) — semantic "has this been done?" over past
/// sessions, recall-shaped output with the recency/staleness/error/commit
/// signals surfaced so the agent can weigh each match. `--raw` prints the
/// matched digest text per hit (the true rank surface, R1) rather than the
/// transcript — fetched via the doc body (digest REPLACES body, #11).
#[allow(clippy::too_many_arguments)]
pub async fn recollect(
    query: Option<&str>,
    similar_to: Option<&str>,
    folder: Option<&str>,
    project: Option<&str>,
    since: Option<&str>,
    limit: u32,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
    raw: bool,
    tree: Option<&str>,
) -> Result<()> {
    // R7 — exactly one of query / --similar-to (clap already blocks "both").
    let query = query.map(str::trim).filter(|s| !s.is_empty());
    if query.is_none() && similar_to.is_none() {
        return Err(anyhow!("pass a query or --similar-to <session_id>"));
    }
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(15, bearer)?;
    let limit_s = limit.to_string();
    let mut params: Vec<(&str, &str)> = vec![("limit", &limit_s)];
    match (query, similar_to) {
        (Some(q), _) => params.push(("q", q)),
        (None, Some(sid)) => params.push(("similar_to", sid)),
        _ => unreachable!("validated above"),
    }
    if let Some(f) = folder {
        params.push(("folder", f));
    }
    // W4/W3.A — the project axis (registry id, repository or raw project_key),
    // composes (AND) with --folder exactly as the server's `?project=` does.
    if let Some(p) = project {
        params.push(("project", p));
    }
    if let Some(s) = since {
        params.push(("since", s));
    }
    if let Some(t) = tree {
        params.push(("tree", t));
    }
    let body: serde_json::Value = client
        .get(format!("{url}/api/sessions/recollect"))
        .query(&params)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }
    let empty: Vec<serde_json::Value> = Vec::new();
    let rows = body["sessions"].as_array().unwrap_or(&empty);
    let ms = body["ms"].as_u64().unwrap_or(0);
    if rows.is_empty() {
        let label = query
            .map(|q| format!("“{q}”"))
            .unwrap_or_else(|| format!("session {}", similar_to.unwrap_or("?")));
        println!("no past session matches {label} — try a broader query");
        for note in recollect_notes(&body) {
            println!("{note}");
        }
        return Ok(());
    }
    println!("{} session(s) in {ms} ms", rows.len());
    for r in rows {
        let sid = r["session_id"].as_str().unwrap_or("-");
        let sid8: String = sid.chars().take(8).collect();
        let name = r["display_name"].as_str().unwrap_or("-");
        let kb = r["kb"].as_str().unwrap_or("-");
        let folder_label = r["folder"].as_str().unwrap_or("");
        let score = r["score"].as_f64().unwrap_or(0.0);
        let age = r["age_days"].as_i64().unwrap_or(0);
        let stale = r["stale"].as_bool().unwrap_or(false);
        let errs = r["error_count"].as_i64().unwrap_or(0);
        let commits = r["commit_count"].as_i64().unwrap_or(0);
        let harness = r["harness"].as_str().unwrap_or("claude");
        let where_ = match (folder_label.is_empty(), harness != "claude") {
            (false, true) => format!("[{kb}/{folder_label}] · {harness}"),
            (false, false) => format!("[{kb}/{folder_label}]"),
            (true, true) => format!("[{kb}] · {harness}"),
            (true, false) => format!("[{kb}]"),
        };
        // R3 discipline: staleness/success are SURFACED signals ONLY — never
        // reorder, never drop; the server's rank order is printed verbatim.
        let stale_badge = if stale { "  ⚠ stale" } else { "" };
        println!();
        println!(
            "◆ {score:.2}  {sid8}  {where_}  {name}",
            name = truncate(name, 50),
        );
        println!("      {age}d old  {errs} err  {commits} commits{stale_badge}");
        if let Some(helper) = r["helper_session_id"].as_str() {
            let helper8: String = helper.chars().take(8).collect();
            let helper_name = r["helper_name"].as_str().unwrap_or("-");
            println!(
                "      matched in helper  {helper8}  {}",
                truncate(helper_name, 50)
            );
        }
        // The other ways of the same conversation have no row of their own.
        for way in r["ways"].as_array().into_iter().flatten() {
            let way8: String = way["session_id"]
                .as_str()
                .unwrap_or("-")
                .chars()
                .take(8)
                .collect();
            let way_name = way["display_name"].as_str().unwrap_or("-");
            println!("      also in  {way8}  {}", truncate(way_name, 50));
        }
        if let Some(p) = r["first_user_prompt"].as_str().filter(|p| !p.is_empty()) {
            println!("      asked  {}", truncate(p, 70));
        }
        if let Some(closed) = r["outcome"].as_str().filter(|p| !p.is_empty()) {
            println!("      ended  {}", truncate(closed, 70));
        }
        // W4/R13/Proposal-3 `--raw` — `RecollectSessionOut.summary` IS the
        // digest excerpt (D1-B: title · first-prompt · closed) — the true
        // rank surface (R1), already on THIS response (zero extra fetch;
        // "the cheapest existing route" per the design is this one).
        if raw {
            match r["summary"].as_str().filter(|s| !s.is_empty()) {
                Some(digest) => println!("      raw    {digest}"),
                None => println!("      raw    (no digest excerpt recorded)"),
            }
        }
    }
    let notes = recollect_notes(&body);
    if !notes.is_empty() {
        println!("\n{}", notes.join("\n"));
    }
    Ok(())
}

/// What `recollect` did not look at: a corpus that was late or failed, and a
/// search that stopped before it had read everything.
fn recollect_notes(body: &serde_json::Value) -> Vec<String> {
    let lanes = body["degraded"].as_array().into_iter().flatten();
    lanes
        .map(|d| {
            let kb = d["kb"].as_str().unwrap_or("?");
            let class = d["error_class"].as_str().unwrap_or("other");
            if d["lane"] == "recollect.vector" {
                format!("{kb} was searched by words only, not by meaning ({class}).")
            } else {
                format!("{kb} did not answer ({class}), so its sessions are missing here.")
            }
        })
        .chain(unread_note(body).map(str::to_string))
        .collect()
}

fn unread_note(body: &serde_json::Value) -> Option<&'static str> {
    (body["more_not_read"] == true).then_some(
        "Not every captured session was looked at, so others may match. \
         Use more exact words, or --project or --since.",
    )
}

// ---- W0.6 — kb-code Wave 0 probes: by-commit, provenance-report, why-line ---

/// `kb sessions by-commit <sha>` — the sha→session reverse lookup
/// (`GET /api/sessions/by-commit?sha=`): every session_commits row across the
/// fleet whose sha/sha_full starts with the given full or short sha.
pub async fn by_commit(
    sha: &str,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(10, bearer)?;
    let body: serde_json::Value = client
        .get(format!("{url}/api/sessions/by-commit"))
        .query(&[("sha", sha)])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }
    let empty: Vec<serde_json::Value> = Vec::new();
    let matches = body["matches"].as_array().unwrap_or(&empty);
    if matches.is_empty() {
        println!("no session recorded a commit matching {sha}");
        return Ok(());
    }
    println!("{} match(es) for {sha}:", matches.len());
    for m in matches {
        let kb = m["kb"].as_str().unwrap_or("-");
        let name = m["display_name"].as_str().unwrap_or("-");
        let started = m["started_at"].as_i64().unwrap_or(0);
        let kind = m["kind"].as_str().unwrap_or("commit");
        let resolved = m["resolved"].as_bool().unwrap_or(false);
        let sha_disp = m["sha_full"]
            .as_str()
            .or_else(|| m["sha"].as_str())
            .unwrap_or("-------");
        let subject = m["subject"].as_str().unwrap_or("");
        println!();
        println!(
            "  {ts}  [{kb}]  {kind:<6} {sha_disp}{res}",
            ts = format_started(started),
            res = if resolved { "" } else { "  (unresolved)" },
        );
        println!("      {}", truncate(subject, 74));
        println!("      session: {}", truncate(name, 64));
        if let Some(trailers) = m["trailers"].as_array() {
            for t in trailers.iter().filter_map(|t| t.as_str()) {
                println!("      trailer: {t}");
            }
        }
    }
    Ok(())
}

/// One repo commit as parsed from `git log`, aligned with its own
/// `Kb-Session` trailer (a second, position-aligned `git log` pass).
#[derive(Debug, Clone)]
struct RepoCommit {
    full_sha: String,
    // `short_sha`/`date`/`subject` round out the parse (and are asserted by
    // `walk_repo_commits_pairs_trailer_with_the_right_commit`) but aren't
    // consumed by today's aggregate-only report — `#[allow(dead_code)]`
    // rather than dropping them, since a future per-commit `--json` listing
    // (or `why-line`-style debugging) wants them already parsed.
    #[allow(dead_code)]
    short_sha: String,
    /// `--date=short` display date (`YYYY-MM-DD`).
    #[allow(dead_code)]
    date: String,
    /// Author unix timestamp — `%ad`'s short form isn't comparable to the
    /// capture-era boundary, so `provenance_report` also asks for `%at`.
    at_unix: i64,
    #[allow(dead_code)]
    subject: String,
    has_trailer: bool,
}

/// Walk `git -C <repo> log --format='%H %h %ad %at %s' --date=short` (newest
/// first, from HEAD) plus a second, position-aligned pass over
/// `--format='%(trailers:key=Kb-Session,valueonly,unfold)'` for the trailer
/// check. The two passes rely on `git log`'s default (reverse-chronological)
/// order being identical run-to-run against the same ref state — true unless
/// a commit lands on the repo between the two invocations (a probe-tool-scale
/// risk, not a hard guarantee).
async fn walk_repo_commits(repo: &Path) -> Result<Vec<RepoCommit>> {
    let mut log = kb_core::vcs::git_command(repo, "log");
    log.args(["--format=%H %h %ad %at %s", "--date=short"]);
    let log_out = kb_core::vcs::git_output(log).await.context("run git log")?;
    if !log_out.status.success() {
        bail!(
            "git log failed: {}",
            String::from_utf8_lossy(&log_out.stderr).trim()
        );
    }
    let mut trailers = kb_core::vcs::git_command(repo, "log");
    trailers.arg("--format=%(trailers:key=Kb-Session,valueonly,unfold)");
    let trailer_out = kb_core::vcs::git_output(trailers)
        .await
        .context("run git log (trailers)")?;
    if !trailer_out.status.success() {
        bail!(
            "git log (trailers) failed: {}",
            String::from_utf8_lossy(&trailer_out.stderr).trim()
        );
    }
    let log_text = String::from_utf8_lossy(&log_out.stdout);
    let trailer_text = String::from_utf8_lossy(&trailer_out.stdout);
    let trailer_lines: Vec<&str> = trailer_text.lines().collect();

    let mut commits = Vec::new();
    for (i, line) in log_text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let mut parts = line.splitn(5, ' ');
        let (Some(full), Some(short), Some(date), Some(at)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let subject = parts.next().unwrap_or("").to_string();
        let has_trailer = trailer_lines.get(i).is_some_and(|t| !t.trim().is_empty());
        commits.push(RepoCommit {
            full_sha: full.to_ascii_lowercase(),
            short_sha: short.to_ascii_lowercase(),
            date: date.to_string(),
            at_unix: at.parse().unwrap_or(0),
            subject,
            has_trailer,
        });
    }
    Ok(commits)
}

/// One `commit-map` bulk-feed row, trimmed to what `provenance_report` needs.
#[derive(Debug, Clone)]
struct RecordedRow {
    sha: Option<String>,
    sha_full: Option<String>,
    started_at: i64,
}

/// Fetch the ENTIRE `GET /api/sessions/commit-map` feed, paging on
/// `next_offset` until a short page. Preferred over `by-commit` for
/// `provenance_report` (one bulk fetch vs. one round trip per commit).
async fn fetch_all_recorded_commits(
    url: &str,
    client: &reqwest::Client,
) -> Result<Vec<RecordedRow>> {
    let mut all = Vec::new();
    let mut offset: u64 = 0;
    const PAGE_LIMIT: u64 = 5000; // the server's MAX for /commit-map
    loop {
        let body: serde_json::Value = client
            .get(format!("{url}/api/sessions/commit-map"))
            .query(&[
                ("limit", PAGE_LIMIT.to_string()),
                ("offset", offset.to_string()),
            ])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let empty: Vec<serde_json::Value> = Vec::new();
        let page = body["commits"].as_array().unwrap_or(&empty);
        let got = page.len();
        for r in page {
            all.push(RecordedRow {
                sha: r["sha"].as_str().map(|s| s.to_ascii_lowercase()),
                sha_full: r["sha_full"].as_str().map(|s| s.to_ascii_lowercase()),
                started_at: r["started_at"].as_i64().unwrap_or(0),
            });
        }
        match body["next_offset"].as_u64() {
            Some(n) if got > 0 => offset = n,
            _ => break,
        }
    }
    Ok(all)
}

/// The FIRST-matching-bucket classification for one repo commit (Wave 0
/// W0.6's wedge instrument). Pure + unit-testable: no git/HTTP inside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProvenanceBucket {
    /// The commit carries its own `Kb-Session` trailer — exact join.
    Trailer,
    /// Not trailer-tagged, but the daemon's commit-map has a row whose
    /// sha/sha_full resolves to this commit.
    Recorded,
    /// Older than the earliest session capture the daemon knows about (no
    /// trailer, not recorded — kb-memory wasn't running yet).
    PreCapture,
    /// Inside the capture era, no trailer, not recorded.
    NonSession,
}

impl ProvenanceBucket {
    fn as_str(self) -> &'static str {
        match self {
            Self::Trailer => "trailer",
            Self::Recorded => "recorded",
            Self::PreCapture => "pre-capture",
            Self::NonSession => "non-session",
        }
    }
}

/// Classify one commit into the first matching bucket. `capture_era_start`
/// is `None` when the daemon holds no recorded commits at all (then
/// `pre-capture` can never fire — every non-trailer/non-recorded commit
/// falls to `non-session`).
fn classify_commit(
    has_trailer: bool,
    is_recorded: bool,
    commit_at_unix: i64,
    capture_era_start: Option<i64>,
) -> ProvenanceBucket {
    if has_trailer {
        ProvenanceBucket::Trailer
    } else if is_recorded {
        ProvenanceBucket::Recorded
    } else if capture_era_start.is_some_and(|start| commit_at_unix < start) {
        ProvenanceBucket::PreCapture
    } else {
        ProvenanceBucket::NonSession
    }
}

/// Does `full_sha` match any recorded row (`row.sha_full == full_sha`, or
/// `full_sha` starts with a recorded short `row.sha`)?
fn commit_is_recorded(
    full_sha: &str,
    recorded_full: &HashSet<String>,
    recorded_shorts: &[String],
) -> bool {
    recorded_full.contains(full_sha)
        || recorded_shorts
            .iter()
            .any(|s| full_sha.starts_with(s.as_str()))
}

/// The reverse direction — does a recorded row match any repo commit? (its
/// `sha_full` is one of `repo_full`, or its short `sha` is a prefix of one).
/// Feeds the orphan pass ("rebased-or-squashed").
fn row_matches_repo(row: &RecordedRow, repo_full: &HashSet<String>, repo_shas: &[String]) -> bool {
    if let Some(full) = &row.sha_full {
        if repo_full.contains(full) {
            return true;
        }
    }
    if let Some(short) = &row.sha {
        if repo_shas.iter().any(|c| c.starts_with(short.as_str())) {
            return true;
        }
    }
    false
}

/// `kb sessions provenance-report --repo <path>` — the WEDGE INSTRUMENT: for
/// every commit in the repo's history (from HEAD), classify it into the
/// FIRST matching bucket (trailer / recorded / pre-capture / non-session),
/// then a separate orphan pass counts recorded shas that match no commit in
/// the repo (rebased-or-squashed). Probe-grade measurement, not the final
/// wave-3 join — the classification ladder here is what wave-3 will refine.
pub async fn provenance_report(
    repo: &Path,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(30, bearer)?;

    let commits = walk_repo_commits(repo).await?;
    if commits.is_empty() {
        bail!("no commits found in {} (from HEAD)", repo.display());
    }
    let recorded = fetch_all_recorded_commits(&url, &client).await?;

    let recorded_full: HashSet<String> =
        recorded.iter().filter_map(|r| r.sha_full.clone()).collect();
    let recorded_shorts: Vec<String> = recorded.iter().filter_map(|r| r.sha.clone()).collect();
    let capture_era_start: Option<i64> = recorded.iter().map(|r| r.started_at).min();

    let mut buckets: [usize; 4] = [0; 4]; // trailer, recorded, pre-capture, non-session
    let mut era_buckets: [usize; 4] = [0; 4];
    let mut era_commit_count = 0usize;
    let mut classified: Vec<(&RepoCommit, ProvenanceBucket)> = Vec::with_capacity(commits.len());
    for c in &commits {
        let is_recorded = commit_is_recorded(&c.full_sha, &recorded_full, &recorded_shorts);
        let bucket = classify_commit(c.has_trailer, is_recorded, c.at_unix, capture_era_start);
        buckets[bucket_index(bucket)] += 1;
        if bucket != ProvenanceBucket::PreCapture {
            era_commit_count += 1;
            era_buckets[bucket_index(bucket)] += 1;
        }
        classified.push((c, bucket));
    }

    let repo_full: HashSet<String> = commits.iter().map(|c| c.full_sha.clone()).collect();
    let repo_shas: Vec<String> = commits.iter().map(|c| c.full_sha.clone()).collect();
    let orphan_count = recorded
        .iter()
        .filter(|r| !row_matches_repo(r, &repo_full, &repo_shas))
        .count();

    let total = commits.len();
    let bucket_json = |b: ProvenanceBucket| {
        let n = buckets[bucket_index(b)];
        serde_json::json!({
            "bucket": b.as_str(),
            "count": n,
            "pct": pct(n, total),
        })
    };
    let era_bucket_json = |b: ProvenanceBucket| {
        let n = era_buckets[bucket_index(b)];
        serde_json::json!({
            "bucket": b.as_str(),
            "count": n,
            "pct": pct(n, era_commit_count),
        })
    };
    let all_buckets = [
        ProvenanceBucket::Trailer,
        ProvenanceBucket::Recorded,
        ProvenanceBucket::PreCapture,
        ProvenanceBucket::NonSession,
    ];
    let non_era_buckets = [
        ProvenanceBucket::Trailer,
        ProvenanceBucket::Recorded,
        ProvenanceBucket::NonSession,
    ];

    if json {
        let body = serde_json::json!({
            "repo": repo.display().to_string(),
            "total_commits": total,
            "capture_era_start": capture_era_start,
            "capture_era_commit_count": era_commit_count,
            "buckets": all_buckets.iter().map(|b| bucket_json(*b)).collect::<Vec<_>>(),
            "capture_era_buckets": non_era_buckets.iter().map(|b| era_bucket_json(*b)).collect::<Vec<_>>(),
            "orphan_count": orphan_count,
        });
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }

    println!("provenance report · {}", repo.display());
    println!("  {total} commit(s) from HEAD");
    match capture_era_start {
        Some(start) => println!(
            "  capture era starts {} ({} commit(s) in-era)",
            format_started(start),
            era_commit_count
        ),
        None => println!("  no recorded session commits — capture era unknown"),
    }
    println!();
    println!("  overall:");
    for b in all_buckets {
        let n = buckets[bucket_index(b)];
        println!("    {:<12} {n:>6}  ({:>5.1}%)", b.as_str(), pct(n, total));
    }
    if era_commit_count > 0 {
        println!();
        println!("  capture-era subset ({era_commit_count} commits, pre-capture excluded):");
        for b in non_era_buckets {
            let n = era_buckets[bucket_index(b)];
            println!(
                "    {:<12} {n:>6}  ({:>5.1}%)",
                b.as_str(),
                pct(n, era_commit_count)
            );
        }
    }
    println!();
    println!("  orphans (recorded, no matching repo commit — rebased/squashed): {orphan_count}");
    Ok(())
}

fn bucket_index(b: ProvenanceBucket) -> usize {
    match b {
        ProvenanceBucket::Trailer => 0,
        ProvenanceBucket::Recorded => 1,
        ProvenanceBucket::PreCapture => 2,
        ProvenanceBucket::NonSession => 3,
    }
}

fn pct(n: usize, total: usize) -> f64 {
    if total == 0 {
        0.0
    } else {
        (n as f64) / (total as f64) * 100.0
    }
}

/// `git blame --porcelain` of one line of `file` as it stands in the work tree.
async fn blame_line(repo: &Path, file: &str, line: usize) -> Result<String> {
    let mut cmd = kb_core::vcs::git_command(repo, "blame");
    cmd.args(["-L", &format!("{line},{line}"), "--porcelain", "--", file]);
    let out = kb_core::vcs::git_output(cmd)
        .await
        .context("run git blame")?;
    if !out.status.success() {
        bail!(
            "git blame failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `kb sessions why-line <file>:<line> --repo <path>` — a THIN probe (not the
/// final wave-3 ladder): `git blame` the line → its commit's `Kb-Session`
/// trailer if any → else the `by-commit` daemon lookup → print
/// `{sha, subject, confidence, session_id?, display_name?}`.
/// `confidence` is `"trailer"` (exact, no daemon round trip needed),
/// `"exact"` (the daemon's commit-map matched the blamed sha), or `"none"`.
pub async fn why_line(
    file_line: &str,
    repo: &Path,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let (file, line) = parse_file_line(file_line)?;
    let stdout = blame_line(repo, &file, line).await?;
    let (sha, blame_subject) = parse_blame_porcelain(&stdout)
        .ok_or_else(|| anyhow!("could not parse `git blame` output for {file_line}"))?;
    // The all-zero sha is git's "uncommitted / working-tree" sentinel.
    let is_real_commit = sha.bytes().any(|b| b != b'0');

    let mut confidence = "none";
    let mut session_id: Option<String> = None;
    let mut display_name: Option<String> = None;
    let mut subject = blame_subject;

    if is_real_commit {
        let resolved = kb_core::vcs::resolve_commit(repo, &sha).await;
        if let Some(s) = resolved.subject.clone() {
            subject = Some(s);
        }
        if let Some(kb_sid) = resolved
            .trailers
            .iter()
            .find_map(|t| t.strip_prefix("Kb-Session:").map(str::trim))
        {
            confidence = "trailer";
            session_id = Some(kb_sid.to_string());
        } else if let Ok(url) = require_daemon(daemon, bearer).await {
            let client = http::client_with_timeout_and_bearer(10, bearer)?;
            let lookup_sha = resolved.sha_full.as_deref().unwrap_or(&sha);
            if lookup_sha.len() >= 7 {
                if let Ok(resp) = client
                    .get(format!("{url}/api/sessions/by-commit"))
                    .query(&[("sha", lookup_sha)])
                    .send()
                    .await
                {
                    if let Ok(resp) = resp.error_for_status() {
                        if let Ok(body) = resp.json::<serde_json::Value>().await {
                            if let Some(m) = body["matches"].as_array().and_then(|a| a.first()) {
                                confidence = "exact";
                                session_id = m["session_id"].as_str().map(str::to_string);
                                display_name = m["display_name"].as_str().map(str::to_string);
                            }
                        }
                    }
                }
            }
        }
    }

    if json {
        let body = serde_json::json!({
            "sha": sha,
            "subject": subject,
            "confidence": confidence,
            "session_id": session_id,
            "display_name": display_name,
        });
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }
    println!("{file_line}");
    println!(
        "  sha:        {sha}{}",
        if is_real_commit {
            ""
        } else {
            "  (uncommitted)"
        }
    );
    println!("  subject:    {}", subject.as_deref().unwrap_or("-"));
    println!("  confidence: {confidence}  [probe-grade — not the final wave-3 ladder]");
    if let Some(sid) = &session_id {
        println!("  session:    {sid}");
    }
    if let Some(name) = &display_name {
        println!("  session as: {}", truncate(name, 64));
    }
    Ok(())
}

/// Parse `git blame -L N,N --porcelain` output: the first line's leading
/// token is the sha; a `summary <text>` line (when present) is the subject.
fn parse_blame_porcelain(out: &str) -> Option<(String, Option<String>)> {
    let first = out.lines().next()?;
    let sha = first.split_whitespace().next()?.to_ascii_lowercase();
    let subject = out
        .lines()
        .find_map(|l| l.strip_prefix("summary "))
        .map(str::to_string);
    Some((sha, subject))
}

/// Split `<file>:<line>` on the LAST `:` (paths don't contain `:` on the
/// platforms this probe targets — see the module doc / README's WSL2 scope).
fn parse_file_line(spec: &str) -> Result<(String, usize)> {
    let (file, line) = spec
        .rsplit_once(':')
        .ok_or_else(|| anyhow!("expected <file>:<line>, got {spec:?}"))?;
    if file.is_empty() {
        return Err(anyhow!("expected <file>:<line>, got {spec:?}"));
    }
    let line: usize = line
        .parse()
        .map_err(|_| anyhow!("invalid line number in {spec:?}"))?;
    if line == 0 {
        bail!("line number must be >= 1");
    }
    Ok((file.to_string(), line))
}

pub(crate) async fn require_daemon(daemon: Option<&str>, bearer: Option<&str>) -> Result<String> {
    http::detect_daemon(daemon, bearer).await.ok_or_else(|| {
        anyhow!(
            "daemon not reachable{} — start it with `kb daemon`",
            daemon.map(|d| format!(" at {d}")).unwrap_or_default()
        )
    })
}

/// One open comment in `kb sessions show`. A row typed through a reader link
/// is named as such and its text quoted on its own line(s).
fn session_comment_line(c: &serde_json::Value) -> String {
    use crate::commands::provenance;
    let user = c["user"].as_str();
    let who = provenance::who(c["author"].as_str().unwrap_or("?"), user);
    let body = truncate(c["body"].as_str().unwrap_or(""), 64);
    if provenance::is_link(user) {
        format!("      ({who})\n{}", provenance::quote(&body, "        "))
    } else {
        format!("      ({who}) {body}")
    }
}

pub(crate) fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(n).collect();
        out.push('…');
        out
    }
}

pub(crate) fn format_started(unix: i64) -> String {
    if unix == 0 {
        return "—".into();
    }
    // Format YYYY-MM-DD HH:MM UTC without pulling in chrono for one
    // call site — same Hinnant civil_from_days inverse the kb_core
    // sessions parser uses.
    let days = unix.div_euclid(86_400);
    let time = unix.rem_euclid(86_400);
    let hour = time / 3600;
    let min = (time % 3600) / 60;
    // civil_from_days (Hinnant). Translated from C++.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {hour:02}:{min:02}Z")
}

// --- W3.R-b — `kb sessions replay` -----------------------------------------

/// Format a beat instant as `HH:MM:SS` UTC. Same clock-free arithmetic
/// `format_started` uses (no chrono for one call site).
fn fmt_clock(unix: i64) -> String {
    if unix <= 0 {
        return "--:--:--".into();
    }
    let time = unix.rem_euclid(86_400);
    let (h, m, s) = (time / 3600, (time % 3600) / 60, time % 60);
    format!("{h:02}:{m:02}:{s:02}")
}

/// Format the gap since the previous beat. `""` for the first beat (there is
/// nothing to be relative to); `+27s` / `+2m24s` / `+1h04m` after that.
fn fmt_gap(seq: usize, delta_secs: i64) -> String {
    if seq == 0 {
        return String::new();
    }
    let d = delta_secs.max(0);
    if d < 60 {
        format!("+{d}s")
    } else if d < 3_600 {
        format!("+{}m{:02}s", d / 60, d % 60)
    } else {
        format!("+{}h{:02}m", d / 3_600, (d % 3_600) / 60)
    }
}

/// Collapse a snippet to one deterministic line (a `new_string` hunk is
/// multi-line; a timeline row is not).
fn one_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !space && !out.is_empty() {
                out.push(' ');
                space = true;
            }
        } else {
            out.push(c);
            space = false;
        }
    }
    out.trim_end().to_string()
}

/// What one beat points AT: the resolved source-relative path when the daemon
/// matched it to an artifact, else the raw transcript path verbatim (a beat
/// out of every corpus is rendered as a plain path, never dropped), else the
/// beat's own label.
fn replay_beat_target(b: &serde_json::Value) -> String {
    let beat = &b["beat"];
    let kind = beat["kind"].as_str().unwrap_or("other");
    let mut s = String::new();
    match b["source_relative"]
        .as_str()
        .or_else(|| beat["path"].as_str())
    {
        Some(p) => {
            s.push_str(p);
            if let Some(lr) = beat["line_range"].as_array() {
                if lr.len() == 2 {
                    s.push_str(&format!(
                        " (L{}-L{})",
                        lr[0].as_i64().unwrap_or(0),
                        lr[1].as_i64().unwrap_or(0)
                    ));
                }
            }
            if let Some(h) = b["heading_slug"].as_str() {
                s.push_str(&format!(" #{h}"));
            }
        }
        None => {
            let d = beat["detail"].as_str().unwrap_or("");
            if matches!(kind, "prompt" | "assistant") {
                s.push_str(&format!("\"{}\"", truncate(&one_line(d), 60)));
            } else {
                s.push_str(&one_line(d));
            }
        }
    }
    if let Some(sn) = beat["snippet"].as_str() {
        s.push_str(&format!("  \"{}\"", truncate(&one_line(sn), 48)));
    }
    let count = beat["count"].as_i64().unwrap_or(1);
    if count > 1 {
        s.push_str(&format!(" ×{count}"));
    }
    s
}

/// Render `GET /api/sessions/{sid}/replay` as a deterministic textual
/// timeline: one line per beat, fixed columns, no colour and no terminal-width
/// dependence, so the output is golden-pinnable (the kb-list/1 grammar is
/// pinned this way in two crates) and diffable between runs.
///
/// The `--json` path prints the wire bytes VERBATIM instead, which is what
/// makes "if the SPA can show it, the CLI can print it" enforceable rather
/// than aspirational — both surfaces read the same bytes.
pub fn render_replay(v: &serde_json::Value) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "session   {}\n",
        v["session_id"].as_str().unwrap_or("-")
    ));
    out.push_str(&format!("kb        {}\n", v["kb"].as_str().unwrap_or("-")));
    let empty = Vec::new();
    let beats = v["beats"].as_array().unwrap_or(&empty);
    out.push_str(&format!(
        "beats     {} shown · {} matched · {} in timeline\n",
        beats.len(),
        v["matched"].as_i64().unwrap_or(0),
        v["total_beats"].as_i64().unwrap_or(0),
    ));
    // R7/S6 — only surfaced when non-default, so every existing golden
    // fixture (which never sets `window.from_seq`) renders byte-identically.
    let from_seq = v["window"]["from_seq"].as_i64().unwrap_or(0);
    if from_seq > 0 {
        out.push_str(&format!("window    from beat {from_seq} (--from-seq)\n"));
    }
    let dur = v["duration_secs"].as_i64().unwrap_or(0);
    out.push_str(&format!(
        "span      {} → {} ({}m{:02}s)\n",
        fmt_clock(v["started_at"].as_i64().unwrap_or(0)),
        fmt_clock(v["ended_at"].as_i64().unwrap_or(0)),
        dur / 60,
        dur % 60,
    ));
    if v["scrubbed"].as_bool().unwrap_or(false) {
        out.push_str(&format!(
            "scrubbed  {} redaction(s) applied before the timeline was built\n",
            v["redactions"].as_i64().unwrap_or(0)
        ));
    }
    if v["truncated"].as_bool().unwrap_or(false) {
        out.push_str(&format!(
            "truncated {} beat(s) dropped at the replay cap\n",
            v["dropped"].as_i64().unwrap_or(0)
        ));
    }
    out.push('\n');
    if beats.is_empty() {
        out.push_str("(no beats)\n");
        return out;
    }
    for b in beats {
        let beat = &b["beat"];
        let line = format!(
            "{}  {:<7}{:<10}{}",
            fmt_clock(beat["ts_unix"].as_i64().unwrap_or(0)),
            fmt_gap(
                beat["seq"].as_u64().unwrap_or(0) as usize,
                beat["delta_secs"].as_i64().unwrap_or(0)
            ),
            beat["kind"].as_str().unwrap_or("other"),
            replay_beat_target(b),
        );
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// `kb sessions replay <session_id>` — the session-replay/1 timeline over the
/// daemon's `GET /api/sessions/{sid}/replay`.
pub async fn replay(
    session_id: &str,
    artifact: Option<&str>,
    from_seq: Option<usize>,
    limit: Option<usize>,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    // A 33 MB capture is realistic: recover + (optional) scrub + parse is the
    // most expensive read in the sessions surface, so allow more than the
    // 10 s the metadata verbs use.
    let client = http::client_with_timeout_and_bearer(60, bearer)?;
    let mut req = client.get(format!(
        "{url}/api/sessions/{}/replay",
        http::encode_path_segment(session_id)
    ));
    if let Some(a) = artifact {
        req = req.query(&[("artifact", a)]);
    }
    // R7/S6 — the serve-window params: the daemon now computes the FULL
    // timeline and slices it here, so a long session's tail is reachable via
    // `--from-seq` rather than lost at the old 2,000-beat compute cap.
    if let Some(n) = from_seq {
        req = req.query(&[("from_seq", n.to_string())]);
    }
    if let Some(n) = limit {
        req = req.query(&[("limit", n.to_string())]);
    }
    let body = req.send().await?.error_for_status()?.text().await?;
    if json {
        // Verbatim wire bytes — same payload the SPA renders.
        println!("{body}");
        return Ok(());
    }
    let v: serde_json::Value =
        serde_json::from_str(&body).context("replay response was not JSON")?;
    print!("{}", render_replay(&v));
    Ok(())
}

/// `kb sessions backfill-project-key` — fill NULL `sessions.project_key`
/// from a path already on the row (`repo_root`, else `cwd`).
///
/// Dry-run unless `apply` is true (`--apply`). With a daemon running the
/// work goes through `POST /api/sessions/backfill-project-key`, so the
/// daemon's storage actor stays the single writer of every `index.db` (and
/// a run that changed rows bumps the index generation). Only when NO daemon
/// answers does it open each configured kb's `index.db` itself with
/// [`Db::open`] — nothing else is writing then. Prints
/// `would_change=<n> changed=<n>`; `apply == false` writes nothing.
pub async fn backfill_project_key(
    config: Option<&PathBuf>,
    apply: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    if let Some(url) = http::detect_daemon(daemon, bearer).await {
        let client = http::client_with_timeout_and_bearer(120, bearer)?;
        let resp = client
            .post(format!("{url}{}", backfill_project_key_path(apply)))
            .send()
            .await
            .with_context(|| format!("POST {url}/api/sessions/backfill-project-key"))?
            .error_for_status()?;
        let body: serde_json::Value = resp.json().await?;
        let (would, changed) = backfill_totals(&body)?;
        println!("would_change={would} changed={changed}");
        if let Some(d) = body.get("degraded").and_then(|d| d.as_array()) {
            for lane in d {
                eprintln!(
                    "warning: backfill failed for kb {} ({})",
                    lane["kb"].as_str().unwrap_or("?"),
                    lane["error_class"].as_str().unwrap_or("other")
                );
            }
        }
        return Ok(());
    }
    backfill_project_key_offline(config, apply)
}

/// The route + query for one run (PURE: pinned by a unit test).
pub(crate) fn backfill_project_key_path(apply: bool) -> String {
    format!("/api/sessions/backfill-project-key?apply={apply}")
}
/// `kb sessions card <sid> [--json]` — GET the daemon-rendered
/// `kb-session-card/1` and print its `text` verbatim (human), or the
/// whole card JSON (`--json`). The CLI NEVER renders card lanes; the
/// daemon fills `text` and the CLI only prints it. A missing session
/// aborts with the same not-found error other `kb sessions` verbs use.
pub async fn session_card(
    session_id: &str,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(10, bearer)?;
    let card: serde_json::Value = client
        .get(format!("{url}{}", session_card_path(session_id)))
        .send()
        .await?
        .error_for_status()
        .with_context(|| format!("session {session_id} not found"))?
        .json()
        .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&card)?);
        return Ok(());
    }
    let text = card
        .get("text")
        .and_then(|t| t.as_str())
        .ok_or_else(|| anyhow!("session card reply has no `text` field"))?;
    print!("{text}");
    Ok(())
}

/// `kb sessions brief <id-or-prefix> [--budget N] [--json]` (BRIEF13) - GET
/// the daemon-rendered `kb-session-brief/1` and print its `text` verbatim
/// (human), or the whole brief JSON (`--json`). The CLI NEVER renders a
/// brief of its own: the daemon fills `text` and the CLI only prints it.
/// The daemon resolves a unique id prefix; an ambiguous prefix (409) prints
/// the candidates and fails; a missing session aborts with the same
/// not-found error other `kb sessions` verbs use.
pub async fn session_brief(
    session_id: &str,
    budget: Option<usize>,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let url = require_daemon(daemon, bearer).await?;
    let session_id: &str =
        &super::session_terminal::session_id_for(session_id, daemon, bearer).await?;
    let client = http::client_with_timeout_and_bearer(30, bearer)?;
    let resp = client
        .get(format!("{url}{}", session_brief_path(session_id, budget)))
        .send()
        .await?;
    if resp.status().as_u16() == 409 {
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        bail!("{}", ambiguous_brief_message(session_id, &body));
    }
    let status = resp.status();
    if !status.is_success() {
        bail!("{}", brief_error_message(status.as_u16(), session_id));
    }
    let brief: serde_json::Value = resp.json().await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&brief)?);
        return Ok(());
    }
    let text = brief
        .get("text")
        .and_then(|t| t.as_str())
        .ok_or_else(|| anyhow!("session brief reply has no `text` field"))?;
    print!("{text}");
    Ok(())
}

/// What a non-success, non-409 brief reply means to the operator (PURE):
/// only a 404 is "not found"; a 401 is the bearer; anything else is the
/// daemon failing, never a missing session.
pub(crate) fn brief_error_message(status: u16, session_id: &str) -> String {
    match status {
        404 => format!("session {session_id} not found"),
        401 => "unauthorized (401): the daemon rejected the bearer token (the one `kb token \
                show` prints)"
            .to_string(),
        403 => "forbidden (403): the daemon refused this request".to_string(),
        s if s >= 500 => {
            format!("the daemon failed to build the brief for {session_id} (HTTP {s})")
        }
        s => format!("unexpected reply from the daemon for {session_id} (HTTP {s})"),
    }
}

/// The brief route for one session (PURE: pinned by a unit test). `budget`
/// is passed through verbatim; the daemon clamps it.
pub(crate) fn session_brief_path(session_id: &str, budget: Option<usize>) -> String {
    let base = format!(
        "/api/sessions/{}/brief",
        http::encode_path_segment(session_id)
    );
    match budget {
        Some(n) => format!("{base}?budget={n}"),
        None => base,
    }
}

/// The 409 body's candidates as printable lines (PURE).
pub(crate) fn ambiguous_brief_message(prefix: &str, body: &serde_json::Value) -> String {
    let mut out = format!("session id prefix {prefix:?} is ambiguous; candidates:");
    if let Some(list) = body.get("candidates").and_then(|c| c.as_array()) {
        for c in list {
            out.push_str(&format!(
                "\n  {}  {}  {}  {}",
                c["session_id"].as_str().unwrap_or("?"),
                c["harness"].as_str().unwrap_or("?"),
                c["kb"].as_str().unwrap_or("?"),
                c["title"].as_str().unwrap_or("")
            ));
        }
    }
    out
}

/// The card route for one session (PURE: pinned by a unit test).
pub(crate) fn session_card_path(session_id: &str) -> String {
    format!(
        "/api/sessions/{}/card",
        http::encode_path_segment(session_id)
    )
}

/// `(would_change, changed)` out of the route's reply.
pub(crate) fn backfill_totals(body: &serde_json::Value) -> Result<(u64, u64)> {
    let field = |k: &str| {
        body.get(k)
            .and_then(|v| v.as_u64())
            .ok_or_else(|| anyhow!("backfill-project-key: reply has no `{k}` count"))
    };
    Ok((field("would_change")?, field("changed")?))
}

/// No daemon: open every configured kb `index.db` directly.
fn backfill_project_key_offline(config: Option<&PathBuf>, apply: bool) -> Result<()> {
    let cfg_path = super::resolve_config_path(config)?;
    let cfg = super::load_config_or_default(&cfg_path)?;
    let paths = KbPaths::new(cfg.daemon.name.as_deref().unwrap_or("default"))?;
    let mut would_change = 0u64;
    let mut changed = 0u64;
    let mut opened = 0usize;
    for name in cfg.kb.keys() {
        let sqlite = paths.kb_sqlite(name);
        if !sqlite.is_file() {
            continue;
        }
        let mut db = Db::open(&sqlite).with_context(|| format!("open {}", sqlite.display()))?;
        let (would, did) = db.sessions_backfill_project_key(apply)?;
        would_change += would;
        changed += did;
        opened += 1;
    }
    if opened == 0 {
        bail!(
            "no kb index.db found — configure a corpus and index it first \
             (sessions rows live in each kb's index.db)"
        );
    }
    println!("would_change={would_change} changed={changed}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_command_for_detail_uses_the_raw_id_of_a_segment_part() {
        use serde_json::json;
        assert_eq!(
            resume_command_for_detail(
                &json!({"harness":"omp","session_id":"raw-p02","segment_of":"raw"}),
                "raw-p02"
            ),
            "omp -r raw"
        );
        assert_eq!(
            resume_command_for_detail(&json!({"harness":"grok","cwd":"/w/x"}), "s1"),
            "grok -r s1 --cwd /w/x"
        );
        assert_eq!(resume_command_for_detail(&json!({}), "s1"), "claude -r s1");
    }

    /// v044-X3 (A4.f6): the CLI no longer writes `index.db` behind a running
    /// daemon's back — it names the route, the dry-run default is explicit
    /// on the wire, and the reply's counts are what gets printed.
    #[test]
    fn backfill_goes_through_the_daemon_route_dry_run_by_default() {
        assert_eq!(
            backfill_project_key_path(false),
            "/api/sessions/backfill-project-key?apply=false"
        );
        assert_eq!(
            backfill_project_key_path(true),
            "/api/sessions/backfill-project-key?apply=true"
        );
        let body = serde_json::json!({"apply": true, "would_change": 3, "changed": 2, "kbs": []});
        assert_eq!(backfill_totals(&body).unwrap(), (3, 2));
        assert!(backfill_totals(&serde_json::json!({})).is_err());
    }

    /// A3 — the card route builder is pure (id verbatim, unreserved ids
    /// unchanged, segment-escaping for ids with reserved chars).
    #[test]
    fn session_card_path_names_the_card_route_of_one_session() {
        assert_eq!(session_card_path("sess-1"), "/api/sessions/sess-1/card");
        assert_eq!(session_card_path("a/b"), "/api/sessions/a%2Fb/card");
    }

    /// BRIEF13 - the brief route builder is pure; the budget rides verbatim.
    #[test]
    fn session_brief_path_names_the_brief_route_of_one_session() {
        assert_eq!(
            session_brief_path("sess-1", None),
            "/api/sessions/sess-1/brief"
        );
        assert_eq!(
            session_brief_path("sess-1", Some(800)),
            "/api/sessions/sess-1/brief?budget=800"
        );
        assert_eq!(
            session_brief_path("a/b", Some(1)),
            "/api/sessions/a%2Fb/brief?budget=1"
        );
    }

    #[test]
    fn brief_error_message_tells_the_failure_classes_apart() {
        assert_eq!(brief_error_message(404, "s-1"), "session s-1 not found");
        assert!(brief_error_message(401, "s-1").starts_with("unauthorized (401)"));
        assert!(!brief_error_message(401, "s-1").contains("not found"));
        for st in [500u16, 503] {
            let m = brief_error_message(st, "s-1");
            assert!(m.contains(&format!("HTTP {st}")), "{m}");
            assert!(!m.contains("not found"), "{m}");
        }
    }

    #[test]
    fn ambiguous_brief_message_lists_every_candidate() {
        let body = serde_json::json!({"candidates": [
            {"session_id": "abc-1", "kb": "k", "harness": "claude", "title": "T one"},
            {"session_id": "abc-2", "kb": "k", "harness": "omp", "title": null}
        ]});
        let m = ambiguous_brief_message("abc", &body);
        assert!(m.starts_with("session id prefix \"abc\" is ambiguous"));
        assert!(m.contains("\n  abc-1  claude  k  T one"));
        assert!(m.contains("\n  abc-2  omp  k  "));
    }

    #[test]
    fn sessions_show_names_a_reader_link_comment() {
        let link = serde_json::json!({"author": "you", "user": "k.1@reader", "body": "a\n  ↳ r_1 you: ok"});
        let out = session_comment_line(&link);
        assert!(
            out.contains("(reader link `k.1@reader`, not the operator)"),
            "{out}"
        );
        assert!(
            out.lines().skip(1).all(|l| l.starts_with("        >")),
            "{out}"
        );
        let op = serde_json::json!({"author": "you", "body": "hello"});
        assert_eq!(session_comment_line(&op), "      (you) hello");
    }

    #[test]
    fn truncate_caps_at_n_with_ellipsis() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello world", 5), "hello…");
    }

    #[test]
    fn written_by_line_says_who_when_and_how_many_others() {
        let mut body = serde_json::json!({"sessions": [], "written_by": {
            "session_id": "s-1", "kb": "sessions", "display_name": "Plan the garden",
            "harness": "claude", "at": 1_779_616_800, "how": "wrote", "others": 0
        }});
        assert_eq!(
            written_by_line(&body).unwrap(),
            "Written by Plan the garden, 2026-05-24  [s-1]"
        );
        body["written_by"]["how"] = "edited".into();
        body["written_by"]["others"] = 2.into();
        assert_eq!(
            written_by_line(&body).unwrap(),
            "Edited by Plan the garden, 2026-05-24 +2 edited  [s-1]"
        );
        assert_eq!(written_by_line(&serde_json::json!({"sessions": []})), None);
    }

    #[test]
    fn relink_files_is_a_dry_run_that_says_so() {
        assert_eq!(
            relink_files_path(false),
            "/api/sessions/relink-files?apply=false"
        );
        assert_eq!(
            relink_files_path(true),
            "/api/sessions/relink-files?apply=true"
        );
        let mut body = serde_json::json!({
            "apply": false, "scanned": 9, "would_change": 4, "changed": 0,
            "targets": [{"kb": "notes", "linked": 4, "on_disk": 3, "unlinked": 0, "rows": 5}],
            "without_files": ["docs", "ideas"],
        });
        assert_eq!(
            relink_files_report(&body),
            "would_change=4 changed=0 scanned=9\n\
             \x20 notes: 4 linked (3 on disk), 0 unlinked, 5 in all\n\
             no session file leads to: docs, ideas\n\
             nothing was written; repeat with --apply\n"
        );
        body["apply"] = true.into();
        assert!(!relink_files_report(&body).contains("--apply"));
    }

    #[test]
    fn format_started_renders_known_unix() {
        // 2026-05-24 10:00:00 UTC = 1_779_616_800 (matches the
        // kb_core sessions module's own test fixture).
        assert_eq!(format_started(1_779_616_800), "2026-05-24 10:00Z");
        assert_eq!(format_started(0), "—");
    }

    // --- W0.6 probe unit tests ------------------------------------------

    #[test]
    fn parse_file_line_splits_on_last_colon() {
        assert_eq!(
            parse_file_line("src/main.rs:42").unwrap(),
            ("src/main.rs".to_string(), 42)
        );
        assert!(parse_file_line("no-colon-here").is_err());
        assert!(parse_file_line(":42").is_err(), "empty file component");
        assert!(parse_file_line("f.rs:0").is_err(), "line must be >= 1");
        assert!(parse_file_line("f.rs:nope").is_err());
    }

    #[test]
    fn parse_blame_porcelain_extracts_sha_and_summary() {
        let out = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef 12 12 1\n\
                    author kb-test\n\
                    summary feat: the real subject\n\
                    filename src/main.rs\n\
                    \tlet x = 1;\n";
        let (sha, subject) = parse_blame_porcelain(out).unwrap();
        assert_eq!(sha, "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef");
        assert_eq!(subject.as_deref(), Some("feat: the real subject"));
    }

    #[test]
    fn parse_blame_porcelain_none_on_empty_input() {
        assert!(parse_blame_porcelain("").is_none());
    }

    #[test]
    fn classify_commit_trailer_wins_over_everything() {
        // A trailer-tagged commit is `trailer` even if it's also recorded
        // and technically pre-capture — trailer is the FIRST-matching rule.
        assert_eq!(
            classify_commit(true, true, 100, Some(200)),
            ProvenanceBucket::Trailer
        );
    }

    #[test]
    fn classify_commit_recorded_beats_pre_capture_and_non_session() {
        assert_eq!(
            classify_commit(false, true, 100, Some(200)),
            ProvenanceBucket::Recorded
        );
    }

    #[test]
    fn classify_commit_pre_capture_only_when_era_known_and_earlier() {
        assert_eq!(
            classify_commit(false, false, 100, Some(200)),
            ProvenanceBucket::PreCapture
        );
        // On-or-after the era start is NOT pre-capture.
        assert_eq!(
            classify_commit(false, false, 200, Some(200)),
            ProvenanceBucket::NonSession
        );
    }

    #[test]
    fn classify_commit_unknown_era_never_yields_pre_capture() {
        // No recorded commits at all → era boundary unknown → every
        // non-trailer/non-recorded commit falls to non-session.
        assert_eq!(
            classify_commit(false, false, 1, None),
            ProvenanceBucket::NonSession
        );
    }

    #[test]
    fn commit_is_recorded_matches_full_and_short_prefix() {
        let full: HashSet<String> = ["aaaa000011112222333344445555666677778888".to_string()]
            .into_iter()
            .collect();
        let shorts = vec!["bbbb000".to_string()];
        assert!(commit_is_recorded(
            "aaaa000011112222333344445555666677778888",
            &full,
            &shorts
        ));
        assert!(commit_is_recorded(
            "bbbb0001111222233334444555566667777888899",
            &full,
            &shorts
        ));
        assert!(!commit_is_recorded(
            "cccc0000000000000000000000000000000000",
            &full,
            &shorts
        ));
    }

    #[test]
    fn row_matches_repo_checks_both_directions() {
        let repo_full: HashSet<String> = ["1111222233334444555566667777888899990000".to_string()]
            .into_iter()
            .collect();
        let repo_shas = vec!["1111222233334444555566667777888899990000".to_string()];
        let matching = RecordedRow {
            sha: Some("1111222".to_string()),
            sha_full: None,
            started_at: 0,
        };
        let orphan = RecordedRow {
            sha: Some("deadbee".to_string()),
            sha_full: None,
            started_at: 0,
        };
        assert!(row_matches_repo(&matching, &repo_full, &repo_shas));
        assert!(!row_matches_repo(&orphan, &repo_full, &repo_shas));
    }

    #[test]
    fn pct_handles_zero_total() {
        assert_eq!(pct(0, 0), 0.0);
        assert_eq!(pct(1, 4), 25.0);
    }

    // --- scratch-git-repo integration (real `git`, present in dev/CI) -----

    fn run_git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.email=test@kb",
                "-c",
                "user.name=kb-test",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?} failed");
    }

    #[tokio::test]
    async fn walk_repo_commits_pairs_trailer_with_the_right_commit() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        run_git(&root, &["init", "-q"]);
        std::fs::write(root.join("a.txt"), "one").unwrap();
        run_git(&root, &["add", "a.txt"]);
        run_git(&root, &["commit", "-q", "-m", "plain: no trailer"]);
        std::fs::write(root.join("a.txt"), "two").unwrap();
        run_git(&root, &["add", "a.txt"]);
        run_git(
            &root,
            &["commit", "-q", "-m", "feat: tagged\n\nKb-Session: sess-abc"],
        );

        let commits = walk_repo_commits(&root).await.unwrap();
        assert_eq!(commits.len(), 2);
        // Newest first (git log default order).
        assert!(
            commits[0].has_trailer,
            "the newest commit carries the trailer"
        );
        assert_eq!(commits[0].subject, "feat: tagged");
        assert!(!commits[1].has_trailer, "the older commit has none");
        assert_eq!(commits[1].subject, "plain: no trailer");
        assert!(commits[0].at_unix > 0);
        assert_eq!(commits[0].full_sha.len(), 40);
        assert!(commits[0].full_sha.starts_with(&commits[0].short_sha));
    }

    /// The probes run git in whatever repository `--repo` names; none of the
    /// programs that repository's configuration names may run.
    #[tokio::test]
    async fn repo_probes_never_run_a_program_the_repository_names() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let root = dir.join("repo");
        let marker = dir.join("marker");
        std::fs::create_dir(&root).unwrap();
        run_git(&root, &["init", "-q"]);
        std::fs::write(root.join(".gitattributes"), "*.txt diff=evil filter=evil\n").unwrap();
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-q", "-m", "first"]);
        let evil = format!("touch '{}'; false", marker.display());
        for key in [
            "core.pager",
            "core.fsmonitor",
            "diff.external",
            "diff.evil.textconv",
            "filter.evil.clean",
        ] {
            run_git(&root, &["config", key, &evil]);
        }
        run_git(&root, &["config", "filter.evil.required", "true"]);
        // Newer than the index, so the work tree has to be read.
        std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();

        let commits = walk_repo_commits(&root).await.unwrap();
        assert_eq!(commits.len(), 1);
        let blame = blame_line(&root, "a.txt", 1).await.unwrap();
        let (sha, _) = parse_blame_porcelain(&blame).unwrap();
        assert_eq!(sha, commits[0].full_sha);
        assert_eq!(crate::commands::memory::current_repo_slug_in(&root), "repo");
        assert!(!marker.exists(), "a program named by the repository ran");

        // The fixture is live: plain git does run them.
        let _ = std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["blame", "--porcelain", "--", "a.txt"])
            .output()
            .unwrap();
        assert!(marker.exists(), "the hostile configuration is inert");
    }

    #[tokio::test]
    async fn walk_repo_commits_errors_on_non_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let err = walk_repo_commits(tmp.path()).await.unwrap_err();
        assert!(err.to_string().contains("git log"));
    }
}

/// W3.R-b — the `kb sessions replay` human renderer is GOLDEN-PINNED, exactly
/// as the kb-list/1 Markdown grammar is pinned in kb-core and kb-cli. The
/// output is a deterministic, colour-free, width-independent timeline: a
/// change to a column or a target rule has to be made deliberately here.
#[cfg(test)]
mod replay_render_tests {
    use super::*;
    use serde_json::json;

    fn wire() -> serde_json::Value {
        json!({
            "grammar": "session-replay/1",
            "session_id": "9f8b7182-d433-4a1e-9c2b-000000000001",
            "kb": "sessions",
            "artifact_id": "aaaabbbbcccc",
            "started_at": 1_753_524_251_i64,
            "ended_at": 1_753_524_715_i64,
            "duration_secs": 464,
            "records": 812,
            "metadata_skipped": 5,
            "out_of_order": 0,
            "collapsed": 3,
            "truncated": false,
            "dropped": 0,
            "total_beats": 4,
            "matched": 4,
            "scrubbed": false,
            "redactions": 0,
            "beats": [
                {
                    "beat": {
                        "seq": 0, "ts_unix": 1_753_524_251_i64, "delta_secs": 0,
                        "kind": "prompt",
                        "detail": "read the sessions recon and tell me what is missing",
                        "count": 1
                    }
                },
                {
                    "beat": {
                        "seq": 1, "ts_unix": 1_753_524_278_i64, "delta_secs": 27,
                        "kind": "read", "detail": "sessions.rs",
                        "path": "/home/u/kb/crates/kb-core/src/sessions.rs",
                        "line_range": [1, 340],
                        "count": 2
                    }
                },
                {
                    "beat": {
                        "seq": 2, "ts_unix": 1_753_524_422_i64, "delta_secs": 144,
                        "kind": "edit", "detail": "biography.ts",
                        "path": "/home/u/kb/web/src/lib/biography.ts",
                        "snippet": "export function\n  assembleBiography(rows)",
                        "count": 1
                    },
                    "kb": "docs",
                    "artifact_id": "0011aabbccdd",
                    "source_relative": "web/lib/biography.ts"
                },
                {
                    "beat": {
                        "seq": 3, "ts_unix": 1_753_524_715_i64, "delta_secs": 293,
                        "kind": "commit",
                        "detail": "873de78 docs: README API canon",
                        "count": 1
                    }
                }
            ]
        })
    }

    #[test]
    fn golden_timeline_render() {
        let got = render_replay(&wire());
        let want = "\
session   9f8b7182-d433-4a1e-9c2b-000000000001
kb        sessions
beats     4 shown · 4 matched · 4 in timeline
span      10:04:11 → 10:11:55 (7m44s)

10:04:11         prompt    \"read the sessions recon and tell me what is missing\"
10:04:38  +27s   read      /home/u/kb/crates/kb-core/src/sessions.rs (L1-L340) ×2
10:07:02  +2m24s edit      web/lib/biography.ts  \"export function assembleBiography(rows)\"
10:11:55  +4m53s commit    873de78 docs: README API canon
";
        assert_eq!(got, want, "\n--- got ---\n{got}\n--- want ---\n{want}");
    }

    /// The heading slug the daemon resolved for a ranged read rides the line —
    /// it is the id the iframe accepts as `kb:scroll-to-id`.
    #[test]
    fn heading_slug_rides_a_resolved_ranged_beat() {
        let mut v = wire();
        v["beats"][1]["source_relative"] = json!("notes/recon.html");
        v["beats"][1]["heading_slug"] = json!("kb-what-is-missing");
        let got = render_replay(&v);
        assert!(
            got.contains("notes/recon.html (L1-L340) #kb-what-is-missing ×2"),
            "{got}"
        );
    }

    /// An out-of-corpus path resolves to nothing and MUST still render, as the
    /// plain path the transcript recorded.
    #[test]
    fn unresolved_path_renders_verbatim() {
        let got = render_replay(&wire());
        assert!(
            got.contains("/home/u/kb/crates/kb-core/src/sessions.rs"),
            "{got}"
        );
    }

    /// Honest counters, honestly surfaced: a scrubbed / truncated response
    /// says so in the header rather than quietly serving a shorter timeline.
    #[test]
    fn scrub_and_truncation_are_surfaced_in_the_header() {
        let mut v = wire();
        v["scrubbed"] = json!(true);
        v["redactions"] = json!(3);
        v["truncated"] = json!(true);
        v["dropped"] = json!(112);
        let got = render_replay(&v);
        assert!(got.contains("scrubbed  3 redaction(s) applied"), "{got}");
        assert!(got.contains("truncated 112 beat(s) dropped"), "{got}");
    }

    #[test]
    fn empty_timeline_says_so() {
        let mut v = wire();
        v["beats"] = json!([]);
        v["matched"] = json!(0);
        v["total_beats"] = json!(0);
        let got = render_replay(&v);
        assert!(
            got.contains("beats     0 shown · 0 matched · 0 in timeline"),
            "{got}"
        );
        assert!(got.ends_with("(no beats)\n"), "{got}");
    }

    #[test]
    fn gap_formatting_covers_seconds_minutes_hours() {
        assert_eq!(
            fmt_gap(0, 999),
            "",
            "the first beat has nothing to be relative to"
        );
        assert_eq!(fmt_gap(1, 0), "+0s");
        assert_eq!(fmt_gap(1, 27), "+27s");
        assert_eq!(fmt_gap(1, 144), "+2m24s");
        assert_eq!(fmt_gap(1, 3_600), "+1h00m");
        assert_eq!(fmt_gap(1, 7_845), "+2h10m");
        assert_eq!(
            fmt_gap(1, -5),
            "+0s",
            "a clamped negative delta never renders as a minus"
        );
    }
}

#[cfg(test)]
mod f10_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_since_accepts_unix_date_and_relative_forms() {
        let now = 1_800_000_000;
        assert_eq!(parse_since("1700000000", now).unwrap(), 1_700_000_000);
        assert_eq!(parse_since("7d", now).unwrap(), now - 7 * 86_400);
        assert_eq!(parse_since("12h", now).unwrap(), now - 12 * 3_600);
        assert_eq!(parse_since("2026-01-02", now).unwrap(), 1_767_312_000);
        assert!(parse_since("last tuesday", now).is_err());
    }

    #[test]
    fn render_coverage_prints_subagents_apart_and_a_dash_for_an_old_daemon() {
        let body = json!({
            "days": 7, "excluded_live": 0,
            "harnesses": [{"harness": "omp", "sessions": 4, "subagents": 1274,
                "user_turns": 20, "landed_turns": 8, "lost_turns": 0}],
            "total": {"harness": "all", "sessions": 4, "user_turns": 20,
                "landed_turns": 8, "lost_turns": 0}
        });
        let out = render_coverage(&body);
        let line = |name: &str| {
            out.lines()
                .find(|l| l.trim_start().starts_with(name))
                .unwrap()
                .to_string()
        };
        assert!(line("omp").ends_with("1274"), "{out}");
        assert!(line("all").ends_with('-'), "{out}");
    }

    #[test]
    fn render_coverage_prints_every_harness_and_the_total() {
        let body = json!({
            "days": 7, "excluded_live": 2,
            "harnesses": [{"harness": "claude", "sessions": 3, "user_turns": 20,
                "landed_turns": 8, "lost_turns": 1, "landed_pct": 40.0, "lost_pct": 11.1}],
            "total": {"harness": "all", "sessions": 3, "user_turns": 20,
                "landed_turns": 8, "lost_turns": 1, "landed_pct": 40.0}
        });
        let out = render_coverage(&body);
        assert!(
            out.contains("last 7 day(s) · 2 live session(s) excluded"),
            "{out}"
        );
        assert!(out.contains("claude") && out.contains("40.0%") && out.contains("11.1%"));
        assert!(out
            .lines()
            .any(|l| l.trim_start().starts_with("all") && l.contains('-')));
    }

    // --- v0.46 SEG-A — segmented capture, CLI half ------------------------

    #[test]
    fn segment_chip_reads_only_the_derived_wire_fields() {
        assert_eq!(
            segment_chip(&json!({"segment_idx": 2, "segment_count": 3})),
            "  [part 2/3]"
        );
        assert_eq!(segment_chip(&json!({"segment_idx": 4})), "  [part 4]");
        assert_eq!(
            segment_chip(&json!({"session_id": "plain"})),
            "",
            "an ordinary session prints no chip"
        );
    }

    #[test]
    fn a_run_is_marked_by_what_is_recorded_and_a_part_or_a_helper_is_not() {
        for (row, chip) in [
            (
                json!({"user_turns": 9, "parent_session_id": "boss"}),
                "  [started by an agent]",
            ),
            (json!({"user_turns": 1}), "  [short, 1 request]"),
            (json!({"user_turns": 0}), "  [short, 0 requests]"),
            (json!({"user_turns": 2}), ""),
            (
                json!({"user_turns": 1, "segment_idx": 1, "segment_count": 2}),
                "",
            ),
            (json!({"user_turns": 1, "segment_of": "long"}), ""),
            (
                json!({"user_turns": 1, "parent_session_id": "main", "root_session_id": "main"}),
                "",
            ),
            // An older daemon.
            (json!({}), ""),
        ] {
            assert_eq!(run_chip(&row), chip, "{row}");
        }
    }

    /// `recover --chain` joins part bodies in order: part 1 verbatim, every
    /// continuation part loses ONLY its own adapter-meta header line (the one
    /// naming `segmentOf`), and a part that lacks a trailing newline never
    /// fuses with the next part's first line.
    #[test]
    fn join_chain_bodies_drops_only_continuation_headers() {
        let p1 = concat!(
            r#"{"sessionId":"raw","type":"adapter-meta","harness":"omp"}"#,
            "\n",
            r#"{"sessionId":"raw","type":"user","message":{"content":"a"}}"#,
            "\n",
        )
        .to_string();
        let p2 = concat!(
            r#"{"sessionId":"raw-p02","type":"adapter-meta","harness":"omp","segmentOf":"raw","segmentIdx":2}"#,
            "\n",
            r#"{"sessionId":"raw-p02","type":"user","message":{"content":"b segmentOf mention"}}"#,
        )
        .to_string(); // no trailing newline on purpose
        let p3 = concat!(
            r#"{"sessionId":"raw-p03","type":"adapter-meta","segmentOf":"raw","segmentIdx":3}"#,
            "\n",
            r#"{"sessionId":"raw-p03","type":"user","message":{"content":"c"}}"#,
            "\n",
        )
        .to_string();
        let got = join_chain_bodies(&[p1.clone(), p2, p3]);
        let lines: Vec<&str> = got.lines().collect();
        assert_eq!(lines.len(), 4, "{got}");
        assert_eq!(
            lines[0],
            p1.lines().next().unwrap(),
            "part 1 header kept verbatim"
        );
        assert!(lines[1].contains(r#""raw","type":"user""#));
        assert!(
            lines[2].contains("b segmentOf mention"),
            "a mere mention of the key is not a header"
        );
        assert!(lines[3].contains(r#""raw-p03","type":"user""#));
        assert!(got.ends_with('\n'));
        assert!(
            got.lines()
                .all(|l| serde_json::from_str::<serde_json::Value>(l).is_ok()),
            "every line is still one JSON object"
        );
    }
}

// OL IDEA3 -- the session evidence card in the terminal.
#[cfg(test)]
mod evidence_tests {
    use super::*;
    use serde_json::json;

    fn detail() -> serde_json::Value {
        json!({
            "kb": "sessions",
            "evidence": {
                "verdict": "verified",
                "phrase": "cargo clippy passed after the last edit",
                "deciding": {"cmd": "cargo clippy -p widget -- -D warnings"},
                "checks_total": 2, "checks_after_edit": 1,
                "edits_ignored": 0, "uncommitted": true
            },
            "checks": [
                {"label": "cargo test", "cmd": "cargo test -p widget 2>&1 | tail -5",
                 "text": "passed (read from its output)", "after_last_edit": false},
                {"label": "cargo clippy", "cmd": "cargo clippy -p widget -- -D warnings",
                 "text": "passed (background run)", "after_last_edit": true}
            ],
            "unnamed_edits": ["render.rs", "mod.rs"],
            "unnamed_edits_total": 5
        })
    }

    #[test]
    fn show_sections_include_checks() {
        assert!(SHOW_SECTIONS.contains(&"checks"));
        // Scoped JSON carries exactly the detail wire's evidence fields.
        let j = checks_section_json(&detail());
        assert_eq!(j["evidence"]["verdict"], "verified");
        assert_eq!(j["checks"].as_array().unwrap().len(), 2);
        assert_eq!(j["unnamed_edits_total"], 5);
        let bare = checks_section_json(&json!({"evidence": {"verdict": "no_edits"}}));
        assert_eq!(bare["checks"], json!([]));
        assert_eq!(bare["unnamed_edits"], json!([]));
        assert_eq!(bare["unnamed_edits_total"], 0);
    }

    #[test]
    fn evidence_lines_print_the_phrase_the_command_and_the_gaps() {
        assert_eq!(
            evidence_lines(&detail()),
            vec![
                "checked   cargo clippy passed after the last edit".to_string(),
                "          $ cargo clippy -p widget -- -D warnings".to_string(),
                "not named  render.rs, mod.rs (+3 more)".to_string(),
                "commit    none detected in this session".to_string(),
            ]
        );
    }

    #[test]
    fn evidence_lines_for_not_extracted_name_the_fix() {
        let d = json!({"kb": "sessions", "evidence": {"verdict": "not_extracted", "uncommitted": false}});
        assert_eq!(
            evidence_lines(&d),
            vec!["checked   not extracted for this capture (predates it; kb reindex sessions fills it)"]
        );
    }

    #[test]
    fn evidence_lines_stay_quiet_without_edits() {
        let d = json!({"evidence": {"verdict": "no_edits", "uncommitted": false}});
        assert!(evidence_lines(&d).is_empty());
        // An older daemon sends no evidence at all.
        assert!(evidence_lines(&json!({"session_id": "x"})).is_empty());
        assert!(checks_block_lines(&json!({"session_id": "x"})).is_empty());
    }

    #[test]
    fn evidence_lines_unchecked_has_no_command_line() {
        let d = json!({"evidence": {"verdict": "unchecked", "phrase": "edited, no checks ran",
                                     "uncommitted": false}});
        assert_eq!(evidence_lines(&d), vec!["checked   edited, no checks ran"]);
    }

    #[test]
    fn evidence_block_lists_each_check_before_or_after() {
        assert_eq!(
            checks_block_lines(&detail()),
            vec![
                "checks (2 of 2)".to_string(),
                "  passed (read from its output)  cargo test  before the last edit".to_string(),
                "      $ cargo test -p widget 2>&1 | tail -5".to_string(),
                "  passed (background run)  cargo clippy  after the last edit".to_string(),
                "      $ cargo clippy -p widget -- -D warnings".to_string(),
            ]
        );
    }

    #[test]
    fn evidence_list_suffix_appends_the_phrase_only_when_present() {
        let row = json!({"evidence": {"verdict": "stale",
            "phrase": "edited after the last check: cargo test passed"}});
        assert_eq!(
            evidence_list_suffix(&row),
            "  \u{b7} edited after the last check: cargo test passed"
        );
        assert_eq!(
            evidence_list_suffix(&json!({"evidence": {"verdict": "no_edits"}})),
            ""
        );
        assert_eq!(evidence_list_suffix(&json!({})), "");
    }

    #[test]
    fn evidence_resume_lines_carry_the_phrase_and_the_missing_commit() {
        assert_eq!(
            resume_evidence_lines(&detail()),
            vec![
                "Checks: cargo clippy passed after the last edit".to_string(),
                "  $ cargo clippy -p widget -- -D warnings".to_string(),
                "Not committed: no commit detected in this session".to_string(),
            ]
        );
        let clean = json!({"evidence": {"verdict": "no_edits", "uncommitted": false}});
        assert!(resume_evidence_lines(&clean).is_empty());
    }
}

#[cfg(test)]
mod empty_list_tests {
    use super::empty_list_message;

    #[test]
    fn nothing_captured_is_said_only_for_an_unfiltered_list() {
        assert_eq!(empty_list_message(false, false), "no sessions captured yet");
        assert_eq!(
            empty_list_message(false, true),
            "no session matches these filters"
        );
        assert_eq!(empty_list_message(true, false), "no undistilled sessions");
        assert_eq!(
            empty_list_message(true, true),
            "no undistilled session matches these filters"
        );
    }
}

#[cfg(test)]
mod unread_note_tests {
    use super::{recollect_notes, unread_note};
    use serde_json::json;

    #[test]
    fn only_a_search_that_stopped_short_is_noted() {
        let note = unread_note(&json!({"sessions": [], "more_not_read": true}));
        assert!(note.unwrap().starts_with("Not every captured session"));
        for whole in [json!({"sessions": []}), json!({"more_not_read": false})] {
            assert_eq!(unread_note(&whole), None);
        }
    }

    #[test]
    fn a_corpus_that_did_not_answer_is_named() {
        assert!(recollect_notes(&json!({"sessions": []})).is_empty());
        let late = json!({
            "sessions": [],
            "more_not_read": true,
            "degraded": [
                {"kb": "talks", "lane": "recollect", "error_class": "timeout"},
                {"kb": "notes", "lane": "recollect.vector", "error_class": "embed"},
            ],
        });
        let notes = recollect_notes(&late);
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(notes[0].starts_with("talks did not answer (timeout)"));
        assert!(notes[1].starts_with("notes was searched by words only"));
        assert!(notes[2].starts_with("Not every captured session"));
    }
}
