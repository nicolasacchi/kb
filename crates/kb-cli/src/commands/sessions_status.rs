//! `kb sessions status` (LSC-1/LSC-2/LSC-5, `docs/research/
//! kb-live-sessions-cockpit-2026-08.html` §8 "The CLI and the machine
//! surface") — the live-sessions snapshot: who holds the ball, right now,
//! grouped into the three lanes the operator asked for: IN PROGRESS,
//! WAITING ON YOU, FINISHED / COLD.
//!
//! **LSC-1 shipped `--local`** — direct-disk, zero daemon, the same
//! "offline path" precedent `kb sessions read --live` already established
//! (design §8: "`--local` is not a fallback; it is the honest primitive").
//!
//! **LSC-2 wires the daemon-backed mode** (`GET /api/sessions/live-status`,
//! design §6): [`run_daemon`] fetches the merged cockpit view and maps each
//! wire row back into a [`LiveSession`] so it flows through the EXACT SAME
//! filtering (`parse_state_filter`/project/harness) and presentation
//! (`group_lanes`/`print_lane`) code `--local` already uses — human and
//! `--json` output are identical in shape between the two modes by
//! construction (one filter/sort/render path, two ways to fill
//! `Vec<LiveSession>`), not by parallel re-implementation.
//!
//! **LSC-5 fans `--local` out across every harness**: the pure
//! classification work — the Claude Code adapter (`derive_state`,
//! `classify_claude_transcript`, `scan_claude_projects`) plus its three
//! siblings (codex/grok/opencode) and the unified `scan_all` fan-out —
//! lives in `kb_core::sessions::{live, live_adapters}`. This module stays
//! presentation only: root resolution, csv filter parsing, lane
//! grouping/sorting, and the two renderers (human text / `--json`).
//! `--root` overrides ONLY the Claude Code root (its pre-LSC-5 meaning,
//! unchanged); the other four harnesses use their real default locations
//! (`live_adapters::LiveRoots::with_defaults`) — no new per-harness root
//! flags in this phase, keeping the CLI surface stable. `print_lane` shows
//! each row's harness glyph (mirrors the SPA's `harnessGlyph` convention in
//! `web/src/lib/sessionChips.ts` exactly) and `group_lanes` breaks a
//! same-`since_secs` tie by `kb_core::sessions::HARNESSES`'s canonical
//! order — both apply to daemon-mode rows too, since `--local` and daemon
//! mode share this one render path.

use anyhow::{bail, Result};
use kb_core::sessions::live::{
    is_tool_label, BackgroundCounts, BlockedRequest, Confidence, Holder, LivePolicy, LiveSession,
    LiveState, NameSource, SaveNote, StateSource,
};
use kb_core::sessions::live_adapters::{self, LiveRoots};
use kb_core::sessions::HARNESSES;
use std::path::{Path, PathBuf};

/// The validated Python spike's cheap-gate window (design §12's evidence
/// appendix cites this exact classifier): a transcript untouched for a full
/// week cannot possibly be live, so `scan_claude_projects` never even opens
/// it. Kept identical to the spike's own constant so `kb sessions status
/// --local`'s buckets are directly comparable to it (the work order's
/// cross-check requirement).
const MAX_AGE_SECS: i64 = 7 * 86_400;

#[allow(clippy::too_many_arguments)]
pub async fn run(
    config: Option<&PathBuf>,
    local: bool,
    root: Option<&PathBuf>,
    json: bool,
    state: Option<&str>,
    project: Option<&str>,
    harness: Option<&str>,
    limit: Option<usize>,
    no_color: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    if !local {
        let rows = fetch_daemon_rows(daemon, bearer).await?;
        return filter_and_render(
            rows,
            json,
            state,
            project,
            harness,
            limit,
            no_color,
            "no live sessions reported by the daemon (POST /api/sessions/beat \
             hasn't landed one yet, and no recent capture qualifies for the \
             Tier-0 degraded view)",
        );
    }

    let root_dir = resolve_root(config, root)?;
    let now_unix = chrono::Utc::now().timestamp();
    let policy = LivePolicy::default();
    // LSC-5: fan out across every harness. `claude` is pinned to the
    // already-resolved root (config/`--root`/default ladder, unchanged);
    // `with_defaults()` fills codex/grok/opencode with their real
    // default locations — never overwriting an explicit override, and
    // there are none to overwrite here since this phase adds no new
    // per-harness root flags.
    let roots = LiveRoots {
        claude: Some(root_dir.clone()),
        ..Default::default()
    }
    .with_defaults();
    let rows = live_adapters::scan_all(&roots, now_unix, &policy, MAX_AGE_SECS);
    filter_and_render(
        rows,
        json,
        state,
        project,
        harness,
        limit,
        no_color,
        &format!(
            "no live sessions found across claude ({}) / codex / opencode / grok \
             (touched within {})",
            root_dir.display(),
            fmt_elapsed(MAX_AGE_SECS)
        ),
    )
}

