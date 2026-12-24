//! SEC-K2 — [`user_git`]: the ONE way this daemon starts `git` on a
//! repository the operator configured.
//!
//! A repository's own configuration can name programs: a hooks directory
//! (`core.hooksPath`, which may point INTO the tree and so at whatever a
//! checked-out branch contains), a filesystem monitor, an external diff
//! command, a text-conversion filter, a signature checker. Browsing a
//! repository must not run any of them. Every call here therefore turns
//! them off on the command line, where no configuration file can turn them
//! back on, and never prompts or takes an optional lock.
//!
//! The environment is otherwise the daemon's own: a fetch still needs the
//! operator's ssh agent and credential helper. Calls that carry a
//! credential of kb's own go through `review_store::StoreGit`, which clears
//! the environment as well.
//!
//! Two things are deliberately left alone, because git gives no way to turn
//! them off without naming each one, and because only the operator's own
//! configuration can define the command behind them: merge drivers and
//! clean/smudge filters (a checkout of a repository that uses a
//! large-file filter needs them). `git range-diff` starts its own `git log`
//! and does not pass it `--no-textconv`.
//!
//! What it returns is not a `Command` but a [`GitCommand`], whose only ways to
//! run go through [`crate::exec`]: no call can forget the limits.

use crate::exec::{self, Cost};
use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

/// `-c` settings of every call. `log.showSignature` runs the configured
/// signature program once per commit and mixes its text into the output.
const NO_REPO_PROGRAMS: &[&str] = &[
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "log.showSignature=false",
];

/// One `git` call that has not started yet.
pub(crate) struct GitCommand {
    cmd: Command,
    subcommand: String,
    cost: Cost,
    whole_history: bool,
    time: Option<Duration>,
    stdin: Option<Vec<u8>>,
}

impl GitCommand {
    pub(crate) fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.cmd.arg(arg);
        self
    }

    pub(crate) fn env(mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> Self {
        self.cmd.env(key, value);
        self
    }

    pub(crate) fn envs<K, V>(mut self, vars: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        self.cmd.envs(vars);
        self
    }

    /// Bytes for git to read instead of an empty input.
    pub(crate) fn stdin(mut self, bytes: Vec<u8>) -> Self {
        self.stdin = Some(bytes);
        self
    }

    /// These arguments make a normally expensive subcommand read one object
    /// or one file (see [`Cost::Cheap`]).
    pub(crate) fn cheap(mut self) -> Self {
        self.cost = Cost::Cheap;
        self
    }

    /// A walk over all commits of a time window or of the repository, which
    /// runs as background work whoever asked for it.
    pub(crate) fn whole_history(mut self) -> Self {
        self.whole_history = true;
        self
    }

    /// A time limit of this call's own, for a call that waits on a network.
    pub(crate) fn time(mut self, limit: Duration) -> Self {
        self.time = Some(limit);
        self
    }

    /// Run it to the end. An error is git that could not start, or a limit
    /// that was reached: then it carries an [`exec::Stopped`].
    pub(crate) fn output(mut self) -> std::io::Result<Output> {
        exec::run(
            &mut self.cmd,
            exec::Job {
                subcommand: &self.subcommand,
                cost: self.cost,
                whole_history: self.whole_history,
                time: self.time,
                stdin: self.stdin,
            },
        )
    }

    /// [`Self::output`] for a call whose exit code is the whole answer.
    pub(crate) fn succeeds(self) -> std::io::Result<bool> {
        self.output().map(|out| out.status.success())
    }
}

/// What a subcommand costs with ordinary arguments. An unknown one counts as
/// expensive.
fn cost_of(subcommand: &str) -> Cost {
    match subcommand {
        "cat-file" | "config" | "for-each-ref" | "ls-tree" | "merge-base" | "rev-parse"
        | "show-ref" => Cost::Cheap,
        "checkout" | "fetch" | "switch" | "update-ref" | "worktree" => Cost::Write,
        _ => Cost::Heavy,
    }
}

