//! The look of a terminal: light or dark (TERMLOOK, `docs/kb-term.md`).
//!
//! The runner keeps it with the terminal and tells the program. What is here:
//! the route that changes it, and the look a launch starts with. The page says
//! it on its own launches; one that no page asked for (a timer, an idea, an
//! agent) starts with what a page said last. That is held in memory only: after
//! a restart of kb such a launch is as it was before there was a look, until a
//! page speaks again.
//!
//! A runner from before the look is never sent one: its launches are as ever.

use std::sync::{Arc, Mutex};

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Extension;
use serde::Deserialize;

use super::binding::is_valid_term_id;
use super::files_read::ERR_TERMINAL_RUNNER_TOO_OLD;
use super::gate::{gate, Problem};
use super::rules::runner_takes;
use super::wire::{Look, RunnerReply, RunnerRequest};
use crate::middleware::Identity;
use crate::routes::terms::{bad_request, call, no_store, relay};
use crate::state::KbHandles;

/// The runner's word that a launch may carry a look and that `set_look` is
/// there (`kb_term::wire::RUNNER_CAPABILITIES`).
pub(crate) const CAPABILITY: &str = "launch_look";

/// What an older runner's `bad-request` says to the `set_look` op.
const SET_LOOK_UNKNOWN_OP: &str = "unknown variant `set_look`";

/// The look a launch carries, and whether its program is left on its own theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LaunchLook {
    pub(crate) look: Look,
    pub(crate) own_theme: bool,
}

/// What a page said last; see the module comment.
#[derive(Debug, Default)]
pub(crate) struct LastLook(Mutex<Option<LaunchLook>>);

impl LastLook {
    fn get(&self) -> Option<LaunchLook> {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The look of a launch that asked for this much, remembered when it named
    /// one. Without a look there is nothing for `own_theme` to be about, unless
    /// a page named one before.
    fn settle(&self, look: Option<Look>, own_theme: Option<bool>) -> Option<LaunchLook> {
        let mut last = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(look) = look {
            let own_theme = own_theme.unwrap_or(false);
            *last = Some(LaunchLook { look, own_theme });
        }
        last.map(|l| LaunchLook {
            own_theme: own_theme.unwrap_or(l.own_theme),
            ..l
        })
    }

    /// A running terminal was given `look`: the page changed. The choice about
    /// the theme stays.
    fn changed(&self, look: Look) {
        let own_theme = self.get().is_some_and(|l| l.own_theme);
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(LaunchLook { look, own_theme });
    }
}

/// The look of a launch that asked for `look` and `own_theme`; `None` when no
/// page ever named one or the runner is too old. A launch never fails for it.
pub(crate) async fn for_launch(
    state: &Arc<KbHandles>,
    look: Option<Look>,
    own_theme: Option<bool>,
) -> Option<LaunchLook> {
    let settled = state.terminals.last_look.settle(look, own_theme)?;
    (runner_takes(state, CAPABILITY).await == Some(true)).then_some(settled)
}

/// A launch that no page asked for, with the look a page named last. Any other
/// request, and a launch that has one, comes back as it is.
pub(crate) async fn with_last(state: &Arc<KbHandles>, mut req: RunnerRequest) -> RunnerRequest {
    if let RunnerRequest::Launch {
        look: look @ None,
        own_theme,
        ..
    } = &mut req
    {
        if let Some(last) = for_launch(state, None, None).await {
            *look = Some(last.look);
            *own_theme = last.own_theme;
        }
    }
    req
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LookBody {
    look: Look,
}

/// `PUT /api/terms/{id}/look`: give a running terminal another look and let the
/// runner tell its program. The answer is the runner's `{look, changed}`. The
/// open pages read the list again only when something changed: every page sends
/// the look of its theme, and most of them say what is there already.
pub async fn set_look(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    let Ok(LookBody { look }) = serde_json::from_slice(&body) else {
        return bad_request("send `look`: `light` or `dark`");
    };
    let req = RunnerRequest::SetLook {
        id: id.clone(),
        look,
    };
    match call(&state, &req).await {
        Err(e) => e,
        Ok(RunnerReply::Err { code, message })
            if code == "bad-request" && message.contains(SET_LOOK_UNKNOWN_OP) =>
        {
            no_store(Problem::response(
                ERR_TERMINAL_RUNNER_TOO_OLD,
                StatusCode::CONFLICT,
                "Conflict",
                "update kb-termd".to_string(),
            ))
        }
        Ok(reply) => {
            if let RunnerReply::Ok { data } = &reply {
                state.terminals.last_look.changed(look);
                if data["changed"] == true {
                    super::events::emit_row_changed(&state, &id);
                }
            }
            relay(reply)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn with(look: Look, own_theme: bool) -> Option<LaunchLook> {
        Some(LaunchLook { look, own_theme })
    }

    /// Nothing is invented: until a page names a look, a launch has none. Then
    /// the last word holds, for a launch that says nothing and for one that
    /// says only what to do with the theme.
    #[test]
    fn a_launch_takes_what_a_page_said_last() {
        let last = LastLook::default();
        assert_eq!(last.settle(None, None), None);
        assert_eq!(last.settle(None, Some(true)), None);
        let light = with(Look::Light, false);
        assert_eq!(last.settle(Some(Look::Light), None), light);
        assert_eq!(last.settle(None, None), light);
        assert_eq!(last.settle(None, Some(true)), with(Look::Light, true));
        assert_eq!(last.settle(None, None), light, "that was for one launch");

        let own = with(Look::Dark, true);
        assert_eq!(last.settle(Some(Look::Dark), Some(true)), own);
        last.changed(Look::Light);
        assert_eq!(last.settle(None, None), with(Look::Light, true));
    }

    #[test]
    fn the_first_word_may_be_a_change() {
        let last = LastLook::default();
        last.changed(Look::Light);
        assert_eq!(last.settle(None, None), with(Look::Light, false));
    }
}
