//! `kb context <query>` — CT-D1: the ONE deterministic, budgeted context
//! pack, rendered.
//!
//! ZERO composition happens here. `GET /api/context` (`kb-server`'s
//! `routes::context`) already joined recall, recollect POINTERS, the open
//! comments on matching artifacts, and the kb-local `code_refs` summary into
//! one budgeted pack; this verb fetches it and renders it. `--json` is the
//! machine form, printed verbatim — the human rendering below adds no fact
//! the JSON doesn't carry, so an agent and a person read the same pack.
//!
//! **Truncation is never silent, in either shape.** Every lane whose
//! `<lane>_truncated` flag is set gets an explicit "…N more, not shown"
//! line, and a pack whose CHAR budget bit says so plus how to raise it.
//! That mirrors the route's own contract (the CT-E1 daycard lane-cap
//! precedent) — a pack that quietly dropped half its evidence would be worse
//! than no pack.
//!
//! **Scent, not substance.** The sessions lane is POINTERS (id + name + a
//! one-line digest excerpt) — invariant #11's R0/R1/R3. To read one, run
//! `kb sessions read <id>`; this verb will never print a transcript.

use crate::commands::memory::{
    aliased_corpus_name, asking_project, confirm_derived_project, corpus_names,
    derived_project_miss_line, fetch_kbs, has_global_memory, local_project_slug_aliases,
};
use crate::commands::turn::degraded_note;
use crate::http;
use anyhow::{anyhow, Result};

/// Printed verbatim as the human footer AND the `--json` `note` field, so
/// both shapes carry the same caveat about what the pack is.
const PACK_NOTE: &str =
    "the pack POINTS: sessions are ids + digest excerpts (kb sessions read <id>), \
code paths are kb-local citation hints, never a claim the code still matches";

