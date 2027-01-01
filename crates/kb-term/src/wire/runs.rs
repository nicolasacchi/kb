//! RUNS: the commands of an answer, run by the person in a small terminal of
//! their own.
//!
//! The contract in words is `docs/kb-term.md` "Running the commands of an
//! answer". This module is only its shapes: the data of the `run_*` ops of
//! [`Request`](super::Request), the refusals and the limits. kb-server passes
//! the JSON on as it is, so the page reads the same shapes.
//!
//! A command and what it wrote are [`Hidden`]: no formatted value shows them. An
//! error of serde quotes its input, so nobody logs or forwards one of a `run_*`
//! request.

use serde::{Deserialize, Serialize};

use super::{ExecShell, Hidden};

/// The capability a runner lists on `ping` when it has the `run_*` ops.
pub const RUNS_CAPABILITY: &str = "runs";

/// Commands of one run.
pub const RUN_STEPS_MAX: usize = 20;
/// Bytes of one command line.
pub const RUN_LINE_MAX_BYTES: usize = 2000;
/// Bytes of a script, and of all the commands of a run together.
pub const RUN_TEXT_MAX_BYTES: usize = 32 * 1024;
/// Runs with a command at work, on one runner.
pub const RUNS_LIVE_MAX: usize = 3;
/// Runs that are open, the finished ones too, on one runner.
pub const RUNS_OPEN_MAX: usize = 12;
/// A finished run closes by itself after so long.
pub const RUN_KEEP_SECS: u64 = 24 * 3600;
/// Names in one `run_programs`.
pub const RUN_NAMES_MAX: usize = 64;
/// Characters of one such name.
pub const RUN_NAME_MAX_CHARS: usize = 64;
/// Characters of the key a page gives a block.
pub const RUN_BLOCK_MAX_CHARS: usize = 120;
/// Lines of the result that can be given to the agent.
pub const RUN_RESULT_LINES: usize = 200;
/// Bytes of it: with a line around it a message stays under 8 KB.
pub const RUN_RESULT_MAX_BYTES: usize = 7 * 1024;

/// Whether `name` can be the name of a program: no path, no option, no space.
pub fn is_run_name(name: &str) -> bool {
    (1..=RUN_NAME_MAX_CHARS).contains(&name.len())
        && !name.starts_with('-')
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+@-[".contains(&b))
}

/// Whether `block` can be the key of a block: the page makes it and only the
/// page reads it.
pub fn is_run_block(block: &str) -> bool {
    (1..=RUN_BLOCK_MAX_CHARS).contains(&block.len())
        && block
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

/// How a run is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunState {
    /// A command is at work.
    Running,
    /// A command failed and the ones after it did not start.
    Failed,
    /// Every command ended well.
    Done,
    /// It was stopped, or its shell ended before the last command.
    Stopped,
    /// Its terminal is gone, and the output with it.
    Lost,
}

/// How one command of a run is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunStepState {
    /// It has not started.
    Waiting,
    /// It is at work.
    Running,
    /// It ended with 0.
    Done,
    /// It ended with another number, or by a signal.
    Failed,
    /// It was stopped.
    Stopped,
}

/// One command of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStep {
    /// Its exact text.
    pub text: Hidden,
    /// How it is.
    pub state: RunStepState,
    /// The number it ended with.
    pub code: Option<i32>,
    /// The signal that ended the shell while it was at work.
    pub signal: Option<i32>,
    /// When it started, unix milliseconds.
    pub started_at: Option<u64>,
    /// When it ended.
    pub ended_at: Option<u64>,
}

/// One run. The answer of every op that starts or changes one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunData {
    /// Its id.
    pub run: String,
    /// The terminal under whose answer it stands.
    pub term: String,
    /// The key of the block, as the page gave it.
    pub block: String,
    /// The shell.
    pub shell: ExecShell,
    /// Whether it is one script and not a list of command lines.
    pub script: bool,
    /// The folder it started in.
    pub cwd: String,
    /// The commands, in order.
    pub steps: Vec<RunStep>,
    /// How it is.
    pub state: RunState,
    /// The number of the command that failed, when its shell still waits: the
    /// run can go on from that one or a later one, with its folder and its
    /// variables. Absent: it can only be started again.
    pub go_on: Option<u32>,
    /// Whether the command at work waits for something typed that it does not
    /// show, as a password is.
    pub password: bool,
    /// It was stopped, but a program of it would not end.
    pub still_running: bool,
    /// When it started, unix milliseconds.
    pub started_at: u64,
    /// When it ended or failed.
    pub ended_at: Option<u64>,
}

/// The answer of `run_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunsData {
    /// The runs of the terminal, the oldest first.
    pub runs: Vec<RunData>,
    /// Other terminals with a command at work: they count against
    /// [`RUNS_LIVE_MAX`].
    pub elsewhere: Vec<String>,
}

