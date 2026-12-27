//! `kb-term turn` with real processes: who runs when, what the command gets and
//! gives back, and that nothing of a job outlives the reasons to end it. Every
//! test has a run folder of its own. They wait for conditions, never for times.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const KB_TERM: &str = env!("CARGO_BIN_EXE_kb-term");

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < end, "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A process that ended counts as gone, collected or not.
fn is_gone(pid: u32) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let state = stat.rsplit(')').next().unwrap_or("").trim_start();
    state.is_empty() || state.starts_with(['Z', 'X'])
}

fn signal(pid: u32, sig: libc::c_int) {
    // SAFETY: a plain signal to a process this test started and did not collect.
    assert_eq!(unsafe { libc::kill(pid.cast_signed(), sig) }, 0);
}

/// One `kb-term turn` with a command; ended with everything in it when dropped.
struct Job(Option<Child>);

impl Job {
    fn child(&mut self) -> &mut Child {
        self.0.as_mut().unwrap()
    }

    fn pid(&self) -> u32 {
        self.0.as_ref().unwrap().id()
    }

    /// Let a job that reads its stdin come to its end.
    fn release(&mut self) {
        drop(self.child().stdin.take());
    }

    fn line(&mut self) -> String {
        first_line(self.child().stdout.take().unwrap())
    }

    fn end(mut self) -> Output {
        let child = self.child();
        until("the end of a job", || child.try_wait().unwrap().is_some());
        self.0.take().unwrap().wait_with_output().unwrap()
    }