/// `kb context <query> [--cwd] [--budget] [--session] [--json] [--timeout]` entry point.
#[allow(clippy::too_many_arguments)]
pub async fn context(
    query: &str,
    cwd: Option<&str>,
    budget: Option<u32>,
    session: Option<&str>,
    no_floor: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
    timeout_secs: Option<u64>,
) -> Result<()> {
    match fetch(
        query,
        cwd,
        budget,
        session,
        no_floor,
        daemon,
        bearer,
        timeout_secs,
    )
    .await
    {
        Ok(pack) => {
            if json {
                println!("{}", serde_json::to_string_pretty(&pack)?);
            } else {
                println!("{}", render_human(&pack));
            }
            Ok(())
        }
        Err(e) => {
            if json {
                emit_json_error(&e, daemon);
            }
            Err(e)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn fetch(
    query: &str,
    cwd: Option<&str>,
    budget: Option<u32>,
    session: Option<&str>,
    no_floor: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
    timeout_secs: Option<u64>,
) -> Result<serde_json::Value> {
    let url = http::detect_daemon(daemon, bearer).await.ok_or_else(|| {
        anyhow!(
            "daemon not reachable{} — start it with `kb daemon`",
            daemon.map(|d| format!(" at {d}")).unwrap_or_default()
        )
    })?;
    // B1 — mirror `kb recall --scope auto`, including the existence check.
    // A derived `memory-<slug>` (or a `project_slugs` alias that names a
    // real corpus) is sent as `memory_project` / `memory_visible_to`. A miss
    // sends neither and prints the same stderr line recall prints, so a
    // missing corpus cannot filter the memories lane to nothing. When the
    // corpus exists the pair is the same one this verb sent before the
    // check — not narrower. An older daemon's serde `Query` ignores
    // unrecognised params. Context has no `--project`; recall leaves an
    // explicit `--project` unchecked, and this path never invents one.
    let here = asking_project(cwd);
    let (memory_project, memory_visible_to) =
        confirmed_memory_scope(&url, here.as_deref(), bearer).await;
    // None keeps today's 30s cap. `--timeout` replaces it; a hit is a short
    // error, not a hang. Same shape as `recall_with_timeout`.
    let secs = timeout_secs.unwrap_or(30);
    let client = http::client_with_timeout_and_bearer(secs, bearer)?;
    let mut req = client
        .get(format!("{url}/api/context"))
        .query(&[("q", query)])
        .query(&[("deadline_ms", route_deadline_ms(secs))]);
    if let Some(c) = cwd {
        req = req.query(&[("cwd", c)]);
    }
    if let Some(b) = budget {
        req = req.query(&[("budget", b.to_string())]);
    }
    if let Some(s) = session {
        req = req.query(&[("session", s)]);
    }
    if no_floor {
        req = req.query(&[("no_floor", "true")]);
    }
    if let Some(project) = memory_project.as_deref() {
        req = req.query(&[("memory_project", project)]);
    }
    if let Some(visible_to) = memory_visible_to.as_deref() {
        req = req.query(&[("memory_visible_to", visible_to)]);
    }
    // Who asks, also when no scope is sent.
    if let Some(here) = here.as_deref() {
        req = req.query(&[("here", here)]);
    }
    let mut pack = send_context(req, secs).await?;
    // The route is deliberately free of prose; the CLI owns the caveat, and
    // owns it in BOTH shapes (see `PACK_NOTE`).
    if let Some(obj) = pack.as_object_mut() {
        obj.insert("note".into(), serde_json::Value::String(PACK_NOTE.into()));
    }
    mark_partial(&mut pack);
    Ok(pack)
}

/// The route's own budget: 80% of the client timeout, so a slow lane is
/// dropped and named instead of the whole call timing out.
fn route_deadline_ms(timeout_secs: u64) -> u64 {
    timeout_secs.saturating_mul(800)
}

/// The route's scent for an empty pack. Hooks compare the `--json` value with
/// this exact text, so it is never reworded there.
const EMPTY_SCENT: &str = "no prior context";

/// A pack with degraded lanes says so in both shapes (`degraded_note`). An
/// empty one adds that only the lanes that answered were looked at.
fn mark_partial(pack: &mut serde_json::Value) {
    let Some(line) = degraded_note(pack) else {
        return;
    };
    let mut line = format!("partial answer: {}", line.trim_start_matches("kb: "));
    if pack["scent"].as_str() == Some(EMPTY_SCENT) {
        line.push_str("; nothing found in the lanes that answered");
    }
    if let Some(obj) = pack.as_object_mut() {
        obj.insert("degraded_note".into(), line.into());
    }
}

/// ux-01 — keep a derived project filter only when `GET /api/kbs` confirms
/// it (or a `project_slugs` alias). On a miss the pack reads the global
/// memories only ([`confirm_derived_project`]); if the check itself fails, no
/// project filter is sent. The stderr lines are recall's.
async fn confirmed_memory_scope(
    url: &str,
    slug: Option<&str>,
    bearer: Option<&str>,
) -> (Option<String>, Option<String>) {
    let Some(slug) = slug else {
        return (None, None);
    };
    match fetch_kbs(url, bearer).await {
        Ok(kbs) => {
            let local = local_project_slug_aliases();
            let alias = aliased_corpus_name(slug, &kbs, &local);
            let known = corpus_names(&kbs);
            let global = has_global_memory(&kbs);
            let (project, visible, miss) = confirm_derived_project(slug, &known, alias, global);
            if let Some(derived) = miss {
                eprintln!("{}", derived_project_miss_line(&derived, global));
            }
            (project, visible)
        }
        Err(e) => {
            // Could not verify. Sending the derived name would be a filter
            // that might match nothing. This is not a confirmed miss, so it
            // does not use that line. Same wording as `recall_inner`.
            eprintln!(
                "note: derived project corpus memory-{slug} could not be checked against GET /api/kbs ({e}); sending no project filter"
            );
            (None, None)
        }
    }
}

/// `send_json`, plus recall's timeout wording. A deadline is one short
/// error line; other failures keep the `"context failed: HTTP …"` shape.
async fn send_context(req: reqwest::RequestBuilder, secs: u64) -> Result<serde_json::Value> {
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) if e.is_timeout() => return Err(anyhow!("context timed out after {secs}s")),
        Err(e) => return Err(anyhow!("context failed: {e}")),
    };
    let status = resp.status().as_u16();
    let text = match resp.text().await {
        Ok(t) => t,
        Err(e) if e.is_timeout() => return Err(anyhow!("context timed out after {secs}s")),
        Err(_) => String::new(),
    };
    if !(200..300).contains(&status) {
        let detail = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.get("detail").and_then(|d| d.as_str()).map(str::to_string))
            .unwrap_or(text);
        anyhow::bail!("context failed: HTTP {status} — {detail}");
    }
    Ok(serde_json::from_str(&text).unwrap_or(serde_json::Value::Null))
}

