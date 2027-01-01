//! term-int: the commands of an answer (RUNS) against a REAL runner, a REAL tap
//! and real tmux: two steps in one shell, a failure and going on, a hidden
//! prompt, a pager that is none, Stop, the limits and what stays behind.
//!
//! Gated like the other term-int lanes: `KB_TMUX_BIN` and `KB_TAP_BIN` unset
//! means SKIP, unless `KB_REQUIRE_TMUX=1` (a missing binary then FAILS).

#[path = "common/write_script.rs"]
mod write_script;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kb_term::runner::config::RunnerConfig;
use kb_term::runner::rpc::dispatch;
use kb_term::runner::server::serve;
use kb_term::runner::supervisor::DirectSupervisor;
use kb_term::runner::Runner;
use kb_term::wire::{
    self, ExecShell, Hidden, Request, Response, RunData, RunState, RunStepState, RunsData,
};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::broadcast;

#[allow(dead_code)]
#[path = "integration/common.rs"]
mod common;

fn tap() -> Option<PathBuf> {
    let bin = std::env::var("KB_TAP_BIN").ok().filter(|b| !b.is_empty());
    let must = std::env::var("KB_REQUIRE_TMUX").as_deref() == Ok("1");
    assert!(bin.is_some() || !must, "KB_REQUIRE_TMUX=1, no KB_TAP_BIN");
    bin.map(PathBuf::from)
}

struct Rig {
    runner: Arc<Runner<DirectSupervisor>>,
    /// The terminal under whose answers the runs stand.
    id: String,
    cfg: RunnerConfig,
    dir: tempfile::TempDir,
    _shutdown: broadcast::Sender<()>,
}

impl Drop for Rig {
    /// No tmux server outlives a test, a failed one neither.
    fn drop(&mut self) {
        for s in ["run/s", "run/runs/s"] {
            let socks = std::fs::read_dir(self.dir.path().join(s));
            for sock in socks.into_iter().flatten().flatten() {
                if sock.path().extension().is_some_and(|e| e == "sock") {
                    let mut cmd = std::process::Command::new(&self.cfg.tmux_bin);
                    cmd.arg("-S").arg(sock.path()).arg("kill-server");
                    common::run_bounded(&mut cmd, Duration::from_secs(5));
                }
            }
        }
    }
}

