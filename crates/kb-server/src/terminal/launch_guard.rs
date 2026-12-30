//! kbt2 HUBGUARD — server guard rails for `POST /api/terms`.
//!
//! Two things live here, both pure so they are testable without a runner:
//!
//! * the **cap**: [`ERR_TERMINAL_CAP`], [`cap_refusal`] and [`count_live`].
//!   The `launch` handler counts the runner's live terminals and spawns
//!   under the ONE `TerminalState::launch_lock`, so two concurrent launches
//!   cannot both pass the count check.
//! * the **audit line**: [`AuditFields`] / [`emit_audit`], one `info!` per
//!   launch attempt that passed the gate. It carries the harness, the LAST
//!   path component of the cwd, the resume sid, the resolved identity and
//!   the outcome; never prompt or handoff text, the full cwd, a header or a
//!   token.

use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response;

use crate::routes::terms::{no_store, plain_token, TermItem};
use crate::terminal::gate::Problem;

/// Problem type of a launch refused because the runner already reports
/// `[terminal] max_terms` live terminals (HTTP 429, like the ticket-full
/// capacity refusal; 409 stays "state conflict on one terminal"). The SPA
/// keys on this type, never the status or the detail text.
pub(crate) const ERR_TERMINAL_CAP: &str = "urn:kb:errors:terminal-cap";

/// Problem type of a `fullscreen` launch refused because the runner is too
/// old to know the renderer option, or knows it for Claude alone (HTTP 409).
/// The SPA hides the choice when the list does not name the harness, so this
/// is the typed backstop for a saved launch, or one that raced a runner
/// downgrade.
pub(crate) const ERR_TERMINAL_RENDERER_UNSUPPORTED: &str =
    "urn:kb:errors:terminal-renderer-unsupported";

/// What a runner says that knows the renderer for Claude alone. A newer one
/// says "claude or omp", so the whole text is compared.
const CLAUDE_ONLY_RUNNER: &str = "renderer fullscreen requires harness claude";

/// Whether a runner's `bad-request` to a `fullscreen` launch means that the
/// runner is too old for it: it does not know the field
/// (`deny_unknown_fields`), or takes it for Claude alone.
pub(crate) fn runner_predates_renderer(message: &str) -> bool {
    message.contains("unknown field `renderer`") || message == CLAUDE_ONLY_RUNNER
}

/// The typed 409 for a renderer the runner does not support.
pub(crate) fn renderer_unsupported() -> Response<Body> {
    no_store(Problem::response(
        ERR_TERMINAL_RENDERER_UNSUPPORTED,
        StatusCode::CONFLICT,
        "Conflict",
        "the terminal runner cannot start this agent full screen; update the runner".to_string(),
    ))
}

/// `urn:kb:errors:terminal-model-unsupported`: the runner is too old to start a
/// session on a chosen model (HTTP 409).
pub(crate) const ERR_TERMINAL_MODEL_UNSUPPORTED: &str = "urn:kb:errors:terminal-model-unsupported";

/// Whether a runner's `bad-request` means that it does not know `model`.
pub(crate) fn runner_predates_model(message: &str) -> bool {
    message.contains("unknown field `model`")
}

/// The typed 409 for a model the runner cannot be told.
pub(crate) fn model_unsupported() -> Response<Body> {
    no_store(Problem::response(
        ERR_TERMINAL_MODEL_UNSUPPORTED,
        StatusCode::CONFLICT,
        "Conflict",
        "the terminal runner is too old to choose the model; update it, or start without one"
            .to_string(),
    ))
}

/// Longest value (in chars) any audit field carries.
const AUDIT_FIELD_CAP: usize = 64;

/// The typed 429 for a launch over the cap. `live` is what the runner
/// reported (0 when the cap itself is 0).
pub(crate) fn cap_refusal(live: u64, cap: u64) -> Response<Body> {
    let detail = if cap == 0 {
        "terminal launching is disabled (max_terms = 0)".to_string()
    } else {
        format!("terminal limit reached: {live} of {cap} live terminals; end one first")
    };
    no_store(Problem::response(
        ERR_TERMINAL_CAP,
        StatusCode::TOO_MANY_REQUESTS,
        "Too Many Requests",
        detail,
    ))
}

/// Live terminals among a parsed runner `list`: every row whose
/// `pane_dead` is not `true` and that is not `stale` (a row without the
/// fields counts as live; `remain-on-exit` keeps dead panes in the list
/// until they are killed, and a stale row is a socket whose holder no longer
/// answers, so neither holds a launch slot; BPH-A4). A holder that is
/// merely slow can read as stale for a moment: that lets one extra launch
/// through, never refuses one wrongly, and the limit itself is unchanged.
pub(crate) fn count_live(items: &[TermItem]) -> u64 {
    items.iter().filter(|i| !i.pane_dead && !i.stale).count() as u64
}

/// The one comparison a launch is refused on: `live >= cap` (so `cap == 0`
/// is always at the cap).
pub(crate) fn at_cap(live: u64, cap: u64) -> bool {
    live >= cap
}

/// `(live, cap)` as the list route reports them: the live count is the very
/// [`count_live`] the launch handler compares against `cap` with [`at_cap`].
pub(crate) fn cap_facts(items: &[TermItem], cap: u64) -> (u64, u64) {
    (count_live(items), cap)
}

/// How a launch attempt ended, as the audit line names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Accepted,
    RefusedCap,
    RefusedRunning,
    BadRequest,
    RunnerError,
}

