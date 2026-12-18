//! kbt2 DISP43 (sessctl unit U4.3) -- the routes of the operator's standing
//! permission rules. The grammar, the matcher and the derivation of the
//! active set are pure and live in [`crate::dispatch_rules`]; this file owns
//! the three routes and what they refuse.
//!
//! - `POST /api/dispatch/rules` (create) and
//!   `POST /api/dispatch/rules/{id}/revoke`: OPERATOR ONLY, behind the
//!   terminal-tier gate like `perm-decision` (exact Origin, intent header, no
//!   loopback bypass, token callers refused). An agent can never create or
//!   revoke a rule, and no CLI verb writes one.
//! - `GET /api/dispatch/rules`: the rules (active, and the expired or revoked
//!   of the last day) with their remaining time and how often each decided.
//!   Readable by the plain bearer like the rest of the dispatch reads, so
//!   `kb dispatch rules` works; every text in it was checked scrub-stable at
//!   creation and is scrubbed again on the way out.
//!
//! The whole trio is a bodiless 404 unless `[dispatch] enabled` AND
//! `[dispatch] permission_hook` are on. Rules never persist harness-side: kb
//! writes no Claude or omp settings.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Extension;
use kb_core::dispatch::{Actor, Consent, FromKind, Kind, NewRow, Strength, RULE_MAX_TTL_SECS};
use kb_core::session_scrub::{scrub_transcript, ScrubOptions};
use serde::{Deserialize, Serialize};

use crate::dispatch_rules::{
    self as drules, ArgField, Effect, MatchKind, RuleDef, RuleState, Scope, ScopeKind,
};
use crate::middleware::Identity;
use crate::routes::dispatch_claim::open_ledger;
use crate::routes::dispatch_ops::{operator_gate, OpsWire};
use crate::routes::dispatch_perm::scrub_cap;
use crate::routes::dispatch_send::act_id_ok;
use crate::routes::dispatch_start::{
    append_blocking, bad_request, bodiless_404, internal_problem, marker_id_ok, no_store_json,
    problem, read_rows,
};
use crate::state::KbHandles;

const ERR_RULE_SECRET: &str = "urn:kb:errors:rule-secret";
const ERR_RULE_TTL: &str = "urn:kb:errors:rule-ttl";
const ERR_RULE_INVALID: &str = "urn:kb:errors:rule-invalid";
const ERR_RULE_LIMIT: &str = "urn:kb:errors:rule-limit";
const ERR_RULE_DUPLICATE: &str = "urn:kb:errors:rule-duplicate";
const ERR_RULE_UNKNOWN: &str = "urn:kb:errors:dispatch-unknown";

/// Request bodies of the rule routes are tiny.
const BODY_MAX: usize = 8 * 1024;
/// Seconds an expired or revoked rule stays in the list.
const LIST_TAIL_SECS: i64 = 24 * 60 * 60;
/// Rows of the list.
const LIST_MAX: usize = 100;

