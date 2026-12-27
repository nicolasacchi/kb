//! A text the operator ordered in advance, written while he is not there: the
//! first prompt of a timed launch ([`super::timers`]) and the word to go on after
//! a turn that failed ([`super::go_on`]).

use std::sync::Arc;

use super::when_done::{dispatch_text_in, is_behind_another};
use crate::routes::terms::{send_unseen, spa_viewer_opens, why_not_free, NotFree, Unseen};
use crate::state::KbHandles;

/// Why the text did not go for sure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NotSaid {
    /// No session is linked to the terminal.
    Unlinked,
    /// The agent asks something: the text would be its answer.
    Asks,
    /// Another text may stand in the input line.
    Taken,
    /// The terminal did not answer.
    NoAnswer,
    /// The terminal refused it.
    Refused,
    /// It stands in the input line; its Enter was refused.
    Written,
    /// It may have been sent, or stand in the input line.
    Unsure,
}

impl NotSaid {
    /// Nothing was written, so it can be tried again.
    pub(super) fn left_no_trace(self) -> bool {
        !matches!(self, NotSaid::Written | NotSaid::Unsure)
    }

    /// The same for the operator, about a session that has just started.
    pub(super) fn words(self) -> &'static str {
        match self {
            NotSaid::Unlinked => "The agent was not ready in time. The message was not sent.",
            NotSaid::Asks => "The agent asks something first. The message was not sent.",
            NotSaid::Taken => "Somebody was typing in the terminal. The message was not sent.",
            NotSaid::NoAnswer => "The terminal did not answer. The message was not sent.",
            NotSaid::Refused => "The terminal did not take the message.",
            NotSaid::Written => "The message stands in the terminal and was not sent.",
            NotSaid::Unsure => "The message may not have been sent. Look in the terminal.",
        }
    }
}

/// Whether a text can go into `term` now.
pub(super) fn free(state: &KbHandles, term: &str) -> Result<(), NotSaid> {
    match why_not_free(state, term) {
        Some(NotFree::Unbound) => Err(NotSaid::Unlinked),
        Some(NotFree::Blocked) => Err(NotSaid::Asks),
        Some(NotFree::JustTyped) => Err(NotSaid::Taken),
        None if state.terminals.operator_input.holds_line(term)
            || dispatch_text_in(state, term) =>
        {
            Err(NotSaid::Taken)
        }
        None => Ok(()),
    }
}

/// Write `text` and its Enter into `term`, once.
pub(super) async fn say(state: &Arc<KbHandles>, term: &str, text: &str) -> Result<(), NotSaid> {
    free(state, term)?;
    if is_behind_another(state, "", term).await {
        return Err(NotSaid::Taken);
    }
    let turn = state.terminals.input_turns.wait(term).await;
    let turn = turn.ok_or(NotSaid::NoAnswer)?;
    if !spa_viewer_opens(state, term).await {
        return Err(NotSaid::NoAnswer);
    }
    // Opening took a moment, in which somebody may have typed.
    free(state, term)?;
    match send_unseen(state, term, text.to_string(), turn).await {
        Unseen::Sent => Ok(()),
        Unseen::Written => Err(NotSaid::Written),
        Unseen::Unsure => Err(NotSaid::Unsure),
        Unseen::Refused { .. } => Err(NotSaid::Refused),
    }
}
