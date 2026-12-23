//! The guest gate: the operator-side check in front of every WIDENING
//! mutation of the guest tier (resume today; promote and restore later).
//!
//! It is built ONLY on the tier-neutral verdicts of `terminal::gate`
//! ([`mutation_verdict`], [`read_verdict`]) with the intent `guest` and the
//! `[guest] refuse_token_callers` flag. It is NOT the terminal's `gate`: that
//! one answers 404 unless `[terminal]` is on, so a guest-only deploy could
//! never pass it.
//!
//! Three entry points:
//!
//! * [`guest_gate`] refuses (problem+json, its own URNs) a WIDENING mutation:
//!   `[guest]` mounted, then exact Origin, then `X-Kb-Intent: guest`, then a
//!   non-token caller class.
//! * [`narrowing_origin`] is the whole of what a NARROWING mutation (pause)
//!   asks: a request with no `Origin` (the CLI, an agent) passes; one that
//!   carries an `Origin` passes only when the gate's own `check_origin` does,
//!   so a script in an artifact iframe cannot send it. [`guest_passes_mutation`]
//!   says whether the FULL mutation verdict holds (what `via: spa` means).
//! * [`guest_reads_text`] is the READ rule as a predicate. It never refuses a
//!   request: it decides whether guest-authored text (an access row's query)
//!   may be in the answer. A plain-bearer or CLI-shaped read still gets ids,
//!   states, sizes and counts; it just gets no guest text.
//!
//! HONEST SCOPE: the gate stops cross-site requests and accidents and keeps
//! guest-authored text out of the default read path of local agents. It does
//! not stop a local process that forges both headers; such a process can
//! already write the corpus. The loopback bypass of `auth_bearer` does not
//! help a caller on a WIDENING route: a loopback caller with no Origin and no
//! intent is refused there. A READ needs only one of the headers from a
//! token-less loopback caller (the intent; an `Origin`, when present, must be
//! exact), because a same-origin GET carries no `Origin`.

use crate::middleware::Identity;
use crate::state::KbHandles;
use crate::terminal::gate::{
    check_origin, disabled, mutation_verdict, read_verdict, GateRefusal, Problem as GateProblem,
};
use axum::body::Body;
use axum::http::{HeaderMap, Response, StatusCode};

/// The intent value the guest gate asks for (`X-Kb-Intent: guest`).
pub(crate) const GUEST_INTENT: &str = "guest";

/// `urn:kb:errors:guest-origin-refused` (also the cross-site read refusal).
pub(crate) const ERR_GUEST_ORIGIN_REFUSED: &str = "urn:kb:errors:guest-origin-refused";
/// `urn:kb:errors:guest-intent-required`.
pub(crate) const ERR_GUEST_INTENT_REQUIRED: &str = "urn:kb:errors:guest-intent-required";
/// `urn:kb:errors:guest-token-refused`.
pub(crate) const ERR_GUEST_TOKEN_REFUSED: &str = "urn:kb:errors:guest-token-refused";

/// The URN of a refusal: the guest tier's own, same statuses as the
/// terminal's.
pub(crate) fn urn_of(r: GateRefusal) -> &'static str {
    match r {
        GateRefusal::Origin | GateRefusal::SecFetchSite => ERR_GUEST_ORIGIN_REFUSED,
        GateRefusal::Intent => ERR_GUEST_INTENT_REQUIRED,
        GateRefusal::Token | GateRefusal::Unauthenticated => ERR_GUEST_TOKEN_REFUSED,
    }
}

fn detail_of(r: GateRefusal) -> &'static str {
    match r {
        GateRefusal::Origin => "this guest route requires an exact parent or same-host Origin",
        GateRefusal::SecFetchSite => {
            "this guest route refuses a request whose Sec-Fetch-Site is not same-origin or none"
        }
        GateRefusal::Intent => "this guest route requires `X-Kb-Intent: guest`",
        GateRefusal::Token => "token-authenticated callers are refused on this guest route",
        GateRefusal::Unauthenticated => {
            "this guest route needs a loopback caller or the identity header from a trusted proxy"
        }
    }
}

/// The refusal response: 403 `application/problem+json`, `no-store`.
pub(crate) fn refusal(r: GateRefusal) -> Response<Body> {
    GateProblem::response(
        urn_of(r),
        StatusCode::FORBIDDEN,
        "Forbidden",
        detail_of(r).to_string(),
    )
}

/// The gate of a WIDENING mutation: `[guest]` mounted -> Origin -> intent ->
/// caller class. A daemon with `[guest]` absent or off answers a bodiless
/// 404 before anything else, so it leaks nothing about the tier.
pub(crate) async fn guest_gate(
    state: &KbHandles,
    headers: &HeaderMap,
    identity: &Identity,
) -> Result<(), Response<Body>> {
    if state.guest.is_off() {
        return Err(disabled());
    }
    let refuse = state.config.read().await.guest.refuse_token_callers;
    mutation_verdict(
        headers,
        &state.origin,
        identity.source,
        GUEST_INTENT,
        refuse,
    )
    .map_err(refusal)
}

/// The Origin rule of a NARROWING mutation: no `Origin` is admitted (a
/// non-browser caller), an `Origin` must pass the gate's own `check_origin`
/// (the parent origin or the request's own Host; the artifact suffix and any
/// foreign site are refused), 403 `guest-origin-refused`.
#[allow(clippy::result_large_err)]
pub(crate) fn narrowing_origin(
    state: &KbHandles,
    headers: &HeaderMap,
) -> Result<(), Response<Body>> {
    if !headers.contains_key(axum::http::header::ORIGIN) {
        return Ok(());
    }
    check_origin(headers, &state.origin).map_err(refusal)
}

/// Does the request pass the FULL mutation verdict (Origin, intent, caller
/// class)? A predicate: it never refuses.
pub(crate) async fn guest_passes_mutation(
    state: &KbHandles,
    headers: &HeaderMap,
    identity: &Identity,
) -> bool {
    let refuse = state.config.read().await.guest.refuse_token_callers;
    mutation_verdict(
        headers,
        &state.origin,
        identity.source,
        GUEST_INTENT,
        refuse,
    )
    .is_ok()
}

/// May guest-authored text be in this answer? The read rule (intent, an exact
/// Origin when present, `Sec-Fetch-Site`, caller class) as a predicate.
/// Fails closed: a request that fails any step reads without guest text.
pub(crate) async fn guest_reads_text(
    state: &KbHandles,
    headers: &HeaderMap,
    identity: &Identity,
) -> bool {
    let refuse = state.config.read().await.guest.refuse_token_callers;
    read_verdict(
        headers,
        &state.origin,
        identity.source,
        GUEST_INTENT,
        refuse,
    )
    .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_refusal_has_its_own_guest_urn_not_the_terminals() {
        for r in [
            GateRefusal::Origin,
            GateRefusal::SecFetchSite,
            GateRefusal::Intent,
            GateRefusal::Token,
            GateRefusal::Unauthenticated,
        ] {
            let urn = urn_of(r);
            assert!(urn.contains("guest-"), "{urn}");
            assert!(!urn.contains("terminal"), "{urn}");
            assert!(!detail_of(r).contains("terminal"));
            assert_eq!(refusal(r).status(), StatusCode::FORBIDDEN);
        }
    }
}
