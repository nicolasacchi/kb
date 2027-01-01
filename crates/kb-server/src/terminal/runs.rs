//! The commands of an answer, run in a small terminal of their own (RUNS): what
//! passes between the page and the daemon. The contract in words is
//! `docs/kb-term.md` "Running the commands of an answer".
//!
//! Only the shapes are here; the routes are `runs_routes` and the terminal itself
//! `runs_ws`. The shapes are `kb-term`'s (`wire/runs.rs`), kept in step by the
//! files in `crates/kb-term/tests/golden-runs`. A state that a newer runner may
//! add is kept as it is, so it reaches the page instead of failing here.
//!
//! A command and what it wrote are [`Hidden`]. An error of serde quotes its
//! input: the routes answer their own sentence and never log or forward one.

use serde::{Deserialize, Serialize};

use super::browser::Hidden;
use super::exec::{check_command, is_refused_char};
use super::wire::{ExecShell, Look};

/// Sockets of small terminals of the whole daemon at the same time.
pub const MAX_RUN_SOCKETS: usize = 12;
/// The largest body of a start and of a go on: 32 KiB of commands, escaped.
pub const MAX_STEPS_BODY_BYTES: usize = 80 * 1024;
/// The largest body of a lookup of names.
pub const MAX_NAMES_BODY_BYTES: usize = 8 * 1024;
/// The largest body of the other `POST`s.
pub const MAX_BODY_BYTES: usize = 1024;

/// Commands of one run.
pub const MAX_STEPS: usize = 20;
/// Bytes of all of them together.
pub const MAX_TEXT_BYTES: usize = 32 * 1024;
/// Names in one lookup.
pub const MAX_NAMES: usize = 64;
/// Characters of one name.
const MAX_NAME_CHARS: usize = 64;
/// Characters of the key of a block.
const MAX_BLOCK_CHARS: usize = 120;
/// Bytes of the result for the agent: with a line around it a message stays
/// under 8 KB.
pub const MAX_RESULT_BYTES: usize = 7 * 1024;
/// The size of a grid, as the runner takes it.
const COLS: std::ops::RangeInclusive<u16> = 20..=500;
const ROWS: std::ops::RangeInclusive<u16> = 5..=200;

// The answer of `POST /api/terms/{id}/runs/programs`: for each name of the
// question, in its order, whether there is such a program. (Plain comments: ts-rs
// would copy doc comments into the generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermRunPrograms {
    pub found: Vec<bool>,
}

// One command of a run. `code` is the number it ended with, `signal` the signal
// that ended the shell in it. Times are unix milliseconds.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermRunStep {
    #[cfg_attr(feature = "ts-export", ts(type = "string"))]
    pub text: Hidden,
    #[cfg_attr(
        feature = "ts-export",
        ts(type = "\"waiting\" | \"running\" | \"done\" | \"failed\" | \"stopped\"")
    )]
    pub state: String,
    pub code: Option<i32>,
    pub signal: Option<i32>,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub started_at: Option<u64>,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub ended_at: Option<u64>,
}

// One run. `block` is the key the page gave. `go_on` is the number of the command
// that failed while its shell still waits; null: it can only be started again.
// `password`: the command waits for something typed that it does not show.
// `still_running`: it was stopped and a program of it would not end.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermRun {
    pub run: String,
    pub term: String,
    pub block: String,
    #[cfg_attr(feature = "ts-export", ts(type = "\"sh\" | \"bash\" | \"zsh\""))]
    pub shell: String,
    pub script: bool,
    pub cwd: String,
    pub steps: Vec<TermRunStep>,
    #[cfg_attr(
        feature = "ts-export",
        ts(type = "\"running\" | \"failed\" | \"done\" | \"stopped\" | \"lost\"")
    )]
    pub state: String,
    pub go_on: Option<u32>,
    pub password: bool,
    pub still_running: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub started_at: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub ended_at: Option<u64>,
}

// The answer of `GET /api/terms/{id}/runs`, the oldest first. `elsewhere`: the
// other terminals with a command at work.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermRuns {
    pub runs: Vec<TermRun>,
    pub elsewhere: Vec<String>,
}

