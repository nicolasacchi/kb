//! BPH-B2 -- `POST /api/client-errors` (the SPA's error beacon) and
//! `GET /api/client-errors` (the in-memory ring, newest first).
//!
//! An ordinary `auth_bearer` /api route (operator tier, invariant #4: admission
//! is byte-identical to its neighbours). The POST sits in its own
//! rate-limited sub-router (router.rs); the body is capped at 4 KiB and the
//! field set is closed (see `crate::client_errors`). Nothing is persisted or
//! indexed: the ring is memory-only and one tracing line records each post.
//! The `spa.error` event carries `{fingerprint, kind, label, build_sha,
//! count}` only, and fires on a new fingerprint or a count step.

use crate::client_errors::{sanitize, Refusal, BODY_CAP};
use crate::middleware::error_to_problem_json;
use crate::state::KbHandles;
use axum::{
    body::Body,
    extract::State,
    http::{header, Response, StatusCode},
    response::IntoResponse,
    Json,
};
use serde_json::{json, Value};
use std::sync::Arc;

fn too_large() -> Response<Body> {
    let body = json!({
        "type": "urn:kb:errors:payload-too-large",
        "title": "Payload Too Large",
        "status": 413,
        "detail": format!("client error reports are capped at {BODY_CAP} bytes"),
    });
    Response::builder()
        .status(StatusCode::PAYLOAD_TOO_LARGE)
        .header(header::CONTENT_TYPE, "application/problem+json")
        .body(Body::from(body.to_string()))
        .expect("static response")
}

pub async fn post(State(state): State<Arc<KbHandles>>, body: Body) -> Response<Body> {
    // `to_bytes` stops at the limit, so an oversized body is never buffered.
    let bytes = match axum::body::to_bytes(body, BODY_CAP).await {
        Ok(b) => b,
        Err(_) => return too_large(),
    };
    let parsed: Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => {
            return error_to_problem_json(&kb_core::Error::BadRequest(
                "body must be a JSON object".into(),
            ))
        }
    };
    let entry = match sanitize(&parsed, chrono::Utc::now().timestamp()) {
        Ok(e) => e,
        Err(Refusal::NotObject) => {
            return error_to_problem_json(&kb_core::Error::BadRequest(
                "body must be a JSON object".into(),
            ))
        }
        Err(Refusal::BadKind) => {
            return error_to_problem_json(&kb_core::Error::BadRequest(
                "kind must be one of root|boundary|window|unhandledrejection|boot".into(),
            ))
        }
    };
    let (stored, event) = state.client_errors.record(entry);
    // The one trace beyond RAM: a single structured line, already scrubbed.
    tracing::warn!(
        target: "kb::client_errors",
        fingerprint = %stored.fingerprint,
        kind = %stored.kind,
        label = %stored.label,
        build = %stored.build_sha,
        path = %stored.path,
        ua = %stored.ua_family,
        count = stored.count,
        message = %stored.message,
        "spa client error"
    );
    if let Some(ev) = event {
        state.bus.emit("spa.error", ev.to_json());
    }
    StatusCode::NO_CONTENT.into_response()
}

pub async fn get(State(state): State<Arc<KbHandles>>) -> Json<Value> {
    let (errors, since_boot) = state.client_errors.snapshot();
    Json(json!({
        "schema": "kb-client-errors/1",
        "since_boot": since_boot,
        "errors": errors,
    }))
}