// ---------------------------------------------------------------------------
// Wire
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScopeBody {
    kind: String,
    value: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {
    scope: ScopeBody,
    tool: String,
    arg_field: String,
    #[serde(rename = "match")]
    match_kind: String,
    effect: String,
    pattern: String,
    #[serde(default)]
    expires_in_secs: Option<i64>,
    #[serde(default)]
    note: Option<String>,
}

/// `200` body of a create.
#[derive(Debug, Serialize)]
pub struct RuleCreated {
    pub id: String,
    pub expires_at: i64,
}

/// One rule of the list.
#[derive(Debug, Serialize)]
pub struct RuleWire {
    pub id: String,
    pub scope: Scope,
    pub tool: String,
    pub arg_field: ArgField,
    #[serde(rename = "match")]
    pub match_kind: MatchKind,
    pub effect: Effect,
    pub pattern: String,
    pub note: String,
    pub created_at: i64,
    pub created_by: String,
    pub expires_at: i64,
    pub remaining_secs: i64,
    /// `active`, `expired` or `revoked`.
    pub state: &'static str,
    /// Approve/deny rows this rule has made.
    pub use_count: usize,
}

/// Body of `GET /api/dispatch/rules`.
#[derive(Debug, Serialize)]
pub struct RuleList {
    pub rules: Vec<RuleWire>,
}

fn scrubbed(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    scrub_transcript(s, &ScrubOptions::secrets_only()).0
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

async fn feature_on(state: &Arc<KbHandles>) -> bool {
    let cfg = state.config.read().await;
    cfg.dispatch.enabled() && cfg.dispatch.permission_hook()
}

fn operator_actor(identity: &Identity) -> Actor {
    Actor {
        kind: FromKind::Operator,
        id: identity.user.clone(),
        harness: String::new(),
        strength: Strength::Operator,
    }
}

// ---------------------------------------------------------------------------
// Validation (pure)
// ---------------------------------------------------------------------------

type Refusal = (&'static str, StatusCode, String);

fn invalid(msg: impl Into<String>) -> Refusal {
    (ERR_RULE_INVALID, StatusCode::BAD_REQUEST, msg.into())
}

fn secret(what: &str) -> Refusal {
    (
        ERR_RULE_SECRET,
        StatusCode::BAD_REQUEST,
        format!(
            "the {what} holds something the secrets floor would change; a rule never stores one"
        ),
    )
}

/// True when the secrets floor would leave `text` as it is.
fn scrub_stable(text: &str) -> bool {
    scrub_cap(text, 1 << 20) == text
}

/// Turn a create body into a definition, or the refusal. `now` is the
/// request's clock.
fn build_def(b: &CreateBody, now: i64) -> Result<RuleDef, Refusal> {
    let kind = match b.scope.kind.as_str() {
        "session" => ScopeKind::Session,
        "harness" => ScopeKind::Harness,
        "project" => ScopeKind::Project,
        _ => return Err(invalid("scope.kind must be session, harness or project")),
    };
    if !marker_id_ok(&b.scope.value) {
        return Err(invalid("scope.value must be a plain token"));
    }
    if !drules::RULE_TOOLS.contains(&b.tool.as_str()) {
        return Err(invalid(
            "tool must be one of Bash, Write, Edit, Read, MultiEdit, NotebookEdit",
        ));
    }
    let arg_field = match b.arg_field.as_str() {
        "command" => ArgField::Command,
        "file_path" => ArgField::FilePath,
        _ => return Err(invalid("arg_field must be command or file_path")),
    };
    if drules::field_for_tool(&b.tool) != Some(arg_field) {
        return Err(invalid(
            "arg_field does not belong to that tool (Bash: command; file tools: file_path)",
        ));
    }
    let match_kind = match b.match_kind.as_str() {
        "exact" => MatchKind::Exact,
        "prefix" => MatchKind::Prefix,
        "glob" => return Err(invalid("glob rules are not built; use exact or prefix")),
        _ => return Err(invalid("match must be exact or prefix")),
    };
    let effect = match b.effect.as_str() {
        "allow" => Effect::Allow,
        "deny" => Effect::Deny,
        _ => return Err(invalid("effect must be allow or deny")),
    };
    if b.pattern.is_empty() || b.pattern.len() > drules::PATTERN_MAX || b.pattern.contains('\0') {
        return Err(invalid(format!(
            "pattern must be 1 to {} bytes",
            drules::PATTERN_MAX
        )));
    }
    let note = b.note.clone().unwrap_or_default();
    if note.chars().count() > drules::NOTE_MAX || note.chars().any(char::is_control) {
        return Err(invalid(format!(
            "note must be one line of at most {} characters",
            drules::NOTE_MAX
        )));
    }
    let Some(secs) = b.expires_in_secs else {
        return Err((
            ERR_RULE_TTL,
            StatusCode::BAD_REQUEST,
            "expires_in_secs is required".into(),
        ));
    };
    if secs <= 0 || secs > RULE_MAX_TTL_SECS {
        return Err((
            ERR_RULE_TTL,
            StatusCode::BAD_REQUEST,
            format!("a rule lives 1 to {RULE_MAX_TTL_SECS} seconds (24 hours at most)"),
        ));
    }
    let def = RuleDef {
        scope: Scope {
            kind,
            value: b.scope.value.clone(),
        },
        tool: b.tool.clone(),
        arg_field,
        match_kind,
        effect,
        pattern: b.pattern.clone(),
        expires_at: now + secs,
        note,
    };
    if !def.well_formed() {
        return Err(invalid(match (match_kind, arg_field) {
            (MatchKind::Prefix, ArgField::Command) => {
                "a Bash prefix may not hold ; & | ` $ ( ) < > or a newline"
            }
            (MatchKind::Prefix, ArgField::FilePath) => {
                "a file prefix must be an absolute path below the root with no .. component"
            }
            _ => "the rule is not well formed",
        }));
    }
    if !scrub_stable(&def.pattern) {
        return Err(secret("pattern"));
    }
    if !scrub_stable(&def.note) {
        return Err(secret("note"));
    }
    if !scrub_stable(&def.scope.value) {
        return Err(secret("scope"));
    }
    // The stored body goes through the same floor: it must come back as is.
    if !scrub_stable(&def.to_json()) {
        return Err(secret("rule"));
    }
    Ok(def)
}

// ---------------------------------------------------------------------------
// POST /api/dispatch/rules
// ---------------------------------------------------------------------------

/// Two definitions are the same rule: every field but `expires_at` and
/// `note`.
fn same_rule(a: &RuleDef, b: &RuleDef) -> bool {
    a.scope == b.scope
        && a.tool == b.tool
        && a.arg_field == b.arg_field
        && a.match_kind == b.match_kind
        && a.effect == b.effect
        && a.pattern == b.pattern
}

/// `POST /api/dispatch/rules`: the operator creates one standing rule.
pub async fn create(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if !feature_on(&state).await {
        return bodiless_404();
    }
    if let Err(e) = operator_gate(&state, &headers, &identity).await {
        return e;
    }
    if body.len() > BODY_MAX {
        return bad_request("request body over 8 KiB");
    }
    let req: CreateBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(_) => {
            return problem(
                ERR_RULE_INVALID,
                StatusCode::BAD_REQUEST,
                "malformed rule body",
            )
        }
    };
    let at = now();
    let def = match build_def(&req, at) {
        Ok(d) => d,
        Err((urn, st, msg)) => return problem(urn, st, msg),
    };
    let Ok(ledger) = open_ledger(&state).await else {
        return internal_problem();
    };
    let _guard = state.dispatch_start.lock.lock().await;
    let rows = match read_rows(&ledger).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch ledger could not be read");
            return internal_problem();
        }
    };
    let recs = drules::records_from_rows(&rows);
    let active_recs: Vec<_> = recs
        .iter()
        .filter(|r| r.state(at) == RuleState::Active)
        .collect();
    // DISPINT: an identical ACTIVE rule is refused, naming it. Expiry and
    // note are not part of the identity (a second tap carries a later
    // expiry); a different scope, tool, field, match, effect or pattern is
    // a different rule.
    if let Some(twin) = active_recs.iter().find(|r| same_rule(&r.def, &def)) {
        return problem(
            ERR_RULE_DUPLICATE,
            StatusCode::CONFLICT,
            format!("an identical rule is already active: {}", twin.id),
        );
    }
    let active = active_recs.len();
    if active >= drules::ACTIVE_CAP {
        return problem(
            ERR_RULE_LIMIT,
            StatusCode::CONFLICT,
            format!("{} rules are active; revoke one first", drules::ACTIVE_CAP),
        );
    }
    let json = def.to_json();
    let actor = operator_actor(&identity);
    let expires_at = def.expires_at;
    let row = append_blocking(&state, &ledger, move |l| {
        let mut row = NewRow::new(at, Kind::Rule, actor);
        row.body_raw = Some(&json);
        row.reason = Some(drules::CREATE_REASON.into());
        row.consent = Consent::Free;
        l.append(row)
    })
    .await;
    match row {
        Ok(r) => no_store_json(
            StatusCode::OK,
            &RuleCreated {
                id: r.id,
                expires_at,
            },
        ),
        Err(e) => {
            tracing::warn!(error = %e, "dispatch rule row failed");
            internal_problem()
        }
    }
}

