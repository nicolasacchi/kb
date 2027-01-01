//! `kb turn "<prompt>"` — the per-prompt hook's ONE call.
//!
//! The daemon already composes recall + the turn-1 scent under a shared
//! deadline (`GET /api/turn`); this verb is the thin client. It works out the
//! repo slug locally (git main-checkout basename + the local `project_slugs`
//! aliases; when the local config has none for this repo, one bounded
//! config-only `GET /api/kbs?counts=false` supplies the daemon's), passes `project=` (every
//! candidate corpus name, the daemon takes the first it has) /
//! `visible_to=` so the daemon can narrow recall exactly as `kb recall`'s
//! auto scope does, and names every degraded lane in one short line so a
//! skipped lane is visible instead of silent.
//!
//! Nothing here ranks or composes memory text: `text` is printed verbatim.
//! The `degraded_note` field is the only thing this verb adds, and it is
//! derived from the response's own `degraded[]`.
//!
//! The slate lane replaces `kb slate open` / `kb slate delta`, which report the
//! head they served as the session's cursor. The route is a GET and writes no
//! cursor, so this verb reports it too, after it has printed.

use crate::commands::memory::{
    current_repo_slug, current_repo_slug_in, local_project_slug_aliases,
    served_project_slug_aliases,
};
use crate::commands::slate::cursor_report_body;
use crate::http;
use crate::session_identity;
use anyhow::{anyhow, Result};
use std::collections::HashMap;

/// Per-prompt budget the hook gives the daemon, ms. Sits under the 13 s
/// shared hook budget so the CLI's own HTTP margin still fits.
pub const DEFAULT_DEADLINE_MS: u64 = 9000;
/// Cap on the daemon alias lookup, seconds; it must not eat the turn budget.
const ALIAS_LOOKUP_SECS: u64 = 2;
/// HTTP slack on top of the server deadline (connect, serialisation).
const HTTP_MARGIN_SECS: u64 = 2;
/// Cap on the cursor report, seconds (the one `kb slate delta` gives its own).
const CURSOR_REPORT_SECS: u64 = 1;

/// `(project, visible_to)` for a repo slug, with no I/O. `project` is a csv
/// of CANDIDATES — the local `project_slugs` alias (when there is one) then
/// `memory-<slug>` — because the daemon is the one that knows which corpora
/// exist and takes the first it has, exactly as `kb recall`'s
/// `confirm_derived_project` does. Sending only the alias made an alias
/// absent from the daemon miss `memory-<slug>` even though it existed.
/// `visible_to` carries the slug and every candidate. When none exists the
/// daemon reads its global memories only, or everything where none is global.
pub(crate) fn turn_scope(
    slug: &str,
    aliases: &HashMap<String, String>,
) -> (Option<String>, Option<String>) {
    let slug = slug.trim();
    if slug.is_empty() {
        return (None, None);
    }
    let derived = format!("memory-{slug}");
    let mut candidates: Vec<String> = Vec::new();
    if let Some(alias) = aliases.get(slug) {
        candidates.push(alias.clone());
    }
    if !candidates.contains(&derived) {
        candidates.push(derived);
    }
    let visible = format!("{slug},{}", candidates.join(","));
    (Some(candidates.join(",")), Some(visible))
}

/// One short line naming every degraded lane, or `None` when nothing
/// degraded. `embed` and `reembed` are keyword-only fallbacks (results still came back);
/// every other class means the lane's results were dropped.
pub(crate) fn degraded_note(resp: &serde_json::Value) -> Option<String> {
    let arr = resp.get("degraded")?.as_array()?;
    let mut parts: Vec<String> = Vec::new();
    for d in arr {
        let lane = d.get("lane").and_then(|v| v.as_str()).unwrap_or("?");
        let class = d
            .get("error_class")
            .and_then(|v| v.as_str())
            .unwrap_or("other");
        let part = if class == "embed" {
            format!("{lane} degraded (embed down, keyword-only)")
        } else if class == "reembed" {
            format!("{lane} degraded (new model, still embedding: keyword-only)")
        } else {
            format!("{lane} skipped ({class})")
        };
        if !parts.contains(&part) {
            parts.push(part);
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("kb: {}", parts.join("; ")))
    }
}

