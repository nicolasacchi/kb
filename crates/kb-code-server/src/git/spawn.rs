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

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

/// `-c` settings of every call. `log.showSignature` runs the configured
/// signature program once per commit and mixes its text into the output.
const NO_REPO_PROGRAMS: &[&str] = &[
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "log.showSignature=false",
];

/// `git -C <root> <args>` with the protections in the module doc. `args`
/// starts with any global options, then the subcommand.
pub(crate) fn user_git<I, S>(root: &Path, args: I) -> Command
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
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
            Some(subcommand) => {
                cmd.args(content_guards(subcommand));
                break;
            }
            None => break,
        }
    }
    cmd.args(args);
    cmd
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
}