// ---------------------------------------------------------------------------
// POST /api/dispatch/rules/{id}/revoke
// ---------------------------------------------------------------------------

/// `POST /api/dispatch/rules/{id}/revoke`: the operator withdraws a rule. It
/// is effective on the very next permission request (the active set is
/// re-derived under the same lock the requests take).
pub async fn revoke(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response<Body> {
    if !feature_on(&state).await {
        return bodiless_404();
    }
    if let Err(e) = operator_gate(&state, &headers, &identity).await {
        return e;
    }
    let unknown = || {
        problem(
            ERR_RULE_UNKNOWN,
            StatusCode::NOT_FOUND,
            format!("no rule {id}"),
        )
    };
    if !act_id_ok(&id) {
        return unknown();
    }
    let Ok(ledger) = open_ledger(&state).await else {
        return internal_problem();
    };
    let _guard = state.dispatch_start.lock.lock().await;
    let rows = match read_rows(&ledger).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch ledger could not be read");
            return internal_problem();
        }
    };
    let recs = drules::records_from_rows(&rows);
    let Some(rec) = recs.iter().find(|r| r.id == id) else {
        return unknown();
    };
    if rec.revoked_at.is_some() {
        return no_store_json(
            StatusCode::OK,
            &OpsWire {
                ids: Vec::new(),
                state: Some("revoked".into()),
            },
        );
    }
    let at = now();
    let actor = operator_actor(&identity);
    let of = id.clone();
    let row = append_blocking(&state, &ledger, move |l| {
        let mut row = NewRow::new(at, Kind::Rule, actor);
        row.of = Some(of);
        row.reason = Some(drules::REVOKE_REASON.into());
        row.consent = Consent::Free;
        l.append(row)
    })
    .await;
    match row {
        Ok(r) => no_store_json(
            StatusCode::OK,
            &OpsWire {
                ids: vec![r.id],
                state: Some("revoked".into()),
            },
        ),
        Err(e) => {
            tracing::warn!(error = %e, "dispatch rule revoke row failed");
            internal_problem()
        }
    }
}

