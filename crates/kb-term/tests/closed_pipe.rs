//! A reader that closes the pipe early (`kb-term ls | head -1`) is a normal
//! end for every verb (`kb_term::stdio`): no panic text, the verb's own exit
//! code, and nothing it still had to do is skipped. The runner is a fake on a
//! private socket.

use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const KB_TERM: &str = env!("CARGO_BIN_EXE_kb-term");
const KB_TERMD: &str = env!("CARGO_BIN_EXE_kb-termd");

/// The write end of a pipe whose reader is already gone: every write fails,
/// with no race against how fast the child prints.
fn closed() -> Stdio {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    writer.into()
}

/// `exe args` with a closed stdout, away from this host's home and runner.
fn cmd(exe: &str, home: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(exe);
    cmd.env_clear()
        .env("HOME", home)
        .env("PATH", home)
        .env("KB_TERM_RUNNER_SOCK", home.join("runner/runner.sock"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(closed())
        .stderr(Stdio::piped());
    cmd
}

/// Run to the end; a verb that outlives its reader is killed and fails.
fn ends(mut cmd: Command) -> Output {
    let mut child = cmd.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            child.kill().unwrap();
            let out = child.wait_with_output().unwrap();
            panic!("{cmd:?} outlived its reader: {}", stderr(&out));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A runner that knows the session `abcd1234`, and the ops it was asked.
fn fake_runner(home: &Path) -> Arc<Mutex<Vec<String>>> {
    let sock: PathBuf = home.join("runner/runner.sock");
    std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(sock).unwrap();
    let ops = Arc::new(Mutex::new(Vec::new()));
    let seen = ops.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let mut conn = conn.unwrap();
            for line in BufReader::new(conn.try_clone().unwrap()).lines() {
                let Ok(line) = line else { break };
                let req: serde_json::Value = serde_json::from_str(&line).unwrap();
                let op = req["op"].as_str().unwrap().to_string();
                let data = match op.as_str() {
                    "list" => serde_json::json!([{"id": "abcd1234", "harness": "omp"}]),
                    "launch" => serde_json::json!({"id": "abcd1234"}),
                    "kill" => serde_json::json!({"exit_code": 0, "forced": false}),
                    _ => serde_json::json!({}),
                };
                seen.lock().unwrap().push(op);
                let reply =
                    serde_json::json!({"v": 1, "id": req["id"], "status": "ok", "data": data});
                if writeln!(conn, "{reply}").is_err() {
                    break;
                }
            }
        }
    });
    ops
}

#[test]
fn a_verb_ends_normally_when_its_reader_is_gone() {
    let tmp = tempfile::tempdir().unwrap();
    fake_runner(tmp.path());
    for (exe, args) in [
        (KB_TERM, &["ls"][..]),
        (KB_TERM, &["ls", "--json"]),
        (KB_TERM, &["new", "omp", "--no-attach"]),
        (KB_TERM, &["kill", "abcd1234"]),
        (KB_TERM, &["--help"]),
        (KB_TERM, &["--version"]),
        (KB_TERMD, &["--ops"]),
        (KB_TERMD, &["--help"]),
    ] {
        let out = ends(cmd(exe, tmp.path(), args));
        assert_eq!(stderr(&out), "", "{args:?}");
        assert!(out.status.success(), "{args:?}: {:?}", out.status);
    }
}

/// The report depends on the host, so the code is compared with a run that
/// is read to the end.
#[test]
fn doctor_keeps_its_exit_code() {
    let tmp = tempfile::tempdir().unwrap();
    for args in [&["doctor"][..], &["doctor", "--json"]] {
        let mut read = cmd(KB_TERM, tmp.path(), args);
        read.stdout(Stdio::piped());
        let want = read.output().unwrap();
        assert!(!want.stdout.is_empty(), "{args:?} printed a report");
        let got = ends(cmd(KB_TERM, tmp.path(), args));
        assert_eq!(stderr(&got), "", "{args:?}");
        assert_eq!(got.status.code(), want.status.code(), "{args:?}");
    }
}

#[test]
fn a_failure_keeps_its_exit_code_when_nobody_reads_the_reason() {
    let tmp = tempfile::tempdir().unwrap();
    for (args, code) in [
        (&["ls"][..], 3), // no runner
        (&["attach", "abcd1234"], 3),
        (&["kill", "not an id"], 2),
        (&["new", "omp", "--cols", "1"], 2),
        (&["no-such-verb"], 2),
        (&[], 2),
    ] {
        let mut c = cmd(KB_TERM, tmp.path(), args);
        c.stderr(closed());
        assert_eq!(ends(c).status.code(), Some(code), "{args:?}");
    }
}

fn termios(fd: &OwnedFd) -> (u32, u32, u32) {
    // SAFETY: `fd` is an open terminal and `t` is a plain C struct it fills.
    let t = unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        assert_eq!(libc::tcgetattr(fd.as_raw_fd(), &mut t), 0);
        t
    };
    (t.c_iflag as u32, t.c_oflag as u32, t.c_lflag as u32)
}

/// `kb-term attach X 2>&1 | head -1` while the tap is down: the attach has
/// only reconnect notes to print and nobody reads them. It must hand the
/// terminal back, close its viewer and end, not reconnect for ever.
#[test]
fn an_attach_without_a_reader_restores_the_terminal_and_ends() {
    let tmp = tempfile::tempdir().unwrap();
    let ops = fake_runner(tmp.path());
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: openpty fills two fds that nothing else owns; the null
    // pointers ask for the default name, termios and size.
    let (_master, slave) = unsafe {
        let rc = libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        assert_eq!(rc, 0);
        (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave))
    };
    let before = termios(&slave);
    let mut c = cmd(KB_TERM, tmp.path(), &["attach", "abcd1234"]);
    c.stdin(slave.try_clone().unwrap()).stderr(closed());
    let out = ends(c);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(termios(&slave), before, "the terminal is left as it was");
    assert_eq!(
        *ops.lock().unwrap(),
        ["list", "viewer_open", "viewer_close"]
    );
}
