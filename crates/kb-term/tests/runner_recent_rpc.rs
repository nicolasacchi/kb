//! The runner's `fs_recent` RPC arm (FILERECENT) over a real `runner.sock`
//! with a script standing in for tmux: the root is the `@kb_cwd` value,
//! `since` is `@kb_started`, and an absent start time answers `not-found`.

#[path = "common/write_script.rs"]
mod write_script;
use write_script::write_script;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kb_term::runner::supervisor::DirectSupervisor;
use kb_term::runner::{Runner, RunnerConfig};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const ID: &str = "abcd1234";
const DEADLINE: Duration = Duration::from_secs(10);
const STARTED: i64 = 1_700_000_000;

struct Served {
    _tmp: tempfile::TempDir,
    sock: PathBuf,
    shutdown: tokio::sync::broadcast::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}

fn set_mtime(p: &Path, secs: i64) {
    use std::os::unix::ffi::OsStrExt;
    let ts = libc::timespec {
        tv_sec: secs as libc::time_t,
        tv_nsec: 0,
    };
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
    // SAFETY: valid NUL-terminated path and two timespecs.
    let rc = unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), [ts, ts].as_ptr(), 0) };
    assert_eq!(rc, 0);
}

async fn serve(started: Option<i64>) -> Served {
    let tmp = tempfile::tempdir().unwrap();
    let run_dir = tmp.path().join("run");
    let sessions = run_dir.join("s");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(sessions.join(format!("{ID}.sock")), b"").unwrap();
    let cwd = tmp.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::write(cwd.join("old.txt"), b"old").unwrap();
    set_mtime(&cwd.join("old.txt"), STARTED - 1000);
    std::fs::write(cwd.join("new.txt"), b"new").unwrap();
    set_mtime(&cwd.join("new.txt"), STARTED + 1000);
    let started_arm = match started {
        Some(s) => format!("elif [ \"$last\" = \"@kb_started\" ]; then echo {s};"),
        None => String::new(),
    };
    let script = tmp.path().join("fake-tmux.sh");
    write_script(
        &script,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do last=\"$a\"; done\nif [ \"$last\" = \"@kb_cwd\" ]; then printf '%s\\n' '{}'; {started_arm} fi\nexit 0\n",
            cwd.display()
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let sock_dir = run_dir.join("runner");
    std::fs::create_dir_all(&sock_dir).unwrap();
    let sock = sock_dir.join("runner.sock");
    let cfg = RunnerConfig::test_config(
        run_dir,
        script.to_string_lossy().into_owned(),
        tmp.path().join("conf"),
    );
    let runner: Arc<Runner<DirectSupervisor>> = Arc::new(Runner::direct(cfg));
    let listener = kb_term::runner::server::bind_runner_socket(&sock).unwrap();
    let (shutdown, rx) = tokio::sync::broadcast::channel::<()>(1);
    let sock_for_task = sock.clone();
    let task = tokio::spawn(async move {
        let _ = kb_term::runner::server::serve(runner, listener, sock_for_task, rx).await;
    });
    Served {
        _tmp: tmp,
        sock,
        shutdown,
        task,
    }
}

async fn recent(sock: &Path) -> serde_json::Value {
    let stream = UnixStream::connect(sock).await.unwrap();
    let (rd, mut wr) = stream.into_split();
    let mut rd = BufReader::new(rd);
    wr.write_all(format!("{{\"v\":1,\"op\":\"fs_recent\",\"id\":\"{ID}\"}}\n").as_bytes())
        .await
        .unwrap();
    let mut line = String::new();
    tokio::time::timeout(DEADLINE, rd.read_line(&mut line))
        .await
        .expect("reply deadline")
        .unwrap();
    serde_json::from_str(line.trim()).unwrap()
}

#[tokio::test]
async fn fs_recent_walks_the_cwd_since_the_recorded_start() {
    let s = serve(Some(STARTED)).await;
    let reply = recent(&s.sock).await;
    assert_eq!(reply["status"], "ok", "reply: {reply}");
    assert_eq!(reply["data"]["since_unix"], STARTED);
    let names: Vec<_> = reply["data"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, vec!["new.txt"], "reply: {reply}");
    let _ = s.shutdown.send(());
    let _ = tokio::time::timeout(DEADLINE, s.task).await;
}

#[tokio::test]
async fn fs_recent_without_a_recorded_start_is_not_found() {
    let s = serve(None).await;
    let reply = recent(&s.sock).await;
    assert_eq!(reply["status"], "err", "reply: {reply}");
    assert_eq!(reply["code"], "not-found", "reply: {reply}");
    assert!(
        reply.to_string().contains("no start time recorded"),
        "reply: {reply}"
    );
    let _ = s.shutdown.send(());
    let _ = tokio::time::timeout(DEADLINE, s.task).await;
}