// ---------------------------------------------------------------------------
// GET /api/dispatch/rules
// ---------------------------------------------------------------------------

/// The list, newest rule first (pure over the rows and the clock).
pub(crate) fn list_from_rows(rows: &[kb_core::dispatch::Row], at: i64) -> Vec<RuleWire> {
    let mut out: Vec<RuleWire> = drules::records_from_rows(rows)
        .into_iter()
        .filter(|r| match r.state(at) {
            RuleState::Active => true,
            _ => {
                let ended = r
                    .revoked_at
                    .unwrap_or(r.def.expires_at)
                    .min(r.def.expires_at);
                at - ended <= LIST_TAIL_SECS
            }
        })
        .map(|r| {
            let state = r.state(at);
            RuleWire {
                use_count: drules::use_count(rows, &r.id),
                remaining_secs: if state == RuleState::Active {
                    (r.def.expires_at - at).max(0)
                } else {
                    0
                },
                state: state.as_wire(),
                scope: Scope {
                    kind: r.def.scope.kind,
                    value: scrubbed(&r.def.scope.value),
                },
                tool: r.def.tool,
                arg_field: r.def.arg_field,
                match_kind: r.def.match_kind,
                effect: r.def.effect,
                pattern: scrubbed(&r.def.pattern),
                note: scrubbed(&r.def.note),
                created_at: r.created_at,
                created_by: scrubbed(&r.created_by),
                expires_at: r.def.expires_at,
                id: r.id,
            }
        })
        .collect();
    out.reverse();
    out.truncate(LIST_MAX);
    out
}

