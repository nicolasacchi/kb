//! `kb sessions handoff` as the pane of a new terminal runs it: the real binary,
//! a sandboxed home, and an `echo` standing in for the harness, so what it was
//! started with is on stdout.

use assert_cmd::Command;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Output;

const SID: &str = "08cb5496-12c0-498a-b5ca-5838b38116b0";

struct Host {
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

impl Host {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        for dir in ["home/.claude/sessions", "corpus", "bin", "work"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        symlink("/bin/echo", root.join("bin/claude")).unwrap();
        Self { _tmp: tmp, root }
    }

    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    /// The projects bucket of `cwd` in the sandboxed home.
    fn bucket(&self, cwd: &Path) -> PathBuf {
        let slug = kb_core::session_bundle::claude_project_slug(cwd.to_str().unwrap());
        self.root.join("home/.claude/projects").join(slug)
    }

    /// Claude Code's own file of [`SID`], started in `work`.
    fn own_file(&self) -> PathBuf {
        let dir = self.bucket(&self.work());
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{SID}.jsonl"));
        let record = serde_json::json!({
            "type": "user", "uuid": "u1", "parentUuid": null, "sessionId": SID,
            "cwd": self.work(), "timestamp": "2026-11-16T10:00:00.000Z",
            "message": {"role": "user", "content": "private words"},
        });
        std::fs::write(&path, format!("{record}\n")).unwrap();
        path
    }

    /// Exactly the line the terminal runner builds.
    fn launch(&self, sid: &str, cwd: &Path) -> Output {
        Command::cargo_bin("kb")
            .unwrap()
            .args(["sessions", "handoff", sid, "--to", "claude"])
            .args(["--transplant", "--launch", "--cwd"])
            .arg(cwd)
            .env("HOME", self.root.join("home"))
            .env("PATH", self.root.join("bin"))
            .env("KB_SESSIONS_DIR", self.root.join("corpus"))
            .env("KB_DAEMON_URL", "http://127.0.0.1:1")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("XDG_CONFIG_HOME")
            .output()
            .unwrap()
    }
}

fn stdout(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).unwrap()
}

/// One sentence on stderr, exit code 1, and nobody waited for a key.
fn sentence(out: &Output) -> String {
    let err = String::from_utf8(out.stderr.clone()).unwrap();
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert_eq!(err.lines().count(), 1, "{err}");
    assert!(!err.contains("private words"), "{err}");
    err.trim_end().to_string()
}

#[test]
fn the_same_tool_in_the_same_folder_gets_the_session_itself() {
    let host = Host::new();
    let own = host.own_file();
    let before = std::fs::read(&own).unwrap();
    let out = host.launch(SID, &host.work());
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        stdout(&out).lines().last(),
        Some(format!("-r {SID}").as_str()),
        "resumed under its own id"
    );
    let files = std::fs::read_dir(own.parent().unwrap()).unwrap().count();
    assert_eq!(files, 1, "no copy was placed");
    assert_eq!(std::fs::read(&own).unwrap(), before);
}

#[test]
fn another_folder_gets_a_copy_under_a_new_id() {
    let host = Host::new();
    host.own_file();
    let other = host.root.join("other");
    std::fs::create_dir(&other).unwrap();
    let out = host.launch(SID, &other);
    assert!(out.status.success(), "{out:?}");
    let copy = std::fs::read_dir(host.bucket(&other))
        .unwrap()
        .next()
        .expect("a copy")
        .unwrap()
        .path();
    let new_id = copy.file_stem().unwrap().to_str().unwrap();
    assert_ne!(new_id, SID);
    assert_eq!(
        stdout(&out).lines().last(),
        Some(format!("-r {new_id}").as_str())
    );
}

#[test]
fn a_failure_is_one_plain_sentence() {
    let host = Host::new();
    let gone = host.root.join("gone");
    assert_eq!(
        sentence(&host.launch(SID, &gone)),
        format!("the folder {} is gone: choose another one", gone.display())
    );
    assert!(!gone.exists(), "a folder is never created");
    assert_eq!(
        sentence(&host.launch(SID, &host.work())),
        format!(
            "kb has no capture of this session in {}, and the kb daemon does not answer",
            host.root.join("corpus").display()
        )
    );
    host.own_file();
    std::fs::remove_file(host.root.join("bin/claude")).unwrap();
    assert_eq!(
        sentence(&host.launch(SID, &host.work())),
        "`claude` is not installed on this machine, or not on the PATH"
    );
}
