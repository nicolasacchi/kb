//! BROWSEROOT: the operator-allow-listed extra browse roots and the hard
//! deny list, through a real `runner.sock`. Every root (`cwd`, `browse:0`,
//! `up`) goes through the same containment code, so the table below runs
//! the same rows against each. Every file is synthetic filler written
//! here; every socket read carries a deadline.

#[path = "common/write_script.rs"]
mod write_script;
use write_script::write_script;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kb_term::runner::supervisor::DirectSupervisor;
use kb_term::runner::upload::up_dir;
use kb_term::runner::{Runner, RunnerConfig};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const ID: &str = "abcd1234";
const DEADLINE: Duration = Duration::from_secs(10);

struct Served {
    _tmp: tempfile::TempDir,
    sock: PathBuf,
    sessions: PathBuf,
    cwd: PathBuf,
    browse: PathBuf,
    shutdown: tokio::sync::broadcast::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}

/// A runner whose "tmux" is a tiny script answering `@kb_cwd` with `cwd`
/// (or nothing when `cwd_recorded` is false): no real tmux is involved.
async fn serve_runner(cwd_recorded: bool) -> Served {
    let tmp = tempfile::tempdir().unwrap();
    let run_dir = tmp.path().join("run");
    let sessions = run_dir.join("s");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(sessions.join(format!("{ID}.sock")), b"").unwrap();
    let cwd = tmp.path().join("work");
    std::fs::create_dir_all(cwd.join("sub")).unwrap();
    let browse = tmp.path().join("shared-reports");
    std::fs::create_dir_all(browse.join("sub")).unwrap();
    std::fs::write(cwd.join("hello.txt"), b"hello from cwd").unwrap();
    let script = tmp.path().join("fake-tmux.sh");
    let answer = if cwd_recorded {
        format!("printf '%s\\n' '{}'", cwd.display())
    } else {
        "true".to_string()
    };
    write_script(
        &script,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do last=\"$a\"; done\nif [ \"$last\" = \"@kb_cwd\" ]; then {answer}; fi\nexit 0\n"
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
        sessions,
        cwd,
        browse,
        shutdown,
        task,
    }
}

impl Served {
    async fn stop(self) {
        let _ = self.shutdown.send(());
        let _ = tokio::time::timeout(DEADLINE, self.task).await;
    }
}

type Reader = BufReader<tokio::net::unix::OwnedReadHalf>;
type Writer = tokio::net::unix::OwnedWriteHalf;

async fn open(sock: &Path) -> (Reader, Writer) {
    let stream = UnixStream::connect(sock).await.unwrap();
    let (rd, wr) = stream.into_split();
    (BufReader::new(rd), wr)
}

async fn read_reply(reader: &mut Reader) -> serde_json::Value {
    let mut line = String::new();
    let n = tokio::time::timeout(DEADLINE, reader.read_line(&mut line))
        .await
        .expect("reply deadline")
        .expect("reply read");
    assert!(n > 0, "runner closed without replying");
    serde_json::from_str(line.trim()).expect("reply is JSON")
}

async fn call(reader: &mut Reader, wr: &mut Writer, line: &str) -> serde_json::Value {
    wr.write_all(format!("{line}\n").as_bytes()).await.unwrap();
    read_reply(reader).await
}

/// An `fs_get` that must succeed: the header, then exactly `len` bytes.
async fn get_ok(reader: &mut Reader, wr: &mut Writer, line: &str) -> (serde_json::Value, Vec<u8>) {
    let reply = call(reader, wr, line).await;
    assert_eq!(reply["status"], "ok", "reply: {reply}");
    let len = reply["data"]["len"].as_u64().unwrap() as usize;
    let mut body = vec![0u8; len];
    tokio::time::timeout(DEADLINE, reader.read_exact(&mut body))
        .await
        .expect("body deadline")
        .expect("body read");
    (reply["data"].clone(), body)
}