// The body of `POST /api/terms/{id}/runs`. `steps` are the exact texts the person
// confirmed. `script`: one step, which may have more than one line.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermRunStart {
    pub block: String,
    #[cfg_attr(feature = "ts-export", ts(type = "\"sh\" | \"bash\" | \"zsh\""))]
    pub shell: ExecShell,
    pub script: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "Array<string>"))]
    pub steps: Vec<Hidden>,
    pub cols: u16,
    pub rows: u16,
    #[cfg_attr(feature = "ts-export", ts(type = "\"light\" | \"dark\" | null"))]
    pub look: Option<Look>,
}

// The body of `POST .../runs/{run}/go`: the number of the first command to run,
// and the texts of that one and of all after it, as the person confirmed them.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermRunGo {
    pub from: u32,
    #[cfg_attr(feature = "ts-export", ts(type = "Array<string>"))]
    pub steps: Vec<Hidden>,
}

// The body of `POST .../runs/{run}/size`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermRunSize {
    pub cols: u16,
    pub rows: u16,
}

// The answer of `GET .../runs/{run}/text`: the end of the output, its secrets
// left out. `cut`: there was more before it.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermRunText {
    #[cfg_attr(feature = "ts-export", ts(type = "string"))]
    pub text: Hidden,
    pub cut: bool,
}

// The answer of `POST .../runs/{run}/close`. False: a program of it would not
// end, and it stays in the list.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermRunClosed {
    pub closed: bool,
}

/// `urn:kb:errors:terminal-runner-too-old`: the runner has no `run_*` op (409).
pub const ERR_RUNS_TOO_OLD: (&str, &str) = (
    "urn:kb:errors:terminal-runner-too-old",
    "kb-term on this machine needs an update to run commands here.",
);

/// The refusals of the runner: its code and the problem type, always a 409. The
/// sentence is the runner's own, one of a fixed list, and is passed on.
pub const REFUSALS: [(&str, &str); 8] = [
    ("run-no-shell", "urn:kb:errors:terminal-run-no-shell"),
    ("run-syntax", "urn:kb:errors:terminal-run-syntax"),
    ("run-too-many", "urn:kb:errors:terminal-run-too-many"),
    (
        "run-too-many-open",
        "urn:kb:errors:terminal-run-too-many-open",
    ),
    ("run-tap-too-old", "urn:kb:errors:terminal-run-tap-too-old"),
    ("run-shell-gone", "urn:kb:errors:terminal-run-shell-gone"),
    ("run-changed", "urn:kb:errors:terminal-run-changed"),
    ("run-at-work", "urn:kb:errors:terminal-run-at-work"),
];

/// Whether `name` can be the name of a program: no path, no option, no space.
fn is_name(name: &str) -> bool {
    (1..=MAX_NAME_CHARS).contains(&name.len())
        && !name.starts_with('-')
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+@-[".contains(&b))
}

/// The body of `POST /api/terms/{id}/runs/programs`. They are words of an answer,
/// so they come in a body: a proxy writes addresses into its log. No `Debug`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermRunNames {
    pub names: Vec<String>,
}

impl TermRunNames {
    pub fn check(&self) -> Result<(), &'static str> {
        if (1..=MAX_NAMES).contains(&self.names.len()) && self.names.iter().all(|n| is_name(n)) {
            Ok(())
        } else {
            Err("`names` holds 1 to 64 names of programs, no paths")
        }
    }
}

fn is_block(block: &str) -> bool {
    (1..=MAX_BLOCK_CHARS).contains(&block.len())
        && block
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

pub fn check_size(cols: u16, rows: u16) -> Result<(), &'static str> {
    if COLS.contains(&cols) && ROWS.contains(&rows) {
        Ok(())
    } else {
        Err("a terminal has 20 to 500 columns and 5 to 200 rows")
    }
}