/// The answer of `run_programs`: one word for each name, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunProgramsData {
    /// Whether there is such a program on the PATH of a run.
    pub found: Vec<bool>,
}

/// The answer of `run_text`: the end of what the terminal shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunTextData {
    /// At most [`RUN_RESULT_LINES`] lines and [`RUN_RESULT_MAX_BYTES`].
    pub text: Hidden,
    /// Whether there was more before it.
    pub cut: bool,
}

/// The answer of `run_close`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunCloseData {
    /// False when a program of it would not end: it stays in the list.
    pub closed: bool,
}

/// Why the runner did not do what a `run_*` op asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunRefusal {
    /// The shell is not on this machine.
    NoShell,
    /// The shell cannot read the command with this number.
    Syntax(u32),
    /// [`RUNS_LIVE_MAX`] are at work.
    TooMany,
    /// [`RUNS_OPEN_MAX`] are open.
    TooManyOpen,
    /// The installed tap does not know this kind of terminal.
    TapTooOld,
    /// The shell that failed is gone.
    ShellGone,
    /// What was confirmed is not what the run would do.
    Changed,
    /// A command is at work.
    AtWork,
}

impl RunRefusal {
    /// Every refusal, in the order of `tests/golden-runs/refusals.json`.
    pub const ALL: [RunRefusal; 8] = [
        RunRefusal::NoShell,
        RunRefusal::Syntax(2),
        RunRefusal::TooMany,
        RunRefusal::TooManyOpen,
        RunRefusal::TapTooOld,
        RunRefusal::ShellGone,
        RunRefusal::Changed,
        RunRefusal::AtWork,
    ];

    /// The `code` on the wire.
    pub fn code(self) -> &'static str {
        match self {
            RunRefusal::NoShell => "run-no-shell",
            RunRefusal::Syntax(_) => "run-syntax",
            RunRefusal::TooMany => "run-too-many",
            RunRefusal::TooManyOpen => "run-too-many-open",
            RunRefusal::TapTooOld => "run-tap-too-old",
            RunRefusal::ShellGone => "run-shell-gone",
            RunRefusal::Changed => "run-changed",
            RunRefusal::AtWork => "run-at-work",
        }
    }

    /// What the person reads.
    pub fn sentence(self) -> String {
        match self {
            RunRefusal::NoShell => "This shell is not on this machine.".to_string(),
            RunRefusal::Syntax(n) => {
                format!("Command {n} is not complete or has a mistake in it. Nothing was started.")
            }
            RunRefusal::TooMany => format!(
                "{RUNS_LIVE_MAX} commands are running already. Stop one, or wait until it ends."
            ),
            RunRefusal::TooManyOpen => {
                "Too many small terminals are open. Close one first.".to_string()
            }
            RunRefusal::TapTooOld => {
                "kb-tap on this machine needs an update to run commands here.".to_string()
            }
            RunRefusal::ShellGone => {
                "The shell has ended, so its folder and variables are gone. Start again."
                    .to_string()
            }
            RunRefusal::Changed => {
                "The commands are not the ones that were confirmed. Look at them again.".to_string()
            }
            RunRefusal::AtWork => "A command is still running here.".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Request;
    use super::*;

    #[test]
    fn a_command_and_its_output_are_in_no_formatted_value() {
        let raw = r#"{"op":"run_start","id":"abcd1234","block":"t-1:0","shell":"bash","script":false,"steps":["echo canary"],"cols":100,"rows":24}"#;
        let req: Request = serde_json::from_str(raw).unwrap();
        let step = RunStep {
            text: Hidden("echo canary".to_string()),
            state: RunStepState::Running,
            code: None,
            signal: None,
            started_at: None,
            ended_at: None,
        };
        let text = RunTextData {
            text: Hidden("canary".to_string()),
            cut: false,
        };
        let shown = format!("{req:?} {step:?} {text:?}");
        assert!(!shown.contains("canary"), "{shown}");
        assert_eq!(serde_json::to_string(&req).unwrap(), raw);
    }

    #[test]
    fn a_name_is_a_program_and_never_a_path_or_an_option() {
        for good in ["git", "pass-cli", "python3.12", "g++", "[", "7z"] {
            assert!(is_run_name(good), "{good}");
        }
        let long = "a".repeat(RUN_NAME_MAX_CHARS + 1);
        for bad in [
            "", "-n", "..", ".", "/bin/sh", "a/b", "a b", "a;b", "$x", "è", &long,
        ] {
            assert!(!is_run_name(bad), "{bad}");
        }
        assert!(is_run_block("t-0a1b2c3d4e5f:12"));
        assert!(!is_run_block("a b") && !is_run_block(""));
    }
}