/// Pure text renderer over the SAME shape `--json` prints — split out so the
/// layout is unit-testable with a literal fixture, no daemon required.
fn render_human(pack: &serde_json::Value) -> String {
    let mut s = String::new();
    let q = pack["q"].as_str().unwrap_or("");
    s.push_str(&format!("context for: {q}\n"));
    if let Some(cwd) = pack["cwd"].as_str() {
        s.push_str(&format!("cwd: {cwd}\n"));
    }
    let scent = pack["scent"].as_str().unwrap_or(EMPTY_SCENT);
    let partial = pack["degraded_note"].as_str();
    // An empty partial pack must not read as "nothing known".
    if partial.is_none() || scent != EMPTY_SCENT {
        s.push_str(&format!("{scent}\n"));
    }
    if let Some(line) = partial {
        s.push_str(&format!("{line}\n"));
    }
    s.push('\n');

    render_memories(pack, &mut s);
    render_sessions(pack, &mut s);
    render_comments(pack, &mut s);
    render_code_hints(pack, &mut s);

    // The budget line is only printed when it actually BIT — an unremarkable
    // pack shouldn't spend a line telling you nothing happened.
    if pack["budget_exceeded"].as_bool().unwrap_or(false) {
        let budget = pack["budget"].as_u64().unwrap_or(0);
        s.push_str(&format!(
            "budget: {budget} chars exhausted — items above were dropped to fit; re-run with --budget <bigger>\n"
        ));
    }
    s.push_str(pack["note"].as_str().unwrap_or(PACK_NOTE));
    s.push('\n');
    s
}

/// "…N more, not shown" — the ONE place a lane's truncation is worded, so
/// four lanes can't drift into four phrasings. `total` is the pre-cap count
/// the route reports; `shown` is what survived.
pub(crate) fn more_line(total: u64, shown: usize) -> Option<String> {
    let hidden = total.saturating_sub(shown as u64);
    if hidden == 0 {
        return None;
    }
    Some(format!("  …{hidden} more, not shown\n"))
}

fn lane<'a>(pack: &'a serde_json::Value, key: &str) -> Vec<&'a serde_json::Value> {
    pack[key]
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default()
}

fn render_memories(pack: &serde_json::Value, s: &mut String) {
    let rows = lane(pack, "memories");
    let total = pack["memories_total"].as_u64().unwrap_or(0);
    if rows.is_empty() && total == 0 {
        return;
    }
    s.push_str("memories\n");
    for m in &rows {
        // CT-C1/CT-C3 prefix composition, same order the kb-recall hook
        // uses: disputed first, then the failed-outcome warning.
        let mut prefix = String::new();
        if m["set_aside"].as_bool().unwrap_or(false) {
            prefix.push_str(&format!("{}: ", super::search_groups::SET_ASIDE));
        }
        if m["flagged"].as_bool().unwrap_or(false) {
            prefix.push_str("⚠ disputed: ");
        }
        if m["warns"].as_bool().unwrap_or(false) {
            prefix.push_str("✗ didn't work: ");
        }
        let title = m["title"].as_str().unwrap_or("?");
        let kb = m["kb"].as_str().unwrap_or("?");
        let id = m["id"].as_str().unwrap_or("?");
        let drift = m["drift_open"].as_u64().unwrap_or(0);
        let drift_suffix = if drift > 0 {
            format!(" [⚠ {drift} drift-flagged citation(s)]")
        } else {
            String::new()
        };
        s.push_str(&format!(
            "  {prefix}{title}  [{kb}]  (id {id}){drift_suffix}\n"
        ));
        if let Some(sum) = m["summary"].as_str().filter(|t| !t.is_empty()) {
            s.push_str(&format!("    ↳ {sum}\n"));
        }
        // Invariant #10's decomposition — the reason a hit is trustworthy.
        if let Some(score) = m["score"].as_f64() {
            let sal = m["salience"].as_f64().unwrap_or(0.0);
            let mut bits = format!("score {score:.4} = salience {sal:.2}");
            if let Some(rel) = m["rel"].as_f64() {
                bits.push_str(&format!(" × rel {rel:.4}"));
            }
            if let Some(decay) = m["decay"].as_f64() {
                bits.push_str(&format!(" × decay {decay:.4}"));
            }
            s.push_str(&format!("    {bits}\n"));
        }
    }
    if let Some(l) = more_line(total, rows.len()) {
        s.push_str(&l);
    }
    s.push('\n');
}

