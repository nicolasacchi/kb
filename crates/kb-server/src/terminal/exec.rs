//! `POST /api/terms/{id}/exec` (EXEC): run ONE command line on a terminal's
//! host, in the terminal's launch working directory, outside the agent.
//!
//! Like the sibling routes this is a pure relay. The runner (`kb-term`)
//! starts `<shell> -c <command>` with no terminal and no stdin under its own
//! limits (a wall-clock deadline, an output cap, at most two commands at
//! once) and answers a typed state. This module decides who may ask,
//! validates the request shape, asks the runner, and shapes the HTTP answer.
//! It starts no process itself.
//!
//! **Order of checks.** The mutation gate (`gate::gate`) is the FIRST
//! statement: tier enabled (else a bodiless 404), an exact Origin, the
//! `X-Kb-Intent: terminal` header, no token callers, no loopback bypass. A
//! refused caller learns nothing from this route: the gate's answer is the
//! same whether exec is on or off. That holds for the route only. The
//! switch itself is not secret: `terminal.exec` on `GET /api/identity` is
//! visible to any authenticated caller, like `terminal.enabled`. After the
//! gate comes `[terminal] exec`: off (the default) is a typed 404
//! `urn:kb:errors:terminal-exec-disabled`.
//! Then the id, the body size, the body shape, the command rule and the
//! shell. A refused or malformed request never dials the runner.
//!
//! **Expected outcomes are 200.** `exited`, `signaled`, `timed-out`,
//! `shell-not-found` and `busy` all come back as a typed [`TermExecReply`];
//! only a refusal is an error (an unknown terminal 404, runner down 503).
//!
//! **Version skew.** The runner deploys separately. A runner that predates
//! the op answers `bad-request` with a message naming the unknown variant
//! `exec`; the relay turns exactly that into a 200 `runner-too-old` so the
//! SPA can say so. Any other `bad-request` stays a 400.
//!
//! **Nothing is kept.** The command and its output are never logged, never
//! put on an event or an SSE frame and never persisted. One info line
//! carries the terminal id, the command's byte length, the state and the
//! duration. The answer is `Cache-Control: no-store`.
//!
//! The command does not touch the pane, so this is not operator input: it
//! opens no viewer and stamps nothing.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Response, StatusCode};
use axum::response::IntoResponse;
use axum::Extension;
use serde::Deserialize;

use crate::middleware::Identity;
use crate::routes::terms::{
    bad_request, no_store, payload_too_large, runner_bad_reply, runner_err, runner_for,
};
use crate::state::KbHandles;
use crate::terminal::binding::is_valid_term_id;
use crate::terminal::files_diff::STATE_RUNNER_TOO_OLD;
use crate::terminal::files_read::failure;
use crate::terminal::gate::{gate, Problem};
use crate::terminal::wire::{
    ExecShell, RunnerReply, RunnerRequest, TermExecReply, EXEC_MAX_TIMEOUT_SECS,
    EXEC_MIN_TIMEOUT_SECS,
};

/// `urn:kb:errors:terminal-exec-disabled` — `[terminal] exec` is off (404).
pub(crate) const ERR_TERMINAL_EXEC_DISABLED: &str = "urn:kb:errors:terminal-exec-disabled";

/// The largest request body the route parses before a 413.
const MAX_EXEC_BODY_BYTES: usize = 8 * 1024;

/// The longest command line, in bytes (the runner applies the same rule).
const MAX_COMMAND_BYTES: usize = 2000;

/// What an old runner's `bad-request` message must contain (serde's
/// unknown-variant wording for the op name).
const UNKNOWN_OP_MARKER: &str = "unknown variant `exec`";

// No `Debug`: the command must not be formatted into a log line or a panic
// message by accident.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExecBody {
    command: String,
    shell: String,
    #[serde(default)]
    timeout_secs: Option<u64>,
}