/// The rule of the commands, shared with the page and the runner: what the
/// person confirmed must be all there is. An error never repeats one.
fn check_steps(script: bool, steps: &[Hidden]) -> Result<(), &'static str> {
    let most = if script { 1 } else { MAX_STEPS };
    if !(1..=most).contains(&steps.len()) {
        return Err("a run has 1 to 20 commands, or one script");
    }
    if steps.iter().map(|s| s.0.len()).sum::<usize>() > MAX_TEXT_BYTES {
        return Err("the commands are longer than 32 KiB");
    }
    for Hidden(text) in steps {
        if !script {
            check_command(text)?;
        } else if text.trim().is_empty() {
            return Err("the script is empty");
        } else if text.chars().any(|c| c != '\n' && is_refused_char(c)) {
            return Err("the script holds a control or invisible character");
        }
    }
    Ok(())
}

impl TermRunStart {
    /// What the runner would refuse too, said before it is dialled.
    pub fn check(&self) -> Result<(), &'static str> {
        if !is_block(&self.block) {
            return Err("malformed run body");
        }
        check_size(self.cols, self.rows)?;
        check_steps(self.script, &self.steps)
    }
}

impl TermRunGo {
    /// As above. A script goes on as one step, so its text may have lines; that
    /// the texts are the ones of the run is the runner's to say.
    pub fn check(&self) -> Result<(), &'static str> {
        if self.from == 0 {
            return Err("malformed run body");
        }
        let lines = self.steps.len() == 1 && self.from == 1;
        check_steps(lines, &self.steps)
    }
}