impl Served {
    /// The directory a root names, created on demand.
    fn dir(&self, root: &str) -> PathBuf {
        let d = match root {
            "cwd" => self.cwd.clone(),
            "up" => up_dir(&self.sessions, ID),
            _ => self.browse.clone(),
        };
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn roots_json(&self) -> String {
        format!("[{:?}]", self.browse.to_str().unwrap())
    }

    fn ls(&self, root: &str, path: &str) -> String {
        format!(
            "{{\"v\":1,\"op\":\"fs_ls\",\"id\":\"{ID}\",\"root\":\"{root}\",\"path\":{path:?},\"browse_roots\":{}}}",
            self.roots_json()
        )
    }

    fn get(&self, root: &str, path: &str) -> String {
        format!(
            "{{\"v\":1,\"op\":\"fs_get\",\"id\":\"{ID}\",\"root\":\"{root}\",\"path\":{path:?},\"offset\":0,\"len\":64,\"browse_roots\":{}}}",
            self.roots_json()
        )
    }
}

fn write(dir: &Path, rel: &str, data: &[u8]) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, data).unwrap();
}

/// The roots that apply the hard denies (everything but `up`).
const DENYING: [&str; 2] = ["cwd", "browse:0"];
const ALL: [&str; 3] = ["cwd", "browse:0", "up"];

async fn read_ok(r: &mut Reader, w: &mut Writer, line: &str) -> Vec<u8> {
    let (_, body) = get_ok(r, w, line).await;
    body
}