/// Whether `c` may not appear in a command. The list has a twin in the
/// runner (`kb-term`, `runner::exec`, beside `validate_command`) and
/// another in the web app's confirm line; the three must stay identical,
/// so the server is never handed a command the confirm line would not show
/// faithfully.
///
/// Refused: every control character except tab (so no newline, carriage
/// return or NUL: one line), and the characters that change how a line
/// reads without being seen:
/// - the line and paragraph separators U+2028 and U+2029;
/// - the direction marks U+200E, U+200F and U+061C, the embeddings and
///   overrides U+202A..=U+202E, the isolates U+2066..=U+2069 and the old
///   format characters U+206A..=U+206F;
/// - what has no width: the soft hyphen U+00AD, U+034F, U+17B4, U+17B5,
///   U+180E, U+200B..=U+200D, U+2060..=U+2065, U+FEFF, the marks
///   U+FFF0..=U+FFFB, U+1BCA0..=U+1BCA3 and U+1D173..=U+1D17A;
/// - what looks like a space and is none to a shell: U+00A0, U+1680,
///   U+2000..=U+200A, U+202F, U+205F, U+3000, the fillers U+115F, U+1160,
///   U+3164 and U+FFA0, and the empty Braille cell U+2800;
/// - the variation selectors (U+180B..=U+180F, U+FE00..=U+FE0F) and the tag
///   block with the selectors behind it, U+E0000..=U+E0FFF.
///
/// That is every `Default_Ignorable_Code_Point` and every space but U+0020: the
/// web app's test walks all of Unicode for it.
pub(super) fn is_refused_char(c: char) -> bool {
    (c.is_control() && c != '\t')
        || matches!(
            c,
            '\u{00A0}'
                | '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{115F}'..='\u{1160}'
                | '\u{1680}'
                | '\u{17B4}'..='\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{2000}'..='\u{200F}'
                | '\u{2028}'..='\u{202F}'
                | '\u{205F}'..='\u{206F}'
                | '\u{2800}'
                | '\u{3000}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF0}'..='\u{FFFB}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0000}'..='\u{E0FFF}'
        )
}

/// The command rule, shared with the runner: not empty after trimming, at
/// most [`MAX_COMMAND_BYTES`] bytes, and no character [`is_refused_char`]
/// names. `Err` is the 400 detail; it never repeats the command.
pub(super) fn check_command(command: &str) -> Result<(), &'static str> {
    if command.trim().is_empty() {
        return Err("command is empty");
    }
    if command.len() > MAX_COMMAND_BYTES {
        return Err("command is longer than 2000 bytes");
    }
    if command.chars().any(is_refused_char) {
        return Err("command must be one line with no control or invisible characters");
    }
    Ok(())
}

/// The requested limit as it is sent to the runner: clamped into the
/// runner's own range, absent when the caller named none (the runner then
/// applies its default).
fn clamp_timeout(timeout_secs: Option<u64>) -> Option<u64> {
    timeout_secs.map(|s| s.clamp(EXEC_MIN_TIMEOUT_SECS, EXEC_MAX_TIMEOUT_SECS))
}

/// True iff a runner `bad-request` is the old-runner unknown-op answer.
fn is_unknown_op(code: &str, message: &str) -> bool {
    code == "bad-request" && message.contains(UNKNOWN_OP_MARKER)
}

/// The state word the log line carries: one of the closed set, so text a
/// runner put in `state` can never reach the log.
fn log_state(state: &str) -> &'static str {
    match state {
        "exited" => "exited",
        "signaled" => "signaled",
        "timed-out" => "timed-out",
        "shell-not-found" => "shell-not-found",
        "busy" => "busy",
        STATE_RUNNER_TOO_OLD => STATE_RUNNER_TOO_OLD,
        _ => "other",
    }
}

/// The 404 for `[terminal] exec` off. Typed, unlike the disabled tier's
/// bodiless 404: the caller already passed the gate, so the SPA may say why.
pub(super) fn exec_disabled() -> Response<Body> {
    no_store(Problem::response(
        ERR_TERMINAL_EXEC_DISABLED,
        StatusCode::NOT_FOUND,
        "Not Found",
        "running commands is turned off on this daemon (`[terminal] exec`)".to_string(),
    ))
}