impl TermRunText {
    /// The text as it may go into a message: its secrets left out, and those the
    /// cut left half of too.
    pub fn scrubbed(self) -> Self {
        let Hidden(text) = self.text;
        let mut cut = self.cut;
        let mut from = 0;
        if cut {
            if !text.contains('\n') {
                // The cut is inside this line, maybe inside a word.
                from = text.find(char::is_whitespace).unwrap_or(text.len());
            }
            let end = text.find("-----END ");
            if end.is_some_and(|end| text.find("-----BEGIN ").is_none_or(|begin| end < begin)) {
                // The rest of a key whose beginning is gone.
                let end = end.unwrap_or_default();
                from = text[end..].find('\n').map_or(text.len(), |i| end + i + 1);
            }
        }
        let clean = kb_core::session_scrub::scrub_growing(&text[from..], true);
        let mut rest = clean.as_str();
        while rest.len() > MAX_RESULT_BYTES {
            // What stands for a secret can be longer than it.
            rest = rest.split_once('\n').map_or("", |(_, after)| after);
            cut = true;
        }
        Self {
            text: Hidden(rest.to_string()),
            cut,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde::de::DeserializeOwned;

    use super::*;
    use crate::terminal::wire::RunnerRequest;

    macro_rules! golden {
        ($name:literal) => {
            include_str!(concat!("../../../kb-term/tests/golden-runs/", $name))
        };
    }

    fn round_trip<T: DeserializeOwned + Serialize>(raw: &str) -> T {
        let value: T = serde_json::from_str(raw).unwrap_or_else(|e| panic!("{raw}: {e}"));
        assert_eq!(serde_json::to_string(&value).unwrap(), raw);
        value
    }

    #[test]
    fn the_shapes_are_the_runners() {
        for raw in [
            golden!("req_programs.json"),
            golden!("req_start.json"),
            golden!("req_start_script.json"),
            golden!("req_list.json"),
            golden!("req_go.json"),
            golden!("req_stop.json"),
            golden!("req_close.json"),
            golden!("req_size.json"),
            golden!("req_text.json"),
            golden!("req_stream.json"),
        ] {
            round_trip::<RunnerRequest>(raw);
        }
        for raw in [
            golden!("run_running.json"),
            golden!("run_password.json"),
            golden!("run_failed.json"),
            golden!("run_done.json"),
            golden!("run_stopped.json"),
            golden!("run_still_running.json"),
            golden!("run_lost.json"),
        ] {
            round_trip::<TermRun>(raw);
        }
        round_trip::<TermRuns>(golden!("runs.json"));
        round_trip::<TermRunPrograms>(golden!("programs_data.json"));
        round_trip::<TermRunText>(golden!("text_data.json"));
        round_trip::<TermRunClosed>(golden!("close_data.json"));
    }

    #[test]
    fn every_refusal_of_the_runner_has_a_problem_type() {
        let runner: Vec<serde_json::Value> =
            serde_json::from_str(golden!("refusals.json")).unwrap();
        let codes: Vec<_> = runner.iter().map(|r| r["code"].as_str().unwrap()).collect();
        let known: Vec<_> = REFUSALS.iter().map(|(code, _)| *code).collect();
        assert_eq!(known, codes);
        for (code, urn) in REFUSALS {
            assert_eq!(urn, format!("urn:kb:errors:terminal-{code}"));
        }
    }

    fn steps(texts: &[&str]) -> Vec<Hidden> {
        texts.iter().map(|t| Hidden((*t).to_string())).collect()
    }

    #[test]
    fn a_command_is_one_line_and_only_a_script_has_more() {
        assert!(check_steps(false, &steps(&["cd web", "npm run lint"])).is_ok());
        assert!(check_steps(true, &steps(&["cat <<'E'\n\ta\n\nE"])).is_ok());
        for (script, bad) in [
            (false, vec![]),
            (false, vec!["a\nb"]),
            (false, vec!["ls", " "]),
            (false, vec!["ls \u{202e}x"]),
            (true, vec!["ls\r\nid"]),
            (true, vec!["ls \u{200b}\nid"]),
            (true, vec!["a", "b"]),
            (false, vec!["a"; MAX_STEPS + 1]),
        ] {
            assert!(check_steps(script, &steps(&bad)).is_err(), "{bad:?}");
        }
        let long = "a".repeat(MAX_TEXT_BYTES + 1);
        assert!(check_steps(true, &steps(&[&long])).is_err());
        assert!(check_steps(true, &steps(&[&long[1..]])).is_ok());
    }

    #[test]
    fn a_name_is_no_path_and_no_option() {
        let check = |names: &[&str]| {
            let names = names.iter().map(ToString::to_string).collect();
            TermRunNames { names }.check()
        };
        assert!(check(&["npm", "g++", "["]).is_ok());
        assert!(check(&[]).is_err() && check(&["a"; MAX_NAMES + 1]).is_err());
        for bad in ["", "/bin/sh", "../sh", "-x", "a b", "a;b", ".."] {
            assert!(check(&["npm", bad]).is_err(), "{bad}");
        }
    }

    fn scrub(text: &str, cut: bool) -> TermRunText {
        let text = Hidden(text.to_string());
        TermRunText { text, cut }.scrubbed()
    }

    #[test]
    fn the_text_for_the_agent_holds_no_secret_not_even_the_rest_of_one() {
        let token = format!("ghp_{}", "a1B2".repeat(9));
        let clean = scrub(&format!("ok\ntoken {token}\nend"), false);
        assert!(!clean.text.0.contains(&token) && clean.text.0.ends_with("\nend"));
        assert!(!clean.cut);
        assert_eq!(scrub("a\nb", true).text.0, "a\nb");
        // The beginning of the key was cut away, or its end is not there.
        let rest = "Zm9vYmFy\n-----END PRIVATE KEY-----\nend";
        assert_eq!(scrub(rest, true).text.0, "end");
        let open = "start\n-----BEGIN PRIVATE KEY-----\nZm9vYmFy";
        assert!(!scrub(open, false).text.0.contains("Zm9v"));
        // One long line, cut inside a word.
        assert_eq!(scrub("B2a1B2 end", true).text.0.trim(), "end");
    }

    #[test]
    fn what_stands_for_a_secret_never_makes_the_text_too_long() {
        let line = "password=hunter2hunter2\n";
        let all = line.repeat(MAX_RESULT_BYTES / line.len());
        let clean = scrub(&all, false);
        assert!(!clean.text.0.contains("hunter2"));
        assert!(clean.text.0.len() <= MAX_RESULT_BYTES);
    }

    #[test]
    fn no_command_and_no_output_is_in_a_formatted_value() {
        let start: TermRunStart = serde_json::from_str(
            r#"{"block":"b","shell":"sh","script":false,"steps":["canary"],"cols":80,"rows":20}"#,
        )
        .unwrap();
        let run: TermRun = serde_json::from_str(golden!("run_failed.json")).unwrap();
        let shown = format!("{start:?} {run:?} {:?}", scrub("canary", false));
        assert!(!shown.contains("canary"), "{shown}");
        assert!(!shown.contains("npm run lint"), "{shown}");
    }
}
