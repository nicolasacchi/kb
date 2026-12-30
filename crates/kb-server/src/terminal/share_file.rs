//! SHAREFILE: the file half of the Web Share Target (`POST /capture`).
//!
//! A shared file the kb cannot index (an image, a pdf, anything with no
//! entry in the kb's extension map) is kept in the `[terminal.files]`
//! corpus through the same spool and keep step the terminal upload door
//! uses (`upload::keep_in_kb`, term id `share`, `index=false`, `scrub=false`:
//! the FXKEEP default), with the same 32 MiB per-file cap, the same corpus
//! quota and the same magic-byte sniff in `filestore`.
//!
//! The share POST is a browser navigation, so it cannot carry
//! `X-Kb-Intent`: [`gate_navigation`] is the terminal gate minus that one
//! step (exact present Origin, caller class, no loopback bypass). Every
//! outcome is a `303` to the SPA's `/send-file` page, which reads the result
//! from the query: `shared=ok&n=<count>&k=<artifact id>...[&of=<total>]
//! [&skipped=too-large]` or `shared=refused&reason=<code>`. Only artifact
//! ids ride the URL; a file name, path or content never appears in a URL, a
//! log line or an event.
//! Nothing is fetched and nothing outside the files corpus is written. A
//! refusal writes nothing.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, HeaderMap, Response, StatusCode};
use tokio::io::AsyncWriteExt;

use crate::middleware::Identity;
use crate::routes::capture::percent_encode_component;
use crate::state::KbHandles;
use crate::terminal::gate::gate_navigation;
use crate::terminal::upload::{files_target, keep_in_kb, open_spool, KeepOrigin};

/// The term id every shared file is stored under.
const SHARE_TERM_ID: &str = "share";
/// The stored name of a part that arrived without a file name.
const FALLBACK_NAME: &str = "shared-file";

/// The closed reason set of a refused share (the SPA's `Reason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reason {
    NotAdmitted,
    NotConfigured,
    TooLarge,
    Quota,
    Failed,
}

impl Reason {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Reason::NotAdmitted => "not-admitted",
            Reason::NotConfigured => "not-configured",
            Reason::TooLarge => "too-large",
            Reason::Quota => "quota",
            Reason::Failed => "failed",
        }
    }
}

fn see_other(location: String) -> Response<Body> {
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(header::LOCATION, location)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::empty())
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

/// `/send-file?shared=refused&reason=<code>`.
pub(crate) fn refused_location(reason: Reason) -> String {
    format!("/send-file?shared=refused&reason={}", reason.code())
}

/// `/send-file?shared=ok&n=<count>&k=<id>...` (ids deduplicated by the caller).
///
/// `total` is how many files the share carried; when fewer ids came back
/// (a quota stop, a failed keep, identical bytes) `&of=<total>` is appended so
/// the page can say "kept N of M" rather than imply every file landed.
/// `oversize` (already counted in `total`) appends `&skipped=too-large` so the
/// page can name why some files were left out.
pub(crate) fn ok_location(ids: &[String], total: usize, oversize: usize) -> String {
    let mut out = format!("/send-file?shared=ok&n={}", ids.len());
    for id in ids {
        out.push_str("&k=");
        out.push_str(&percent_encode_component(id));
    }
    if total > ids.len() {
        out.push_str(&format!("&of={total}"));
    }
    if oversize > 0 {
        out.push_str("&skipped=too-large");
    }
    out
}

/// Keep a drained file share. `files` is every `files` part of the request
/// (named or not); `oversize` counts the parts over the file cap, whose bytes
/// were discarded. Oversize parts are skipped (they count toward the shared
/// total) and every remaining file is kept or counted as a failure. The
/// answer is `ok` when at least one file was stored; the share is refused only
/// when none was: `too-large` if oversize parts were the only problem, else
/// the first quota or failure reason.
pub(crate) async fn handle(
    state: &Arc<KbHandles>,
    headers: &HeaderMap,
    identity: &Identity,
    files: Vec<(Option<String>, Vec<u8>)>,
    oversize: usize,
) -> Response<Body> {
    let refuse = |r: Reason| see_other(refused_location(r));
    if gate_navigation(state, headers, identity).await.is_err() {
        return refuse(Reason::NotAdmitted);
    }
    let Some(target) = files_target(state).await else {
        return refuse(Reason::NotConfigured);
    };
    let total = files.len() + oversize;
    let mut ids: Vec<String> = Vec::new();
    let mut first_failure: Option<Reason> = None;
    for (fname, bytes) in files {
        let name = fname
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| FALLBACK_NAME.to_string());
        let mut spool = open_spool(state).await;
        if let Some(sp) = spool.as_mut() {
            if sp.file.write_all(&bytes).await.is_err() {
                spool = None;
            }
        }
        let len = bytes.len() as u64;
        drop(bytes);
        let kb = keep_in_kb(
            Some(target.clone()),
            spool,
            // A share comes from no terminal, so from no session.
            KeepOrigin {
                term_id: SHARE_TERM_ID,
                session_id: None,
            },
            &name,
            false,
            false,
            len,
        )
        .await;
        match (kb.status.as_str(), kb.id) {
            ("stored", Some(id)) => {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            _ => {
                first_failure.get_or_insert(if kb.reason.as_deref() == Some("quota") {
                    Reason::Quota
                } else {
                    Reason::Failed
                });
            }
        }
    }
    if ids.is_empty() {
        return refuse(match first_failure {
            Some(r) => r,
            None if oversize > 0 => Reason::TooLarge,
            None => Reason::Failed,
        });
    }
    see_other(ok_location(&ids, total, oversize))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locations_carry_only_codes_and_ids() {
        assert_eq!(
            refused_location(Reason::NotConfigured),
            "/send-file?shared=refused&reason=not-configured"
        );
        assert_eq!(
            ok_location(&["ab12".to_string(), "cd34".to_string()], 2, 0),
            "/send-file?shared=ok&n=2&k=ab12&k=cd34"
        );
        assert_eq!(
            ok_location(&["ab12".to_string()], 3, 0),
            "/send-file?shared=ok&n=1&k=ab12&of=3"
        );
        assert_eq!(
            ok_location(&["ab12".to_string()], 2, 1),
            "/send-file?shared=ok&n=1&k=ab12&of=2&skipped=too-large"
        );
        assert_eq!(
            ok_location(&["ab12".to_string()], 3, 1),
            "/send-file?shared=ok&n=1&k=ab12&of=3&skipped=too-large"
        );
        for r in [
            Reason::NotAdmitted,
            Reason::NotConfigured,
            Reason::TooLarge,
            Reason::Quota,
            Reason::Failed,
        ] {
            assert!(refused_location(r).ends_with(r.code()));
        }
    }
}
