//! Which pull requests the agents in the terminals opened:
//! `GET /api/term-pulls`.
//!
//! A capture names the ones its session opened with `gh pr create`
//! (`kb_core::sessions::checks::OpenedPull`, in the evidence of its row). This
//! route puts together those of every session that is bound to a terminal now. A
//! long session is captured in parts, and each part names its own. How a pull
//! request stands is not known here: kb asks no forge and never calls kb-code.
//! The page asks kb-code for that.
//!
//! Terminal tier: the handler runs [`gate_read`] first. Derived per request; a
//! capture that lands (`session.captured`) is what changes the answer.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Extension;
use kb_core::sessions::checks::{parse_evidence, OpenedPull};
use kb_core::sessions::live::Holder;
use serde::Serialize;

use super::prompts::no_store;
use crate::middleware::Identity;
use crate::routes::buffered_join;
use crate::routes::sessions::session_chain_parts;
use crate::routes::CorpusFut;
use crate::state::KbHandles;
use crate::terminal::gate::gate_read;

/// The newest pull requests of a session that are told of.
const MAX_PER_SESSION: usize = 40;

// (Plain comments, not doc comments: ts-rs would copy a doc comment into the
// generated TS files.)

// A pull request on github.com. `repo` is `owner/name`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TermPull {
    pub repo: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub number: u64,
}

// The ones a session opened, oldest first.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct TermSessionPulls {
    pub session: String,
    pub pulls: Vec<TermPull>,
}

// The sessions in the terminals that opened any.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Serialize)]
pub struct TermPulls {
    pub sessions: Vec<TermSessionPulls>,
}

/// Those of one session, from its `parts` in order; `of` has what each part
/// opened. A later part that tells of the same one again does not move it.
fn in_order(parts: &[String], of: &HashMap<String, Vec<OpenedPull>>) -> Vec<TermPull> {
    let mut pulls: Vec<TermPull> = Vec::new();
    for pull in parts.iter().filter_map(|p| of.get(p)).flatten() {
        let pull = TermPull {
            repo: pull.repo.clone(),
            number: pull.number,
        };
        if !pulls.contains(&pull) {
            pulls.push(pull);
        }
    }
    pulls.split_off(pulls.len().saturating_sub(MAX_PER_SESSION))
}

/// A session and what its capture says it opened.
type Opened = (String, Vec<OpenedPull>);

/// What each capture in `ids` says its part of a session opened.
async fn opened(state: &Arc<KbHandles>, ids: Vec<String>) -> HashMap<String, Vec<OpenedPull>> {
    let ids = &ids;
    let mut futs: Vec<CorpusFut<'_, Vec<Opened>>> = Vec::new();
    for (kb, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let rows = ctx
                .storage
                .sessions_get_many(ids.clone())
                .await
                .inspect_err(|e| tracing::warn!(kb = %kb, error = %e, "term-pulls: read failed"))
                .unwrap_or_default();
            rows.into_iter()
                .filter_map(|row| {
                    let evidence = parse_evidence(row.evidence_json.as_deref()?)?;
                    (!evidence.pulls.is_empty()).then_some((row.session_id, evidence.pulls))
                })
                .collect()
        }));
    }
    let mut of = HashMap::new();
    for (id, pulls) in buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
    {
        of.entry(id).or_insert(pulls);
    }
    of
}

/// `GET /api/term-pulls`.
pub async fn list(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let bound: BTreeSet<String> = state
        .live_registry
        .snapshot(chrono::Utc::now().timestamp())
        .into_iter()
        .filter(|(row, _, _)| row.holder != Holder::Ended && row.term_bound_unix.is_some())
        .map(|(row, _, _)| row.session_id)
        .collect();
    let mut chains: Vec<(String, Vec<String>)> = Vec::with_capacity(bound.len());
    for session in bound {
        let parts = session_chain_parts(&state, &session).await;
        let ids = parts.into_iter().map(|p| p.session_id).collect();
        chains.push((session, ids));
    }
    let ids: Vec<String> = chains.iter().flat_map(|(_, ids)| ids.clone()).collect();
    let of = if ids.is_empty() {
        HashMap::new()
    } else {
        opened(&state, ids).await
    };
    let sessions = chains
        .into_iter()
        .map(|(session, parts)| TermSessionPulls {
            session,
            pulls: in_order(&parts, &of),
        })
        .filter(|s| !s.pulls.is_empty())
        .collect();
    no_store(axum::Json(TermPulls { sessions }).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parts_of_a_long_session_are_read_as_one() {
        let pull = |number| OpenedPull {
            repo: "acme/shop".into(),
            number,
        };
        let of = HashMap::from([
            ("s-p02".to_string(), vec![pull(3), pull(1)]),
            ("s".to_string(), vec![pull(1), pull(2)]),
            ("s-p03".to_string(), (10..60).map(pull).collect()),
        ]);
        let parts = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let numbers = |pulls: Vec<TermPull>| pulls.iter().map(|p| p.number).collect::<Vec<_>>();
        assert_eq!(numbers(in_order(&parts(&["s", "s-p02"]), &of)), [1, 2, 3]);
        let long = numbers(in_order(&parts(&["s", "s-p02", "s-p03"]), &of));
        assert_eq!((long.len(), long[0], long[39]), (MAX_PER_SESSION, 20, 59));
        assert!(in_order(&parts(&["t"]), &of).is_empty());
    }
}
