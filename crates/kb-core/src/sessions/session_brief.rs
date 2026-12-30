//! BRIEF13 (sessctl U1.3) - `kb-session-brief/1`: a deterministic, budgeted
//! machine summary of ONE session, assembled by the daemon from the existing
//! per-lane readers and rendered to a fixed-format `text`.
//!
//! The brief is the same derived, SURFACED-NEVER-SCORED class as the session
//! card: computed per request, persisted nowhere, read by no ranking module.
//! It is QUOTE-ONLY: every free-text field is a stored value (possibly
//! char-truncated with an ellipsis) or a fixed label from the consts below.
//! Nothing here composes prose, names a "next step" or calls a model.
//!
//! This module owns the wire types and the budgeter ([`fit`]); the route
//! (`kb-server`) fills a full-fidelity [`SessionBrief`] from the readers and
//! calls [`fit`], which truncates every list to what the rendered `text`
//! shows (so the JSON and the text can never disagree) and sets the
//! `<lane>_total` / `<lane>_truncated` / `budget_exceeded` flags.
//!
//! (A different, older module, `sessions::handoff::brief`, exists; it is
//! unrelated and not imported here.)

use crate::sessions::card::{LiveLane, SessionLink};
use crate::sessions::checks::{Outcome, Verdict};
use crate::sessions::links::SessionWay;
use crate::sessions::truncate_chars_ellipsis;
use serde::Serialize;

pub const SESSION_BRIEF_SCHEMA: &str = "kb-session-brief/1";
pub const BRIEF_BUDGET_DEFAULT: usize = 4000;
pub const BRIEF_BUDGET_MIN: usize = 500;
pub const BRIEF_BUDGET_MAX: usize = 32000;

/// Fixed label: a lane the budget could not hold.
pub const REASON_OVER_BUDGET: &str = "over budget";
/// Fixed label: the registry has no row for the session.
pub const REASON_NOT_LIVE: &str = "not live";
/// Fixed label: the capture carries no closing prose.
pub const REASON_NO_PROSE: &str = "no closing prose";
/// Fixed label: the transcript could not be read for this lane.
pub const REASON_TRANSCRIPT_UNREADABLE: &str = "transcript unreadable";
/// `closed.source` values (fixed labels).
pub const SOURCE_VIEW: &str = "view";
pub const SOURCE_STORED: &str = "stored";

/// Per-field char caps applied when the route fills the brief.
pub const CAP_NAME: usize = 60;
pub const CAP_OPENING: usize = 240;
pub const CAP_CLOSED: usize = 480;
pub const CAP_PROMPT: usize = 160;
pub const CAP_ANSWER: usize = 160;
pub const CAP_PATH: usize = 160;
pub const CAP_SUBJECT: usize = 120;
pub const CAP_LABEL: usize = 80;
pub const CAP_OPTION: usize = 60;
/// Ids, kinds, shas and stop reasons quoted into `text`.
pub const CAP_ID: usize = 64;
/// A quote clipped below this many chars is dropped instead.
pub const QUOTE_MIN_CHARS: usize = 24;
/// Longest segment chain listed on the wire (the count is always exact).
pub const SEGMENT_LIST_CAP: usize = 20;

/// Budget share (per mille of the post-header pool) per lane, in text order.
/// An unused share rolls forward to the next lane.
const SHARE_CLOSED: usize = 250;
const SHARE_OPEN: usize = 250;
const SHARE_DECIDED: usize = 200;
const SHARE_DID: usize = 200;
const SHARE_LINEAGE: usize = 50;
const SHARE_LIVE: usize = 50;

/// `?budget=` -> chars. Garbage or absent = the default, never an error;
/// anything numeric is clamped into `BRIEF_BUDGET_MIN..=BRIEF_BUDGET_MAX`.
pub fn clamp_budget(raw: Option<&str>) -> usize {
    match raw.and_then(|s| s.trim().parse::<i64>().ok()) {
        Some(n) => (n.max(0) as usize).clamp(BRIEF_BUDGET_MIN, BRIEF_BUDGET_MAX),
        None => BRIEF_BUDGET_DEFAULT,
    }
}

