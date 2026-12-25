//! `kb doctor --hooks` rows for sessions the agent no longer saves to its own
//! file (see `commands/sessions_unsaved.rs`). Read-only.

use super::{fmt_age, HookCheck};
use crate::commands::sessions_unsaved::{still_behind, Note};
use std::path::Path;

/// Without a copy there is nothing left to do once the session is over, so a
/// note without one is news for a day.
const NO_COPY_WINDOW_SECS: i64 = 86_400;

/// One WARN per session that is still behind, else one PASS.
pub(super) fn unsaved_checks(dir: Option<&Path>, now: i64) -> Vec<HookCheck> {
    const ID: &str = "unsaved-sessions";
    let Some(dir) = dir else {
        return vec![HookCheck::skip(
            ID,
            "could not resolve a cache dir - neither XDG_CACHE_HOME nor HOME is set",
        )];
    };
    let rows: Vec<HookCheck> = still_behind(dir)
        .iter()
        .filter(|n| n.copy.is_some() || now - n.at <= NO_COPY_WINDOW_SECS)
        .map(|n| row(n, now))
        .collect();
    if rows.is_empty() {
        return vec![HookCheck::pass(
            ID,
            "no session is known whose agent stopped saving it to its own file",
        )];
    }
    rows
}

fn row(n: &Note, now: i64) -> HookCheck {
    let since = n
        .since
        .map(|s| format!(" (since {} ago)", fmt_age((now - s).max(0))))
        .unwrap_or_default();
    let (copy, fix) = if n.copy.is_some() {
        (
            "kb keeps a copy",
            format!(
                "when you are done, quit the agent and run: kb sessions recover {} --saved-copy --out <file>, then: omp --resume <file>",
                n.name
            ),
        )
    } else {
        (
            "kb has no copy",
            "what came after is only in the running agent: ask it to write down what matters, then start a new session"
                .to_string(),
        )
    };
    HookCheck::warn(
        format!("unsaved-{}", n.name),
        format!(
            "{} session {}: the agent no longer saves this session to its own file{since}; {copy}",
            n.harness, n.name
        ),
    )
    .with_fix(fix)
}

#[cfg(test)]
mod tests {
    use super::super::CheckStatus;
    use super::*;

    #[test]
    fn a_session_with_a_copy_names_the_way_back_and_one_without_ages_out() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let own = dir.join("private-name.jsonl");
        std::fs::write(&own, "12345").unwrap();
        assert_eq!(
            unsaved_checks(Some(dir), 0)[0].status,
            CheckStatus::Pass,
            "nothing recorded"
        );
        let now = chrono::Utc::now().timestamp();
        std::fs::write(
            dir.join("s-1.jsonl"),
            "{\"type\":\"message\",\"id\":\"bbbbbbbb\"}\n",
        )
        .unwrap();
        for (name, harness, extra) in [("s-1", "omp", "copy=1"), ("c-1", "claude", "bytes=5")] {
            std::fs::write(
                dir.join(format!("{name}.note")),
                format!(
                    "harness={harness}\nfile={}\nsince={}\n{extra}\n",
                    own.display(),
                    now - 7200
                ),
            )
            .unwrap();
        }
        let rows = unsaved_checks(Some(dir), now);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.status == CheckStatus::Warn));
        assert!(rows.iter().all(|r| !r.detail.contains("private-name")));
        let (claude, omp) = (&rows[0], &rows[1]);
        assert!(
            claude.detail.contains("kb has no copy"),
            "{}",
            claude.detail
        );
        assert!(omp.detail.contains("kb keeps a copy"), "{}", omp.detail);
        let fix = omp.fix.clone().unwrap();
        assert!(
            fix.contains("kb sessions recover s-1 --saved-copy"),
            "{fix}"
        );
        // two days later only the one that can still be brought back is listed
        let later = unsaved_checks(Some(dir), now + 2 * 86_400);
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].id, "unsaved-s-1");
        assert_eq!(unsaved_checks(None, now)[0].status, CheckStatus::Skip);
    }
}