impl Outcome {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Outcome::Accepted => "accepted",
            Outcome::RefusedCap => "refused-cap",
            Outcome::RefusedRunning => "refused-running",
            Outcome::BadRequest => "bad-request",
            Outcome::RunnerError => "runner-error",
        }
    }
}

/// The only values an audit line may carry. Every field is already
/// reduced: `-` stands for absent/unusable, and values are char-capped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AuditFields {
    pub harness: String,
    pub cwd_base: String,
    pub resume_sid: String,
    pub identity: String,
    pub outcome: &'static str,
}

fn capped(s: &str) -> String {
    s.chars().take(AUDIT_FIELD_CAP).collect()
}

/// Reduce raw request facts to the audit fields. `harness` is the PARSED
/// enum string (`None` when unparseable); the cwd keeps only its final
/// component; the resume sid appears only when it is a plain token.
pub(crate) fn audit_fields(
    harness: Option<&str>,
    cwd: Option<&str>,
    resume_sid: Option<&str>,
    identity: &str,
    outcome: Outcome,
) -> AuditFields {
    let dash = || "-".to_string();
    AuditFields {
        harness: harness.map(capped).unwrap_or_else(dash),
        cwd_base: cwd
            .and_then(|c| std::path::Path::new(c).file_name())
            .map(|n| capped(&n.to_string_lossy()))
            .unwrap_or_else(dash),
        resume_sid: resume_sid
            .filter(|s| plain_token(s))
            .map(capped)
            .unwrap_or_else(dash),
        identity: if identity.is_empty() {
            dash()
        } else {
            capped(identity)
        },
        outcome: outcome.as_str(),
    }
}

/// Emit the one audit line. Free-text fields go through Debug (`?`) so a
/// control character or newline cannot forge a second line.
pub(crate) fn emit_audit(f: &AuditFields) {
    tracing::info!(
        target: "kb_server::terminal::launch_audit",
        harness = %f.harness,
        cwd_base = ?f.cwd_base,
        resume_sid = ?f.resume_sid,
        identity = ?f.identity,
        outcome = %f.outcome,
        "terminal launch attempt"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(v: serde_json::Value) -> TermItem {
        serde_json::from_value(v).unwrap()
    }

    fn base(cwd: Option<&str>) -> AuditFields {
        audit_fields(Some("omp"), cwd, None, "op", Outcome::Accepted)
    }

    #[test]
    fn cwd_base_is_the_last_component_only() {
        assert_eq!(base(Some("/secret/parent/proj")).cwd_base, "proj");
        assert_eq!(base(Some("/secret/parent/proj/")).cwd_base, "proj");
        assert_eq!(base(Some("/")).cwd_base, "-");
        assert_eq!(base(None).cwd_base, "-");
        let long = format!("/a/{}", "x".repeat(500));
        assert_eq!(base(Some(&long)).cwd_base.chars().count(), 64);
        // A newline stays inside the field and is escaped by Debug at emit.
        let nl = base(Some("/a/b\nINFO forged"));
        assert!(nl.cwd_base.contains('\n'));
        assert!(format!("{:?}", nl.cwd_base).contains("\\n"));
    }

    #[test]
    fn resume_sid_only_when_plain_and_harness_dash_when_unparsed() {
        let f = audit_fields(None, None, Some("sid-1"), "op", Outcome::BadRequest);
        assert_eq!(f.harness, "-");
        assert_eq!(f.resume_sid, "sid-1");
        let bad = audit_fields(None, None, Some("a b\n"), "op", Outcome::BadRequest);
        assert_eq!(bad.resume_sid, "-");
        assert_eq!(bad.outcome, "bad-request");
    }

    #[test]
    fn count_live_skips_only_explicitly_dead_panes() {
        let rows = vec![
            item(serde_json::json!({"id":"a1","pane_pid":1})),
            item(serde_json::json!({"id":"b1","pane_pid":2,"pane_dead":false})),
            item(serde_json::json!({"id":"c1","pane_pid":3,"pane_dead":true})),
        ];
        assert_eq!(count_live(&rows), 2);
        assert_eq!(count_live(&[]), 0);
    }

    /// BPH-A4: a stale row (a holder that no longer answers) holds no slot;
    /// an explicit `stale: false` does.
    #[test]
    fn count_live_skips_stale_rows() {
        let rows = vec![
            item(serde_json::json!({"id":"a1","pane_pid":1,"stale":false})),
            item(serde_json::json!({"id":"b1","pane_pid":null,"stale":true})),
            item(serde_json::json!({"id":"c1","stale":true,"pane_dead":false})),
            item(serde_json::json!({"id":"d1","pane_pid":4})),
        ];
        assert_eq!(count_live(&rows), 2);
        assert_eq!(cap_facts(&rows, 2), (2, 2));
        assert!(at_cap(count_live(&rows), 2));
    }

    #[test]
    fn cap_facts_and_at_cap_agree_with_count_live() {
        let rows = vec![
            item(serde_json::json!({"id":"a1","pane_pid":1})),
            item(serde_json::json!({"id":"c1","pane_pid":3,"pane_dead":true})),
        ];
        assert_eq!(cap_facts(&rows, 3), (1, 3));
        assert!(!at_cap(1, 3));
        assert!(at_cap(1, 1));
        assert!(at_cap(0, 0));
    }

    #[test]
    fn cap_refusal_is_a_typed_429() {
        let r = cap_refusal(8, 8);
        assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(r.headers()["cache-control"], "no-store");
    }
}
