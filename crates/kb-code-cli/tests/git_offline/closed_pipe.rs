//! A reader that closes the pipe early (`kb-code tree | head -1`) is a normal
//! end for every verb: see `kb_core::stdio`, and `kb`'s own `closed_pipe.rs`.

use crate::common::git;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The write end of a pipe whose reader is already gone.
fn closed() -> Stdio {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    writer.into()
}

fn kb_code(args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kb-code"));
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(closed())
        .stderr(Stdio::piped());
    cmd
}

#[test]
fn a_verb_ends_normally_when_its_reader_is_gone() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.email", "test@example.com"]);
    git(dir, &["config", "user.name", "Test"]);
    // Larger than a pipe buffer.
    std::fs::write(dir.join("big.txt"), "one line\n".repeat(50_000)).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "c1"]);
    let repo = dir.to_str().unwrap();
    for args in [
        &["tools"][..],
        &["tools", "--json"],
        &["refs", "--repo", repo],
        &["tree", "--repo", repo],
        &["tree", "--repo", repo, "--json"],
        &["cat", "big.txt", "--repo", repo],
    ] {
        let out = kb_code(args).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {:?} {err}", out.status);
        assert_eq!(err, "", "{args:?}");
    }
}

/// Dropping the output must not turn a follower into a process nobody reads.
/// stderr is closed as well: the reconnect notes must not panic.
#[test]
fn a_verb_that_follows_a_stream_stops_without_a_reader() {
    let mut child = kb_code(&["events", "--daemon", "http://127.0.0.1:1"])
        .stderr(closed())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "{status:?}");
            return;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("kb-code events outlived its reader");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