/// `git -C <root> <args>` with the protections in the module doc. `args`
/// starts with any global options, then the subcommand.
pub(crate) fn user_git<I, S>(root: &Path, args: I) -> GitCommand
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut subcommand = String::new();
    let mut cost = Cost::Heavy;
    let mut cmd = Command::new("git");
    for setting in NO_REPO_PROGRAMS {
        cmd.arg("-c").arg(setting);
    }
    cmd.arg("-C")
        .arg(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let arg: &OsStr = arg.as_ref();
        cmd.arg(arg);
        match arg.to_str() {
            // `-c name=value`: the value is not the subcommand.
            Some("-c") => {
                if let Some(value) = args.next() {
                    cmd.arg(value);
                }
            }
            Some(global) if global.starts_with("--") => {}
            Some(name) => {
                cmd.args(content_guards(name));
                subcommand = name.to_string();
                cost = cost_of(name);
                break;
            }
            None => break,
        }
    }
    let mut args = args.peekable();
    let lists = args.peek().is_some_and(|next| {
        let next: &OsStr = next.as_ref();
        next == "list"
    });
    if subcommand == "worktree" && lists {
        cost = Cost::Cheap;
    }
    cmd.args(args);
    GitCommand {
        cmd,
        subcommand,
        cost,
        whole_history: false,
        time: None,
        stdin: None,
    }
}

/// Options that stop a content-printing subcommand from running a diff
/// driver's program.
fn content_guards(subcommand: &str) -> &'static [&'static str] {
    match subcommand {
        "diff" | "diff-tree" | "log" | "show" => &["--no-ext-diff", "--no-textconv"],
        "blame" => &["--no-textconv"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(args: &[&str]) -> Vec<String> {
        user_git(Path::new("/repo"), args)
            .cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn every_call_turns_repository_programs_off_before_the_subcommand() {
        assert_eq!(
            argv(&["status", "--porcelain"]),
            [
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "log.showSignature=false",
                "-C",
                "/repo",
                "status",
                "--porcelain"
            ]
        );
    }

    #[test]
    fn a_content_subcommand_is_found_behind_global_options() {
        let tail = |args: &[&str]| argv(args).split_off(8);
        assert_eq!(
            tail(&["-c", "core.quotepath=false", "diff", "a", "b"]),
            [
                "-c",
                "core.quotepath=false",
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "a",
                "b"
            ]
        );
        assert_eq!(
            tail(&["--literal-pathspecs", "show", "HEAD:f"]),
            [
                "--literal-pathspecs",
                "show",
                "--no-ext-diff",
                "--no-textconv",
                "HEAD:f"
            ]
        );
        assert_eq!(tail(&["blame", "f"]), ["blame", "--no-textconv", "f"]);
        assert_eq!(tail(&["rev-parse", "HEAD"]), ["rev-parse", "HEAD"]);
    }

    /// A call that writes must never be judged a read: a read is killed when
    /// its request goes away.
    #[test]
    fn the_cost_is_read_off_the_subcommand_behind_global_options() {
        let cost = |args: &[&str]| user_git(Path::new("/repo"), args).cost;
        assert_eq!(cost(&["-c", "a=b", "rev-parse", "HEAD"]), Cost::Cheap);
        assert_eq!(cost(&["--literal-pathspecs", "log"]), Cost::Heavy);
        assert_eq!(cost(&["a-new-subcommand"]), Cost::Heavy);
        assert_eq!(cost(&["worktree", "list", "--porcelain"]), Cost::Cheap);
        for writes in [
            &["checkout", "main"][..],
            &["switch", "main"],
            &["update-ref", "--stdin"],
            &["fetch", "origin"],
            &["worktree", "add", "--", "list"],
        ] {
            assert_eq!(cost(writes), Cost::Write, "{writes:?}");
        }
    }
}