/// `GET /api/dispatch/rules`.
pub async fn list(State(state): State<Arc<KbHandles>>) -> Response<Body> {
    if !feature_on(&state).await {
        return bodiless_404();
    }
    let Ok(ledger) = open_ledger(&state).await else {
        return internal_problem();
    };
    let rows = match read_rows(&ledger).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "dispatch ledger could not be read");
            return internal_problem();
        }
    };
    no_store_json(
        StatusCode::OK,
        &RuleList {
            rules: list_from_rows(&rows, now()),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(pattern: &str, m: &str, secs: Option<i64>) -> CreateBody {
        CreateBody {
            scope: ScopeBody {
                kind: "session".into(),
                value: "s-1".into(),
            },
            tool: "Bash".into(),
            arg_field: "command".into(),
            match_kind: m.into(),
            effect: "allow".into(),
            pattern: pattern.into(),
            expires_in_secs: secs,
            note: None,
        }
    }

    #[test]
    fn the_ttl_is_capped_at_exactly_twenty_four_hours() {
        assert!(build_def(&body("ls", "exact", Some(86_400)), 1_000).is_ok());
        assert_eq!(
            build_def(&body("ls", "exact", Some(86_401)), 1_000)
                .unwrap_err()
                .0,
            ERR_RULE_TTL
        );
        for bad in [Some(0), Some(-5), None] {
            assert_eq!(
                build_def(&body("ls", "exact", bad), 1_000).unwrap_err().0,
                ERR_RULE_TTL
            );
        }
        let d = build_def(&body("ls", "exact", Some(3_600)), 1_000).unwrap();
        assert_eq!(d.expires_at, 4_600);
    }

    #[test]
    fn glob_and_unsafe_prefixes_and_bad_shapes_are_refused() {
        assert_eq!(
            build_def(&body("ls*", "glob", Some(60)), 0).unwrap_err().0,
            ERR_RULE_INVALID
        );
        for p in ["a && b", "a;", "a|b", "echo $HOME", "a `b`", "a >f", "a\nb"] {
            assert_eq!(
                build_def(&body(p, "prefix", Some(60)), 0).unwrap_err().0,
                ERR_RULE_INVALID,
                "{p:?}"
            );
        }
        assert!(build_def(&body("a && b", "exact", Some(60)), 0).is_ok());
        assert!(build_def(&body("", "exact", Some(60)), 0).is_err());
        let mut b = body("/a/b", "prefix", Some(60));
        b.tool = "Write".into();
        b.arg_field = "command".into();
        assert!(build_def(&b, 0).is_err(), "field must belong to the tool");
        b.arg_field = "file_path".into();
        assert!(build_def(&b, 0).is_ok());
        b.pattern = "/a/../b".into();
        assert!(build_def(&b, 0).is_err());
        b.pattern = "/".into();
        assert!(build_def(&b, 0).is_err());
        b.pattern = "rel/path".into();
        assert!(build_def(&b, 0).is_err());
        let mut m = body("x", "exact", Some(60));
        m.tool = "mcp__x__go".into();
        assert!(build_def(&m, 0).is_err(), "no rule for an unlisted tool");
    }

    #[test]
    fn a_secret_shaped_pattern_or_note_is_refused_without_echo() {
        let token = concat!("ghp_", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
        let e = build_def(&body(&format!("echo {token}"), "exact", Some(60)), 0).unwrap_err();
        assert_eq!(e.0, ERR_RULE_SECRET);
        assert!(!e.2.contains("ghp_"), "{}", e.2);
        let mut b = body("ls", "exact", Some(60));
        b.note = Some(format!("because {token}"));
        assert_eq!(build_def(&b, 0).unwrap_err().0, ERR_RULE_SECRET);
        b.note = Some("two\nlines".into());
        assert_eq!(build_def(&b, 0).unwrap_err().0, ERR_RULE_INVALID);
        b.note = Some("x".repeat(201));
        assert_eq!(build_def(&b, 0).unwrap_err().0, ERR_RULE_INVALID);
    }
}
