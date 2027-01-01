//! A FAKE unix runner for the terminal tests: it answers `list` and `exists`
//! from the terminals it was given and serves `fs_tail` and `fs_agents` by
//! running the runner's real readers (`kb_term::runner::{tail, agents}`)
//! against synthetic transcripts on disk, so the whole path (binding, runner op, scrub,
//! interpretation, cache, wire) is exercised without a mount or a host. Shared
//! by the terminal tail and agents tests and the guest session tests; every
//! payload is synthetic.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

/// The terminal of the default fake.
pub const TERM_ID: &str = "abcd1234";
/// Its working directory.
pub const DEFAULT_CWD: &str = "/work/proj";
/// Its pane pid.
pub const PANE_PID: i64 = 4242;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Serve both ops with the runner's real readers.
    Real,
    /// An old runner: both ops are unknown variants.
    OldRunner,
    /// The runner refuses with `not-found`.
    NotFound,
}

pub struct Fake {
    /// Every connection, whatever the op, but no ping: the daemon asks one by
    /// itself once it saw a list.
    pub conns: Arc<AtomicUsize>,
    pub reqs: Arc<Mutex<Vec<serde_json::Value>>>,
    pub mode: Arc<Mutex<Mode>>,
    /// How long `fs_tail` takes to answer (single-flight tests).
    pub delay_ms: Arc<AtomicUsize>,
    /// The same for `exists`.
    pub exists_delay_ms: Arc<AtomicUsize>,
    pub socket: std::path::PathBuf,
    pub projects: std::path::PathBuf,
    /// The label of every terminal. `None`, as at first: a runner that keeps none.
    pub label: Arc<Mutex<Option<serde_json::Value>>>,
    _dir: tempfile::TempDir,
}

impl Fake {
    pub fn tail_requests(&self) -> Vec<serde_json::Value> {
        self.reqs
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r["op"] == "fs_tail")
            .cloned()
            .collect()
    }

    pub fn set_mode(&self, m: Mode) {
        *self.mode.lock().unwrap() = m;
    }

    pub fn transcript_of(&self, cwd: &str, sid: &str) -> std::path::PathBuf {
        let dir = self.projects.join(kb_term::runner::tail::project_slug(cwd));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(format!("{sid}.jsonl"))
    }

    pub fn write_of(&self, cwd: &str, sid: &str, body: &str) {
        std::fs::write(self.transcript_of(cwd, sid), body).unwrap();
    }

    pub fn append_of(&self, cwd: &str, sid: &str, body: &str) {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.transcript_of(cwd, sid))
            .unwrap();
        f.write_all(body.as_bytes()).unwrap();
    }
}

/// One entry of a runner `list` reply.
pub fn term_entry(id: &str, cwd: &str, pane_pid: i64, harness: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id, "harness": harness, "cwd": cwd, "started_unix": 1234567890,
        "resume_sid": null, "pane_pid": pane_pid, "cols": 120, "rows": 40,
        "bracket_paste_flag": true, "pane_dead": false, "exit_code": null, "grid_owner": null
    })
}

pub fn spawn_fake() -> Fake {
    spawn_fake_with(vec![term_entry(TERM_ID, DEFAULT_CWD, PANE_PID, "claude")])
}