/// The reply the relay itself answers when the runner predates `exec`.
fn runner_too_old() -> TermExecReply {
    TermExecReply {
        state: STATE_RUNNER_TOO_OLD.to_string(),
        exit_code: None,
        signal: None,
        output: String::new(),
        truncated: false,
        duration_ms: 0,
    }
}

/// The 200 answer plus the route's one log line. The line carries the id,
/// the command's byte length, the state and the duration, never the
/// command or its output.
fn answer(id: &str, command_bytes: usize, reply: TermExecReply) -> Response<Body> {
    tracing::info!(
        term = %id,
        command_bytes,
        state = log_state(&reply.state),
        duration_ms = reply.duration_ms,
        "terminal exec"
    );
    no_store(axum::Json(reply).into_response())
}

/// `POST /api/terms/{id}/exec`.
pub async fn exec(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    if let Err(e) = gate(&state, &headers, &identity).await {
        return e;
    }
    if !state.config.read().await.terminal.exec() {
        return exec_disabled();
    }
    if !is_valid_term_id(&id) {
        return bad_request("invalid terminal id");
    }
    if body.len() > MAX_EXEC_BODY_BYTES {
        return payload_too_large("request body over 8 KiB");
    }
    let parsed: ExecBody = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return bad_request("malformed exec body"),
    };
    if let Err(detail) = check_command(&parsed.command) {
        return bad_request(detail);
    }
    let Some(shell) = ExecShell::parse(&parsed.shell) else {
        return bad_request("shell must be `sh`, `bash` or `zsh`");
    };
    let command_bytes = parsed.command.len();
    let req = RunnerRequest::Exec {
        id: id.clone(),
        command: parsed.command,
        shell,
        timeout_secs: clamp_timeout(parsed.timeout_secs),
    };
    let runner = runner_for(&state).await;
    match runner.call(&req).await {
        Err(e) => failure(e),
        Ok(RunnerReply::Err { code, message }) => {
            if is_unknown_op(&code, &message) {
                answer(&id, command_bytes, runner_too_old())
            } else {
                runner_err(&code, &message)
            }
        }
        Ok(RunnerReply::Ok { data }) => match serde_json::from_value::<TermExecReply>(data) {
            Ok(reply) => answer(&id, command_bytes, reply),
            Err(_) => runner_bad_reply(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_rule_is_the_contract() {
        for ok in [
            "ls -la",
            "  git status  ",
            "printf 'a\tb'",
            "echo héllo ✓",
            "x",
        ] {
            assert_eq!(check_command(ok), Ok(()), "{ok:?}");
        }
        // Exactly at the cap passes; one byte over does not. The cap counts
        // bytes, so a multibyte character counts by its encoded length.
        assert_eq!(check_command(&"a".repeat(MAX_COMMAND_BYTES)), Ok(()));
        assert!(check_command(&"a".repeat(MAX_COMMAND_BYTES + 1)).is_err());
        assert_eq!(check_command(&"é".repeat(MAX_COMMAND_BYTES / 2)), Ok(()));
        assert!(check_command(&"é".repeat(MAX_COMMAND_BYTES / 2 + 1)).is_err());
        for empty in ["", " ", "\t", "   \t "] {
            assert_eq!(check_command(empty), Err("command is empty"), "{empty:?}");
        }
        for bad in [
            "ls\nrm -rf x",
            "ls\r",
            "ls\r\npwd",
            "a\0b",
            "a\u{1b}[31mb",
            "a\u{7}b",
            "a\u{7f}b",
            "a\u{85}b",
            "ls\n",
        ] {
            assert_eq!(
                check_command(bad),
                Err("command must be one line with no control or invisible characters"),
                "{bad:?}"
            );
        }
    }

    /// The runner keeps a twin of the list (kb-term, `runner/exec.rs`); the
    /// two must name the same code points, so the two function bodies are
    /// compared as source text. The check lives on this side because this
    /// crate already reads kb-term's files in its tests, never the reverse.
    #[test]
    fn the_refused_list_matches_the_runner_twin() {
        fn list_of(src: &str) -> String {
            let at = src
                .find("fn is_refused_char(c: char) -> bool {")
                .expect("is_refused_char");
            let body = &src[at..];
            let end = body.find("\n}\n").expect("end of is_refused_char");
            body[body.find('{').unwrap()..end]
                .split_whitespace()
                .collect()
        }
        assert_eq!(
            list_of(include_str!("exec.rs")),
            list_of(include_str!("../../../kb-term/src/runner/exec.rs")),
            "the daemon's and the runner's refused characters differ"
        );
    }

    /// Every character of the refused list, first and last of each range,
    /// is refused anywhere in a command; its visible neighbours are not.
    #[test]
    fn invisible_and_direction_characters_are_refused() {
        let refused: [(u32, u32); 21] = [
            (0x00A0, 0x00A0),
            (0x00AD, 0x00AD),
            (0x034F, 0x034F),
            (0x061C, 0x061C),
            (0x115F, 0x1160),
            (0x1680, 0x1680),
            (0x17B4, 0x17B5),
            (0x180B, 0x180F),
            (0x2000, 0x200F),
            (0x2028, 0x202F),
            (0x205F, 0x206F),
            (0x2800, 0x2800),
            (0x3000, 0x3000),
            (0x3164, 0x3164),
            (0xFE00, 0xFE0F),
            (0xFEFF, 0xFEFF),
            (0xFFA0, 0xFFA0),
            (0xFFF0, 0xFFFB),
            (0x1BCA0, 0x1BCA3),
            (0x1D173, 0x1D17A),
            (0xE0000, 0xE0FFF),
        ];
        for (first, last) in refused {
            for cp in first..=last {
                let c = char::from_u32(cp).unwrap();
                assert!(is_refused_char(c), "U+{cp:04X}");
                for command in [format!("{c}ls"), format!("l{c}s"), format!("ls{c}")] {
                    assert_eq!(
                        check_command(&command),
                        Err("command must be one line with no control or invisible characters"),
                        "U+{cp:04X}"
                    );
                }
            }
        }
        // Just outside each range, and ordinary non-ASCII text, still pass.
        for cp in [
            0x00A1u32, 0x00AC, 0x00AE, 0x034E, 0x0350, 0x061B, 0x061D, 0x115E, 0x1161, 0x167F,
            0x1681, 0x17B3, 0x17B6, 0x180A, 0x1810, 0x1FFF, 0x2010, 0x2027, 0x2030, 0x205E, 0x2070,
            0x27FF, 0x2801, 0x2FFF, 0x3001, 0x3163, 0x3165, 0xFDFF, 0xFE10, 0xFEFE, 0xFF00, 0xFF9F,
            0xFFA1, 0xFFEF, 0xFFFC, 0x1BC9F, 0x1BCA4, 0x1D172, 0x1D17B, 0xDFFFF, 0xE1000,
        ] {
            let c = char::from_u32(cp).unwrap();
            assert!(!is_refused_char(c), "U+{cp:04X}");
        }
        for ok in [
            "echo héllo",
            "echo 你好",
            "echo שלום",
            "echo \u{1F600}",
            "a\tb",
        ] {
            assert_eq!(check_command(ok), Ok(()), "{ok:?}");
        }
    }

    #[test]
    fn a_refusal_detail_never_repeats_the_command() {
        let sentinel = "synthetic-command-sentinel\n";
        let detail = check_command(sentinel).unwrap_err();
        assert!(!detail.contains("sentinel"), "{detail}");
    }

    #[test]
    fn the_timeout_is_clamped_and_absent_stays_absent() {
        assert_eq!(clamp_timeout(None), None);
        assert_eq!(clamp_timeout(Some(0)), Some(1));
        assert_eq!(clamp_timeout(Some(1)), Some(1));
        assert_eq!(clamp_timeout(Some(30)), Some(30));
        assert_eq!(clamp_timeout(Some(120)), Some(120));
        assert_eq!(clamp_timeout(Some(121)), Some(120));
        assert_eq!(clamp_timeout(Some(500)), Some(120));
        assert_eq!(clamp_timeout(Some(u64::MAX)), Some(120));
    }

    #[test]
    fn only_the_exec_unknown_variant_is_runner_too_old() {
        let old = "bad request: unknown variant `exec`, expected one of `list`, `launch`";
        assert!(is_unknown_op("bad-request", old));
        // Another op unknown (even on a runner that lists `exec` as known),
        // or another bad-request, stays a 400.
        assert!(!is_unknown_op(
            "bad-request",
            "bad request: unknown variant `other`, expected one of `list`, `exec`"
        ));
        assert!(!is_unknown_op(
            "bad-request",
            "bad request: unknown variant `fs_diff`, expected one of `list`"
        ));
        assert!(!is_unknown_op(
            "bad-request",
            "bad request: unknown variant `exec_all`, expected one of `list`"
        ));
        assert!(!is_unknown_op(
            "bad-request",
            "bad request: unknown variant `fish`, expected one of `sh`, `bash`, `zsh`"
        ));
        assert!(!is_unknown_op("bad-request", "command is empty"));
        assert!(!is_unknown_op("not-found", old));
    }

    #[test]
    fn the_runner_too_old_reply_is_empty() {
        let v = serde_json::to_value(runner_too_old()).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "state": "runner-too-old",
                "exit_code": null,
                "signal": null,
                "output": "",
                "truncated": false,
                "duration_ms": 0
            })
        );
    }

    #[test]
    fn the_logged_state_is_a_closed_set() {
        for s in [
            "exited",
            "signaled",
            "timed-out",
            "shell-not-found",
            "busy",
            "runner-too-old",
        ] {
            assert_eq!(log_state(s), s);
        }
        assert_eq!(log_state("synthetic-output-sentinel"), "other");
        assert_eq!(log_state(""), "other");
    }

    /// The command does not touch the pane, so a successful exec is not
    /// operator input: it dials the runner exactly once (no viewer is
    /// opened, no typing is reported) and stamps nothing.
    #[tokio::test]
    async fn a_successful_exec_dials_once_and_is_not_operator_input() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        const TERM: &str = "abcd1234";
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "texec"));
        let state = Arc::new(KbHandles::new("texec".into(), paths, chrono::Utc::now()));
        let sock = tmp.path().join("r.sock");
        {
            let mut cfg = state.config.write().await;
            cfg.terminal.enabled = Some(true);
            cfg.terminal.exec = Some(true);
            cfg.terminal.runner_socket = Some(sock.clone());
        }
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        let dials = Arc::new(AtomicUsize::new(0));
        let counter = dials.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                counter.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut reader = tokio::io::BufReader::new(stream);
                    let mut line = String::new();
                    let _ = reader.read_line(&mut line).await;
                    let mut s = reader.into_inner();
                    let _ = s
                        .write_all(
                            b"{\"status\":\"ok\",\"data\":{\"state\":\"exited\",\"exit_code\":0,\
                              \"signal\":null,\"output\":\"hi\\n\",\"truncated\":false,\
                              \"duration_ms\":12}}\n",
                        )
                        .await;
                });
            }
        });
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::ORIGIN,
            state.origin.parent_origin.parse().unwrap(),
        );
        headers.insert("x-kb-intent", "terminal".parse().unwrap());
        let resp = exec(
            State(state.clone()),
            Extension(Identity {
                user: "u".to_string(),
                source: crate::middleware::IdentitySource::Loopback,
            }),
            headers,
            Path(TERM.to_string()),
            Bytes::from_static(br#"{"command":"echo hi","shell":"sh"}"#),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(dials.load(Ordering::SeqCst), 1);
        assert_eq!(state.terminals.operator_input.last(TERM), None);
    }
}