/// LSC-2 — `GET /api/sessions/live-status`, mapped back into `LiveSession`
/// rows (via [`live_session_from_wire`]) so daemon mode shares
/// [`filter_and_render`] byte-for-byte with `--local`. A row that fails to
/// parse (unrecognised `holder`/`state`/`source`/`confidence` — a future
/// daemon version skew) is skipped rather than failing the whole command;
/// an honest partial list beats an error over one bad row.
async fn fetch_daemon_rows(daemon: Option<&str>, bearer: Option<&str>) -> Result<Vec<LiveSession>> {
    let url = crate::commands::sessions::require_daemon(daemon, bearer).await?;
    let client = crate::http::client_with_timeout_and_bearer(10, bearer)?;
    let body: serde_json::Value = client
        .get(format!("{url}/api/sessions/live-status"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let empty: Vec<serde_json::Value> = Vec::new();
    let raw = body["sessions"].as_array().unwrap_or(&empty);
    Ok(raw.iter().filter_map(live_session_from_wire).collect())
}

/// The `why` of a row blocked on the operator (OL IDEA1): `needs you:
/// permission: <tool>` when the hook named a tool, else `needs you:
/// <reason>`, else a bare `needs you`. `None` for a row that is not blocked.
fn blocked_why(blocked: bool, tool: Option<&str>, reason: Option<&str>) -> Option<String> {
    if !blocked {
        return None;
    }
    let reason = reason.map(str::trim).filter(|r| !r.is_empty());
    Some(match (tool.filter(|t| !t.is_empty()), reason) {
        (Some(t), _) => format!("needs you: permission: {t}"),
        (None, Some(r)) => format!("needs you: {r}"),
        (None, None) => "needs you".to_string(),
    })
}

/// One `kb-server::routes::sessions::LiveStatusRow` JSON object → a
/// `LiveSession`. Deliberately re-parses the wire JSON by hand (rather than
/// importing the server's struct directly) — the established convention in
/// this crate for daemon wire shapes (see `commands/refs.rs`'s doc
/// comments); a hand-parsed mapping degrades gracefully (returns `None`)
/// instead of a hard `serde` error on an unrecognised enum string. Fields
/// with no wire equivalent (`transcript_path`, `version`) get honest
/// placeholders; `why` carries the `blocked`/`detail_reason` flag when set,
/// since it's the only place LSC-1's presenter renders that context, and after
/// it the note that the agent no longer saves the session.
fn live_session_from_wire(v: &serde_json::Value) -> Option<LiveSession> {
    let session_id = v["session_id"].as_str()?.to_string();
    let harness = v["harness"].as_str().unwrap_or("claude").to_string();
    let holder = match v["holder"].as_str()? {
        "agent" => Holder::Agent,
        "human" => Holder::Human,
        "none" => Holder::Ended,
        _ => return None,
    };
    let state = match v["state"].as_str()? {
        "working" => LiveState::Working,
        "stalled" => LiveState::Stalled,
        "waiting" => LiveState::Waiting,
        "cold" => LiveState::Cold,
        "finished" => LiveState::Finished,
        "presumed_ended" => LiveState::PresumedEnded,
        _ => return None,
    };
    let source = match v["source"].as_str()? {
        "hook" => StateSource::Hook,
        "transcript" => StateSource::Transcript,
        "capture" => StateSource::Capture,
        _ => return None,
    };
    let confidence = match v["confidence"].as_str()? {
        "observed" => Confidence::Observed,
        "inferred" => Confidence::Inferred,
        "presumed" => Confidence::Presumed,
        _ => return None,
    };
    let blocked = v["blocked"].as_bool().unwrap_or(false);
    let why = blocked_why(
        blocked,
        v["blocked_tool"].as_str(),
        v["detail_reason"].as_str(),
    );
    // The SAME parser the daemon applies, so a skewed one cannot widen it.
    let unsaved = SaveNote::from_wire(&v["status"]["save"]).and_then(|n| n.text());
    let why = match (why, unsaved) {
        (Some(w), Some(u)) => Some(format!("{w}; {u}")),
        (w, u) => w.or(u),
    };

    Some(LiveSession {
        session_id,
        harness,
        holder,
        state,
        source,
        confidence,
        since_unix: v["since_unix"].as_i64().unwrap_or(0),
        since_secs: v["since_secs"].as_i64().unwrap_or(0),
        project: v["project"].as_str().map(str::to_string),
        cwd: v["cwd"].as_str().map(str::to_string),
        model: v["model"].as_str().map(str::to_string),
        title: v["title"].as_str().map(str::to_string),
        transcript_path: PathBuf::new(),
        resume: v["resume"].as_str().unwrap_or_default().to_string(),
        why,
        version: None,
        // OL IDEA4 — re-checked against the label grammar on read: a
        // malformed name from a skewed daemon is dropped, never rendered.
        last_tool: v["last_tool"]
            .as_str()
            .filter(|t| is_tool_label(t))
            .map(str::to_string),
        last_tool_at: v["last_tool_at"].as_i64(),
        // AH7 — the SAME parser the daemon applies at intake: no
        // hand-written rules here, so a skewed daemon cannot widen them.
        background: BackgroundCounts::from_wire(&v["background"]),
        // GLANCE1 — the daemon's own ladder result and request, re-validated
        // by the SAME parser the daemon applies; the CLI adds no rule.
        name: v["name"].as_str().and_then(|n| {
            kb_core::sessions::live::scrub_line_opt(n, kb_core::sessions::live::LIVE_NAME_MAX_CHARS)
        }),
        name_source: v["name_source"].as_str().and_then(NameSource::parse),
        request: BlockedRequest::from_wire(&v["request"]),
    })
}

/// The shared filter → group → render tail of `run` for BOTH `--local` and
/// daemon mode (LSC-2): applies the three CLI filters, then
/// [`group_lanes`]/[`print_lane`] exactly as before — this is the ONE place
/// that decides what a `--json`/human snapshot looks like, so the two
/// source modes can never drift in presentation.
#[allow(clippy::too_many_arguments)]
fn filter_and_render(
    mut rows: Vec<LiveSession>,
    json: bool,
    state: Option<&str>,
    project: Option<&str>,
    harness: Option<&str>,
    limit: Option<usize>,
    no_color: bool,
    empty_message: &str,
) -> Result<()> {
    if let Some(s) = state {
        let wanted = parse_state_filter(s)?;
        rows.retain(|r| wanted.contains(&r.state));
    }
    if let Some(p) = project {
        rows.retain(|r| {
            r.project
                .as_deref()
                .map(|x| x.eq_ignore_ascii_case(p))
                .unwrap_or(false)
        });
    }
    if let Some(h) = harness {
        if !HARNESSES.iter().any(|known| known.eq_ignore_ascii_case(h)) {
            bail!(
                "unknown --harness value {h:?} (expected one of: {})",
                HARNESSES.join(", ")
            );
        }
        rows.retain(|r| r.harness.eq_ignore_ascii_case(h));
    }

    if rows.is_empty() {
        if json {
            println!("[]");
        } else {
            println!("{empty_message}");
        }
        return Ok(());
    }

    let Lanes {
        in_progress,
        waiting,
        resuming,
        finished,
    } = group_lanes(&rows, limit);

    if json {
        // The machine surface: one flat array, lane order preserved
        // (IN PROGRESS, WAITING ON YOU, RESUMING ON THEIR OWN, FINISHED/COLD)
        // so a caller that doesn't care about lanes still gets a stable, sensible order.
        let all: Vec<&LiveSession> = in_progress
            .iter()
            .chain(waiting.iter())
            .chain(resuming.iter())
            .chain(finished.iter())
            .copied()
            .collect();
        println!("{}", serde_json::to_string_pretty(&all)?);
        return Ok(());
    }

    let now_unix = chrono::Utc::now().timestamp();
    print_lane("IN PROGRESS", &in_progress, no_color, now_unix);
    print_lane("WAITING ON YOU", &waiting, no_color, now_unix);
    print_lane("RESUMING ON THEIR OWN", &resuming, no_color, now_unix);
    print_lane("FINISHED / COLD", &finished, no_color, now_unix);
    Ok(())
}

/// `--root` wins; else `[sessions] live_transcripts_dir` from `kb.toml`
/// (the SAME config `kb sessions read --live` reads, via the SAME
/// `resolve_config_path`/`load_config_or_default` pair); else the
/// universal default `~/.claude/projects`.
fn resolve_root(config: Option<&PathBuf>, explicit_root: Option<&PathBuf>) -> Result<PathBuf> {
    if let Some(r) = explicit_root {
        return Ok(r.clone());
    }
    let cfg_path = crate::commands::resolve_config_path(config)?;
    let cfg = crate::commands::load_config_or_default(&cfg_path)?;
    if let Some(dir) = cfg.sessions.resolved_live_dir() {
        return Ok(dir);
    }
    let home = std::env::var_os("HOME")
        .ok_or_else(|| anyhow::anyhow!("HOME is not set; pass --root explicitly"))?;
    Ok(Path::new(&home).join(".claude").join("projects"))
}

/// csv over the six-state vocabulary. Accepts both `presumed_ended` (the
/// wire spelling) and `presumed-ended` (friendlier to type).
fn parse_state_filter(s: &str) -> Result<Vec<LiveState>> {
    s.split(',')
        .map(str::trim)
        .filter(|tok| !tok.is_empty())
        .map(|tok| match tok {
            "working" => Ok(LiveState::Working),
            "stalled" => Ok(LiveState::Stalled),
            "waiting" => Ok(LiveState::Waiting),
            "cold" => Ok(LiveState::Cold),
            "finished" => Ok(LiveState::Finished),
            "presumed_ended" | "presumed-ended" => Ok(LiveState::PresumedEnded),
            other => bail!(
                "unknown --state value {other:?} (expected one of: \
                 working, stalled, waiting, cold, finished, presumed_ended)"
            ),
        })
        .collect()
}

/// The four operator-facing lanes `group_lanes` returns.
struct Lanes<'a> {
    in_progress: Vec<&'a LiveSession>,
    waiting: Vec<&'a LiveSession>,
    /// AH7 — `Waiting` rows whose harness reported background AGENTS still
    /// running at the turn end: the session wakes itself when they report
    /// back. A shell-only or other-only row stays in `waiting`.
    resuming: Vec<&'a LiveSession>,
    finished: Vec<&'a LiveSession>,
}

/// Split `rows` into the operator-facing lanes and apply the
/// design's per-lane ordering (§7 "Ordering per lane"): waiting sorts
/// longest-wait-first (that's the "you are the bottleneck" signal),
/// in-progress sorts most-recently-active first, finished sorts
/// newest-first. `limit`, when present, caps EACH lane independently (so a
/// small `--limit` still shows a balanced snapshot across all three lanes
/// rather than letting a busy IN PROGRESS lane crowd out WAITING ON YOU
/// entirely) — this same per-lane cap is what `--json`'s flat array is
/// built from too, so human and machine output never disagree about which
/// rows survive a `--limit`.
fn group_lanes(rows: &[LiveSession], limit: Option<usize>) -> Lanes<'_> {
    let mut in_progress: Vec<&LiveSession> = rows
        .iter()
        .filter(|r| matches!(r.state, LiveState::Working | LiveState::Stalled))
        .collect();
    let (mut resuming, mut waiting): (Vec<&LiveSession>, Vec<&LiveSession>) = rows
        .iter()
        .filter(|r| matches!(r.state, LiveState::Waiting))
        .partition(|r| r.background.is_some_and(|b| b.agent > 0));
    let mut finished: Vec<&LiveSession> = rows
        .iter()
        .filter(|r| {
            matches!(
                r.state,
                LiveState::Cold | LiveState::Finished | LiveState::PresumedEnded
            )
        })
        .collect();

    // Most-recently-active first == smallest since_secs first. A tie
    // (same since_secs, e.g. two rows with second-granularity timestamps
    // landing on the same wall-clock second) breaks by
    // `kb_core::sessions::HARNESSES`'s canonical order (LSC-5) — a
    // deterministic, documented tie-break rather than whatever order the
    // scan happened to discover the two harnesses in.
    in_progress.sort_by_key(|r| (r.since_secs, harness_rank(&r.harness)));
    // Longest-wait first == largest since_secs first; same tie-break.
    waiting.sort_by_key(|r| (std::cmp::Reverse(r.since_secs), harness_rank(&r.harness)));
    resuming.sort_by_key(|r| (std::cmp::Reverse(r.since_secs), harness_rank(&r.harness)));
    // Newest-first == smallest since_secs first; same tie-break.
    finished.sort_by_key(|r| (r.since_secs, harness_rank(&r.harness)));

    if let Some(n) = limit {
        in_progress.truncate(n);
        waiting.truncate(n);
        resuming.truncate(n);
        finished.truncate(n);
    }

    Lanes {
        in_progress,
        waiting,
        resuming,
        finished,
    }
}

