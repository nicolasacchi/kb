//! Naming a session by the kb terminal it ran in: `kb sessions handoff`, `read`,
//! `show` and `brief` take a terminal id, or the address of its page
//! (`https://kb.example.com/terminals/<id>`), where they take a session id.
//!
//! The daemon answers from the captures it holds
//! (`GET /api/sessions/by-terminal/{term}`): it does not know whether the terminal
//! is still there, and never asks. The host in an address is not looked at and
//! nothing is sent to it: the daemon asked is the one the command uses anyway.
//!
//! What a capture says about its terminal is a hint from the session's own
//! environment. So a session that has the id wins over a terminal with it, and
//! the choice among several is always said (on stderr). The daemon puts one-shot
//! runs last: they inherit the terminal of the agent that started them.

use anyhow::{anyhow, bail, Result};
use kb_core::filestore::valid_term_id;

use crate::http;

/// The full-text index of a daemon that has just started is read from disk.
const LOOKUP_TIMEOUT_SECS: u64 = 30;

/// The part of a terminal's address that comes before its id.
const PAGE: &str = "/terminals/";

/// The terminal id in the address of a terminal's page. `None` when `arg` is no
/// such address, an error when it is one without a usable id.
fn terminal_in_address(arg: &str) -> Option<Result<&str>> {
    let path = arg.split(['?', '#']).next().unwrap_or(arg);
    let at = path.rfind(PAGE)?;
    let id = path[at + PAGE.len()..].trim_end_matches('/');
    Some(if valid_term_id(id) {
        Ok(id)
    } else {
        Err(anyhow!("`{arg}` is not the address of a terminal"))
    })
}

/// The session `arg` names. An `arg` that cannot be a terminal, or is not one kb
/// knows a session of, comes back as it is, so the caller's own lookup answers
/// for it. Only an address that leads nowhere is an error here.
pub async fn session_id_for(
    arg: &str,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<String> {
    let (term, is_address) = match terminal_in_address(arg) {
        Some(term) => (term?, true),
        None if valid_term_id(arg) => (arg, false),
        None => return Ok(arg.to_string()),
    };
    let Some(url) = http::detect_daemon(daemon, bearer).await else {
        if is_address {
            bail!("the kb daemon does not answer, so kb cannot look up terminal {term}");
        }
        return Ok(arg.to_string());
    };
    if !is_address && session_exists(&url, arg, bearer).await {
        return Ok(arg.to_string());
    }
    match newest_session_of(&url, term, bearer).await {
        Ok(Some(id)) => Ok(id),
        Ok(None) if is_address => bail!(
            "kb has no captured session of terminal {term}: a session is known by its terminal \
             from its first capture on, and one captured by an older kb is not"
        ),
        Err(e) if is_address => Err(e),
        _ => Ok(arg.to_string()),
    }
}

/// Does the daemon know a session with this id? No answer counts as a yes: then
/// the caller's own request says what is wrong.
async fn session_exists(url: &str, id: &str, bearer: Option<&str>) -> bool {
    let Ok(client) = http::client_for_daemon(LOOKUP_TIMEOUT_SECS, bearer, url) else {
        return true;
    };
    let url = format!("{url}/api/sessions/{}", http::encode_path_segment(id));
    match client.get(url).send().await {
        Ok(resp) => resp.status() != reqwest::StatusCode::NOT_FOUND,
        Err(_) => true,
    }
}

/// The last active session of the terminal; the others are listed on stderr.
async fn newest_session_of(url: &str, term: &str, bearer: Option<&str>) -> Result<Option<String>> {
    let client = http::client_for_daemon(LOOKUP_TIMEOUT_SECS, bearer, url)?;
    let resp = client
        .get(format!("{url}/api/sessions/by-terminal/{term}"))
        .send()
        .await
        .map_err(|_| anyhow!("the kb daemon does not answer, so kb cannot look up a terminal"))?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        bail!("this kb daemon is too old to find a session by its terminal; use the session id");
    }
    if !status.is_success() {
        bail!("the kb daemon did not look up terminal {term} (HTTP {status})");
    }
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|_| anyhow!("the kb daemon gave an answer kb cannot read"))?;
    if let Some(note) = degraded_note(&body) {
        eprintln!("{note}");
    }
    let sessions = body["sessions"].as_array().map_or(&[][..], Vec::as_slice);
    let Some(id) = sessions.first().and_then(|s| s["session_id"].as_str()) else {
        return Ok(None);
    };
    eprintln!("{}", choice_note(term, sessions));
    Ok(Some(id.to_string()))
}

/// Which corpora could not be asked, or nothing.
fn degraded_note(body: &serde_json::Value) -> Option<String> {
    let kbs: Vec<&str> = body["degraded"]
        .as_array()?
        .iter()
        .filter_map(|d| d["kb"].as_str())
        .collect();
    (!kbs.is_empty()).then(|| {
        format!(
            "note: {} could not be searched, so a session of this terminal may be missing",
            kbs.join(", ")
        )
    })
}

