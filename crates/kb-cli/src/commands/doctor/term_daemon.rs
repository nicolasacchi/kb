//! `kb doctor --hooks` rows for terminals on a daemon of their own.
//!
//! No row at all while `KB_TERM_DAEMON_URL` is unset. With it:
//!
//! - `term-daemon-url`: both addresses, and whether the second one is a second
//!   daemon the hooks will talk to (loopback only).
//! - `term-daemon-terminals`: whether that daemon answers with `[terminal]` on,
//!   and whether the shared one has it off.
//! - `term-daemon-sessions`: whether it serves the sessions corpus. Without it
//!   every session in a terminal looks "not saved" there.
//!
//! Reads `GET /api/identity` and `GET /api/kbs`, no terminal route. A refused
//! address and a token are never printed.

use super::{fetch_identity, fetch_kbs, DaemonStamp, HookCheck, KbLite};
use crate::term_lane::{acceptable, OwnToken, TermEnv};

const DOC: &str = "see docs/kb-term-install.md, \"Terminals on a daemon of their own\"";

/// `asked` is the daemon this doctor run looked at and `asked_identity` what it
/// said; `shared` the token stored for it.
pub(super) async fn checks(
    env: &TermEnv,
    asked: &str,
    asked_identity: Option<&DaemonStamp>,
    shared: Option<&str>,
) -> Vec<HookCheck> {
    if env.term.is_none() {
        return Vec::new();
    }
    let token = env.own_token(shared);
    let address = address_row(env, &token);
    let Some(term) = env.split().filter(|t| acceptable(t)) else {
        return vec![address];
    };
    // What the shared daemon said counts only when it is the one just asked.
    let main = asked_identity.filter(|_| asked.trim_end_matches('/') == env.main_url());
    // Past no proxy and through no redirect, like the hooks.
    let bearer = token.into_bearer();
    let client = match crate::http::client_for_daemon(8, bearer.as_deref(), term) {
        Ok(c) => c,
        Err(e) => {
            return vec![
                address,
                HookCheck::skip("term-daemon-terminals", format!("no HTTP client: {e}")),
            ]
        }
    };
    let identity = fetch_identity(&client, term).await;
    // It is there, and turns this caller away: so it does with every beat.
    let refused = matches!(&identity, Err(e) if e.downcast_ref::<reqwest::Error>().and_then(|e| e.status()) == Some(reqwest::StatusCode::UNAUTHORIZED));
    let identity = identity.ok();
    let kbs = fetch_kbs(&client, term).await.ok();
    vec![
        address,
        if refused {
            refused_row(term)
        } else {
            terminals_row(term, identity.as_ref(), main)
        },
        sessions_row(term, kbs.as_deref()),
    ]
}

fn address_row(env: &TermEnv, token: &OwnToken) -> HookCheck {
    const ID: &str = "term-daemon-url";
    let main = env.main_url();
    let Some(term) = env.split() else {
        return HookCheck::warn(
            ID,
            format!(
                "KB_TERM_DAEMON_URL is the daemon of the memories ({main}), so it changes nothing"
            ),
        )
        .with_fix("unset it, or give the terminals a daemon of their own");
    };
    if !acceptable(term) {
        return HookCheck::warn(
            ID,
            format!(
                "KB_TERM_DAEMON_URL is not a loopback address: nothing is sent to it. Memories: {main}"
            ),
        )
        .with_fix(format!("use http://127.0.0.1:<port>; {DOC}"));
    }
    let both = format!("memories, slate: {main}; terminals: {term}");
    match token {
        OwnToken::NotSet => HookCheck::pass(ID, format!("{both} (no token of its own)")),
        OwnToken::Token(_) => {
            HookCheck::pass(ID, format!("{both} (token from KB_TERM_TOKEN_FILE)"))
        }
        OwnToken::Unusable => HookCheck::warn(
            ID,
            format!("{both}. KB_TERM_TOKEN_FILE is not an absolute path of a readable file with a token on its first line"),
        )
        .with_fix("correct the path, or unset it: a daemon that runs on this host needs no token"),
        OwnToken::SameAsShared => HookCheck::warn(
            ID,
            format!("{both}. KB_TERM_TOKEN_FILE holds the token of the other daemon, so it is not sent"),
        )
        .with_fix("give each daemon a token of its own"),
    }
}

fn refused_row(term: &str) -> HookCheck {
    HookCheck::warn(
        "term-daemon-terminals",
        format!("{term} answers, but refuses this caller (401): no session is linked to its terminal until the saved copy is read"),
    )
    .with_fix(format!(
        "a daemon in a container needs a token: `kb token issue <operator>` in ITS config directory, the token in a file of its own, and KB_TERM_TOKEN_FILE naming it in the runner's environment; {DOC}"
    ))
}