/// A per-lane debug prefix for states a merged lane doesn't otherwise name
/// (`IN PROGRESS` merges `working`+`stalled`; `FINISHED / COLD` merges
/// `cold`+`finished`+`presumed_ended`) — mirrors the design §3/§12
/// evidence's rendered `stalled? silent >45m` style. `None` when the lane
/// name alone already says everything (`working`, `waiting`).
fn state_prefix(state: LiveState) -> Option<&'static str> {
    match state {
        LiveState::Stalled => Some("stalled?"),
        LiveState::Cold => Some("cold"),
        LiveState::Finished => Some("finished"),
        LiveState::PresumedEnded => Some("presumed_ended?"),
        LiveState::Working | LiveState::Waiting => None,
    }
}

/// A row's position in `kb_core::sessions::HARNESSES`'s canonical order —
/// `usize::MAX` for an unrecognised harness string (a future wire skew),
/// so it sorts last rather than panicking or silently reordering the
/// known set.
fn harness_rank(harness: &str) -> usize {
    HARNESSES
        .iter()
        .position(|h| h.eq_ignore_ascii_case(harness))
        .unwrap_or(usize::MAX)
}

/// One glyph per harness — byte-identical to the SPA's `harnessGlyph`
/// (`web/src/lib/sessionChips.ts`): claude=◆, codex=⬢, opencode=⬡,
/// grok=✦, omp=π, unrecognised=● (that file's own fallback glyph).
/// Kept in lock-step by inspection (no shared source between a Rust CLI
/// and a TS module) — the SPA's own `harnessGlyph` test pins the same
/// mappings. A legacy `kimi` row (support removed) renders the fallback glyph
/// with its label verbatim.
fn harness_glyph(harness: &str) -> &'static str {
    match harness {
        "claude" => "◆",
        "codex" => "⬢",
        "opencode" => "⬡",
        "grok" => "✦",
        "omp" => "π",
        _ => "●",
    }
}

