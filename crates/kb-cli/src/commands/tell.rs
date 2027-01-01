//! `kb tell "<one line>"`: tell the operator that what he waits for is ready
//! (`POST /api/tell`).
//!
//! It goes to the devices he registered and onto the row of the terminal the
//! agent runs in. The answer says what became of it, because an agent that
//! believes he knows, and he does not, waits for nothing.
//!
//! `kb tell --memories N`, for a timed run that is in no terminal: so many memories
//! wait for an answer on the Memory page. The daemon has the words.
//!
//! Exit codes: 0 the daemon took it, also when it waits for the end of the quiet
//! hours or no device gets messages; 1 the daemon was not reached, is too old or
//! failed; 2 usage; 3 refused, with the reason.

use anyhow::Result;
use serde_json::{json, Value};

use crate::http::{client_for_daemon, transport_kind, TransportKind};

const DEFAULT_DAEMON: &str = "http://127.0.0.1:4000";
/// Longer than the daemon needs for a push service that does not answer.
const TIMEOUT_SECS: u64 = 45;

const EXIT_ERROR: i32 = 1;
const EXIT_USAGE: i32 = 2;
const EXIT_REFUSED: i32 = 3;

const NO_TERMINAL: &str = "this is no kb terminal (KB_TERM_ID is not set), so nothing was sent; \
                           name one with --term";
const NO_ANSWER: &str = "the daemon did not answer; the line may have been sent. \
                         Within 10 minutes the same line is not sent twice";

pub struct TellArgs<'a> {
    pub text: &'a str,
    /// Say that so many memories wait, in place of `text`.
    pub memories: Option<u8>,
    /// Default: `KB_TERM_ID`, which the terminal sets.
    pub term: Option<&'a str>,
    pub daemon: Option<&'a str>,
    pub bearer: Option<&'a str>,
    pub json: bool,
}

fn fail(json: bool, code: i32, why: &str) -> ! {
    if json {
        println!("{}", json!({"error": why, "exit": code}));
    } else {
        eprintln!("kb tell: {why}");
    }
    std::process::exit(code);
}

/// `08:00`, on this machine's clock.
fn clock(unix: i64) -> Option<String> {
    let at = chrono::DateTime::from_timestamp(unix, 0)?;
    let here = at.with_timezone(&chrono::Local);
    Some(here.format("%H:%M").to_string())
}

/// Where it can be read when no device gets it.
const ON_TERMINALS: &str = "It stands on the Terminals page.";
const ON_MEMORY: &str = "They stand on the Memory page.";

/// What became of a line that was taken; `None` for an answer that is none.
fn told(answer: &Value, page: &str, clock: impl Fn(i64) -> Option<String>) -> Option<String> {
    let count = |key: &str| answer[key].as_u64();
    let (sent, waiting, missed) = (count("sent")?, count("waiting")?, count("missed")?);
    let until = answer["until_unix"].as_i64().and_then(clock);
    let mut said = Vec::new();
    match sent {
        0 => {}
        1 => said.push("Sent to 1 device.".to_string()),
        n => said.push(format!("Sent to {n} devices.")),
    }
    if waiting > 0 {
        let there = match (sent, waiting) {
            (0, _) => "there".to_string(),
            (_, 1) => "on 1 other".to_string(),
            (_, n) => format!("on {n} others"),
        };
        said.push(match until {
            Some(until) => format!("It is quiet {there} until {until}; he gets it then."),
            None => format!("It is quiet {there} now; he gets it when that ends."),
        });
    }
    if said.is_empty() {
        let why = match missed {
            0 => "No device gets messages.",
            _ => "No device could be reached.",
        };
        return Some(format!("{why} {page}"));
    }
    if missed > 0 {
        said.push(format!("{missed} could not be reached."));
    }
    Some(said.join(" "))
}

/// The exit code and the sentence for what the daemon answered.
fn outcome(
    status: u16,
    body: &str,
    page: &str,
    clock: impl Fn(i64) -> Option<String>,
) -> (i32, String) {
    let answer: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let detail = answer["detail"].as_str();
    let ours = answer["type"]
        .as_str()
        .is_some_and(|t| t.ends_with(":tell-no-session"));
    match (status, detail) {
        (200, _) => match told(&answer, page, clock) {
            Some(said) => (0, said),
            None => (
                EXIT_ERROR,
                "the daemon gave an answer that this kb does not know".to_string(),
            ),
        },
        // Every daemon answers these for a route it does not have.
        (404 | 405, _) if !ours => (
            EXIT_ERROR,
            "the daemon is older than this command, so nothing was sent; it needs an update"
                .to_string(),
        ),
        (429, Some(why)) => {
            let again = answer["again_unix"].as_i64().and_then(clock);
            let again = again.map_or(String::new(), |at| format!("; the next one goes at {at}"));
            (EXIT_REFUSED, format!("not sent: {why}{again}"))
        }
        (400 | 404 | 413 | 422, Some(why)) => (EXIT_REFUSED, format!("not sent: {why}")),
        (_, Some(why)) => (EXIT_ERROR, format!("{why} (HTTP {status})")),
        (_, None) => (EXIT_ERROR, format!("the daemon answered HTTP {status}")),
    }
}