/// The slate slug to send: an explicit `--slate` wins; else, when `--lanes`
/// names the slate lane, this repo's own slug (the cwd -> main-checkout
/// basename `kb slate` uses), so a hook can ask for the lane without
/// resolving a slug itself. No lane, or a name no slate can have (longer than a
/// slug may be) -> none: the daemon would name the lane degraded on every
/// prompt.
fn slate_slug_for<'a>(
    slate: Option<&'a str>,
    lanes: Option<&str>,
    repo_slug: &'a str,
) -> Option<&'a str> {
    if slate.is_some() {
        return slate;
    }
    let wants = lanes.is_some_and(|l| l.split(',').any(|x| x.trim() == "slate"));
    (wants && kb_core::slate::SlateSlug::new(repo_slug).is_ok()).then_some(repo_slug)
}

/// Do `lanes` name the slate lane and no other?
fn only_slate(lanes: Option<&str>) -> bool {
    let mut names = lanes
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .peekable();
    names.peek().is_some() && names.all(|l| l == "slate")
}

/// The slate head to report as served: the reply's `head_seq`, when it is past
/// the cursor the caller came with. The daemon ignores a report that is not
/// newer than the one it holds, so a quiet prompt sends none.
fn cursor_to_report(resp: &serde_json::Value, since: Option<u64>) -> Option<u64> {
    let head = resp.get("head_seq")?.as_u64()?;
    (since < Some(head)).then_some(head)
}

/// Tell the daemon this session was served the slate up to `seq`. Fire and
/// forget: the caller has printed, and a failure changes neither its output nor
/// its exit code.
async fn report_cursor(base: &str, bearer: Option<&str>, slug: &str, session: &str, seq: u64) {
    let Ok(client) = http::client_for_daemon(CURSOR_REPORT_SECS, bearer, base) else {
        return;
    };
    // The session is given, so the ladder is asked for the harness name only
    // and neither marker file is read.
    let harness = session_identity::resolve(&session_identity::Inputs {
        flag_session: Some(session),
        flag_harness: None,
        env: &|k| std::env::var(k).ok(),
        repo_marker: None,
        legacy_marker: None,
        now: 0,
    })
    .harness;
    let _ = client
        .post(format!(
            "{base}/api/slates/{}/cursor",
            http::encode_path_segment(slug)
        ))
        .json(&cursor_report_body(session, seq, &harness))
        .send()
        .await;
}