/// OL IDEA4 — `last: Bash 38m`: the name of the most recent tool the
/// session STARTED and how long ago. `None` unless BOTH fields are present.
/// Started is not running, hence `last:` and never `running`.
fn evidence_label(
    last_tool: Option<&str>,
    last_tool_at: Option<i64>,
    now_unix: i64,
) -> Option<String> {
    let (tool, at) = (last_tool?, last_tool_at?);
    Some(format!("last: {tool} {}", fmt_elapsed(now_unix - at)))
}

/// The bracketed debug tag of one row: the state prefix, the tool evidence
/// (joined to the prefix with ` · `, or alone), then `why` after one space.
/// A row without evidence composes exactly as it did before OL IDEA4.
fn compose_tag(prefix: Option<&str>, evidence: Option<&str>, why: Option<&str>) -> String {
    let head = match (prefix, evidence) {
        (Some(p), Some(e)) => format!("{p} · {e}"),
        (Some(p), None) => p.to_string(),
        (None, Some(e)) => e.to_string(),
        (None, None) => String::new(),
    };
    match (head.is_empty(), why) {
        (false, Some(w)) => format!("{head} {w}"),
        (false, None) => head,
        (true, Some(w)) => w.to_string(),
        (true, None) => String::new(),
    }
}

/// AH7 — `bg: 2 agents, 1 shell, 3 other`: the background work a waiting
/// row's harness reported still running. Singular `1 agent` / `1 shell`,
/// parts only when > 0, `None` when the total is 0.
fn background_tag(b: Option<&BackgroundCounts>) -> Option<String> {
    let b = b?;
    let mut parts: Vec<String> = Vec::new();
    if b.agent > 0 {
        parts.push(format!(
            "{} {}",
            b.agent,
            if b.agent == 1 { "agent" } else { "agents" }
        ));
    }
    if b.shell > 0 {
        parts.push(format!(
            "{} {}",
            b.shell,
            if b.shell == 1 { "shell" } else { "shells" }
        ));
    }
    if b.other > 0 {
        parts.push(format!("{} other", b.other));
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("bg: {}", parts.join(", ")))
    }
}