    fn code(self) -> Option<i32> {
        self.end().status.code()
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn first_line(from: impl Read) -> String {
    let mut line = String::new();
    BufReader::new(from).read_line(&mut line).unwrap();
    line.trim_end().to_string()
}

struct Host {
    dir: tempfile::TempDir,
}

impl Host {
    fn new() -> Host {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("run")).unwrap();
        std::fs::create_dir(dir.path().join("demo")).unwrap();
        Host { dir }
    }

    /// The folder every job runs in.
    fn demo(&self) -> PathBuf {
        self.dir.path().join("demo")
    }

    fn text(&self, file: &str) -> String {
        std::fs::read_to_string(self.demo().join(file)).unwrap_or_default()
    }

    /// `program args` away from this machine's own queue and settings.
    fn command(&self, program: &str, args: &[&str]) -> Command {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .current_dir(self.demo())
            .env("HOME", self.dir.path())
            .env("KB_TERM_RUN_DIR", self.dir.path().join("run"))
            .env_remove("KB_TERM_ID")
            .env_remove("KB_TERM_TURN_ID")
            .env_remove("KB_TERM_TURNS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    fn turn(&self, args: &[&str]) -> Command {
        let mut cmd = self.command(KB_TERM, &["turn"]);
        cmd.args(args);
        cmd
    }

    fn start(&self, args: &[&str]) -> Job {
        Job(Some(self.turn(args).spawn().unwrap()))
    }

    /// `sh -c script` as a job.
    fn sh(&self, script: &str) -> Job {
        self.start(&["--", "sh", "-c", script])
    }

    /// `(name, state, id)` of everybody in the queue.
    fn rows(&self) -> Vec<(String, String, String)> {
        let out = self.turn(&["--list", "--json"]).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let list: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let word = |row: &serde_json::Value, key: &str| row[key].as_str().unwrap().to_string();
        list["turns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (word(r, "name"), word(r, "state"), word(r, "id")))
            .collect()
    }

    /// Start a job that lasts until it is released, and see it in `state`.
    fn holder(&self, name: &str, state: &str) -> (Job, String) {
        let job = self.start(&["--name", name, "--", "cat"]);
        let mut id = String::new();
        until(&format!("{name} {state}"), || {
            let row = self
                .rows()
                .into_iter()
                .find(|r| r.0 == name && r.1 == state);
            id = row.map_or(String::new(), |r| r.2);
            !id.is_empty()
        });
        (job, id)
    }

    fn act(&self, what: &str, id: &str) -> Option<i32> {
        self.turn(&[what, id]).status().unwrap().code()
    }
}

#[test]
fn the_exit_code_is_the_commands() {
    let host = Host::new();
    assert_eq!(host.start(&["--", "true"]).code(), Some(0));
    assert_eq!(host.start(&["--", "false"]).code(), Some(1));
    assert_eq!(host.sh("exit 7").code(), Some(7));
    assert_eq!(host.sh("kill -9 $$").code(), Some(137));
    assert_eq!(host.start(&["--", "./no-such-program"]).code(), Some(127));
    std::fs::write(host.demo().join("plain.txt"), "x").unwrap();
    assert_eq!(host.start(&["--", "./plain.txt"]).code(), Some(126));
    assert_eq!(host.start(&["true"]).code(), Some(2), "no -- before it");
    assert_eq!(host.start(&["--"]).code(), Some(2));
    assert!(host.rows().is_empty(), "nobody stays in the queue");
}

#[test]
fn the_command_gets_what_the_caller_has_and_a_low_priority() {
    let host = Host::new();
    let script = "cat; echo to-stderr >&2; pwd; echo \"$SYNTHETIC\"; cut -d' ' -f19 /proc/$$/stat";
    let mut cmd = host.turn(&["--", "sh", "-c", script]);
    let mut job = Job(Some(cmd.env("SYNTHETIC", "value").spawn().unwrap()));
    let stdin = job.child().stdin.as_mut().unwrap();
    stdin.write_all(b"typed\n").unwrap();
    job.release();
    let out = job.end();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    let demo = std::fs::canonicalize(host.demo()).unwrap();
    assert_eq!(lines[..3], ["typed", demo.to_str().unwrap(), "value"]);
    assert!(lines[3].parse::<i32>().unwrap() >= 10, "niceness: {stdout}");
    // It did not wait, so it has nothing to say.
    assert_eq!(String::from_utf8(out.stderr).unwrap(), "to-stderr\n");
}

#[test]
fn jobs_run_in_their_order_and_first_changes_it() {
    let host = Host::new();
    let (mut a, a_id) = host.holder("a", "running");
    let next = |name: &str| {
        let script = format!("echo {name} >> log");
        let job = host.start(&["--name", name, "--", "sh", "-c", &script]);
        until(name, || host.rows().iter().any(|r| r.0 == name));
        job
    };
    let (mut b, c) = (next("b"), next("c"));
    let said = first_line(b.child().stderr.take().unwrap());
    let start = "kb-term: waiting: 1 before me, now runs: a in demo, since ";
    assert!(said.starts_with(start), "{said}");
    let c_id = host.rows()[2].2.clone();
    assert_eq!(host.act("--first", &c_id), Some(0));
    let names: Vec<String> = host.rows().into_iter().map(|r| r.0).collect();
    assert_eq!(names, ["a", "c", "b"]);
    assert_eq!(host.act("--first", "zzzz9999"), Some(4));
    assert_eq!(host.act("--first", "not an id"), Some(2));
    assert_eq!(host.text("log"), "", "nobody ran beside a");
    a.release();
    assert_eq!(a.code(), Some(0));
    assert_eq!((b.code(), c.code()), (Some(0), Some(0)));
    assert_eq!(host.text("log"), "c\nb\n");
    assert_eq!(host.act("--stop", &a_id), Some(4), "it is over");
}

/// Many start at the same moment. The folder each of them creates is there only
/// while one runs, so a second one beside it would fail to create it.
#[test]
fn never_do_two_run_at_once() {
    let host = Host::new();
    let script = "mkdir busy || exit 9; sleep 0.02; echo x >> ran; rmdir busy";
    let jobs: Vec<Job> = (0..8).map(|_| host.sh(script)).collect();
    for job in jobs {
        assert_eq!(job.code(), Some(0));
    }
    assert_eq!(host.text("ran").lines().count(), 8);
    assert!(host.rows().is_empty());
}

#[test]
fn a_limit_of_two_lets_two_run_and_the_third_wait() {
    let host = Host::new();
    let share = host.dir.path().join(".local/share/kb-term");
    std::fs::create_dir_all(&share).unwrap();
    std::fs::write(share.join("turns"), "2\n").unwrap();
    let (mut a, _) = host.holder("a", "running");
    let (_b, _) = host.holder("b", "running");
    let (_c, _) = host.holder("c", "waiting");
    a.release();
    assert_eq!(a.code(), Some(0));
    until("c runs", || host.rows().iter().all(|r| r.1 == "running"));
    assert_eq!(host.rows().len(), 2);
}

#[test]
fn a_job_inside_a_job_does_not_wait_for_itself() {
    let host = Host::new();
    let inner = format!("'{KB_TERM}' turn -- sh -c 'echo inner; exit 6'");
    let out = host.sh(&inner).end();
    assert_eq!(out.status.code(), Some(6));
    assert_eq!(out.stdout, b"inner\n");
    // The id of a job that is over is no way past the queue.
    let _a = host.holder("a", "running");
    let mut cmd = host.turn(&["--max-wait", "0", "--", "true"]);
    let late = cmd.env("KB_TERM_TURN_ID", "zzzz9999").status().unwrap();
    assert_eq!(late.code(), Some(75));
}

#[test]
fn when_the_wait_is_too_long_nothing_runs() {
    let host = Host::new();
    let _a = host.holder("a", "running");
    let out = host
        .start(&["--max-wait", "0s", "--", "touch", "ran"])
        .end();
    assert_eq!(out.status.code(), Some(75));
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(said.contains("nothing ran"), "{said}");
    assert!(!host.demo().join("ran").exists());
    assert_eq!(host.rows().len(), 1, "it left the queue");
}

#[test]
fn a_signal_reaches_the_whole_command_and_its_answer_comes_back() {
    let host = Host::new();
    let mut polite = host.sh("trap 'exit 5' TERM; echo ready; while :; do sleep 0.02; done");
    assert_eq!(polite.line(), "ready");
    signal(polite.pid(), libc::SIGTERM);
    assert_eq!(polite.code(), Some(5));

    let mut parent = host.sh("sleep 600 & echo $!; wait");
    let sleeper: u32 = parent.line().parse().unwrap();
    signal(parent.pid(), libc::SIGTERM);
    assert_eq!(parent.code(), Some(143));
    until("the end of the sleeper", || is_gone(sleeper));
}

#[test]
fn a_waiting_job_leaves_at_a_signal() {
    let host = Host::new();
    let _a = host.holder("a", "running");
    let (b, _) = host.holder("b", "waiting");
    signal(b.pid(), libc::SIGTERM);
    assert_eq!(b.code(), Some(143));
    assert_eq!(host.rows().len(), 1);
}

#[test]
fn a_killed_job_takes_its_command_along_and_the_next_one_runs() {
    let host = Host::new();
    let mut a = host.sh("sleep 600 & echo $!; wait");
    let sleeper: u32 = a.line().parse().unwrap();
    let (b, _) = host.holder("b", "waiting");
    let (mut c, _) = host.holder("c", "waiting");
    // Neither is collected: the queue has to see through that.
    signal(b.pid(), libc::SIGKILL);
    signal(a.pid(), libc::SIGKILL);
    until("the end of the command", || is_gone(sleeper));
    let runs = |name: &str| {
        let rows = host.rows();
        rows.iter().any(|r| r.0 == name && r.1 == "running")
    };
    until("c runs", || runs("c"));
    assert_eq!(host.rows().len(), 1);
    c.release();
    assert_eq!(c.code(), Some(0));
}

#[test]
fn stop_ends_a_job_that_runs_and_one_that_waits() {
    let host = Host::new();
    let mut a = host.sh("sleep 600 & echo $!; wait");
    let sleeper: u32 = a.line().parse().unwrap();
    let a_id = host.rows()[0].2.clone();
    let b = host.start(&["--name", "b", "--", "touch", "ran"]);
    until("b waits", || host.rows().len() == 2);
    let b_id = host.rows()[1].2.clone();
    for (job, id) in [(b, b_id), (a, a_id)] {
        assert_eq!(host.act("--stop", &id), Some(0));
        let out = job.end();
        assert_eq!(out.status.code(), Some(143));
        let said = String::from_utf8(out.stderr).unwrap();
        assert!(said.contains("somebody ended this job"), "{said}");
    }
    assert!(is_gone(sleeper), "nothing of a stopped job is left");
    assert!(!host.demo().join("ran").exists());
    assert!(host.rows().is_empty());
}

/// The shell of an agent is killed: its job must not go on for nobody.
#[test]
fn a_job_ends_when_its_caller_is_gone_unless_it_was_told_to_stay() {
    let host = Host::new();
    let caller = |how: &str| {
        let script = format!("{how} '{KB_TERM}' turn -- sh -c 'echo $$; exec sleep 600' & wait");
        let mut shell = Job(Some(host.command("sh", &["-c", &script]).spawn().unwrap()));
        let command: u32 = shell.line().parse().unwrap();
        (shell, command)
    };
    let (shell, command) = caller("");
    drop(shell);
    until("the end of the command", || is_gone(command));

    let (shell, command) = caller("nohup");
    drop(shell);
    // It looks for its caller once a second.
    std::thread::sleep(Duration::from_millis(1_500));
    assert!(!is_gone(command));
    let id = host.rows()[0].2.clone();
    assert_eq!(host.act("--stop", &id), Some(0));
    until("the end of the command", || is_gone(command));
}

#[test]
fn the_list_names_the_task_the_folder_and_the_terminal() {
    let host = Host::new();
    let empty = host.turn(&["--list"]).output().unwrap();
    assert_eq!(empty.stdout, b"No heavy jobs.\n");
    std::fs::write(host.demo().join("task.sh"), "sleep 600\n").unwrap();
    let mut cmd = host.turn(&["--", "sh", "task.sh", "hunter2"]);
    let job = cmd.env("KB_TERM_ID", "abcd1234").spawn().unwrap();
    let _job = Job(Some(job));
    let mut text = String::new();
    until("the job runs", || {
        let out = host.turn(&["--list"]).output().unwrap();
        text = String::from_utf8(out.stdout).unwrap();
        text.contains("runs")
    });
    let named = "sh task.sh (demo)  terminal abcd1234";
    assert!(text.contains(named), "{text}");
    assert!(!text.contains("hunter2"), "{text}");
    let folder = host.dir.path().join("run/turns");
    assert!(!everything_in(&folder).contains("hunter2"));
}

fn everything_in(dir: &Path) -> String {
    let files = std::fs::read_dir(dir).unwrap().flatten();
    files
        .map(|f| std::fs::read_to_string(f.path()).unwrap_or_default())
        .collect()
}