/// Which session was taken, and the ones that were not.
fn choice_note(term: &str, sessions: &[serde_json::Value]) -> String {
    let row = |s: &serde_json::Value| {
        let text = |key: &str| s[key].as_str().unwrap_or("-").to_string();
        format!(
            "{}  {}  {}{}{}",
            text("session_id"),
            text("harness"),
            super::sessions::truncate(&text("display_name"), 60),
            s["parent_session_id"]
                .as_str()
                .map_or(String::new(), |p| format!("  (started by {p})")),
            if s["one_shot"].as_bool() == Some(true) {
                "  (one-shot run)"
            } else {
                ""
            }
        )
    };
    let mut note = format!("note: terminal {term} ran {}", row(&sessions[0]));
    if sessions.len() > 1 {
        note.push_str(
            "\nnote: this is the last active one of it, one-shot runs last; \
             the others, by session id:",
        );
        for s in &sessions[1..] {
            note.push_str(&format!("\n  {}", row(s)));
        }
    }
    note
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::{dead_origin, recording_stub};

    #[test]
    fn an_address_gives_its_terminal_and_other_text_gives_none() {
        for ok in [
            "https://kb.example.com/terminals/ab12cd34ef",
            "https://kb.example.com/terminals/ab12cd34ef/",
            "https://kb.example.com/terminals/ab12cd34ef?view=conversation#turn",
            "http://127.0.0.1:4000/terminals/ab12cd34ef",
            "kb.example.com/terminals/ab12cd34ef",
            "/terminals/ab12cd34ef",
        ] {
            assert_eq!(
                terminal_in_address(ok).unwrap().unwrap(),
                "ab12cd34ef",
                "{ok}"
            );
        }
        for bad in [
            "https://kb.example.com/terminals/",
            "https://kb.example.com/terminals/_review",
            "https://kb.example.com/terminals/ab12/other",
        ] {
            assert!(terminal_in_address(bad).unwrap().is_err(), "{bad}");
        }
        for none in [
            "ab12cd34ef",
            "0190a1b2-0000-7000-8000-000000000001",
            "https://kb.example.com/sessions/ab12cd34ef",
            "https://kb.example.com/?next=/terminals/ab12cd34ef",
        ] {
            assert!(terminal_in_address(none).is_none(), "{none}");
        }
    }

    #[tokio::test]
    async fn an_id_that_cannot_be_a_terminal_asks_nobody() {
        for id in ["0190a1b2-0000-7000-8000-000000000001", "ses_AbC", ""] {
            let dead = dead_origin();
            assert_eq!(session_id_for(id, Some(&dead), None).await.unwrap(), id);
        }
    }

    #[tokio::test]
    async fn without_a_daemon_a_bare_id_passes_and_an_address_is_an_error() {
        let dead = dead_origin();
        let id = "ab12cd34ef";
        assert_eq!(session_id_for(id, Some(&dead), None).await.unwrap(), id);
        let e = session_id_for("/terminals/ab12cd34ef", Some(&dead), None)
            .await
            .unwrap_err()
            .to_string();
        assert!(e.contains("does not answer"), "{e}");
    }

    /// The stub says yes to everything, so the session of this id exists.
    #[tokio::test]
    async fn a_session_with_the_id_wins_over_a_terminal_with_it() {
        let (url, _rx) = recording_stub(r#"{"sessions":[{"session_id":"other"}]}"#);
        assert_eq!(
            session_id_for("ab12cd34ef", Some(&url), None)
                .await
                .unwrap(),
            "ab12cd34ef"
        );
    }

    #[tokio::test]
    async fn an_address_asks_the_daemon_of_the_command_and_takes_the_first() {
        let (url, rx) =
            recording_stub(r#"{"sessions":[{"session_id":"newest"},{"session_id":"older"}]}"#);
        let got = session_id_for(
            "https://kb.example.com/terminals/ab12cd34ef",
            Some(&url),
            None,
        )
        .await
        .unwrap();
        assert_eq!(got, "newest");
        let asked: Vec<String> = rx.try_iter().collect();
        assert_eq!(
            asked,
            [
                "GET /api/identity HTTP/1.1",
                "GET /api/sessions/by-terminal/ab12cd34ef HTTP/1.1"
            ]
        );
    }

    #[test]
    fn the_note_names_the_session_taken_and_lists_the_others() {
        let s = serde_json::json!([
            {"session_id": "s-2", "harness": "omp", "display_name": "second"},
            {"session_id": "s-1", "harness": "claude", "display_name": "first",
             "parent_session_id": "s-0"},
        ]);
        let all = s.as_array().unwrap();
        assert_eq!(
            choice_note("ab12", &all[..1]),
            "note: terminal ab12 ran s-2  omp  second"
        );
        assert_eq!(
            choice_note("ab12", all),
            "note: terminal ab12 ran s-2  omp  second\n\
             note: this is the last active one of it, one-shot runs last; the others, by session id:\n  \
             s-1  claude  first  (started by s-0)"
        );
        let helper = serde_json::json!({"session_id": "s-3", "one_shot": true});
        assert!(choice_note("ab12", &[helper]).ends_with("(one-shot run)"));
    }

    #[test]
    fn a_corpus_that_could_not_be_asked_is_named() {
        let body = serde_json::json!({"degraded": [{"kb": "one"}, {"kb": "two"}]});
        assert!(degraded_note(&body).unwrap().contains("one, two"));
        assert_eq!(degraded_note(&serde_json::json!({})), None);
    }
}