fn print_lane(name: &str, rows: &[&LiveSession], no_color: bool, now_unix: i64) {
    if rows.is_empty() {
        return;
    }
    let header = format!("=== {name} ({})", rows.len());
    println!("{}", if no_color { header } else { bold(&header) });
    for r in rows {
        let elapsed = fmt_elapsed(r.since_secs);
        let project = r.project.as_deref().unwrap_or("-");
        // GLANCE1 — the NAME column is the daemon's own ladder result; a row
        // without one (`--local`, an older daemon) keeps the old title text.
        let title = r
            .name
            .as_deref()
            .or(r.title.as_deref())
            .unwrap_or("(no title)");
        let sid8: String = r.session_id.chars().take(8).collect();
        let glyph = harness_glyph(&r.harness);
        // Safe to share the slot: tool evidence is never shown on a Waiting
        // row (`tool_evidence_visible`), and background only rides one.
        let evidence = evidence_label(r.last_tool.as_deref(), r.last_tool_at, now_unix)
            .or_else(|| background_tag(r.background.as_ref()));
        let tag = compose_tag(state_prefix(r.state), evidence.as_deref(), r.why.as_deref());
        let line = format!(
            "  {elapsed:>6}  {glyph} {:<16}  {:<52}  {sid8}  [{tag}]",
            crate::commands::sessions::truncate(project, 16),
            crate::commands::sessions::truncate(title, 52),
        );
        println!(
            "{}",
            if no_color {
                line
            } else {
                dim_tail(&line, &tag)
            }
        );
        // GLANCE1 — a blocked row with a pending request shows it on an
        // indented line under the row (the daemon's fields, verbatim).
        if let Some(req) = r.request.as_ref() {
            println!("          {}", request_line(req));
        }
    }
    println!();
}

/// GLANCE1 — `request: question (AskUserQuestion): Which database? [pg | sqlite]`.
/// Kind, optional tool, the question else the summary, then the options.
/// Pure rendering of the daemon's already-scrubbed fields.
fn request_line(r: &BlockedRequest) -> String {
    let mut s = format!("request: {}", r.kind.as_str());
    if let Some(t) = r.tool.as_deref() {
        s.push_str(&format!(" ({t})"));
    }
    if let Some(t) = r.question.as_deref().or(r.summary.as_deref()) {
        s.push_str(&format!(": {t}"));
    }
    if let Some(o) = r.options.as_ref().filter(|o| !o.is_empty()) {
        s.push_str(&format!(" [{}]", o.join(" | ")));
    }
    s
}

/// Humanised elapsed time: `45s` / `12m` / `1h23m` / `2d` — the exact
/// grammar the work order specifies.
fn fmt_elapsed(secs: i64) -> String {
    let secs = secs.max(0);
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3_600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h{:02}m", secs / 3_600, (secs % 3_600) / 60)
    } else {
        format!("{}d", secs / 86_400)
    }
}

/// SGR bold — mirrors `session_read.rs`'s own `bold`/`dim` convention (each
/// terminal presenter in this crate owns its own tiny color helpers rather
/// than sharing one, since the `--no-color` gate is always applied at the
/// call site, not centrally).
fn bold(s: &str) -> String {
    format!("\x1b[1m{s}\x1b[0m")
}

