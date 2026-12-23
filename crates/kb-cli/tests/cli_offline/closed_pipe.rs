//! A reader that closes the pipe early (`kb tools | head -1`) is a normal end
//! for every verb (`kb_core::stdio`): no panic text, the verb's own exit code,
//! and nothing it still had to do is skipped.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Nothing listens here.
const DEAD: &str = "http://127.0.0.1:1";

/// The write end of a pipe whose reader is already gone: every write fails,
/// with no race against how fast the child prints.
fn closed() -> Stdio {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    writer.into()
}

fn kb(home: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kb"));
    cmd.env("KB_HOME", home)
        .env_remove("KB_STATE_DIR")
        .env_remove("KB_CONFIG_DIR")
        .env_remove("KB_CACHE_DIR")
        .args(args)
        .stdin(Stdio::null())
        .stdout(closed())
        .stderr(Stdio::piped());
    cmd
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// Wait for a verb that would otherwise never end.
fn ends(mut cmd: Command) -> Output {
    let mut child = cmd.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            child.kill().unwrap();
            let out = child.wait_with_output().unwrap();
            panic!("{cmd:?} outlived its reader: {}", stderr(&out));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    child.wait_with_output().unwrap()
}

#[test]
fn a_verb_ends_normally_when_its_reader_is_gone() {
    let tmp = tempfile::tempdir().unwrap();
    for args in [
        &["tools"][..],
        &["tools", "--core"],
        &["version", "--json"],
        &["model", "list"],
        &["status", "--daemon", DEAD],
        &["status", "--json", "--daemon", DEAD],
        &["--help"],
    ] {
        let out = kb(tmp.path(), args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {:?}", out.status);
        assert_eq!(stderr(&out), "", "{args:?}");
    }
}

#[test]
fn a_failed_check_keeps_its_exit_code() {
    let tmp = tempfile::tempdir().unwrap();
    let out = kb(tmp.path(), &["daemon", "doctor", "--endpoint", DEAD])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(!stderr(&out).contains("panicked"), "{}", stderr(&out));
}

/// `reset` lists what it will remove, then removes it: the closed pipe must
/// not cut it in between.
#[test]
fn a_verb_that_prints_before_it_writes_still_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = tmp.path().join("kb.toml");
    std::fs::write(
        &cfg,
        format!(
            "[daemon]\nname = \"pipe\"\n\n[server]\naddr = \"127.0.0.1:1\"\n\n[kb.smoke]\npath = \"{}\"\n",
            tmp.path().display()
        ),
    )
    .unwrap();
    let lance = tmp.path().join("state/pipe/smoke/lance");
    std::fs::create_dir_all(&lance).unwrap();
    let args = [
        "--config",
        cfg.to_str().unwrap(),
        "reset",
        "--kb",
        "smoke",
        "--yes",
    ];
    let out = kb(tmp.path(), &args).output().unwrap();
    assert!(out.status.success(), "{:?} {}", out.status, stderr(&out));
    assert_eq!(stderr(&out), "");
    assert!(!lance.exists(), "reset was cut short");
}

#[test]
fn a_filter_with_large_output_ends_normally() {
    let tmp = tempfile::tempdir().unwrap();
    let mut child = kb(tmp.path(), &["sessions", "scrub"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let line = "{\"type\":\"user\",\"text\":\"plain\"}\n";
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(line.repeat(50_000).as_bytes()).unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{:?} {}", out.status, stderr(&out));
    assert_eq!(stderr(&out), "");
}

/// Dropping the output must not turn a follower into a process nobody reads.
#[test]
fn a_verb_that_follows_a_stream_stops_without_a_reader() {
    let tmp = tempfile::tempdir().unwrap();
    for args in [
        &["events", "--follow", "--daemon", DEAD][..],
        &["push", "--daemon", DEAD],
        &["status", "--watch", "1", "--daemon", DEAD],
        &["daemon", "doctor", "--watch", "1", "--endpoint", DEAD],
    ] {
        let out = ends(kb(tmp.path(), args));
        assert!(out.status.success(), "{args:?}: {:?}", out.status);
        assert!(!stderr(&out).contains("panicked"), "{args:?}");
    }
}

/// The stub ends every event stream at once, so this follower only ever has
/// reconnect notes to print, and `2>&1 | head -1` drops those too.
#[test]
fn a_follower_with_nothing_to_print_stops_without_a_reader() {
    let tmp = tempfile::tempdir().unwrap();
    let stub = crate::status::spawn_stats_stub(None);
    let mut cmd = kb(tmp.path(), &["dispatch", "watch", "--daemon", &stub]);
    cmd.stderr(closed());
    let out = ends(cmd);
    assert!(out.status.success(), "{:?}", out.status);
}

#[test]
fn a_closed_stderr_is_no_panic_either() {
    let tmp = tempfile::tempdir().unwrap();
    // The follower reports each failed connect on stderr.
    let mut cmd = kb(tmp.path(), &["events", "--follow", "--daemon", DEAD]);
    cmd.stderr(closed());
    let out = ends(cmd);
    assert!(out.status.success(), "{:?}", out.status);
}