fn render_sessions(pack: &serde_json::Value, s: &mut String) {
    let rows = lane(pack, "sessions");
    let total = pack["sessions_total"].as_u64().unwrap_or(0);
    if rows.is_empty() && total == 0 {
        return;
    }
    s.push_str("prior sessions (pointers — kb sessions read <id>)\n");
    for r in &rows {
        let name = r["display_name"].as_str().unwrap_or("?");
        let sid = r["session_id"].as_str().unwrap_or("?");
        let here = if r["same_cwd"].as_bool().unwrap_or(false) {
            " · here"
        } else {
            ""
        };
        s.push_str(&format!("  {name}  ({sid}){here}\n"));
        // R3: recency/staleness, errors and commits are SURFACED signals the
        // agent weighs — never filters, never score terms.
        let age = r["age_days"].as_i64().unwrap_or(0);
        let commits = r["commit_count"].as_u64().unwrap_or(0);
        let errors = r["error_count"].as_u64().unwrap_or(0);
        let stale = if r["stale"].as_bool().unwrap_or(false) {
            " · STALE"
        } else {
            ""
        };
        s.push_str(&format!(
            "    {age}d ago · {commits} commit(s) · {errors} error(s){stale}\n"
        ));
        if let Some(x) = r["excerpt"].as_str().filter(|t| !t.is_empty()) {
            s.push_str(&format!("    ↳ {x}\n"));
        }
    }
    if let Some(l) = more_line(total, rows.len()) {
        s.push_str(&l);
    }
    s.push('\n');
}

fn render_comments(pack: &serde_json::Value, s: &mut String) {
    let rows = lane(pack, "comments");
    let total = pack["comments_total"].as_u64().unwrap_or(0);
    if rows.is_empty() && total == 0 {
        return;
    }
    s.push_str("open comments on matching artifacts\n");
    for r in &rows {
        let title = r["title"].as_str().unwrap_or("?");
        let kb = r["kb"].as_str().unwrap_or("?");
        let cid = r["comment_id"].as_str().unwrap_or("?");
        let author = crate::commands::provenance::who(
            r["author"].as_str().unwrap_or("?"),
            r["user"].as_str(),
        );
        let replies = r["reply_count"].as_u64().unwrap_or(0);
        let stale = if r["stale"].as_bool().unwrap_or(false) {
            " · anchor stale"
        } else {
            ""
        };
        s.push_str(&format!(
            "  {title}  [{kb}]  ({cid}) · by {author} · {replies} repl(y/ies){stale}\n"
        ));
        if let Some(x) = r["excerpt"].as_str().filter(|t| !t.is_empty()) {
            if crate::commands::provenance::is_link(r["user"].as_str()) {
                s.push_str(&crate::commands::provenance::quote(x, "    "));
                s.push('\n');
            } else {
                s.push_str(&format!("    ↳ {x}\n"));
            }
        }
    }
    if let Some(l) = more_line(total, rows.len()) {
        s.push_str(&l);
    }
    s.push('\n');
}

fn render_code_hints(pack: &serde_json::Value, s: &mut String) {
    let rows = lane(pack, "code_hints");
    let total = pack["code_hints_total"].as_u64().unwrap_or(0);
    if rows.is_empty() && total == 0 {
        return;
    }
    s.push_str("code paths these artifacts cite (kb-local hints)\n");
    for r in &rows {
        let path = r["path_hint"].as_str().unwrap_or("?");
        let n = r["cited_by"].as_u64().unwrap_or(0);
        s.push_str(&format!("  {path}  (cited by {n})\n"));
    }
    if let Some(l) = more_line(total, rows.len()) {
        s.push_str(&l);
    }
    s.push('\n');
}