/// Dim JUST the trailing `[...]` debug tag on an already-formatted row
/// line — the columns before it (elapsed/project/title/sid) stay plain so
/// the row is still scannable; the tag is "meta, not content" (same
/// rationale as `session_read.rs`'s elision/hint lines).
fn dim_tail(line: &str, tag: &str) -> String {
    let bracketed = format!("[{tag}]");
    match line.rfind(&bracketed) {
        Some(idx) => format!("{}\x1b[2m{bracketed}\x1b[0m", &line[..idx],),
        None => line.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::sessions::live::{Confidence, Holder, StateSource};
    use std::path::PathBuf;

    fn row(session_id: &str, state: LiveState, since_secs: i64, project: &str) -> LiveSession {
        LiveSession {
            session_id: session_id.to_string(),
            harness: "claude".to_string(),
            holder: match state {
                LiveState::Working | LiveState::Stalled => Holder::Agent,
                LiveState::Waiting | LiveState::Cold => Holder::Human,
                LiveState::Finished | LiveState::PresumedEnded => Holder::Ended,
            },
            state,
            source: StateSource::Transcript,
            confidence: Confidence::Inferred,
            since_unix: 0,
            since_secs,
            project: Some(project.to_string()),
            cwd: None,
            model: None,
            title: Some("t".to_string()),
            transcript_path: PathBuf::from("/tmp/x.jsonl"),
            resume: format!("claude -r {session_id}"),
            why: Some("stop_reason=tool_use, tail=assistant".to_string()),
            version: None,
            last_tool: None,
            last_tool_at: None,
            background: None,
            name: None,
            name_source: None,
            request: None,
        }
    }

    fn bg(agent: u8, shell: u8, other: u8) -> Option<BackgroundCounts> {
        Some(BackgroundCounts {
            agent,
            shell,
            other,
        })
    }

    #[test]
    fn fmt_elapsed_matches_the_specified_grammar() {
        assert_eq!(fmt_elapsed(45), "45s");
        assert_eq!(fmt_elapsed(12 * 60), "12m");
        assert_eq!(fmt_elapsed(3_600 + 23 * 60), "1h23m");
        assert_eq!(fmt_elapsed(2 * 86_400), "2d");
    }

    #[test]
    fn parse_state_filter_accepts_csv_and_rejects_unknown_tokens() {
        let got = parse_state_filter("waiting, cold").unwrap();
        assert_eq!(got, vec![LiveState::Waiting, LiveState::Cold]);
        assert!(parse_state_filter("bogus").is_err());
    }

    #[test]
    fn group_lanes_sorts_waiting_longest_wait_first() {
        let rows = vec![
            row("a", LiveState::Waiting, 60, "kb"),
            row("b", LiveState::Waiting, 3_000, "kb"),
            row("c", LiveState::Waiting, 600, "kb"),
        ];
        let waiting = group_lanes(&rows, None).waiting;
        let ids: Vec<&str> = waiting.iter().map(|r| r.session_id.as_str()).collect();
        assert_eq!(ids, vec!["b", "c", "a"]);
    }

    #[test]
    fn group_lanes_sorts_in_progress_most_recently_active_first() {
        let rows = vec![
            row("a", LiveState::Working, 600, "kb"),
            row("b", LiveState::Stalled, 3_000, "kb"),
            row("c", LiveState::Working, 30, "kb"),
        ];
        let in_progress = group_lanes(&rows, None).in_progress;
        let ids: Vec<&str> = in_progress.iter().map(|r| r.session_id.as_str()).collect();
        assert_eq!(ids, vec!["c", "a", "b"]);
    }

    #[test]
    fn group_lanes_merges_stalled_into_in_progress_and_cold_into_finished() {
        let rows = vec![
            row("a", LiveState::Working, 10, "kb"),
            row("b", LiveState::Stalled, 3_000, "kb"),
            row("c", LiveState::Cold, 40_000, "kb"),
            row("d", LiveState::Waiting, 100, "kb"),
        ];
        let Lanes {
            in_progress,
            waiting,
            finished,
            ..
        } = group_lanes(&rows, None);
        assert_eq!(in_progress.len(), 2);
        assert_eq!(waiting.len(), 1);
        assert_eq!(finished.len(), 1);
    }

    #[test]
    fn group_lanes_limit_is_applied_per_lane_independently() {
        let rows = vec![
            row("a", LiveState::Working, 10, "kb"),
            row("b", LiveState::Working, 20, "kb"),
            row("c", LiveState::Waiting, 100, "kb"),
        ];
        let Lanes {
            in_progress,
            waiting,
            ..
        } = group_lanes(&rows, Some(1));
        assert_eq!(in_progress.len(), 1);
        assert_eq!(waiting.len(), 1);
    }

    #[test]
    fn state_prefix_names_stalled_and_cold_but_not_working_or_waiting() {
        assert_eq!(state_prefix(LiveState::Stalled), Some("stalled?"));
        assert_eq!(state_prefix(LiveState::Cold), Some("cold"));
        assert_eq!(state_prefix(LiveState::Working), None);
        assert_eq!(state_prefix(LiveState::Waiting), None);
    }

    /// LSC-5: `harness_glyph` must be byte-identical to the SPA's
    /// `harnessGlyph` (`web/src/lib/sessionChips.test.ts`'s pinned
    /// mapping) — same five harnesses (OK1 added `omp`), same fallback
    /// glyph.
    #[test]
    fn harness_glyph_matches_the_spa_convention() {
        assert_eq!(harness_glyph("claude"), "◆");
        assert_eq!(harness_glyph("codex"), "⬢");
        assert_eq!(harness_glyph("opencode"), "⬡");
        assert_eq!(harness_glyph("grok"), "✦");
        // kimi support was removed: a legacy row gets the fallback glyph.
        assert_eq!(harness_glyph("kimi"), "●");
        assert_eq!(harness_glyph("omp"), "π");
        assert_eq!(harness_glyph("some-future-harness"), "●");
    }

    #[test]
    fn harness_rank_follows_the_closed_set_order_and_is_case_insensitive() {
        assert_eq!(harness_rank("claude"), 0);
        assert_eq!(harness_rank("codex"), 1);
        assert_eq!(harness_rank("opencode"), 2);
        assert_eq!(harness_rank("grok"), 3);
        assert_eq!(harness_rank("omp"), 4);
        assert_eq!(harness_rank("KIMI"), usize::MAX);
        assert_eq!(harness_rank("bogus"), usize::MAX);
    }

    /// LSC-5: a same-`since_secs` tie breaks by the canonical harness
    /// order, not scan-discovery order.
    #[test]
    fn group_lanes_breaks_a_since_secs_tie_by_canonical_harness_order() {
        let mut a = row("a", LiveState::Working, 100, "kb");
        a.harness = "omp".to_string();
        let mut b = row("b", LiveState::Working, 100, "kb");
        b.harness = "claude".to_string();
        let mut c = row("c", LiveState::Working, 100, "kb");
        c.harness = "codex".to_string();
        let rows = [a, b, c];
        let in_progress = group_lanes(&rows, None).in_progress;
        let ids: Vec<&str> = in_progress.iter().map(|r| r.session_id.as_str()).collect();
        assert_eq!(ids, vec!["b", "c", "a"]);
    }

    #[test]
    fn filter_and_render_rejects_an_unknown_harness_value() {
        let rows = vec![row("a", LiveState::Working, 10, "kb")];
        let err = filter_and_render(rows, true, None, None, Some("bogus"), None, true, "empty")
            .unwrap_err();
        assert!(err.to_string().contains("unknown --harness value"));
    }

    fn wire(extra: serde_json::Value) -> serde_json::Value {
        let mut v = serde_json::json!({
            "session_id": "s", "harness": "claude", "holder": "agent",
            "state": "working", "source": "hook", "confidence": "observed",
            "since_unix": 1, "since_secs": 2,
        });
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    }

    #[test]
    fn a_blocked_row_reads_needs_you_in_three_forms() {
        let with_tool = live_session_from_wire(&wire(serde_json::json!({
            "blocked": true, "blocked_tool": "Bash", "detail_reason": "Claude needs your permission to use Bash"
        })))
        .unwrap();
        assert_eq!(
            with_tool.why.as_deref(),
            Some("needs you: permission: Bash")
        );
        let reason_only = live_session_from_wire(&wire(serde_json::json!({
            "blocked": true, "detail_reason": "Claude Code needs your input"
        })))
        .unwrap();
        assert_eq!(
            reason_only.why.as_deref(),
            Some("needs you: Claude Code needs your input")
        );
        let bare = live_session_from_wire(&wire(serde_json::json!({"blocked": true}))).unwrap();
        assert_eq!(bare.why.as_deref(), Some("needs you"));
    }

    #[test]
    fn a_non_blocked_row_has_no_why() {
        let r = live_session_from_wire(&wire(serde_json::json!({
            "blocked": false, "detail_reason": "stale text"
        })))
        .unwrap();
        assert_eq!(r.why, None);
    }

    #[test]
    fn a_session_that_is_no_longer_saved_says_so() {
        let save = serde_json::json!({"save": {"state": "behind", "copy": true}});
        let text = "not saved: the agent no longer saves this session; kb keeps a copy";
        let r = live_session_from_wire(&wire(serde_json::json!({"status": save}))).unwrap();
        assert_eq!(r.why.as_deref(), Some(text));
        let r = live_session_from_wire(&wire(serde_json::json!({
            "blocked": true, "status": save
        })))
        .unwrap();
        assert_eq!(r.why, Some(format!("needs you; {text}")));
        let saved = serde_json::json!({"save": {"state": "saved"}});
        let r = live_session_from_wire(&wire(serde_json::json!({"status": saved}))).unwrap();
        assert_eq!(r.why, None);
    }

    #[test]
    fn evidence_label_formats_name_and_age_and_needs_both_fields() {
        let now = 10_000;
        assert_eq!(
            evidence_label(Some("Bash"), Some(now - 38 * 60), now).as_deref(),
            Some("last: Bash 38m")
        );
        assert_eq!(
            evidence_label(Some("Bash"), Some(now - 3_600 - 5 * 60), now).as_deref(),
            Some("last: Bash 1h05m")
        );
        assert_eq!(evidence_label(Some("Bash"), None, now), None);
        assert_eq!(evidence_label(None, Some(now), now), None);
        assert_eq!(evidence_label(None, None, now), None);
    }

    #[test]
    fn compose_tag_is_unchanged_without_evidence_and_appends_it_after_the_prefix() {
        let (p, e, w) = (
            Some("stalled?"),
            Some("last: Bash 38m"),
            Some("stop_reason=tool_use"),
        );
        // Without evidence: byte-identical to the pre-IDEA4 composition.
        assert_eq!(compose_tag(p, None, w), "stalled? stop_reason=tool_use");
        assert_eq!(compose_tag(p, None, None), "stalled?");
        assert_eq!(compose_tag(None, None, w), "stop_reason=tool_use");
        assert_eq!(compose_tag(None, None, None), "");
        // With evidence: after the prefix with " · ", or alone; why follows.
        assert_eq!(
            compose_tag(p, e, w),
            "stalled? · last: Bash 38m stop_reason=tool_use"
        );
        assert_eq!(compose_tag(p, e, None), "stalled? · last: Bash 38m");
        assert_eq!(
            compose_tag(None, e, w),
            "last: Bash 38m stop_reason=tool_use"
        );
        assert_eq!(compose_tag(None, e, None), "last: Bash 38m");
    }

    #[test]
    fn live_session_from_wire_reads_last_tool_fields() {
        let r = live_session_from_wire(&wire(serde_json::json!({
            "last_tool": "Bash", "last_tool_at": 1234
        })))
        .unwrap();
        assert_eq!(r.last_tool.as_deref(), Some("Bash"));
        assert_eq!(r.last_tool_at, Some(1234));
        let none = live_session_from_wire(&wire(serde_json::json!({}))).unwrap();
        assert!(none.last_tool.is_none() && none.last_tool_at.is_none());
        // A name outside the label grammar is dropped, never rendered.
        let bad = live_session_from_wire(&wire(serde_json::json!({
            "last_tool": "/bin/sh -c x", "last_tool_at": 5
        })))
        .unwrap();
        assert!(bad.last_tool.is_none());
        // The --json surface omits the fields when absent.
        let v = serde_json::to_value(&none).unwrap();
        assert!(v.get("last_tool").is_none() && v.get("last_tool_at").is_none());
    }

    #[test]
    fn live_session_from_wire_reads_background_with_the_server_rules() {
        let wire_bg = |bgv: serde_json::Value| {
            live_session_from_wire(&wire(serde_json::json!({
                "holder": "human", "state": "waiting", "background": bgv,
            })))
            .unwrap()
        };
        assert_eq!(
            wire_bg(serde_json::json!({"agent": 2, "shell": 1})).background,
            bg(2, 1, 0)
        );
        for bad in [
            serde_json::json!("x"),
            serde_json::json!({"agent": 100}),
            serde_json::json!({"agent": "2"}),
            serde_json::json!({"agent": 0}),
            serde_json::Value::Null,
        ] {
            assert!(wire_bg(bad).background.is_none());
        }
        let v = serde_json::to_value(wire_bg(serde_json::Value::Null)).unwrap();
        assert!(v.get("background").is_none());
        let v = serde_json::to_value(wire_bg(serde_json::json!({"agent": 1}))).unwrap();
        assert_eq!(v["background"]["agent"], 1);
    }

    #[test]
    fn group_lanes_splits_resuming_from_waiting() {
        let mut a = row("a", LiveState::Waiting, 100, "kb");
        a.background = bg(1, 0, 0);
        let mut b = row("b", LiveState::Waiting, 900, "kb");
        b.background = bg(2, 1, 0);
        let mut c = row("c", LiveState::Waiting, 50, "kb");
        c.background = bg(0, 1, 0);
        let mut d = row("d", LiveState::Waiting, 60, "kb");
        d.background = bg(0, 0, 4);
        let mut e = row("e", LiveState::Cold, 40_000, "kb");
        e.background = bg(3, 0, 0);
        let rows = [a, b, c, d, e, row("f", LiveState::Waiting, 10, "kb")];
        let l = group_lanes(&rows, None);
        let ids = |v: &[&LiveSession]| -> Vec<String> {
            v.iter().map(|r| r.session_id.clone()).collect()
        };
        assert_eq!(ids(&l.resuming), vec!["b", "a"]);
        assert_eq!(ids(&l.waiting), vec!["d", "c", "f"]);
        assert_eq!(ids(&l.finished), vec!["e"]);
        // --limit caps resuming independently of waiting.
        let l = group_lanes(&rows, Some(1));
        assert_eq!(ids(&l.resuming), vec!["b"]);
        assert_eq!(ids(&l.waiting), vec!["d"]);
    }

    #[test]
    fn background_tag_grammar() {
        assert_eq!(background_tag(None), None);
        assert_eq!(background_tag(bg(0, 0, 0).as_ref()), None);
        assert_eq!(
            background_tag(bg(2, 1, 3).as_ref()).as_deref(),
            Some("bg: 2 agents, 1 shell, 3 other")
        );
        assert_eq!(
            background_tag(bg(1, 2, 0).as_ref()).as_deref(),
            Some("bg: 1 agent, 2 shells")
        );
        assert_eq!(
            background_tag(bg(0, 0, 1).as_ref()).as_deref(),
            Some("bg: 1 other")
        );
    }
    #[test]
    fn request_line_renders_kind_tool_question_or_summary_and_options() {
        use kb_core::sessions::live::RequestKind;
        let q = BlockedRequest {
            kind: RequestKind::Question,
            tool: Some("AskUserQuestion".to_string()),
            asked_by: None,
            summary: Some("ignored when a question exists".to_string()),
            question: Some("Which database?".to_string()),
            options: Some(vec!["pg".to_string(), "sqlite".to_string()]),
            summary_redacted: false,
        };
        assert_eq!(
            request_line(&q),
            "request: question (AskUserQuestion): Which database? [pg | sqlite]"
        );
        let p = BlockedRequest {
            kind: RequestKind::Permission,
            tool: Some("Bash".to_string()),
            asked_by: None,
            summary: Some("cargo test".to_string()),
            question: None,
            options: None,
            summary_redacted: false,
        };
        assert_eq!(request_line(&p), "request: permission (Bash): cargo test");
        let bare = BlockedRequest {
            kind: RequestKind::Plan,
            tool: None,
            asked_by: None,
            summary: None,
            question: None,
            options: Some(Vec::new()),
            summary_redacted: false,
        };
        assert_eq!(request_line(&bare), "request: plan");
    }

    #[test]
    fn live_session_from_wire_reads_name_source_and_request_with_the_server_rules() {
        let wire = |extra: serde_json::Value| {
            let mut v = serde_json::json!({
                "session_id": "s1", "harness": "claude", "holder": "agent",
                "state": "working", "source": "hook", "confidence": "observed",
            });
            for (k, x) in extra.as_object().unwrap() {
                v[k] = x.clone();
            }
            live_session_from_wire(&v).unwrap()
        };
        let r = wire(serde_json::json!({
            "name": "fix\u{1b}[31m login", "name_source": "native",
            "request": {"kind": "plan", "summary": "Proceed?"},
        }));
        // control characters never reach the terminal
        assert_eq!(r.name.as_deref(), Some("fix[31m login"));
        assert_eq!(r.name_source, Some(NameSource::Native));
        assert_eq!(r.request.unwrap().summary.as_deref(), Some("Proceed?"));
        let none = wire(serde_json::json!({"name_source": "bogus", "request": {"kind": "bogus"}}));
        assert!(none.name.is_none() && none.name_source.is_none() && none.request.is_none());
    }
}