#[allow(clippy::too_many_arguments)]
pub async fn turn(
    prompt: &str,
    cwd: Option<&str>,
    session: Option<&str>,
    deadline_ms: Option<u64>,
    lanes: Option<&str>,
    slate: Option<&str>,
    slate_since: Option<u64>,
    dedup_session: bool,
    served_after: Option<i64>,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let base = daemon
        .unwrap_or("http://127.0.0.1:4000")
        .trim_end_matches('/')
        .to_string();
    let deadline = deadline_ms.unwrap_or(DEFAULT_DEADLINE_MS);
    let slug = match cwd {
        Some(c) => current_repo_slug_in(&std::path::PathBuf::from(c)),
        None => current_repo_slug(),
    };
    // `--lanes ...slate` without `--slate` names this repo's slate (the same
    // cwd -> main-checkout-basename slug `kb slate` uses) - what lets the hook
    // ask for the lane without resolving a slug itself.
    let slate_slug = slate_slug_for(slate, lanes, &slug);
    // That lane alone, where no slate can be named after the directory (`/`):
    // there is nothing to ask. The daemon would name the lane degraded, and the
    // hook would repeat that under every trivial prompt.
    if slate_slug.is_none() && only_slate(lanes) {
        if json {
            println!("{}", serde_json::json!({ "text": "" }));
        }
        return Ok(());
    }
    let mut aliases = local_project_slug_aliases();
    // No local alias for this repo: ask the daemon (config-only listing, no
    // storage reads) so a machine with no local kb.toml still resolves the
    // aliases the daemon was started with. Bounded and best effort: an
    // older daemon, a slow one or an unreachable one leaves `aliases` as is.
    if !slug.is_empty() && !aliases.contains_key(slug.trim()) {
        if let Ok(Ok(kbs)) = tokio::time::timeout(
            std::time::Duration::from_secs(ALIAS_LOOKUP_SECS),
            crate::commands::memory::fetch_kbs(&base, bearer),
        )
        .await
        {
            aliases.extend(served_project_slug_aliases(&kbs));
        }
    }
    let (project, visible_to) = turn_scope(&slug, &aliases);
    let secs = deadline.div_ceil(1000) + HTTP_MARGIN_SECS;
    let client = http::client_for_daemon(secs, bearer, &base)?;
    let deadline_str = deadline.to_string();
    let mut req = client
        .get(format!("{base}/api/turn"))
        .query(&[("q", prompt), ("deadline_ms", deadline_str.as_str())]);
    if let Some(c) = cwd {
        req = req.query(&[("cwd", c)]);
    }
    if let Some(s) = session {
        req = req.query(&[("session", s)]);
    }
    // SG-Q3: opt-in; absent flags leave the request byte-identical.
    if dedup_session {
        req = req.query(&[("dedup_session", "1")]);
        if let Some(t) = served_after {
            req = req.query(&[("served_after", t.to_string().as_str())]);
        }
    }
    // Beside other lanes, a slate that cannot be named is dropped for the same
    // reason.
    let lanes_owned: Option<String> = match (lanes, slate_slug) {
        (Some(l), None) if l.split(',').any(|x| x.trim() == "slate") => Some(
            l.split(',')
                .filter(|x| x.trim() != "slate")
                .collect::<Vec<_>>()
                .join(","),
        ),
        (l, _) => l.map(str::to_string),
    };
    if let Some(l) = lanes_owned.as_deref() {
        req = req.query(&[("lanes", l)]);
    }
    if let Some(sl) = slate_slug {
        req = req.query(&[("slate", sl)]);
    }
    if let Some(n) = slate_since {
        req = req.query(&[("slate_since", n.to_string().as_str())]);
    }
    if let Some(p) = &project {
        req = req.query(&[("project", p.as_str())]);
    }
    if let Some(v) = &visible_to {
        req = req.query(&[("visible_to", v.as_str())]);
    }
    // Who asks, also when no scope could be derived.
    if !slug.is_empty() {
        req = req.query(&[("here", slug.as_str())]);
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) if e.is_timeout() => {
            return Err(anyhow!(
                "daemon slow (GET {base}/api/turn > {secs}s) — it is up but busy, not down"
            ))
        }
        Err(e) if e.is_connect() => {
            return Err(anyhow!(
                "daemon not reachable at {base} — start it with `kb daemon`"
            ))
        }
        Err(e) => return Err(anyhow!("turn failed: {e}")),
    };
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        // kb-recall.sh reads this wording, and "daemon not reachable" above, to
        // pick its fallback: 404/405 is an older daemon without the route.
        return Err(anyhow!("turn failed: HTTP {}", status.as_u16()));
    }
    let mut value: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| anyhow!("turn: bad JSON from daemon: {e}"))?;
    let note = degraded_note(&value);
    if let (Some(n), Some(obj)) = (&note, value.as_object_mut()) {
        obj.insert("degraded_note".into(), serde_json::Value::String(n.clone()));
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        let text = value["text"].as_str().unwrap_or("");
        if !text.is_empty() {
            println!("{text}");
        }
        if let Some(n) = note {
            eprintln!("{n}");
        }
    }
    let session = session.map(str::trim).filter(|s| !s.is_empty());
    if let (Some(slug), Some(session), Some(seq)) =
        (slate_slug, session, cursor_to_report(&value, slate_since))
    {
        report_cursor(&base, bearer, slug, session, seq).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scope_derives_memory_slug_without_io() {
        let (p, v) = turn_scope("kb", &HashMap::new());
        assert_eq!(p.as_deref(), Some("memory-kb"));
        assert_eq!(v.as_deref(), Some("kb,memory-kb"));
    }

    /// An alias is a candidate, not a replacement: BOTH names go on the wire
    /// (alias first), so the daemon can fall back to `memory-<slug>` when the
    /// alias is not one of ITS corpora.
    #[test]
    fn scope_sends_both_the_alias_and_the_derived_candidate() {
        let mut a = HashMap::new();
        a.insert("kb".to_string(), "memory-core".to_string());
        let (p, v) = turn_scope("kb", &a);
        assert_eq!(p.as_deref(), Some("memory-core,memory-kb"));
        assert_eq!(v.as_deref(), Some("kb,memory-core,memory-kb"));
        assert_eq!(turn_scope("", &a), (None, None));
        // An alias equal to the derived name is not sent twice.
        let mut same = HashMap::new();
        same.insert("kb".to_string(), "memory-kb".to_string());
        assert_eq!(
            turn_scope("kb", &same),
            (Some("memory-kb".into()), Some("kb,memory-kb".into()))
        );
    }

    #[test]
    fn degraded_note_names_each_lane_once() {
        let r = json!({"degraded": [
            {"kb": "turn", "lane": "recall", "error_class": "timeout"},
            {"kb": "memory-x", "lane": "recall", "error_class": "timeout"},
            {"kb": "turn", "lane": "context", "error_class": "storage"},
        ]});
        assert_eq!(
            degraded_note(&r).as_deref(),
            Some("kb: recall skipped (timeout); context skipped (storage)")
        );
    }

    #[test]
    fn degraded_note_calls_an_embed_fallback_a_fallback_not_a_skip() {
        let r =
            json!({"degraded": [{"kb": "m", "lane": "recall.vector", "error_class": "reembed"}]});
        assert_eq!(
            degraded_note(&r).unwrap(),
            "kb: recall.vector degraded (new model, still embedding: keyword-only)"
        );
        let r = json!({"degraded": [{"kb": "m", "lane": "recall", "error_class": "embed"}]});
        assert_eq!(
            degraded_note(&r).as_deref(),
            Some("kb: recall degraded (embed down, keyword-only)")
        );
    }

    #[test]
    fn degraded_note_is_none_when_clean() {
        assert_eq!(degraded_note(&json!({"text": "x"})), None);
        assert_eq!(degraded_note(&json!({"degraded": []})), None);
    }

    #[test]
    fn slate_lane_without_a_slug_uses_the_repo_slug() {
        assert_eq!(slate_slug_for(None, Some("recall,slate"), "kb"), Some("kb"));
        assert_eq!(slate_slug_for(Some("x"), Some("recall"), "kb"), Some("x"));
        assert_eq!(slate_slug_for(None, Some("recall,context"), "kb"), None);
        assert_eq!(slate_slug_for(None, None, "kb"), None);
        assert_eq!(slate_slug_for(None, Some("slate"), ""), None);
        // A directory name longer than a slug may be has no slate to ask for.
        let long = "a".repeat(65);
        assert_eq!(slate_slug_for(None, Some("recall,slate"), &long), None);
    }

    #[test]
    fn only_slate_means_that_lane_and_no_other() {
        assert!(only_slate(Some("slate")));
        assert!(only_slate(Some(" slate ,")));
        for other in [None, Some(""), Some(","), Some("recall,slate")] {
            assert!(!only_slate(other), "{other:?}");
        }
    }

    #[test]
    fn only_a_head_past_the_callers_cursor_is_reported() {
        let r = json!({"head_seq": 7});
        assert_eq!(cursor_to_report(&r, None), Some(7), "the seed reports");
        assert_eq!(cursor_to_report(&r, Some(6)), Some(7));
        assert_eq!(cursor_to_report(&r, Some(7)), None, "nothing new");
        assert_eq!(cursor_to_report(&r, Some(9)), None);
        // No slate yet, or the lane did not run.
        assert_eq!(cursor_to_report(&json!({"text": ""}), None), None);
        // An empty slate has a head too, and its first report counts.
        assert_eq!(cursor_to_report(&json!({"head_seq": 0}), None), Some(0));
    }
}