/// Control chars out (whitespace controls become one space each), then a
/// char cap with the sessions-wide ellipsis. Quote-preserving: no other
/// edit is made to the stored value.
pub fn clean(s: &str, max: usize) -> String {
    let flat: String = s
        .chars()
        .filter_map(|c| match c {
            '\n' | '\r' | '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect();
    truncate_chars_ellipsis(flat.trim(), max)
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// The serde name of a wire enum (`Verdict`, `Outcome`, `LiveState`, ...).
fn label<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Wire types.
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Quote {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct BriefHeader {
    pub title: Option<String>,
    pub display_name: String,
    pub harness: String,
    pub project_slug: Option<String>,
    pub started_at: i64,
    pub ended_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BriefFile {
    pub path: String,
    pub action: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BriefCommit {
    pub kind: String,
    pub sha: Option<String>,
    pub subject: Option<String>,
    pub resolved: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BriefCheck {
    pub label: String,
    pub outcome: Outcome,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct DidLane {
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opening: Option<Quote>,
    pub user_turns: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files_reason: Option<String>,
    pub files: Vec<BriefFile>,
    pub files_total: u32,
    pub files_truncated: bool,
    pub files_read: u32,
    pub files_edited: u32,
    pub files_wrote: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commits_reason: Option<String>,
    pub commits: Vec<BriefCommit>,
    pub commits_total: u32,
    pub commits_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
    pub checks: Vec<BriefCheck>,
    pub checks_total: u32,
    pub checks_truncated: bool,
}

impl DidLane {
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            available: false,
            reason: Some(reason.into()),
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BriefDecision {
    pub kind: String,
    pub prompt: String,
    pub answer: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct DecidedLane {
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub items: Vec<BriefDecision>,
    pub total: u32,
    pub truncated: bool,
}

impl DecidedLane {
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            available: false,
            reason: Some(reason.into()),
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BriefAsk {
    /// `ask` or `plan` (the conversation projection's own kinds).
    pub kind: String,
    pub q: String,
    pub options: Vec<String>,
    pub turn_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct BriefNotCommitted {
    pub files: Vec<String>,
    pub total: u32,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct OpenLane {
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asks_reason: Option<String>,
    pub pending_asks: Vec<BriefAsk>,
    pub pending_asks_total: u32,
    pub pending_asks_truncated: bool,
    /// `None` = not computed (a files or commits reader failed).
    pub not_committed: Option<BriefNotCommitted>,
    pub failing_checks: Vec<BriefCheck>,
    pub failing_checks_total: u32,
    pub failing_checks_truncated: bool,
}

impl OpenLane {
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            available: false,
            reason: Some(reason.into()),
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ClosedLane {
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub text_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    /// `view` (the scrub-first interpreted transcript) or `stored` (the
    /// capture-time closing-prose column, used when the transcript cannot
    /// be read).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl ClosedLane {
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            available: false,
            reason: Some(reason.into()),
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct LineageLane {
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub root_session_id: Option<String>,
    pub parent_session_id: Option<String>,
    /// Exact part count (0 for an ordinary session).
    pub segment_total: u32,
    pub segment_chain: Vec<String>,
    pub segment_truncated: bool,
    pub child_total: u64,
    /// Which session it came from and which came from it (`kb-session-link/1`);
    /// at most as many ways as parts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<SessionWay>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ways: Vec<SessionWay>,
    pub ways_total: u32,
    pub continued_from: Option<SessionLink>,
    pub continued_in_total: u32,
}

impl LineageLane {
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            available: false,
            reason: Some(reason.into()),
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Pointers {
    pub resume: String,
    pub card_url: String,
    pub view_url: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionBrief {
    pub schema: String,
    pub session_id: String,
    pub kb: String,
    pub artifact_id: String,
    #[serde(skip_serializing_if = "is_false")]
    pub capture_pending: bool,
    pub budget: usize,
    pub budget_exceeded: bool,
    pub scrubbed: bool,
    pub text: String,
    pub header: BriefHeader,
    pub did: DidLane,
    pub decided: DecidedLane,
    pub open: OpenLane,
    pub closed: ClosedLane,
    pub lineage: LineageLane,
    pub live: LiveLane,
    pub pointers: Pointers,
}

impl SessionBrief {
    /// An empty shell: every lane unavailable, no text yet.
    pub fn shell(session_id: &str, budget: usize) -> Self {
        Self {
            schema: SESSION_BRIEF_SCHEMA.to_string(),
            session_id: session_id.to_string(),
            kb: String::new(),
            artifact_id: String::new(),
            capture_pending: false,
            budget,
            budget_exceeded: false,
            scrubbed: false,
            text: String::new(),
            header: BriefHeader::default(),
            did: DidLane::unavailable(REASON_OVER_BUDGET),
            decided: DecidedLane::unavailable(REASON_OVER_BUDGET),
            open: OpenLane::unavailable(REASON_OVER_BUDGET),
            closed: ClosedLane::unavailable(REASON_OVER_BUDGET),
            lineage: LineageLane::unavailable(REASON_OVER_BUDGET),
            live: LiveLane::unavailable(REASON_NOT_LIVE),
            pointers: Pointers::default(),
        }
    }
}

/// The three fixed-template pointers of a session (no composed prose).
pub fn pointers_for(session_id: &str, resume: &str) -> Pointers {
    Pointers {
        resume: resume.to_string(),
        card_url: format!("/api/sessions/{session_id}/card"),
        view_url: format!("/api/sessions/{session_id}/view"),
    }
}

// ---------------------------------------------------------------------------
// Text rendering + the budgeter.
// ---------------------------------------------------------------------------

/// Chars a line adds to the text (itself plus its newline).
fn cost(line: &str) -> usize {
    line.chars().count() + 1
}

fn iso(unix: i64) -> String {
    if unix <= 0 {
        return "-".to_string();
    }
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_else(|| "-".to_string())
}

fn header_lines(b: &SessionBrief) -> Vec<String> {
    let mut v = Vec::new();
    if b.kb.is_empty() {
        v.push(format!("{} {}", b.schema, b.session_id));
    } else {
        v.push(format!("{} {} (kb {})", b.schema, b.session_id, b.kb));
    }
    v.push(format!(
        "{} | {} | {}",
        b.header.display_name,
        b.header.harness,
        b.header.project_slug.as_deref().unwrap_or("-")
    ));
    v.push(format!(
        "started {} | ended {}",
        iso(b.header.started_at),
        iso(b.header.ended_at)
    ));
    if b.capture_pending {
        v.push(format!(
            "capture pending: {}",
            crate::sessions::card::CAPTURE_PENDING_REASON
        ));
    }
    v
}

fn pointer_lines(b: &SessionBrief) -> Vec<String> {
    vec![
        format!("resume: {}", b.pointers.resume),
        format!("card: {}", b.pointers.card_url),
        format!("view: {}", b.pointers.view_url),
    ]
}

/// One text section: a heading and its item lines. No items = a head-only
/// line (an empty head is skipped).
struct Sec {
    head: String,
    items: Vec<String>,
}

impl Sec {
    fn only(head: String) -> Self {
        Sec {
            head,
            items: Vec::new(),
        }
    }
    fn list(head: String, items: Vec<String>) -> Self {
        if items.is_empty() {
            Sec::only(String::new())
        } else {
            Sec { head, items }
        }
    }
}

/// Greedy fit of `secs` into `cap` chars. A list section needs its heading
/// AND its first item or it is skipped whole. Returns, per section, how many
/// items were shown (a head-only section counts 1 when its line fit), plus
/// the chars used; the lines are appended to `out`.
fn fit_sections(secs: &[Sec], cap: usize, out: &mut Vec<String>) -> (Vec<usize>, usize) {
    let mut used = 0usize;
    let mut shown = vec![0usize; secs.len()];
    for (i, s) in secs.iter().enumerate() {
        if s.head.is_empty() {
            continue;
        }
        let head_cost = cost(&s.head);
        if s.items.is_empty() {
            if used + head_cost <= cap {
                out.push(s.head.clone());
                used += head_cost;
                shown[i] = 1;
            }
            continue;
        }
        if used + head_cost + cost(&s.items[0]) > cap {
            continue;
        }
        out.push(s.head.clone());
        used += head_cost;
        for it in &s.items {
            let c = cost(it);
            if used + c > cap {
                break;
            }
            out.push(it.clone());
            used += c;
            shown[i] += 1;
        }
    }
    (shown, used)
}

fn sha7(sha: &Option<String>) -> String {
    sha.as_deref()
        .map(|s| clean(s, CAP_ID).chars().take(7).collect::<String>())
        .unwrap_or_default()
}

fn closed_prefix(c: &ClosedLane) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(t) = &c.turn_id {
        parts.push(format!("turn {}", clean(t, CAP_ID)));
    }
    if let Some(s) = &c.stop_reason {
        parts.push(format!("stop {}", clean(s, CAP_ID)));
    }
    if parts.is_empty() {
        "closed: ".to_string()
    } else {
        format!("closed ({}): ", parts.join(", "))
    }
}

fn with_turn(text: &str, turn: &Option<String>) -> String {
    match turn {
        Some(t) => format!("{text} (turn {})", clean(t, CAP_ID)),
        None => text.to_string(),
    }
}

/// Apply `b.budget` to a full-fidelity brief: truncate every list to what
/// the text shows, set the `_total`/`_truncated`/`budget_exceeded` flags and
/// render `b.text`. Deterministic: same input, same bytes.
pub fn fit(b: &mut SessionBrief) {
    let header = header_lines(b);
    let pointers = pointer_lines(b);
    let mandatory: usize = header.iter().chain(pointers.iter()).map(|l| cost(l)).sum();
    if mandatory > b.budget {
        // Even the always-shipped lines overflow: say so, ship only them.
        b.budget_exceeded = true;
        drop_lanes(b);
        let mut text = String::new();
        for l in header.iter().chain(pointers.iter()) {
            text.push_str(l);
            text.push('\n');
        }
        b.text = text;
        return;
    }
    b.budget_exceeded = false;
    let pool = b.budget - mandatory;
    let mut remaining = pool;
    let mut carry = 0usize;
    let mut body: Vec<String> = Vec::new();
    let take = |share: usize, remaining: usize, carry: usize| -> usize {
        (pool * share / 1000 + carry).min(remaining)
    };

    // closed
    {
        let cap = take(SHARE_CLOSED, remaining, carry);
        let mut used = 0usize;
        if b.closed.available {
            let prefix = closed_prefix(&b.closed);
            let text = b.closed.text.clone().unwrap_or_default();
            let room = cap.saturating_sub(prefix.chars().count() + 1);
            if room < QUOTE_MIN_CHARS.min(text.chars().count()) {
                b.closed = ClosedLane::unavailable(REASON_OVER_BUDGET);
            } else {
                let clipped = truncate_chars_ellipsis(&text, room);
                if clipped != text {
                    b.closed.text_truncated = true;
                }
                let line = format!("{prefix}{clipped}");
                used = cost(&line);
                b.closed.text = Some(clipped);
                body.push(line);
            }
        }
        remaining -= used;
        carry = cap - used;
    }

    // open
    {
        let cap = take(SHARE_OPEN, remaining, carry);
        let mut used = 0usize;
        if b.open.available {
            let asks: Vec<String> = b
                .open
                .pending_asks
                .iter()
                .map(|a| {
                    let opts = if a.options.is_empty() {
                        String::new()
                    } else {
                        format!(" [{}]", a.options.join(" | "))
                    };
                    format!(
                        "  - [{}] {}{} (turn {})",
                        clean(&a.kind, CAP_ID),
                        a.q,
                        opts,
                        clean(&a.turn_id, CAP_ID)
                    )
                })
                .collect();
            let nc_items: Vec<String> = b
                .open
                .not_committed
                .as_ref()
                .map(|n| n.files.iter().map(|f| format!("  - {f}")).collect())
                .unwrap_or_default();
            let fails: Vec<String> = b
                .open
                .failing_checks
                .iter()
                .map(|c| format!("  - {}: {}", c.label, label(&c.outcome)))
                .collect();
            let nothing = asks.is_empty()
                && nc_items.is_empty()
                && fails.is_empty()
                && b.open.not_committed.is_some()
                && b.open.asks_reason.is_none();
            let secs = vec![
                Sec::list(format!("open asks ({}):", b.open.pending_asks_total), asks),
                Sec::list(
                    format!(
                        "not committed ({}):",
                        b.open.not_committed.as_ref().map(|n| n.total).unwrap_or(0)
                    ),
                    nc_items,
                ),
                Sec::list(
                    format!("failing checks ({}):", b.open.failing_checks_total),
                    fails,
                ),
                if nothing {
                    Sec::only("open: none".to_string())
                } else {
                    Sec::only(String::new())
                },
            ];
            let (shown, u) = fit_sections(&secs, cap, &mut body);
            used = u;
            b.open.pending_asks.truncate(shown[0]);
            b.open.pending_asks_truncated = shown[0] < b.open.pending_asks_total as usize;
            if let Some(n) = b.open.not_committed.as_mut() {
                n.files.truncate(shown[1]);
                n.truncated = shown[1] < n.total as usize;
            }
            b.open.failing_checks.truncate(shown[2]);
            b.open.failing_checks_truncated = shown[2] < b.open.failing_checks_total as usize;
        }
        remaining -= used;
        carry = cap - used;
    }

    // decided
    {
        let cap = take(SHARE_DECIDED, remaining, carry);
        let mut used = 0usize;
        if b.decided.available {
            let items: Vec<String> = b
                .decided
                .items
                .iter()
                .map(|d| match &d.answer {
                    Some(a) => format!("  - [{}] {} -> {}", clean(&d.kind, CAP_ID), d.prompt, a),
                    None => format!("  - [{}] {}", clean(&d.kind, CAP_ID), d.prompt),
                })
                .collect();
            let secs = vec![Sec::list(format!("decided ({}):", b.decided.total), items)];
            let (shown, u) = fit_sections(&secs, cap, &mut body);
            used = u;
            b.decided.items.truncate(shown[0]);
            b.decided.truncated = shown[0] < b.decided.total as usize;
        }
        remaining -= used;
        carry = cap - used;
    }

    // did
    {
        let cap = take(SHARE_DID, remaining, carry);
        let mut used = 0usize;
        if b.did.available {
            let opening_line = b.did.opening.as_ref().map(|q| {
                // Keep one quote from eating the lane: at most a third.
                let room = (cap / 3).max(QUOTE_MIN_CHARS);
                let clipped = truncate_chars_ellipsis(&q.text, room);
                (
                    clipped.clone(),
                    format!("opened: {}", with_turn(&clipped, &q.turn_id)),
                )
            });
            let files_known = b.did.files_reason.is_none();
            let commits_known = b.did.commits_reason.is_none();
            let commit_items: Vec<String> = b
                .did
                .commits
                .iter()
                .map(|c| {
                    let mut s = format!("  - {}", clean(&c.kind, CAP_ID));
                    let sha = sha7(&c.sha);
                    if !sha.is_empty() {
                        s.push(' ');
                        s.push_str(&sha);
                    }
                    if let Some(sub) = &c.subject {
                        s.push(' ');
                        s.push_str(sub);
                    }
                    s
                })
                .collect();
            let file_items: Vec<String> = b
                .did
                .files
                .iter()
                .map(|f| format!("  - {} {}", f.action, f.path))
                .collect();
            let check_items: Vec<String> = b
                .did
                .checks
                .iter()
                .map(|c| format!("  - {}: {}", c.label, label(&c.outcome)))
                .collect();
            let verdict_head = match &b.did.verdict {
                Some(v) => format!("checks: {}", label(v)),
                None => String::new(),
            };
            let secs = vec![
                match &opening_line {
                    Some((_, l)) => Sec::only(l.clone()),
                    None => Sec::only(String::new()),
                },
                Sec::only(format!("user turns: {}", b.did.user_turns)),
                if files_known {
                    Sec::only(format!(
                        "files: {} total ({} read, {} edited, {} wrote)",
                        b.did.files_total, b.did.files_read, b.did.files_edited, b.did.files_wrote
                    ))
                } else {
                    Sec::only(String::new())
                },
                if check_items.is_empty() {
                    Sec::only(verdict_head)
                } else {
                    Sec::list(verdict_head, check_items)
                },
                if commits_known {
                    Sec::list(format!("commits ({}):", b.did.commits_total), commit_items)
                } else {
                    Sec::only(String::new())
                },
                if files_known {
                    Sec::list(
                        format!("files touched ({}):", b.did.files_total),
                        file_items,
                    )
                } else {
                    Sec::only(String::new())
                },
            ];
            let (shown, u) = fit_sections(&secs, cap, &mut body);
            used = u;
            if let (Some(q), Some((clipped, _))) = (b.did.opening.as_mut(), opening_line) {
                if shown[0] == 1 {
                    q.text = clipped;
                } else {
                    b.did.opening = None;
                }
            }
            // The check list: a verdict-only head has no items to truncate.
            b.did.checks.truncate(shown[3]);
            b.did.checks_truncated = shown[3] < b.did.checks_total as usize;
            b.did.commits.truncate(shown[4]);
            b.did.commits_truncated = shown[4] < b.did.commits_total as usize;
            b.did.files.truncate(shown[5]);
            b.did.files_truncated = shown[5] < b.did.files_total as usize;
        }
        remaining -= used;
        carry = cap - used;
    }

    // lineage
    {
        let cap = take(SHARE_LINEAGE, remaining, carry);
        let mut used = 0usize;
        if b.lineage.available {
            let mut parts: Vec<String> = Vec::new();
            if let Some(r) = &b.lineage.root_session_id {
                parts.push(format!("root {}", clean(r, CAP_ID)));
            }
            if let Some(p) = &b.lineage.parent_session_id {
                parts.push(format!("parent {}", clean(p, CAP_ID)));
            }
            if b.lineage.segment_total > 0 {
                parts.push(format!("parts {}", b.lineage.segment_total));
            }
            if b.lineage.child_total > 0 {
                parts.push(format!("children {}", b.lineage.child_total));
            }
            if let Some(origin) = &b.lineage.origin {
                // By its id: the reader is an agent, and a name costs more.
                let bare = SessionWay {
                    title: None,
                    ..origin.clone()
                };
                parts.push(clean(&bare.origin_words(), CAP_ID * 2));
            }
            if b.lineage.ways_total > 0 {
                parts.push(format!("{} came from it", b.lineage.ways_total));
            }
            let line = if parts.is_empty() {
                "lineage: none".to_string()
            } else {
                format!("lineage: {}", parts.join(" | "))
            };
            if cost(&line) <= cap {
                used = cost(&line);
                body.push(line);
            } else {
                b.lineage = LineageLane::unavailable(REASON_OVER_BUDGET);
            }
        }
        remaining -= used;
        carry = cap - used;
    }

    // live
    {
        let cap = take(SHARE_LIVE, remaining, carry);
        let mut used = 0usize;
        if b.live.available {
            let mut parts: Vec<String> = Vec::new();
            if let Some(s) = &b.live.state {
                parts.push(format!("state {}", label(s)));
            }
            if let Some(h) = &b.live.holder {
                parts.push(format!("holder {}", label(h)));
            }
            if let Some(c) = &b.live.confidence {
                parts.push(format!("confidence {}", label(c)));
            }
            if let Some(bl) = b.live.blocked {
                parts.push(format!("blocked {}", if bl { "yes" } else { "no" }));
            }
            let line = format!("live: {}", parts.join(" | "));
            if cost(&line) <= cap {
                used = cost(&line);
                body.push(line);
            } else {
                b.live = LiveLane::unavailable(REASON_OVER_BUDGET);
            }
        }
        remaining -= used;
        let _ = (remaining, cap - used);
    }

    let mut text = String::new();
    for l in header.iter().chain(body.iter()).chain(pointers.iter()) {
        text.push_str(l);
        text.push('\n');
    }
    b.text = text;
}

/// `fit`'s overflow path: every optional lane dropped with the fixed label.
fn drop_lanes(b: &mut SessionBrief) {
    b.did = DidLane::unavailable(REASON_OVER_BUDGET);
    b.decided = DecidedLane::unavailable(REASON_OVER_BUDGET);
    b.open = OpenLane::unavailable(REASON_OVER_BUDGET);
    b.closed = ClosedLane::unavailable(REASON_OVER_BUDGET);
    b.lineage = LineageLane::unavailable(REASON_OVER_BUDGET);
    b.live = LiveLane::unavailable(REASON_OVER_BUDGET);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::live::{Confidence, Holder, LiveState};

    fn base(budget: usize) -> SessionBrief {
        let mut b = SessionBrief::shell("sid-1", budget);
        b.kb = "smoke".into();
        b.artifact_id = "art-1".into();
        b.header = BriefHeader {
            title: Some("T".into()),
            display_name: "Name".into(),
            harness: "claude".into(),
            project_slug: Some("alpha".into()),
            started_at: 1_700_000_000,
            ended_at: 1_700_000_600,
        };
        b.pointers = pointers_for("sid-1", "claude --resume sid-1");
        b
    }

    fn full(budget: usize) -> SessionBrief {
        let mut b = base(budget);
        b.did = DidLane {
            available: true,
            opening: Some(Quote {
                text: "first prompt".into(),
                turn_id: Some("t-aaa".into()),
            }),
            user_turns: 3,
            files: (0..6)
                .map(|i| BriefFile {
                    path: format!("/w/f{i}.rs"),
                    action: "edit".into(),
                })
                .collect(),
            files_total: 6,
            files_edited: 6,
            commits: vec![BriefCommit {
                kind: "commit".into(),
                sha: Some("0123456789abcdef".into()),
                subject: Some("fix the thing".into()),
                resolved: true,
            }],
            commits_total: 1,
            verdict: Some(Verdict::Failing),
            checks: vec![BriefCheck {
                label: "cargo test".into(),
                outcome: Outcome::Fail,
            }],
            checks_total: 1,
            ..Default::default()
        };
        b.decided = DecidedLane {
            available: true,
            items: vec![BriefDecision {
                kind: "ask".into(),
                prompt: "Which db?".into(),
                answer: Some("sqlite".into()),
            }],
            total: 1,
            ..Default::default()
        };
        b.open = OpenLane {
            available: true,
            pending_asks: vec![BriefAsk {
                kind: "ask".into(),
                q: "Proceed?".into(),
                options: vec!["yes".into(), "no".into()],
                turn_id: "t-bbb".into(),
            }],
            pending_asks_total: 1,
            not_committed: Some(BriefNotCommitted {
                files: vec!["/w/f0.rs".into()],
                total: 1,
                ..Default::default()
            }),
            failing_checks: vec![BriefCheck {
                label: "cargo test".into(),
                outcome: Outcome::Fail,
            }],
            failing_checks_total: 1,
            ..Default::default()
        };
        b.closed = ClosedLane {
            available: true,
            text: Some("all done".into()),
            turn_id: Some("t-ccc".into()),
            stop_reason: Some("end_turn".into()),
            source: Some(SOURCE_VIEW.into()),
            ..Default::default()
        };
        b.lineage = LineageLane {
            available: true,
            root_session_id: Some("root-1".into()),
            segment_total: 2,
            segment_chain: vec!["sid-1".into(), "sid-1-p02".into()],
            child_total: 4,
            ..Default::default()
        };
        b.live = LiveLane {
            available: true,
            state: Some(LiveState::Waiting),
            holder: Some(Holder::Human),
            confidence: Some(Confidence::Observed),
            since_secs: Some(12),
            blocked: Some(true),
            ..Default::default()
        };
        b
    }

    #[test]
    fn clamp_budget_default_min_max_and_garbage() {
        assert_eq!(clamp_budget(None), 4000);
        assert_eq!(clamp_budget(Some("x")), 4000);
        assert_eq!(clamp_budget(Some("")), 4000);
        assert_eq!(clamp_budget(Some("1")), 500);
        assert_eq!(clamp_budget(Some("-9")), 500);
        assert_eq!(clamp_budget(Some("999999")), 32000);
        assert_eq!(clamp_budget(Some(" 1200 ")), 1200);
    }

    #[test]
    fn rendered_ids_kinds_and_stop_reasons_cannot_inject_a_line() {
        let c = ClosedLane {
            available: true,
            turn_id: Some("t-1\n  - [fake] a".into()),
            stop_reason: Some("end_turn\r\n  - [fake] b".into()),
            ..Default::default()
        };
        assert!(!closed_prefix(&c).contains('\n'), "{:?}", closed_prefix(&c));
        assert!(!sha7(&Some("ab\ncdef012".into())).contains('\n'));
        assert!(!with_turn("x", &Some("t\n- y".into())).contains('\n'));
    }

    #[test]
    fn clean_drops_controls_and_flattens_whitespace_controls() {
        assert_eq!(clean("a\x1b[31mb\nc\td", 100), "a[31mb c d");
        assert_eq!(clean("  x  ", 100), "x");
        assert_eq!(clean("abcdef", 4), "abc…");
    }

    #[test]
    fn full_budget_text_golden() {
        let mut b = full(4000);
        fit(&mut b);
        let want = "\
kb-session-brief/1 sid-1 (kb smoke)
Name | claude | alpha
started 2023-11-14T22:13:20Z | ended 2023-11-14T22:23:20Z
closed (turn t-ccc, stop end_turn): all done
open asks (1):
  - [ask] Proceed? [yes | no] (turn t-bbb)
not committed (1):
  - /w/f0.rs
failing checks (1):
  - cargo test: fail
decided (1):
  - [ask] Which db? -> sqlite
opened: first prompt (turn t-aaa)
user turns: 3
files: 6 total (0 read, 6 edited, 0 wrote)
checks: failing
  - cargo test: fail
commits (1):
  - commit 0123456 fix the thing
files touched (6):
  - edit /w/f0.rs
  - edit /w/f1.rs
  - edit /w/f2.rs
  - edit /w/f3.rs
  - edit /w/f4.rs
  - edit /w/f5.rs
lineage: root root-1 | parts 2 | children 4
live: state waiting | holder human | confidence observed | blocked yes
resume: claude --resume sid-1
card: /api/sessions/sid-1/card
view: /api/sessions/sid-1/view
";
        assert_eq!(b.text, want);
        assert!(!b.budget_exceeded);
        assert!(!b.did.files_truncated && !b.decided.truncated);
        assert_eq!(b.did.files.len(), 6);
    }

    #[test]
    fn fit_is_byte_identical_on_repeat() {
        let mut a = full(700);
        let mut c = full(700);
        fit(&mut a);
        fit(&mut c);
        assert_eq!(a.text, c.text);
        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            serde_json::to_string(&c).unwrap()
        );
    }

    #[test]
    fn small_budget_truncates_lists_and_never_overflows() {
        for budget in [500usize, 520, 560, 600, 700, 900] {
            let mut b = full(budget);
            fit(&mut b);
            assert!(
                b.text.chars().count() <= budget,
                "budget {budget}: {} chars\n{}",
                b.text.chars().count(),
                b.text
            );
            assert!(!b.budget_exceeded);
            // Header and pointers always ship.
            assert!(b.text.starts_with("kb-session-brief/1 sid-1"));
            assert!(b.text.contains("view: /api/sessions/sid-1/view"));
        }
        let mut b = full(520);
        fit(&mut b);
        assert!(b.did.files.len() < 6);
        assert!(b.did.files_truncated);
        assert_eq!(b.did.files_total, 6, "totals stay exact");
        // Every list obeys the text: shown files == lines in the text.
        let shown = b.text.matches("  - edit ").count();
        assert_eq!(shown, b.did.files.len());
    }

    #[test]
    fn priority_closed_and_open_outlive_did_files() {
        let mut b = full(520);
        fit(&mut b);
        // At a tight budget the closed quote and the open asks are kept
        // before the file list.
        assert!(b.text.contains("closed ("), "{}", b.text);
        assert!(b.text.contains("open asks (1):"), "{}", b.text);
        assert!(b.did.files.len() < 6);
    }

    #[test]
    fn header_plus_pointers_over_budget_is_flagged_never_silent() {
        let long = "x".repeat(300);
        let mut b = SessionBrief::shell(&long, 500);
        b.header.display_name = "n".into();
        b.header.harness = "claude".into();
        b.pointers = pointers_for(&long, "claude --resume x");
        fit(&mut b);
        assert!(b.budget_exceeded);
        assert!(b.text.contains(&long));
        assert!(!b.closed.available);
        assert_eq!(b.closed.reason.as_deref(), Some(REASON_OVER_BUDGET));
    }

    #[test]
    fn closed_quote_is_clipped_and_flagged() {
        let mut b = full(4000);
        b.closed.text = Some("q".repeat(2000));
        b.budget = 600;
        fit(&mut b);
        assert!(b.closed.text_truncated);
        assert!(b.closed.text.as_ref().unwrap().ends_with('…'));
        assert!(b.text.chars().count() <= 600);
    }

    #[test]
    fn capture_pending_text_names_the_fixed_reason() {
        let mut b = base(1000);
        b.capture_pending = true;
        b.live = LiveLane {
            available: true,
            state: Some(LiveState::Working),
            holder: Some(Holder::Agent),
            confidence: Some(Confidence::Observed),
            blocked: Some(false),
            ..Default::default()
        };
        fit(&mut b);
        assert!(b.text.contains("capture pending: no capture yet"));
        assert!(b.text.contains("live: state working | holder agent"));
        assert!(!b.text.contains("closed"));
    }

    #[test]
    fn open_none_is_a_fixed_label_only_when_everything_was_computed() {
        let mut b = base(1000);
        b.open = OpenLane {
            available: true,
            not_committed: Some(BriefNotCommitted::default()),
            ..Default::default()
        };
        fit(&mut b);
        assert!(b.text.contains("open: none"));
        let mut b2 = base(1000);
        b2.open = OpenLane {
            available: true,
            not_committed: None,
            ..Default::default()
        };
        fit(&mut b2);
        assert!(!b2.text.contains("open: none"));
    }
}