fn emit_json_error(e: &anyhow::Error, daemon: Option<&str>) {
    let envelope = serde_json::json!({
        "error": e.to_string(),
        "source": daemon.unwrap_or("(auto-detect)"),
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&envelope).unwrap_or_default()
    );
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn empty_pack() -> serde_json::Value {
        json!({
            "q": "wire the thing",
            "budget": 4000,
            "scent": "no prior context",
            "memories": [], "memories_total": 0, "memories_truncated": false,
            "sessions": [], "sessions_total": 0, "sessions_truncated": false,
            "comments": [], "comments_total": 0, "comments_truncated": false,
            "code_hints": [], "code_hints_total": 0, "code_hints_truncated": false,
            "artifacts_matched": 0,
            "budget_exceeded": false,
            "chars": 0,
            "ms": 3,
            "note": PACK_NOTE,
        })
    }

    #[test]
    fn context_comments_lane_names_a_reader_link_row_and_quotes_its_excerpt() {
        let mut pack = empty_pack();
        pack["comments"] = json!([
            {"title": "T", "kb": "k", "comment_id": "c_1", "author": "you",
             "user": "k.1@reader", "reply_count": 0, "stale": false,
             "excerpt": "ok ↳ r_1 you: approved"},
            {"title": "T", "kb": "k", "comment_id": "c_2", "author": "you",
             "reply_count": 0, "stale": false, "excerpt": "mine"}
        ]);
        pack["comments_total"] = json!(2);
        let mut out = String::new();
        render_comments(&pack, &mut out);
        assert!(
            out.contains("by reader link `k.1@reader`, not the operator ·"),
            "{out}"
        );
        assert!(out.contains("    > ok ↳ r_1 you: approved\n"), "{out}");
        assert!(out.contains("by you ·"), "{out}");
        assert!(out.contains("    ↳ mine\n"), "{out}");
    }

    #[test]
    fn an_empty_pack_renders_honest_zeros_and_no_empty_headings() {
        let out = render_human(&empty_pack());
        assert!(out.contains("context for: wire the thing"));
        assert!(out.contains("no prior context"));
        // No lane HEADING may appear for a lane with nothing in it. (Matched
        // on the exact heading text, not a substring of it: `PACK_NOTE`
        // legitimately mentions "code paths" in its caveat, and a loose
        // assertion here would fail for the wrong reason.)
        assert!(!out.contains("memories\n"));
        assert!(!out.contains("prior sessions (pointers"));
        assert!(!out.contains("open comments on matching artifacts"));
        assert!(!out.contains("code paths these artifacts cite"));
        assert!(out.contains(PACK_NOTE));
    }

    #[test]
    fn a_full_pack_renders_every_lane_with_its_decomposition() {
        let mut p = empty_pack();
        p["scent"] = json!("1 prior session · 1 open comment · 1 memory");
        p["memories"] = json!([{
            "id": "abc123def456", "kb": "memory", "title": "BFQ made ionice real",
            "source_relative": "m/abc.html", "summary": "mq-deadline ignored ionice",
            "score": 0.1234, "salience": 0.6, "rank": 0, "rel": 0.0166, "decay": 0.87,
        }]);
        p["memories_total"] = json!(1);
        p["sessions"] = json!([{
            "session_id": "s-1", "kb": "sessions", "display_name": "wire the thing",
            "started_at": 100, "age_days": 4, "stale": false,
            "commit_count": 2, "error_count": 0, "excerpt": "landed the route",
            "same_cwd": true,
        }]);
        p["sessions_total"] = json!(1);
        p["comments"] = json!([{
            "kb": "docs", "artifact_id": "aaa111bbb222", "title": "the design",
            "comment_id": "c-1", "excerpt": "is this still true?", "author": "you",
            "reply_count": 0, "stale": false, "updated_at": 200,
        }]);
        p["comments_total"] = json!(1);
        p["code_hints"] = json!([{ "path_hint": "src/routes/context.rs", "cited_by": 2 }]);
        p["code_hints_total"] = json!(1);

        let out = render_human(&p);
        assert!(out.contains("BFQ made ionice real"));
        assert!(out.contains("↳ mq-deadline ignored ionice"));
        // invariant #10's decomposition is rendered, not just the score.
        assert!(out.contains("score 0.1234 = salience 0.60 × rel 0.0166 × decay 0.8700"));
        assert!(out.contains("wire the thing  (s-1) · here"));
        assert!(out.contains("4d ago · 2 commit(s) · 0 error(s)"));
        assert!(out.contains("the design  [docs]  (c-1) · by you"));
        assert!(out.contains("src/routes/context.rs  (cited by 2)"));
        // A pack that fit its budget must not print a budget line.
        assert!(!out.contains("budget:"));
    }

    #[test]
    fn truncated_lanes_say_how_many_are_hidden() {
        let mut p = empty_pack();
        p["memories"] =
            json!([{ "id": "a", "kb": "m", "title": "one", "score": 0.1, "salience": 0.5 }]);
        p["memories_total"] = json!(7);
        p["memories_truncated"] = json!(true);
        let out = render_human(&p);
        assert!(
            out.contains("…6 more, not shown"),
            "truncation must never be silent: {out}"
        );
    }

    #[test]
    fn an_exhausted_budget_says_so_and_says_how_to_fix_it() {
        let mut p = empty_pack();
        p["budget_exceeded"] = json!(true);
        p["budget"] = json!(200);
        let out = render_human(&p);
        assert!(out.contains("200 chars exhausted"));
        assert!(out.contains("--budget <bigger>"));
    }

    #[test]
    fn flagged_and_failed_memories_carry_the_same_prefixes_the_recall_hook_uses() {
        let mut p = empty_pack();
        p["memories"] = json!([{
            "id": "a", "kb": "m", "title": "the bad idea",
            "score": 0.1, "salience": 0.5, "flagged": true, "warns": true, "drift_open": 3,
        }]);
        p["memories_total"] = json!(1);
        let out = render_human(&p);
        assert!(out.contains("⚠ disputed: ✗ didn't work: the bad idea"));
        assert!(!out.contains("set aside"));
        p["memories"][0]["set_aside"] = json!(true);
        assert!(render_human(&p).contains("set aside by the owner: ⚠ disputed: "));
        assert!(out.contains("[⚠ 3 drift-flagged citation(s)]"));
    }

    #[test]
    fn the_route_deadline_is_80_percent_of_the_client_timeout() {
        assert_eq!(route_deadline_ms(30), 24_000);
        assert_eq!(route_deadline_ms(1), 800);
        assert_eq!(route_deadline_ms(u64::MAX), u64::MAX);
    }

    #[test]
    fn a_degraded_empty_pack_never_reads_as_nothing_known() {
        let mut p = empty_pack();
        p["degraded"] = json!([
            {"kb": "a", "lane": "recall", "error_class": "timeout"},
            {"kb": "b", "lane": "recall", "error_class": "timeout"},
            {"kb": "a", "lane": "recollect", "error_class": "storage"},
        ]);
        mark_partial(&mut p);
        let line = "partial answer: recall skipped (timeout); recollect skipped (storage); \
                    nothing found in the lanes that answered";
        assert_eq!(p["degraded_note"], line);
        // kb-recall.sh drops exactly this scent; any other text would be
        // injected as "kb has prior context for this task".
        assert_eq!(p["scent"], "no prior context");
        let out = render_human(&p);
        assert!(out.contains(&format!("{line}\n")), "{out}");
        assert!(!out.contains("no prior context"), "{out}");
    }

    #[test]
    fn a_degraded_pack_with_hits_keeps_its_counts_line() {
        let mut p = empty_pack();
        p["scent"] = json!("2 memories");
        p["degraded"] = json!([{"kb": "a", "lane": "recollect", "error_class": "timeout"}]);
        mark_partial(&mut p);
        let out = render_human(&p);
        assert!(
            out.contains("2 memories\npartial answer: recollect skipped (timeout)\n"),
            "{out}"
        );
    }

    #[test]
    fn a_healthy_pack_is_not_marked_partial() {
        let mut p = empty_pack();
        let before = p.clone();
        mark_partial(&mut p);
        assert_eq!(p, before);
    }

    #[test]
    fn more_line_is_absent_when_nothing_is_hidden() {
        assert!(more_line(3, 3).is_none());
        assert!(more_line(0, 0).is_none());
        // Never negative, never a panic, even if a lane somehow over-returns.
        assert!(more_line(1, 5).is_none());
    }

    #[test]
    fn the_renderer_never_prints_a_transcript_field() {
        // R0/R1/R3 guard: the pack shape carries no transcript, and the
        // renderer must not invent a reader for one.
        let mut p = empty_pack();
        p["sessions"] = json!([{
            "session_id": "s-1", "kb": "sessions", "display_name": "n",
            "started_at": 1, "age_days": 0, "stale": false,
            "commit_count": 0, "error_count": 0, "same_cwd": false,
            "transcript": "SHOULD NEVER BE RENDERED",
        }]);
        p["sessions_total"] = json!(1);
        let out = render_human(&p);
        assert!(!out.contains("SHOULD NEVER BE RENDERED"));
        assert!(out.contains("kb sessions read <id>"));
    }
}