impl Rig {
    async fn start() -> Option<Rig> {
        let (tmux_bin, tap_bin) = (common::require_tmux()?, tap()?);
        let dir = tempfile::Builder::new()
            .prefix("kb-term-runs-")
            .tempdir_in("/tmp")
            .unwrap();
        let run_dir = dir.path().join("run");
        std::fs::create_dir_all(run_dir.join("s")).unwrap();
        std::fs::create_dir_all(run_dir.join("runner")).unwrap();
        let mut cfg = RunnerConfig::test_config(run_dir.clone(), tmux_bin, common::conf_path());
        cfg.require_tap = true;
        cfg.tap_ready_secs = 30;
        cfg.allow_verbatim_probe = true;
        cfg.tap_bin = Some(tap_bin);
        let runner = Arc::new(Runner::direct(cfg.clone()));
        let sock = run_dir.join("runner").join("runner.sock");
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        let (shutdown, rx) = broadcast::channel(4);
        tokio::spawn(serve(runner.clone(), listener, sock, rx));
        let script = dir.path().join("agent.sh");
        write_script::write_script(&script, "#!/bin/sh\nwhile :; do sleep 5; done\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();
        let argv = vec![script.to_string_lossy().into_owned()];
        let launched = dispatch(&runner, &common::launch_req(argv, cwd)).await;
        let Response::Ok { data } = launched else {
            panic!("{launched:?}");
        };
        Some(Rig {
            id: data["id"].as_str().unwrap().to_string(),
            runner,
            cfg,
            dir,
            _shutdown: shutdown,
        })
    }

    async fn ask(&self, req: Request) -> Result<Value, String> {
        match dispatch(&self.runner, &req).await {
            Response::Ok { data } => Ok(data),
            Response::Err { code, .. } => Err(code),
        }
    }

    async fn start_run(&self, steps: &[&str]) -> Result<RunData, String> {
        self.start_in(ExecShell::Bash, steps).await
    }

    async fn start_in(&self, shell: ExecShell, steps: &[&str]) -> Result<RunData, String> {
        let steps = texts(steps);
        let data = self
            .ask(Request::RunStart {
                id: self.id.clone(),
                block: "t-1:0".to_string(),
                shell,
                script: false,
                steps,
                cols: 80,
                rows: 20,
                look: None,
            })
            .await?;
        Ok(serde_json::from_value(data).unwrap())
    }

    async fn runs(&self) -> Vec<RunData> {
        let id = self.id.clone();
        let data = self.ask(Request::RunList { id }).await.unwrap();
        serde_json::from_value::<RunsData>(data).unwrap().runs
    }

    /// Ask for the runs until the one of `run` is as `want` says.
    async fn until(&self, run: &str, what: &str, want: impl Fn(&RunData) -> bool) -> RunData {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let runs = self.runs().await;
            let now = runs.into_iter().find(|r| r.run == run).expect("the run");
            if want(&now) {
                return now;
            }
            assert!(Instant::now() < end, "{what}: {now:?}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn text(&self, run: &str) -> String {
        let (id, run) = (self.id.clone(), run.to_string());
        let data = self.ask(Request::RunText { id, run }).await.unwrap();
        data["text"].as_str().unwrap().to_string()
    }

    async fn stop(&self, run: &str) -> RunData {
        let (id, run) = (self.id.clone(), run.to_string());
        let data = self.ask(Request::RunStop { id, run }).await.unwrap();
        serde_json::from_value(data).unwrap()
    }

    /// Type into a run as the page does: over its stream.
    async fn type_into(&self, run: &str, keys: &str) {
        let sock = self.cfg.run_dir.join("runner").join("runner.sock");
        let mut line = serde_json::to_string(&Request::RunStream {
            id: self.id.clone(),
            run: run.to_string(),
            from: None,
            epoch: None,
            mseq: None,
            history: None,
            profile: None,
        })
        .unwrap();
        line.push('\n');
        let mut stream = BufReader::new(tokio::net::UnixStream::connect(sock).await.unwrap());
        stream.write_all(line.as_bytes()).await.unwrap();
        let mut head = String::new();
        stream.read_line(&mut head).await.unwrap();
        let head: Value = serde_json::from_str(&head).unwrap();
        let viewer = head["data"]["viewer"]
            .as_str()
            .expect("a stream")
            .to_string();
        let frame = serde_json::json!({"t": "input", "data": keys}).to_string();
        let body = wire::s2c_body(&viewer, frame.as_bytes()).unwrap();
        let bytes = wire::encode_envelope(wire::ENV_TEXT, &body).unwrap();
        stream.write_all(&bytes).await.unwrap();
        // The hello names the kind, and the keys get their time.
        let mut seen = Vec::new();
        let end = tokio::time::Instant::now() + Duration::from_secs(3);
        let mut buf = vec![0u8; 8192];
        while let Ok(Ok(n)) = tokio::time::timeout_at(end, stream.read(&mut buf)).await {
            if n == 0 {
                break;
            }
            seen.extend_from_slice(&buf[..n]);
        }
        let seen = String::from_utf8_lossy(&seen);
        assert!(seen.contains(r#""harness":"run""#), "no hello of a run");
    }
}

fn texts(steps: &[&str]) -> Vec<Hidden> {
    steps.iter().map(|s| Hidden(s.to_string())).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn term_int_runs_keep_folder_and_variables_over_a_failure() {
    let Some(rig) = Rig::start().await else {
        return;
    };
    let steps = [
        "mkdir -p sub && cd sub && export MODE=check",
        "test \"$MODE$KB_TERM_ID$TMUX\" = check && pwd > ../where",
        "cat missing-file",
        "pwd >> ../where; echo run-$MODE-end",
    ];
    let run = rig.start_run(&steps).await.unwrap();
    assert_eq!((run.steps.len(), run.term.as_str()), (4, rig.id.as_str()));
    let failed = |r: &RunData| r.state == RunState::Failed;
    let now = rig.until(&run.run, "the third step fails", failed).await;
    assert_eq!(now.go_on, Some(3));
    let states: Vec<_> = now.steps.iter().map(|s| (s.state, s.code)).collect();
    let done = (RunStepState::Done, Some(0));
    let want = [
        done,
        done,
        (RunStepState::Failed, Some(1)),
        (RunStepState::Waiting, None),
    ];
    assert_eq!(states, want);

    let go = |from: u32, steps: &[&str]| Request::RunGo {
        id: rig.id.clone(),
        run: run.run.clone(),
        from,
        steps: texts(steps),
    };
    // Not what was shown, and not a step before the one that failed.
    let other = rig.ask(go(4, &["echo other"])).await;
    assert_eq!(other.unwrap_err(), "run-changed");
    let back = rig.ask(go(2, &steps[1..])).await;
    assert_eq!(back.unwrap_err(), "bad-request");
    // Try again fails again, and the shell still waits.
    rig.ask(go(3, &steps[2..])).await.unwrap();
    let now = rig.until(&run.run, "it fails again", failed).await;
    assert_eq!(now.go_on, Some(3));
    rig.ask(go(4, &steps[3..])).await.unwrap();
    let now = rig
        .until(&run.run, "the rest", |r| r.state == RunState::Done)
        .await;
    assert_eq!(
        (now.go_on, now.steps[2].state),
        (None, RunStepState::Failed)
    );
    let sub = rig.dir.path().join("sub");
    let where_ = std::fs::read_to_string(rig.dir.path().join("where")).unwrap();
    assert_eq!(where_, format!("{0}\n{0}\n", sub.display()));
    // The output stays after the end, with the commands above it.
    let text = rig.text(&run.run).await;
    assert!(text.contains("$ cat missing-file"), "{text}");
    assert!(text.trim_end().ends_with("run-check-end"), "{text}");
    let gone = rig.ask(go(4, &steps[3..])).await;
    assert_eq!(gone.unwrap_err(), "run-shell-gone");

    // It is a terminal to nobody else.
    let list = rig.ask(Request::List {}).await.unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    let ended = rig.ask(Request::Ended {}).await.unwrap();
    assert!(!ended.to_string().contains(&run.run), "{ended}");
    let memory = Request::Memory { detail_ids: None };
    let memory = rig.ask(memory).await.unwrap();
    assert!(!memory.to_string().contains(&run.run), "{memory}");
    let id = run.run.clone();
    let there = rig.ask(Request::Exists { id }).await.unwrap();
    assert_eq!(there["exists"], false);
    // And the commands are for this user alone.
    let files = rig.cfg.run_dir.join("runs/s").join(&run.run);
    use std::os::unix::fs::PermissionsExt;
    for file in std::fs::read_dir(files).unwrap() {
        let file = file.unwrap();
        let mode = file.metadata().unwrap().permissions().mode();
        let name = file.file_name().into_string().unwrap();
        if name.starts_with("step-") || name == "run.json" || name == "go" {
            assert_eq!(mode & 0o777, 0o600, "{name}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn term_int_runs_tell_a_hidden_prompt_from_a_question_and_a_pager() {
    let Some(rig) = Rig::start().await else {
        return;
    };
    // The prompt itself, typed at over the stream.
    let steps = [r#"read -rsp "Code: " x; test "$x" = typed-canary && echo right"#];
    let run = rig.start_run(&steps).await.unwrap().run;
    let hidden = rig.until(&run, "the prompt", |r| r.password).await;
    assert_eq!(hidden.state, RunState::Running);
    rig.type_into(&run, "typed-canary\r").await;
    let over = |r: &RunData| r.state != RunState::Running;
    let now = rig.until(&run, "the prompt is answered", over).await;
    assert_eq!((now.state, now.password), (RunState::Done, false));
    let text = rig.text(&run).await;
    assert!(text.trim_end().ends_with("right"), "{text}");
    assert_eq!(text.matches("typed-canary").count(), 1, "only the command");

    std::fs::write(rig.dir.path().join("long"), "line\n".repeat(200)).unwrap();
    for (step, answer) in [
        ("read -rp 'Go on? [y/N] ' y; test \"$y\" = y", "y\r"),
        ("less long", "q"),
    ] {
        let run = rig.start_run(&[step]).await.unwrap().run;
        rig.until(&run, "it starts", |r| r.steps[0].started_at.is_some())
            .await;
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let now = rig.until(&run, step, |_| true).await;
            assert_eq!((now.state, now.password), (RunState::Running, false));
        }
        rig.type_into(&run, answer).await;
        let now = rig.until(&run, step, over).await;
        assert_eq!(now.state, RunState::Done, "{step}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn term_int_runs_stop_and_close_leave_nothing_running() {
    let Some(rig) = Rig::start().await else {
        return;
    };
    let mark = rig.dir.path().join("pid");
    let polite = "echo $$ > pid; sleep 300";
    // It hears neither Ctrl-C nor a plain request to end.
    let deaf = "trap '' INT TERM; echo $$ > pid; while :; do sleep 1; done";
    for step in [polite, deaf] {
        let _ = std::fs::remove_file(&mark);
        let run = rig.start_run(&[step, "echo never"]).await.unwrap().run;
        assert!(common::poll_until(Duration::from_secs(10), || async { mark.exists() }).await);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let pid: u32 = std::fs::read_to_string(&mark)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let now = rig.stop(&run).await;
        assert_eq!((now.state, now.still_running), (RunState::Stopped, false));
        assert_eq!(now.steps[0].state, RunStepState::Stopped);
        assert_eq!(now.steps[1].state, RunStepState::Waiting);
        assert!(common::pid_gone(pid), "{step}");
        // What it wrote is still there, until it is closed.
        assert!(rig.text(&run).await.starts_with("$ "));
        let (id, of) = (rig.id.clone(), run.clone());
        let closed = rig.ask(Request::RunClose { id, run: of }).await.unwrap();
        assert_eq!(closed["closed"], true);
        let left = rig.cfg.run_dir.join("runs/s");
        assert!(!left.join(&run).exists() && !left.join(format!("{run}.sock")).exists());
    }
    assert!(rig.runs().await.is_empty());
}

/// A server often takes Ctrl-C and ends with 0, as if all went well. What stands
/// after it (a deploy, a delete) must not start then, whoever pressed it.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_runs_never_start_the_next_command_after_ctrl_c() {
    let Some(rig) = Rig::start().await else {
        return;
    };
    let (up, next) = (rig.dir.path().join("up"), rig.dir.path().join("next"));
    let server = r#"sh -c 'trap "exit 0" INT; : > up; while :; do sleep 1; done'"#;
    // Its own way to take Ctrl-C, kept from an earlier command.
    let kept = format!("trap 'true' INT; {server}");
    for (shell, step, typed) in [
        (ExecShell::Bash, server, false),
        (ExecShell::Sh, server, false),
        (ExecShell::Bash, server, true),
        (ExecShell::Sh, server, true),
        (ExecShell::Bash, kept.as_str(), false),
    ] {
        let _ = std::fs::remove_file(&up);
        let run = rig.start_in(shell, &[step, ": > next"]).await.unwrap().run;
        assert!(common::poll_until(Duration::from_secs(10), || async { up.exists() }).await);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let now = if typed {
            rig.type_into(&run, "\u{3}").await;
            let over = |r: &RunData| r.state != RunState::Running;
            rig.until(&run, "Ctrl-C", over).await
        } else {
            rig.stop(&run).await
        };
        let what = format!("{shell:?} typed={typed} {step}");
        assert_eq!((now.state, now.go_on), (RunState::Stopped, None), "{what}");
        assert_eq!(now.steps[1].state, RunStepState::Waiting, "{what}");
        assert!(!next.exists(), "{what}");
    }
}

/// A line copied out of a loop: it fails once, and the person decides.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_runs_a_bare_continue_or_break_is_a_failure_not_a_loop() {
    let Some(rig) = Rig::start().await else {
        return;
    };
    let over = |r: &RunData| r.state != RunState::Running;
    for shell in [ExecShell::Bash, ExecShell::Sh] {
        let _ = std::fs::remove_file(rig.dir.path().join("count"));
        let steps = ["echo one >> count; false || continue", "echo next >> count"];
        let run = rig.start_in(shell, &steps).await.unwrap().run;
        let now = rig.until(&run, "continue", over).await;
        assert_eq!((now.state, now.go_on), (RunState::Failed, Some(1)));
        let go = Request::RunGo {
            id: rig.id.clone(),
            run: run.clone(),
            from: 2,
            steps: texts(&steps[1..]),
        };
        rig.ask(go).await.unwrap();
        let now = rig.until(&run, "the rest", over).await;
        assert_eq!(now.state, RunState::Done);
        let count = std::fs::read_to_string(rig.dir.path().join("count")).unwrap();
        assert_eq!(count, "one\nnext\n", "{shell:?}");

        let run = rig.start_in(shell, &["break", "echo never"]).await;
        let now = rig.until(&run.unwrap().run, "break", over).await;
        assert_eq!(now.state, RunState::Failed, "{shell:?}");
        assert_eq!(now.steps[0].state, RunStepState::Failed);
        assert_eq!(now.steps[1].state, RunStepState::Waiting);
    }
}

/// The holder of a terminal died (no memory, say): nobody can press Stop under it.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_runs_end_with_a_terminal_that_was_gone_before() {
    for leftovers in [true, false] {
        let Some(rig) = Rig::start().await else {
            return;
        };
        let pid = rig.dir.path().join("pid");
        rig.start_run(&["echo $$ > pid; sleep 300"]).await.unwrap();
        assert!(common::poll_until(Duration::from_secs(10), || async { pid.exists() }).await);
        let pid: u32 = std::fs::read_to_string(&pid)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let id = rig.id.clone();
        // While it answers, the one that only clears up takes nothing away.
        let early = rig.ask(Request::Reap { id: id.clone() }).await;
        assert_eq!(early.unwrap_err(), "not-stale");
        assert_eq!(rig.runs().await.len(), 1);

        let holders = rig.cfg.run_dir.join("s");
        let sock = holders.join(format!("{id}.sock"));
        let mut cmd = std::process::Command::new(&rig.cfg.tmux_bin);
        cmd.arg("-S").arg(&sock).arg("kill-server");
        common::run_bounded(&mut cmd, Duration::from_secs(5));
        if leftovers {
            rig.ask(Request::Reap { id }).await.unwrap();
        } else {
            let _ = std::fs::remove_file(&sock);
            let _ = std::fs::remove_dir_all(holders.join(&id));
            let grace_secs = Some(1);
            let gone = rig.ask(Request::Kill { id, grace_secs }).await;
            assert_eq!(gone.unwrap_err(), "not-found");
        }
        assert!(rig.runs().await.is_empty(), "leftovers={leftovers}");
        assert!(common::pid_gone(pid), "leftovers={leftovers}");
    }
}

/// A server of a run that has no terminal in it: nothing is at work, and the
/// person can clear it away.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_runs_without_their_terminal_are_lost_and_can_be_closed() {
    let Some(rig) = Rig::start().await else {
        return;
    };
    let run = rig.start_run(&["sleep 300"]).await.unwrap().run;
    let sock = rig.cfg.run_dir.join("runs/s").join(format!("{run}.sock"));
    let mut cmd = std::process::Command::new(&rig.cfg.tmux_bin);
    cmd.arg("-S").arg(sock).args(["kill-session", "-t", "kb"]);
    common::run_bounded(&mut cmd, Duration::from_secs(5));
    let lost = |r: &RunData| r.state == RunState::Lost;
    rig.until(&run, "no terminal", lost).await;
    let id = rig.id.clone();
    let closed = rig.ask(Request::RunClose { id, run }).await.unwrap();
    assert_eq!(closed["closed"], true);
    assert!(rig.runs().await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn term_int_runs_are_three_at_once_survive_the_runner_and_end_with_their_terminal() {
    let Some(rig) = Rig::start().await else {
        return;
    };
    // Nothing of a command that cannot be read is started or left.
    let bad = rig.start_run(&["echo first > made", "echo 'open"]).await;
    assert_eq!(bad.unwrap_err(), "run-syntax");
    assert!(!rig.dir.path().join("made").exists() && rig.runs().await.is_empty());

    for _ in 0..3 {
        rig.start_run(&["sleep 300"]).await.unwrap();
    }
    let fourth = rig.start_run(&["sleep 300"]).await;
    assert_eq!(fourth.unwrap_err(), "run-too-many");

    // Another runner on the same folder: what the next kb-termd finds.
    let next = Runner::direct(rig.cfg.clone());
    let id = rig.id.clone();
    let found = dispatch(&next, &Request::RunList { id }).await;
    let Response::Ok { data } = found else {
        panic!("{found:?}");
    };
    let found: RunsData = serde_json::from_value(data).unwrap();
    assert_eq!(found.runs.len(), 3);
    assert!(found.runs.iter().all(|r| r.state == RunState::Running));

    let kill = Request::Kill {
        id: rig.id.clone(),
        grace_secs: Some(1),
    };
    rig.ask(kill).await.unwrap();
    assert!(rig.runs().await.is_empty());
}