async fn refused(r: &mut Reader, w: &mut Writer, line: &str) -> String {
    let reply = call(r, w, line).await;
    assert_eq!(reply["status"], "err", "{line} -> {reply}");
    reply["code"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn every_root_serves_the_same_listing_and_read_shape() {
    let s = serve_runner(true).await;
    let (mut r, mut w) = open(&s.sock).await;
    for root in ALL {
        write(&s.dir(root), "notes.txt", b"hello roots");
        let ls = call(&mut r, &mut w, &s.ls(root, "")).await;
        assert_eq!(ls["status"], "ok", "{root}: {ls}");
        assert_eq!(ls["data"]["root"], root);
        let names: Vec<&str> = ls["data"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"notes.txt"), "{root}: {names:?}");
        assert_eq!(
            read_ok(&mut r, &mut w, &s.get(root, "notes.txt")).await,
            b"hello roots"
        );
    }
    s.stop().await;
}

#[tokio::test]
async fn traversal_and_absolute_escapes_are_outside_root_on_every_root() {
    let s = serve_runner(true).await;
    let (mut r, mut w) = open(&s.sock).await;
    for root in ALL {
        let d = s.dir(root);
        write(&d, "sub/keep.txt", b"inside");
        write(d.parent().unwrap(), "sibling-secret.txt", b"top secret");
        for p in [
            "../x",
            "../sibling-secret.txt",
            "sub/../../x",
            "..",
            "/etc/passwd",
            "/",
        ] {
            assert_eq!(
                refused(&mut r, &mut w, &s.get(root, p)).await,
                "outside-root",
                "get {root} {p}"
            );
            assert_eq!(
                refused(&mut r, &mut w, &s.ls(root, p)).await,
                "outside-root",
                "ls {root} {p}"
            );
        }
        // A sibling that merely shares the root's string prefix is outside it.
        let sib = PathBuf::from(format!("{}2", d.display()));
        write(&sib, "x.txt", b"x");
        let abs = sib.join("x.txt");
        assert_eq!(
            refused(&mut r, &mut w, &s.get(root, abs.to_str().unwrap())).await,
            "outside-root",
            "{root}"
        );
    }
    s.stop().await;
}

#[tokio::test]
async fn symlink_escapes_at_the_leaf_and_mid_path_are_refused_on_every_root() {
    let s = serve_runner(true).await;
    let (mut r, mut w) = open(&s.sock).await;
    for root in ALL {
        let d = s.dir(root);
        let outside = d
            .parent()
            .unwrap()
            .join(format!("outside-{}", root.replace(':', "-")));
        write(&outside, "secret.txt", b"top secret");
        std::os::unix::fs::symlink(outside.join("secret.txt"), d.join("leaf_link")).unwrap();
        std::os::unix::fs::symlink(&outside, d.join("dir_link")).unwrap();
        for p in ["leaf_link", "dir_link/secret.txt"] {
            assert_eq!(
                refused(&mut r, &mut w, &s.get(root, p)).await,
                "not-a-file",
                "get {root} {p}"
            );
        }
        assert_eq!(
            refused(&mut r, &mut w, &s.ls(root, "dir_link")).await,
            "not-a-file",
            "{root}"
        );
        // The links are not listed either (counted as skipped).
        let ls = call(&mut r, &mut w, &s.ls(root, "")).await;
        let names: Vec<&str> = ls["data"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert!(
            !names.contains(&"leaf_link") && !names.contains(&"dir_link"),
            "{root}: {names:?}"
        );
    }
    s.stop().await;
}

#[tokio::test]
async fn a_browse_root_that_is_itself_a_symlink_resolves_and_still_contains() {
    let s = serve_runner(true).await;
    let link = s._tmp.path().join("root-link");
    std::os::unix::fs::symlink(&s.browse, &link).unwrap();
    write(&s.browse, "in.txt", b"inside");
    write(s._tmp.path(), "above.txt", b"above");
    let (mut r, mut w) = open(&s.sock).await;
    let line = |root_path: &str, p: &str| {
        format!(
            "{{\"v\":1,\"op\":\"fs_get\",\"id\":\"{ID}\",\"root\":\"browse:0\",\"path\":{p:?},\"offset\":0,\"len\":64,\"browse_roots\":[{root_path:?}]}}"
        )
    };
    let l = link.to_str().unwrap();
    assert_eq!(read_ok(&mut r, &mut w, &line(l, "in.txt")).await, b"inside");
    assert_eq!(
        refused(&mut r, &mut w, &line(l, "../above.txt")).await,
        "outside-root"
    );
    s.stop().await;
}

#[tokio::test]
async fn an_unknown_browse_index_and_browse_with_an_empty_list_are_unknown_root() {
    let s = serve_runner(true).await;
    let (mut r, mut w) = open(&s.sock).await;
    for (root, list) in [
        ("browse:1", s.roots_json()),
        ("browse:9", s.roots_json()),
        ("browse:0", "[]".to_string()),
    ] {
        let ls = format!(
            "{{\"v\":1,\"op\":\"fs_ls\",\"id\":\"{ID}\",\"root\":\"{root}\",\"path\":\"\",\"browse_roots\":{list}}}"
        );
        assert_eq!(
            refused(&mut r, &mut w, &ls).await,
            "unknown-root",
            "{root} {list}"
        );
        let get = format!(
            "{{\"v\":1,\"op\":\"fs_get\",\"id\":\"{ID}\",\"root\":\"{root}\",\"path\":\"a\",\"offset\":0,\"len\":1,\"browse_roots\":{list}}}"
        );
        assert_eq!(
            refused(&mut r, &mut w, &get).await,
            "unknown-root",
            "{root} {list}"
        );
    }
    // No browse_roots field at all behaves as an empty list.
    let bare =
        format!("{{\"v\":1,\"op\":\"fs_ls\",\"id\":\"{ID}\",\"root\":\"browse:0\",\"path\":\"\"}}");
    assert_eq!(refused(&mut r, &mut w, &bare).await, "unknown-root");
    // The grammar is canonical decimal: anything else is a bad request.
    for root in ["browse:", "browse:-1", "browse:01", "browse:x"] {
        let ls = format!(
            "{{\"v\":1,\"op\":\"fs_ls\",\"id\":\"{ID}\",\"root\":\"{root}\",\"path\":\"\",\"browse_roots\":{}}}",
            s.roots_json()
        );
        assert_eq!(refused(&mut r, &mut w, &ls).await, "bad-request", "{root}");
    }
    s.stop().await;
}

#[tokio::test]
async fn a_missing_file_or_relative_browse_root_entry_is_refused() {
    let s = serve_runner(true).await;
    let file = s._tmp.path().join("plain-file");
    std::fs::write(&file, b"x").unwrap();
    let (mut r, mut w) = open(&s.sock).await;
    let gone = s._tmp.path().join("gone");
    for (entry, want) in [
        (gone.to_str().unwrap().to_string(), "not-found"),
        (file.to_str().unwrap().to_string(), "not-found"),
        ("relative/dir".to_string(), "bad-request"),
        ("/".to_string(), "bad-request"),
        ("/srv/../etc".to_string(), "bad-request"),
        (String::new(), "bad-request"),
    ] {
        let ls = format!(
            "{{\"v\":1,\"op\":\"fs_ls\",\"id\":\"{ID}\",\"root\":\"browse:0\",\"path\":\"\",\"browse_roots\":[{entry:?}]}}"
        );
        assert_eq!(refused(&mut r, &mut w, &ls).await, want, "{entry:?}");
    }
    s.stop().await;
}

#[tokio::test]
async fn denied_dotenv_files_are_refused_on_every_denying_root_and_listed_nowhere() {
    let s = serve_runner(true).await;
    let (mut r, mut w) = open(&s.sock).await;
    for root in DENYING {
        let d = s.dir(root);
        for name in [".env", ".env.production", "app/.env.local"] {
            write(&d, name, b"SECRET=1");
            assert_eq!(
                refused(&mut r, &mut w, &s.get(root, name)).await,
                "denied",
                "{root} {name}"
            );
            // Even an absent denied name is `denied`, never `not-found`:
            // the refusal is no existence oracle.
        }
        assert_eq!(
            refused(&mut r, &mut w, &s.get(root, "nested/.env")).await,
            "denied",
            "{root}"
        );
        // REVFIX2: the wider dotenv spellings are denied too.
        for name in [".envrc", "prod.env", ".env-prod", "a/.env/inside.txt"] {
            write(&d, name, b"export A=1");
            assert_eq!(
                refused(&mut r, &mut w, &s.get(root, name)).await,
                "denied",
                "{root} {name}"
            );
        }
        // Near misses are served.
        write(&d, "env.txt", b"plain");
        assert_eq!(
            read_ok(&mut r, &mut w, &s.get(root, "env.txt")).await,
            b"plain",
            "{root}"
        );
    }
    s.stop().await;
}

#[tokio::test]
async fn denied_pem_and_key_extensions_are_refused_case_insensitively() {
    let s = serve_runner(true).await;
    let (mut r, mut w) = open(&s.sock).await;
    for root in DENYING {
        let d = s.dir(root);
        for name in ["a.pem", "b.KEY", "c.Pem", "deep/er/d.key"] {
            write(&d, name, b"-----BEGIN-----");
            assert_eq!(
                refused(&mut r, &mut w, &s.get(root, name)).await,
                "denied",
                "{root} {name}"
            );
        }
        write(&d, "keys.txt", b"fine");
        write(&d, "monkey", b"fine");
        assert_eq!(
            read_ok(&mut r, &mut w, &s.get(root, "keys.txt")).await,
            b"fine",
            "{root}"
        );
        assert_eq!(
            read_ok(&mut r, &mut w, &s.get(root, "monkey")).await,
            b"fine",
            "{root}"
        );
    }
    s.stop().await;
}

#[tokio::test]
async fn denied_ssh_private_keys_but_not_public_keys_or_id_files_elsewhere() {
    let s = serve_runner(true).await;
    let (mut r, mut w) = open(&s.sock).await;
    for root in DENYING {
        let d = s.dir(root);
        write(&d, ".ssh/id_rsa", b"private");
        write(&d, ".ssh/id_ed25519", b"private");
        write(&d, ".ssh/id_rsa.pub", b"public");
        write(&d, ".ssh/config", b"Host x");
        write(&d, "id_rsa", b"not under .ssh");
        assert_eq!(
            refused(&mut r, &mut w, &s.get(root, ".ssh/id_rsa")).await,
            "denied",
            "{root}"
        );
        assert_eq!(
            refused(&mut r, &mut w, &s.get(root, ".ssh/id_ed25519")).await,
            "denied",
            "{root}"
        );
        assert_eq!(
            read_ok(&mut r, &mut w, &s.get(root, ".ssh/id_rsa.pub")).await,
            b"public",
            "{root}"
        );
        assert_eq!(
            read_ok(&mut r, &mut w, &s.get(root, ".ssh/config")).await,
            b"Host x",
            "{root}"
        );
        assert_eq!(
            read_ok(&mut r, &mut w, &s.get(root, "id_rsa")).await,
            b"not under .ssh",
            "{root}"
        );
        // The listing omits the private keys and counts them.
        let ls = call(&mut r, &mut w, &s.ls(root, ".ssh")).await;
        let names: Vec<&str> = ls["data"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["config", "id_rsa.pub"], "{root}");
        assert_eq!(ls["data"]["skipped"], 2, "{root}");
    }
    s.stop().await;
}

#[tokio::test]
async fn denied_git_object_store_but_not_the_rest_of_dot_git() {
    let s = serve_runner(true).await;
    let (mut r, mut w) = open(&s.sock).await;
    for root in DENYING {
        let d = s.dir(root);
        write(&d, ".git/objects/ab/cd", b"blob");
        write(&d, ".git/objects/pack/p.pack", b"pack");
        write(&d, ".git/config", b"[core]");
        assert_eq!(
            refused(&mut r, &mut w, &s.get(root, ".git/objects/ab/cd")).await,
            "denied",
            "{root}"
        );
        assert_eq!(
            refused(&mut r, &mut w, &s.get(root, ".git/objects/pack/p.pack")).await,
            "denied",
            "{root}"
        );
        assert_eq!(
            read_ok(&mut r, &mut w, &s.get(root, ".git/config")).await,
            b"[core]",
            "{root}"
        );
        // Listing inside the object store is refused; `.git` itself lists
        // without `objects`, which is counted as skipped.
        for p in [".git/objects", ".git/objects/ab"] {
            assert_eq!(
                refused(&mut r, &mut w, &s.ls(root, p)).await,
                "denied",
                "{root} {p}"
            );
        }
        let ls = call(&mut r, &mut w, &s.ls(root, ".git")).await;
        let names: Vec<&str> = ls["data"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["config"], "{root}");
        assert_eq!(ls["data"]["skipped"], 1, "{root}");
    }
    s.stop().await;
}

#[tokio::test]
async fn listings_omit_denied_files_and_count_them_in_skipped() {
    let s = serve_runner(true).await;
    let (mut r, mut w) = open(&s.sock).await;
    for root in DENYING {
        let d = s.dir(root);
        for name in [
            ".env.local",
            "a.pem",
            "b.key",
            "ok.txt",
            ".envrc",
            "prod.env",
            ".env/inner.txt",
        ] {
            write(&d, name, b"x");
        }
        let ls = call(&mut r, &mut w, &s.ls(root, "")).await;
        let names: Vec<&str> = ls["data"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        for n in &names {
            assert!(
                ![".env", ".env.local", "a.pem", "b.key", ".envrc", "prod.env"].contains(n),
                "{root}: {n} listed"
            );
        }
        assert!(names.contains(&"ok.txt"), "{root}: {names:?}");
        // The `.env/` directory is hidden like the files, and a listing of
        // it is refused.
        assert!(!names.contains(&".env"), "{root}: {names:?}");
        assert!(ls["data"]["skipped"].as_u64().unwrap() >= 6, "{root}: {ls}");
        assert_eq!(
            refused(&mut r, &mut w, &s.ls(root, ".env")).await,
            "denied",
            "{root}"
        );
    }
    s.stop().await;
}

#[tokio::test]
async fn nested_git_object_stores_are_denied_at_any_depth() {
    let s = serve_runner(true).await;
    let (mut r, mut w) = open(&s.sock).await;
    for root in DENYING {
        let d = s.dir(root);
        write(&d, ".git/modules/m/objects/ab/cd", b"blob");
        write(&d, ".git/worktrees/w/objects/x", b"blob");
        write(&d, ".git/modules/m/config", b"[core]");
        for p in [".git/modules/m/objects/ab/cd", ".git/worktrees/w/objects/x"] {
            assert_eq!(
                refused(&mut r, &mut w, &s.get(root, p)).await,
                "denied",
                "{root} {p}"
            );
        }
        assert_eq!(
            refused(&mut r, &mut w, &s.ls(root, ".git/modules/m/objects")).await,
            "denied",
            "{root}"
        );
        assert_eq!(
            read_ok(&mut r, &mut w, &s.get(root, ".git/modules/m/config")).await,
            b"[core]",
            "{root}"
        );
    }
    s.stop().await;
}

#[tokio::test]
async fn a_browse_root_inside_ssh_or_a_git_directory_is_denied() {
    let s = serve_runner(true).await;
    let (mut r, mut w) = open(&s.sock).await;
    let base = s.cwd.parent().unwrap().to_path_buf();
    let ssh = base.join("home/.ssh/box");
    let gitmod = base.join("repo/.git/modules/m");
    for d in [&ssh, &gitmod] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::write(d.join("ok.txt"), b"x").unwrap();
    }
    for d in [&ssh, &gitmod] {
        let line = format!(
            "{{\"v\":1,\"op\":\"fs_ls\",\"id\":\"{ID}\",\"root\":\"browse:0\",\"path\":\"\",\"browse_roots\":[{:?}]}}",
            d.to_str().unwrap()
        );
        assert_eq!(refused(&mut r, &mut w, &line).await, "denied", "{d:?}");
        let line = format!(
            "{{\"v\":1,\"op\":\"fs_get\",\"id\":\"{ID}\",\"root\":\"browse:0\",\"path\":\"ok.txt\",\"offset\":0,\"len\":8,\"browse_roots\":[{:?}]}}",
            d.to_str().unwrap()
        );
        assert_eq!(refused(&mut r, &mut w, &line).await, "denied", "{d:?}");
    }
    // A symlink that RESOLVES into a `.ssh` directory is judged on the real path.
    let link = base.join("innocent");
    std::os::unix::fs::symlink(&ssh, &link).unwrap();
    let line = format!(
        "{{\"v\":1,\"op\":\"fs_ls\",\"id\":\"{ID}\",\"root\":\"browse:0\",\"path\":\"\",\"browse_roots\":[{:?}]}}",
        link.to_str().unwrap()
    );
    assert_eq!(refused(&mut r, &mut w, &line).await, "denied");
    s.stop().await;
}

#[tokio::test]
async fn the_up_root_is_exempt_from_the_deny_list() {
    let s = serve_runner(true).await;
    let (mut r, mut w) = open(&s.sock).await;
    let d = s.dir("up");
    write(&d, "0123456789ab-a.pem", b"operator upload");
    write(&d, ".env", b"operator upload");
    assert_eq!(
        read_ok(&mut r, &mut w, &s.get("up", "0123456789ab-a.pem")).await,
        b"operator upload"
    );
    assert_eq!(
        read_ok(&mut r, &mut w, &s.get("up", ".env")).await,
        b"operator upload"
    );
    s.stop().await;
}

#[tokio::test]
async fn empty_browse_roots_equals_today() {
    use kb_term::wire::Request;
    // The wire bytes of a request with no extra roots are the pre-BROWSEROOT
    // goldens, byte for byte.
    let ls = Request::FsLs {
        id: ID.to_string(),
        root: "cwd".to_string(),
        path: "src".to_string(),
        browse_roots: Vec::new(),
    };
    assert_eq!(
        serde_json::to_string(&ls).unwrap(),
        include_str!("golden/req_fs_ls.json").trim_end()
    );
    let get = Request::FsGet {
        id: ID.to_string(),
        root: "up".to_string(),
        path: "0123456789ab-report.pdf".to_string(),
        offset: 8_388_608,
        len: 8_388_608,
        browse_roots: Vec::new(),
    };
    assert_eq!(
        serde_json::to_string(&get).unwrap(),
        include_str!("golden/req_fs_get.json").trim_end()
    );
    // And the runner answers cwd and up the same with the field absent,
    // empty or populated.
    let s = serve_runner(true).await;
    write(&s.cwd, "hello2.txt", b"x");
    let (mut r, mut w) = open(&s.sock).await;
    let absent = call(
        &mut r,
        &mut w,
        &format!("{{\"v\":1,\"op\":\"fs_ls\",\"id\":\"{ID}\",\"root\":\"cwd\",\"path\":\"\"}}"),
    )
    .await;
    let empty = call(&mut r, &mut w, &format!("{{\"v\":1,\"op\":\"fs_ls\",\"id\":\"{ID}\",\"root\":\"cwd\",\"path\":\"\",\"browse_roots\":[]}}")).await;
    let full = call(&mut r, &mut w, &s.ls("cwd", "")).await;
    assert_eq!(absent["data"], empty["data"]);
    assert_eq!(absent["data"], full["data"]);
    s.stop().await;
}

#[test]
fn a_runner_that_predates_browse_roots_answers_bad_request_to_the_unknown_field() {
    // The skew path of the relay (501 runner-too-old) rests on this: a
    // request with a field the parser does not know is `bad-request`
    // (`deny_unknown_fields`), whatever the field is.
    let line =
        br#"{"op":"fs_ls","id":"abcd1234","root":"cwd","path":"","a_field_from_the_future":[]}"#;
    let e = kb_term::runner::rpc::parse_request(line).unwrap_err();
    assert_eq!(e.code(), "bad-request");
    // The field this unit adds parses (and is what the old parser would reject).
    let ok =
        br#"{"op":"fs_ls","id":"abcd1234","root":"browse:0","path":"","browse_roots":["/srv/a"]}"#;
    assert!(kb_term::runner::rpc::parse_request(ok).is_ok());
}

/// KEEPPLANS: a document below the folder of a session that has no terminal.
#[tokio::test]
async fn a_document_is_read_without_a_session_and_only_below_its_folder() {
    let s = serve_runner(true).await;
    let (mut r, mut w) = open(&s.sock).await;
    let folder = s.browse.clone();
    write(&folder, "docs/plan.md", b"# Plan\n");
    write(&folder, "page.HTML", b"<p>x</p>");
    write(&folder, "notes.txt", b"text");
    write(&folder, ".env.md", b"KEY=1");
    write(folder.parent().unwrap(), "outside.md", b"not yours");
    std::os::unix::fs::symlink(
        folder.parent().unwrap().join("outside.md"),
        folder.join("link.md"),
    )
    .unwrap();
    let ask = |cwd: &Path, path: &str| {
        format!(
            "{{\"v\":1,\"op\":\"fs_doc\",\"cwd\":{:?},\"path\":{path:?}}}",
            cwd.to_str().unwrap()
        )
    };
    let (head, body) = get_ok(&mut r, &mut w, &ask(&folder, "docs/plan.md")).await;
    assert_eq!(body, b"# Plan\n");
    assert_eq!(head["size"], 7);
    assert_eq!(head["name"], "plan.md");
    // The connection stays in step after the raw bytes.
    let (_, body) = get_ok(&mut r, &mut w, &ask(&folder, "page.HTML")).await;
    assert_eq!(body, b"<p>x</p>");
    let absolute = folder.join("docs/plan.md");
    for (path, code) in [
        ("../outside.md", "outside-root"),
        ("docs/../../outside.md", "outside-root"),
        ("link.md", "not-a-file"),
        ("notes.txt", "not-a-file"),
        (".env.md", "denied"),
        ("gone.md", "not-found"),
        ("", "bad-request"),
        (absolute.to_str().unwrap(), "bad-request"),
    ] {
        let got = refused(&mut r, &mut w, &ask(&folder, path)).await;
        assert_eq!(got, code, "{path}");
    }
    let ssh = folder.join(".ssh");
    write(&ssh, "a.md", b"x");
    for (cwd, code) in [
        (Path::new("/"), "bad-request"),
        (Path::new("relative"), "bad-request"),
        (ssh.as_path(), "denied"),
        (folder.join("no-such-folder").as_path(), "not-found"),
    ] {
        let got = refused(&mut r, &mut w, &ask(cwd, "a.md")).await;
        assert_eq!(got, code, "{}", cwd.display());
    }
    s.stop().await;
}