pub fn spawn_fake_with(terms: Vec<serde_json::Value>) -> Fake {
    let ids: Vec<serde_json::Value> = terms.iter().map(|t| t["id"].clone()).collect();
    let list = serde_json::json!({"status":"ok","data": terms}).to_string();
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("runner.sock");
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    let conns = Arc::new(AtomicUsize::new(0));
    let reqs: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let mode = Arc::new(Mutex::new(Mode::Real));
    let delay_ms = Arc::new(AtomicUsize::new(0));
    let exists_delay_ms = Arc::new(AtomicUsize::new(0));
    let exists_delay = exists_delay_ms.clone();
    let label: Arc<Mutex<Option<serde_json::Value>>> = Arc::default();
    let kept = label.clone();
    let (c, r, m, d, p) = (
        conns.clone(),
        reqs.clone(),
        mode.clone(),
        delay_ms.clone(),
        projects.clone(),
    );
    tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(v) => v,
                Err(_) => return,
            };
            let (c, r, m, d, p, list) = (
                c.clone(),
                r.clone(),
                m.clone(),
                d.clone(),
                p.clone(),
                list.clone(),
            );
            let (ids, exists_delay) = (ids.clone(), exists_delay.clone());
            let kept = kept.clone();
            tokio::spawn(async move {
                let mut reader = tokio::io::BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let v: serde_json::Value = serde_json::from_str(line.trim()).unwrap_or_default();
                if v["op"] != "ping" {
                    c.fetch_add(1, Ordering::SeqCst);
                }
                r.lock().unwrap().push(v.clone());
                let reply = match v["op"].as_str().unwrap_or_default() {
                    "list" => match &*kept.lock().unwrap() {
                        None => list,
                        Some(label) => labelled(&list, label),
                    },
                    "set_meta" if kept.lock().unwrap().is_some() => {
                        let mut kept = kept.lock().unwrap();
                        if let Some(label) = v["label"].as_str() {
                            let label = (!label.is_empty()).then_some(label);
                            *kept = Some(label.into());
                        }
                        let data = serde_json::json!({"label": *kept, "pinned": false});
                        serde_json::json!({"status":"ok","data":data}).to_string()
                    }
                    "exists" => {
                        let ms = exists_delay.load(Ordering::SeqCst) as u64;
                        tokio::time::sleep(Duration::from_millis(ms)).await;
                        let exists = ids.contains(&v["id"]);
                        serde_json::json!({"status":"ok","data":{"exists": exists}}).to_string()
                    }
                    "fs_agents" => {
                        let mode = *m.lock().unwrap();
                        agents_reply(mode, v, &p)
                    }
                    "fs_tail" => {
                        let ms = d.load(Ordering::SeqCst) as u64;
                        if ms > 0 {
                            tokio::time::sleep(Duration::from_millis(ms)).await;
                        }
                        let mode = *m.lock().unwrap();
                        match mode {
                            Mode::OldRunner => err_line(
                                "bad-request",
                                "bad request: unknown variant `fs_tail`, expected one of `list`, `launch`",
                            ),
                            Mode::NotFound => err_line("not-found", "no transcript for that session"),
                            Mode::Real => match serde_json::from_value::<kb_term::wire::Request>(v) {
                                Ok(kb_term::wire::Request::FsTail {
                                    harness,
                                    session_id,
                                    cwd,
                                    from,
                                    inode,
                                    max_bytes,
                                    side,
                                }) => {
                                    // An omp session's main transcript is served
                                    // from the same file as a Claude one here.
                                    let omp = side.is_some()
                                        && harness == kb_term::wire::Harness::Omp;
                                    let args = kb_term::runner::tail::TailArgs {
                                        session_id,
                                        cwd,
                                        from,
                                        inode,
                                        max_bytes,
                                        side,
                                    };
                                    let read = if omp {
                                        kb_term::runner::tail::fs_tail_omp(&p, &args)
                                    } else {
                                        kb_term::runner::tail::fs_tail(&p, &args)
                                    };
                                    match read {
                                        Ok(data) => serde_json::json!({"status":"ok","data":data})
                                            .to_string(),
                                        Err(e) => err_line(e.code(), &e.message()),
                                    }
                                }
                                _ => err_line("bad-request", "not an fs_tail"),
                            },
                        }
                    }
                    _ => err_line("not-found", "no script"),
                };
                let mut stream = reader.into_inner();
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.write_all(b"\n").await;
            });
        }
    });
    Fake {
        conns,
        reqs,
        mode,
        delay_ms,
        exists_delay_ms,
        socket: sock,
        projects,
        label,
        _dir: dir,
    }
}

/// The `list` reply with `label` on every row.
fn labelled(list: &str, label: &serde_json::Value) -> String {
    let mut list: serde_json::Value = serde_json::from_str(list).unwrap();
    for row in list["data"].as_array_mut().unwrap() {
        row["label"] = label.clone();
    }
    list.to_string()
}

/// The files of a session's agents, from the runner's real listing.
fn agents_reply(mode: Mode, v: serde_json::Value, projects: &std::path::Path) -> String {
    use kb_term::runner::agents;
    use kb_term::wire::{Harness, Request};
    match mode {
        Mode::OldRunner => {
            return err_line(
                "bad-request",
                "bad request: unknown variant `fs_agents`, expected one of `list`, `launch`",
            )
        }
        Mode::NotFound => return err_line("not-found", "no transcript for that session"),
        Mode::Real => {}
    }
    let Ok(Request::FsAgents {
        harness,
        session_id,
        cwd,
    }) = serde_json::from_value::<Request>(v)
    else {
        return err_line("bad-request", "not an fs_agents");
    };
    let listed = if harness == Harness::Omp {
        agents::fs_agents_omp(projects, &session_id, &cwd)
    } else {
        agents::fs_agents(projects, &session_id, &cwd)
    };
    match listed {
        Ok(data) => serde_json::json!({"status":"ok","data":data}).to_string(),
        Err(e) => err_line(e.code(), &e.message()),
    }
}

pub fn err_line(code: &str, message: &str) -> String {
    format!("{{\"status\":\"err\",\"code\":\"{code}\",\"message\":\"{message}\"}}")
}