fn terminals_row(term: &str, there: Option<&DaemonStamp>, main: Option<&DaemonStamp>) -> HookCheck {
    const ID: &str = "term-daemon-terminals";
    let Some(there) = there else {
        return HookCheck::warn(ID, format!("no kb daemon answers at {term}"))
            .with_fix(format!("start it, or correct KB_TERM_DAEMON_URL; {DOC}"));
    };
    let instance = |d: &DaemonStamp| d.state_instance.clone().filter(|s| !s.is_empty());
    if let Some(main) = main {
        if instance(there).is_some() && instance(there) == instance(main) {
            return HookCheck::warn(
                ID,
                format!("{term} is the daemon of the memories under another address: it gets every beat twice"),
            )
            .with_fix("unset KB_TERM_DAEMON_URL");
        }
    }
    let on = |d: &DaemonStamp| d.terminal.as_ref().is_some_and(|t| t.enabled);
    if !on(there) {
        return HookCheck::warn(ID, format!("{term} answers, but its terminals are off"))
            .with_fix("set `[terminal] enabled = true` in ITS kb.toml and restart it");
    }
    if main.is_some_and(on) {
        return HookCheck::warn(
            ID,
            format!("{term} serves the terminals, and the daemon of the memories has them on too"),
        )
        .with_fix("set `[terminal] enabled = false` in the kb.toml of the shared daemon");
    }
    HookCheck::pass(ID, format!("{term} serves the terminals"))
}

fn sessions_row(term: &str, kbs: Option<&[KbLite]>) -> HookCheck {
    const ID: &str = "term-daemon-sessions";
    let Some(kbs) = kbs else {
        return HookCheck::skip(ID, format!("{term} did not list its corpora"));
    };
    let found = kbs.iter().find(|k| {
        k.default_search_category.as_deref() == Some("memory-session")
            || k.name.eq_ignore_ascii_case("sessions")
    });
    match found {
        Some(k) => HookCheck::pass(ID, format!("{term} reads the saved sessions (corpus {})", k.name)),
        None => HookCheck::warn(
            ID,
            format!("{term} has no sessions corpus: it cannot tell whether a session in a terminal is saved, and reports them as not saved"),
        )
        .with_fix(format!(
            "add the directory the captures land in as its `[kb.sessions]`; {DOC}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::super::CheckStatus;
    use super::*;

    fn stamp(json: serde_json::Value) -> DaemonStamp {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn one_daemon_under_two_addresses_is_named() {
        let a = stamp(serde_json::json!({"state_instance":"i1","terminal":{"enabled":true}}));
        let b = stamp(serde_json::json!({"state_instance":"i2","terminal":{"enabled":false}}));
        let row = terminals_row("http://localhost:4000", Some(&a), Some(&a));
        assert_eq!(row.status, CheckStatus::Warn);
        assert!(row.detail.contains("twice"));
        let row = terminals_row("http://127.0.0.1:4010", Some(&a), Some(&b));
        assert_eq!(row.status, CheckStatus::Pass);
        // Two daemons that cannot name their instance are not called the same.
        let old = stamp(serde_json::json!({"terminal":{"enabled":true}}));
        let row = terminals_row("http://127.0.0.1:4010", Some(&old), Some(&old));
        assert!(row.detail.contains("on too"), "{}", row.detail);
    }

    #[tokio::test]
    async fn a_daemon_that_refuses_the_caller_is_not_called_absent() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let term = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut peer, _)) = listener.accept().await {
                let _ = peer.read(&mut [0u8; 4096]).await;
                let _ = peer
                    .write_all(b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                    .await;
            }
        });
        let env = TermEnv {
            term: Some(term),
            ..TermEnv::default()
        };
        let rows = checks(&env, "http://127.0.0.1:4000", None, None).await;
        assert!(
            rows[1].detail.contains("refuses this caller"),
            "{}",
            rows[1].detail
        );
    }

    #[tokio::test]
    async fn without_the_variable_there_is_no_row() {
        let env = TermEnv::default();
        assert!(checks(&env, "http://127.0.0.1:4000", None, None)
            .await
            .is_empty());
    }

    #[test]
    fn a_refused_address_is_not_repeated() {
        let env = TermEnv {
            term: Some("https://term.example/SECRETPATH".into()),
            ..Default::default()
        };
        let row = address_row(&env, &OwnToken::NotSet);
        assert_eq!(row.status, CheckStatus::Warn);
        assert!(!row.detail.contains("term.example"), "{}", row.detail);
    }
}