pub async fn run(args: &TellArgs<'_>) -> Result<()> {
    let here = std::env::var("KB_TERM_ID").ok();
    let term = args.term.or(here.as_deref()).map(str::trim);
    let (ask, page) = match (args.memories, term.filter(|t| !t.is_empty())) {
        (Some(count), _) => (json!({"memories": count}), ON_MEMORY),
        (None, Some(term)) => (json!({"term": term, "text": args.text}), ON_TERMINALS),
        (None, None) => fail(args.json, EXIT_USAGE, NO_TERMINAL),
    };
    let base = args.daemon.unwrap_or(DEFAULT_DAEMON).trim_end_matches('/');
    // The text is an agent's own words: to the daemon at that address and nowhere else.
    let client = client_for_daemon(TIMEOUT_SECS, args.bearer, base)?;
    let req = client.post(format!("{base}/api/tell")).json(&ask);
    let resp = match req.send().await {
        Ok(resp) => resp,
        Err(e) if transport_kind(&e) == TransportKind::Connect => {
            let why = format!("the daemon is not reachable at {base}, so nothing was sent");
            fail(args.json, EXIT_ERROR, &why);
        }
        Err(_) => fail(args.json, EXIT_ERROR, NO_ANSWER),
    };
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap_or_default();
    match outcome(status, &body, page, clock) {
        (0, _) if args.json => println!("{}", body.trim()),
        (0, said) => println!("{said}"),
        (code, why) => fail(args.json, code, &why),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(unix: i64) -> Option<String> {
        Some(format!("{:02}:{:02}", unix / 60, unix % 60))
    }

    fn says(body: Value) -> String {
        let (code, said) = outcome(200, &body.to_string(), ON_TERMINALS, at);
        assert_eq!(code, 0, "{said}");
        said
    }

    #[test]
    fn the_answer_says_what_became_of_it() {
        let took = |sent: u64, waiting: u64, missed: u64| json!({"sent": sent, "waiting": waiting, "missed": missed, "until_unix": 480});
        let mixed = "Sent to 1 device. It is quiet on 2 others until 08:00; he gets it then. \
                     1 could not be reached.";
        for (answer, want) in [
            (took(2, 0, 0), "Sent to 2 devices."),
            (took(1, 0, 0), "Sent to 1 device."),
            (
                took(0, 1, 0),
                "It is quiet there until 08:00; he gets it then.",
            ),
            (
                took(0, 0, 0),
                "No device gets messages. It stands on the Terminals page.",
            ),
            (
                took(0, 0, 2),
                "No device could be reached. It stands on the Terminals page.",
            ),
            (took(1, 2, 1), mixed),
        ] {
            assert_eq!(says(answer), want);
        }
        let nobody = took(0, 0, 0).to_string();
        let (_, said) = outcome(200, &nobody, ON_MEMORY, at);
        assert_eq!(
            said,
            "No device gets messages. They stand on the Memory page."
        );
    }

    #[test]
    fn a_refusal_is_told_from_an_old_daemon_and_from_a_failure() {
        let problem = |what: &str, detail: &str| {
            json!({"type": format!("urn:kb:errors:{what}"), "detail": detail, "again_unix": 872})
                .to_string()
        };
        let code = |status: u16, body: &str| outcome(status, body, ON_TERMINALS, at).0;
        for (status, what) in [
            (400, "bad-tell"),
            (404, "tell-no-session"),
            (413, "terminal-payload-too-large"),
            (422, "tell-secret"),
        ] {
            let (code, said) = outcome(status, &problem(what, "the reason"), ON_TERMINALS, at);
            assert_eq!((code, said.as_str()), (3, "not sent: the reason"));
        }
        let (refused, said) = outcome(429, &problem("tell-too-many", "too many"), ON_TERMINALS, at);
        assert_eq!(refused, 3);
        assert_eq!(said, "not sent: too many; the next one goes at 14:32");

        let missing = problem("not-found", "no route");
        for (status, body) in [(404, ""), (405, ""), (404, missing.as_str())] {
            let (code, said) = outcome(status, body, ON_TERMINALS, at);
            assert_eq!(code, 1);
            assert!(said.contains("older"), "{said}");
        }
        assert_eq!(code(200, "<html>"), 1);
        assert_eq!(code(401, &problem("unauthorized", "a token is needed")), 1);
        assert_eq!(code(500, &problem("tell-failed", "unknown")), 1);
        assert_eq!(code(502, ""), 1);
    }
}
