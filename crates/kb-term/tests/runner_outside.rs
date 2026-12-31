//! Ending a program that runs outside kb, on real programs in real terminals.
//! Every program here is a shell under the name of a harness, started by its own
//! test, and only those are ever signalled: the `/proc` the runner reads is a
//! folder in which they are the only ones.

use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::symlink;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime};

use kb_term::pty::open_pty;
use kb_term::runner::holders::{Host, Terminals};
use kb_term::runner::outside::{check, end, Times};
use kb_term::runner::tail::project_slug;
use kb_term::wire::Harness;

const A: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f9";
const B: &str = "11112222333344445555666677778888";
const BOTH: [Harness; 2] = [Harness::Claude, Harness::Omp];

/// Wait for the person, as an agent does.
const WAITS: &str = "printf ready; while read -r line; do :; done";

fn times() -> Times {
    Times {
        gap: Duration::from_millis(400),
        quiet: Duration::from_secs(10),
        wait: Duration::from_secs(20),
    }
}

/// A host on which nothing runs but what the test starts.
struct Lab {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    host: Host,
}

/// A program of the test, and its terminal.
struct Program {
    child: Child,
    master: Option<OwnedFd>,
    slave: Option<OwnedFd>,
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Program {
    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// The last input was `ago`.
    fn last_input(&self, ago: Duration) {
        let slave = self.slave.as_ref().unwrap().try_clone().unwrap();
        let at = SystemTime::now() - ago;
        std::fs::File::from(slave)
            .set_times(std::fs::FileTimes::new().set_accessed(at))
            .unwrap();
    }

    fn type_a_line(&self) {
        let master = self.master.as_ref().unwrap().try_clone().unwrap();
        std::fs::File::from(master).write_all(b"hello\n").unwrap();
    }

    /// It got no signal: a moment later it still runs.
    fn assert_alive(&mut self, what: &str) {
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(self.child.try_wait().unwrap(), None, "{what}: it ended");
    }

    fn how_it_ended(&mut self) -> ExitStatus {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < until, "it still runs");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_for_ready(&self) {
        let master = self.master.as_ref().unwrap().try_clone().unwrap();
        let mut master = std::fs::File::from(master);
        let (mut text, mut buf) = (Vec::new(), [0u8; 256]);
        let until = Instant::now() + Duration::from_secs(20);
        while !text.windows(5).any(|w| w == b"ready") {
            assert!(Instant::now() < until, "the program did not start");
            match master.read(&mut buf) {
                Ok(n) => text.extend_from_slice(&buf[..n]),
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }
}

impl Lab {
    fn new() -> Lab {
        let tmp = tempfile::tempdir().unwrap();
        // The real path: the kernel names open files by it.
        let root = tmp.path().canonicalize().unwrap();
        for dir in [
            "bin",
            "proc",
            "work",
            "claude/sessions",
            "claude/projects",
            "agent/sessions/--work--",
        ] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        symlink("/proc/stat", root.join("proc/stat")).unwrap();
        for harness in BOTH {
            symlink("/bin/sh", root.join("bin").join(harness.as_str())).unwrap();
        }
        // SAFETY: getuid takes nothing and cannot fail.
        let uid = unsafe { libc::getuid() };
        Lab {
            host: Host {
                proc_root: root.join("proc"),
                uid,
                claude_sessions: Some(root.join("claude/sessions")),
                omp_agent: Some(root.join("agent")),
                terminals: Terminals::Units,
            },
            root,
            _tmp: tmp,
        }
    }

    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    fn proc_dir(&self, p: &Program) -> PathBuf {
        self.host.proc_root.join(p.pid().to_string())
    }

    /// The conversation's file, where the harness keeps it.
    fn file(&self, harness: Harness, sid: &str) -> PathBuf {
        match harness {
            Harness::Claude => {
                let folder = project_slug(self.work().to_str().unwrap());
                let folder = self.root.join("claude/projects").join(folder);
                folder.join(format!("{sid}.jsonl"))
            }
            _ => self.root.join(format!(
                "agent/sessions/--work--/2026-12-30T10-00-00-000Z_{sid}.jsonl"
            )),
        }
    }

    /// Replace a file of the program's folder in `/proc`.
    fn say(&self, p: &Program, name: &str, text: &str) {
        let path = self.proc_dir(p).join(name);
        let _ = std::fs::remove_file(&path);
        std::fs::write(path, text).unwrap();
    }

    fn stat(&self, p: &Program) -> String {
        std::fs::read_to_string(format!("/proc/{}/stat", p.pid())).unwrap()
    }

    /// The record Claude keeps of itself; `status` is raw JSON.
    fn claude_says(&self, p: &Program, sid: &str, status: &str) {
        let stat = self.stat(p);
        let start = stat[stat.rfind(')').unwrap() + 1..]
            .split_whitespace()
            .nth(19)
            .unwrap();
        let pid = p.pid();
        let cwd = self.work();
        std::fs::write(
            self.root.join(format!("claude/sessions/{pid}.json")),
            format!(
                r#"{{"pid":{pid},"sessionId":"{sid}","cwd":"{}","procStart":"{start}","kind":"interactive","status":{status},"statusUpdatedAt":1798470653375}}"#,
                cwd.display()
            ),
        )
        .unwrap();
    }

    fn start(&self, harness: Harness, sid: &str, script: &str, at_terminal: bool) -> Program {
        let file = self.file(harness, sid);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{}\n").unwrap();
        let mut cmd = Command::new(self.root.join("bin").join(harness.as_str()));
        // An omp holds the file of its session open.
        let open = match harness {
            Harness::Omp => "exec 9>>\"$1\"; ",
            _ => "",
        };
        cmd.args(["-c", &format!("{open}{script}"), "sh"]).arg(file);
        cmd.current_dir(self.work());
        let (master, slave) = if at_terminal {
            let (master, slave) = open_pty(80, 24, 720, 432).unwrap();
            let end = || Stdio::from(slave.try_clone().unwrap());
            cmd.stdin(end()).stdout(end()).stderr(end());
            // SAFETY: both calls are async-signal-safe and touch no memory.
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY, 0) == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            (Some(master), Some(slave))
        } else {
            // SAFETY: as above.
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            cmd.stdin(Stdio::piped()).stdout(Stdio::null());
            (None, None)
        };
        let child = cmd.spawn().unwrap();
        let p = Program {
            child,
            master,
            slave,
        };
        let dir = self.proc_dir(&p);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["stat", "status", "comm", "fd"] {
            symlink(format!("/proc/{}/{name}", p.pid()), dir.join(name)).unwrap();
        }
        // The kernel's own link, not a link to it: it is read, not followed.
        let cwd = std::fs::read_link(format!("/proc/{}/cwd", p.pid())).unwrap();
        symlink(cwd, dir.join("cwd")).unwrap();
        self.say(&p, "cgroup", "0::/user.slice/session-3.scope\n");
        if harness == Harness::Claude {
            self.claude_says(&p, sid, "\"idle\"");
        }
        if at_terminal {
            p.wait_for_ready();
            p.last_input(Duration::from_secs(3600));
        }
        p
    }

    /// An agent that waits for the person, who has been away for an hour.
    fn idle(&self, harness: Harness, sid: &str) -> Program {
        self.start(harness, sid, WAITS, true)
    }

    /// The mark of a check, or the word of its refusal.
    async fn check(&self, harness: Harness, sid: &str) -> Result<String, String> {
        let done = check(self.host.clone(), harness, sid, &times()).await;
        done.map(|d| d.seen).map_err(|e| e.code().to_string())
    }

    /// Whether the program is gone, or the word of the refusal.
    async fn end(&self, harness: Harness, sid: &str, seen: &str) -> Result<bool, String> {
        let done = end(self.host.clone(), harness, sid, seen, &times()).await;
        if let Ok(data) = &done {
            assert_eq!(Path::new(&data.cwd), self.work(), "{harness:?}");
        }
        done.map(|d| d.gone).map_err(|e| e.code().to_string())
    }

    /// The check and the end both refuse with `word`, and `p` still runs.
    async fn refuses(&self, harness: Harness, sid: &str, p: &mut Program, word: &str, what: &str) {
        let what = format!("{harness:?} {what}");
        let word = Err(format!("outside:{word}"));
        let checked = self.check(harness, sid).await.map(|_| true);
        assert_eq!(checked, word, "{what}");
        assert_eq!(self.end(harness, sid, "any").await, word, "{what}");
        p.assert_alive(&what);
    }
}

#[tokio::test]
async fn an_idle_program_ends_by_one_sigterm_and_the_others_stay() {
    for h in BOTH {
        let lab = Lab::new();
        let mut p = lab.idle(h, A);
        let mut other = lab.idle(h, B);
        let seen = lab.check(h, A).await.unwrap();
        assert_eq!(lab.check(h, A).await.as_ref(), Ok(&seen), "{h:?}: it reads");
        p.assert_alive("a check");
        assert_eq!(lab.end(h, A, &seen).await, Ok(true), "{h:?}");
        assert_eq!(p.how_it_ended().signal(), Some(libc::SIGTERM), "{h:?}");
        other.assert_alive("the other session");
        assert_eq!(lab.check(h, A).await, Err("outside:nobody".to_string()));
    }
}

#[tokio::test]
async fn another_session_and_two_programs_on_one_stop_nothing() {
    for h in BOTH {
        let lab = Lab::new();
        let mut p = lab.idle(h, A);
        lab.refuses(h, B, &mut p, "nobody", "another session").await;
        let mut second = lab.idle(h, A);
        lab.refuses(h, A, &mut p, "two", "two programs").await;
        second.assert_alive("the second program");
    }
}

#[tokio::test]
async fn a_program_that_may_hold_the_session_too_stops_nothing() {
    for h in BOTH {
        let lab = Lab::new();
        let mut p = lab.idle(h, A);
        // Of this one kb does not know the session: no record, no open file.
        let mut silent = lab.idle(h, B);
        match h {
            Harness::Claude => {
                let record = format!("claude/sessions/{}.json", silent.pid());
                std::fs::remove_file(lab.root.join(record)).unwrap();
            }
            _ => {
                let fd = lab.proc_dir(&silent).join("fd");
                std::fs::remove_file(&fd).unwrap();
                std::fs::create_dir(&fd).unwrap();
            }
        }
        lab.refuses(h, A, &mut p, "unclear", "an unknown one").await;
        silent.assert_alive("the unknown one");
        // It is not known where the harness keeps its files.
        let mut lab = lab;
        lab.host.claude_sessions = None;
        lab.host.omp_agent = None;
        lab.refuses(h, A, &mut p, "unclear", "nothing to read")
            .await;
    }
}

#[tokio::test]
async fn a_program_in_a_terminal_of_kb_or_in_an_unknown_place_is_not_ended() {
    for h in BOTH {
        let lab = Lab::new();
        let mut p = lab.idle(h, A);
        let unit = "0::/user.slice/app.slice/kb-term@abcd1234.service\n";
        lab.say(&p, "cgroup", unit);
        lab.refuses(h, A, &mut p, "inside", "inside").await;
        std::fs::remove_file(lab.proc_dir(&p).join("cgroup")).unwrap();
        lab.refuses(h, A, &mut p, "unclear", "no place").await;
    }
}

#[tokio::test]
async fn a_program_nobody_sits_at_is_not_ended() {
    for h in BOTH {
        // Without a terminal: a print run, a batch run.
        let lab = Lab::new();
        let mut p = lab.start(h, A, "while read -r line; do :; done", false);
        if h == Harness::Omp {
            // Without `ready` on a terminal: until it holds its file.
            let fd = lab.proc_dir(&p).join("fd/9");
            let until = Instant::now() + Duration::from_secs(20);
            while !fd.exists() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        lab.refuses(h, A, &mut p, "unclear", "no terminal").await;

        // In a terminal, with something else in front of it (field 8).
        let lab = Lab::new();
        let mut p = lab.idle(h, A);
        let stat = lab.stat(&p);
        let cut = stat.rfind(')').unwrap() + 1;
        let mut fields: Vec<&str> = stat[cut..].split_whitespace().collect();
        fields[5] = "1";
        let behind = format!("{} {}\n", &stat[..cut], fields.join(" "));
        lab.say(&p, "stat", &behind);
        lab.refuses(h, A, &mut p, "terminal", "behind").await;

        // Its input is something else than that terminal.
        let lab = Lab::new();
        let mut p = lab.start(h, A, ELSEWHERE, true);
        lab.refuses(h, A, &mut p, "terminal", "other input").await;

        // Suspended.
        let lab = Lab::new();
        let mut p = lab.idle(h, A);
        signal(&p, libc::SIGSTOP);
        let until = Instant::now() + Duration::from_secs(20);
        while !lab.stat(&p).contains(") T ") && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        lab.refuses(h, A, &mut p, "terminal", "suspended").await;
        signal(&p, libc::SIGCONT);
        p.assert_alive("continued");
    }
}

/// In front in its terminal, with its input from somewhere else. It must not read:
/// a shell puts what it reads from in the place of its input.
const ELSEWHERE: &str = "exec </dev/null; printf ready; while :; do sleep 1; done";

/// Signal a program this test started and still owns.
fn signal(p: &Program, sig: libc::c_int) {
    let pid = libc::pid_t::try_from(p.pid()).unwrap();
    // SAFETY: the child was not waited for, so the pid is still its own.
    assert_eq!(unsafe { libc::kill(pid, sig) }, 0);
}

#[tokio::test]
async fn a_claude_ends_only_while_it_says_idle() {
    let lab = Lab::new();
    let mut p = lab.idle(Harness::Claude, A);
    for (status, word) in [
        ("\"busy\"", "busy"),
        ("\"shell\"", "busy"),
        ("\"waiting\"", "busy"),
        ("\"Idle\"", "unclear"),
        ("\"dreaming\"", "unclear"),
        ("true", "unclear"),
        ("null", "unclear"),
    ] {
        lab.claude_says(&p, A, status);
        lab.refuses(Harness::Claude, A, &mut p, word, status).await;
    }
}

/// The one program that `p` has started, as the kernel lists it.
fn started_by(p: &Program) -> u32 {
    let parent = p.pid().to_string();
    let until = Instant::now() + Duration::from_secs(20);
    while Instant::now() < until {
        for entry in std::fs::read_dir("/proc").unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(pid) = name.parse::<u32>() else {
                continue;
            };
            let stat = std::fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
            let rest = stat.rfind(')').map_or("", |at| &stat[at + 1..]);
            if rest.split_whitespace().nth(1) == Some(parent.as_str()) {
                return pid;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("it started nothing");
}

#[tokio::test]
async fn an_agent_that_runs_a_command_of_the_person_is_not_ended() {
    for h in BOTH {
        let lab = Lab::new();
        let mut p = lab.start(h, A, &format!("sleep 30 & {WAITS}"), true);
        let written = |at: SystemTime| {
            let file = std::fs::File::options().append(true).open(lab.file(h, A));
            file.unwrap().set_modified(at).unwrap();
        };
        let runs = started_by(&p);
        let dir = lab.host.proc_root.join(runs.to_string());
        std::fs::create_dir(&dir).unwrap();
        symlink(format!("/proc/{runs}/stat"), dir.join("stat")).unwrap();
        std::fs::write(dir.join("comm"), "sleep\n").unwrap();
        // It began after the last line of the conversation.
        written(SystemTime::now() - Duration::from_secs(60));
        lab.refuses(h, A, &mut p, "unclear", "a command").await;
        // One from before that line is part of the turn, which the caller knows of.
        written(SystemTime::now());
        assert!(lab.check(h, A).await.is_ok());
        // kb's own watcher starts again whenever kb was away.
        written(SystemTime::now() - Duration::from_secs(60));
        std::fs::write(dir.join("comm"), "kb\n").unwrap();
        assert!(lab.check(h, A).await.is_ok());
        // What cannot be read is not nothing.
        std::fs::remove_file(dir.join("stat")).unwrap();
        std::fs::write(dir.join("stat"), "?").unwrap();
        lab.refuses(h, A, &mut p, "unclear", "unreadable").await;
    }
}

#[tokio::test]
async fn what_happens_between_the_question_and_the_stop_stops_nothing() {
    for h in BOTH {
        let lab = Lab::new();
        let mut p = lab.idle(h, A);
        let input = || Err("outside:input".to_string());
        // Somebody types there: the kernel notes it, and it is in use now.
        let seen = lab.check(h, A).await.unwrap();
        p.type_a_line();
        let until = Instant::now() + Duration::from_secs(20);
        while lab.check(h, A).await.is_ok() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(lab.check(h, A).await.map(|_| true), input(), "{h:?}");
        assert_eq!(lab.end(h, A, &seen).await, input(), "{h:?}: typed");
        // Long enough ago to ask again, and still after the first question.
        p.last_input(Duration::from_secs(60));
        let now = lab.check(h, A).await.unwrap();
        assert_ne!(now, seen, "{h:?}");
        assert_eq!(lab.end(h, A, &seen).await, input(), "{h:?}: old question");
        // The conversation went on.
        let more = || {
            let mut file = std::fs::File::options()
                .append(true)
                .open(lab.file(h, A))
                .unwrap();
            file.write_all(b"{}\n").unwrap();
        };
        more();
        assert_eq!(lab.end(h, A, &now).await, input(), "{h:?}: a new line");
        // The same between the two looks.
        let now = lab.check(h, A).await.unwrap();
        let (done, ()) = tokio::join!(lab.end(h, A, &now), async {
            tokio::time::sleep(times().gap / 2).await;
            more();
        });
        assert_eq!(done, input(), "{h:?}: a line in the gap");
        p.assert_alive("nothing was stopped");
        // Whoever asked is gone before the signal: nobody would go on with it.
        p.last_input(Duration::from_secs(60));
        let now = lab.check(h, A).await.unwrap();
        let left = tokio::time::timeout(times().gap / 2, lab.end(h, A, &now)).await;
        assert!(left.is_err(), "{h:?}: it ended before the second look");
        std::thread::sleep(times().gap);
        p.assert_alive("nobody waits for the answer");
    }
}

#[tokio::test]
async fn a_program_updated_while_it_runs_ends_like_any_other() {
    for h in BOTH {
        let lab = Lab::new();
        let bin = lab.root.join("bin").join(h.as_str());
        std::fs::remove_file(&bin).unwrap();
        // A child writes the file: see `common/write_script.rs`.
        let copied = Command::new("cp")
            .args(["-L", "/bin/sh"])
            .arg(&bin)
            .status();
        assert!(copied.unwrap().success());
        let mut p = lab.idle(h, A);
        std::fs::remove_file(&bin).unwrap();
        let exe = std::fs::read_link(format!("/proc/{}/exe", p.pid())).unwrap();
        assert!(exe.to_string_lossy().ends_with(" (deleted)"), "{exe:?}");
        let seen = lab.check(h, A).await.unwrap();
        assert_eq!(lab.end(h, A, &seen).await, Ok(true), "{h:?}");
        p.how_it_ended();
    }
}

#[tokio::test]
async fn a_program_that_ignores_the_request_is_not_forced_and_not_asked_twice() {
    for h in BOTH {
        let lab = Lab::new();
        let mut p = lab.start(h, A, &format!("trap '' TERM; {WAITS}"), true);
        let seen = lab.check(h, A).await.unwrap();
        let mut short = times();
        short.wait = Duration::from_millis(300);
        let done = end(lab.host.clone(), h, A, &seen, &short).await.unwrap();
        assert!(!done.gone, "{h:?}");
        p.assert_alive("never SIGKILL");
        lab.refuses(h, A, &mut p, "asked", "a second time").await;
    }
}

#[tokio::test]
async fn without_the_folder_or_the_conversation_nothing_is_stopped() {
    for h in BOTH {
        let lab = Lab::new();
        let mut p = lab.idle(h, A);
        std::fs::remove_dir(lab.work()).unwrap();
        lab.refuses(h, A, &mut p, "folder", "no folder").await;

        let lab = Lab::new();
        let mut p = lab.idle(h, A);
        std::fs::remove_file(lab.file(h, A)).unwrap();
        // An omp whose open file has no name any more may hold any session.
        let word = match h {
            Harness::Claude => "not_saved",
            _ => "unclear",
        };
        lab.refuses(h, A, &mut p, word, "no file").await;
    }
}

#[tokio::test]
async fn a_program_that_is_not_surely_this_users_is_not_ended() {
    for h in BOTH {
        let lab = Lab::new();
        let mut p = lab.idle(h, A);
        let uid = lab.host.uid;
        let other = uid + 1;
        // It got the rights of another user on the way.
        lab.say(
            &p,
            "status",
            &format!("Uid:\t{uid}\t{other}\t{other}\t{other}\n"),
        );
        lab.refuses(h, A, &mut p, "unclear", "other rights").await;
        std::fs::remove_file(lab.proc_dir(&p).join("status")).unwrap();
        lab.refuses(h, A, &mut p, "unclear", "no owner").await;
    }
}
