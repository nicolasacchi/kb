//! `kb-term turn`: wait for the turn, run the command, and the three verbs that
//! look at the queue and change it.
//!
//! Everything said here goes to stderr: stdout belongs to the command. While it
//! waits it says where it stands when that changes and at least once a minute,
//! one line each, so that an agent whose tool gives up on a silent command sees
//! that this one lives.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::job::{self, Caller, Guard, Signals, EXIT_STOPPED};
use super::{
    allowed, data, default_dir, unix_secs, NewTicket, Place, Process, Queue, Step, Ticket,
    TURN_ID_ENV,
};
use crate::runner::ids::valid_id;
use crate::runner::meta::clean_label;
use crate::wire::{TurnAct, TurnState};

/// `--max-wait` is over: try again later (`EX_TEMPFAIL` of sysexits).
const EXIT_NOT_NOW: u8 = 75;
/// The queue could not be used.
const EXIT_FAILED: u8 = 1;
const EXIT_USAGE: u8 = 2;
/// No job by that id, as with the other verbs.
const EXIT_NOT_FOUND: u8 = 4;

/// Said when somebody pressed Stop, so that the agent knows it was no crash.
pub(super) const STOPPED: &str = "kb-term: somebody ended this job from the list of heavy jobs";

/// The longest silence while waiting.
const SAY_AGAIN: Duration = Duration::from_secs(60);

/// The next in the queue looks this often; one further back less, up to a second.
const LOOK: Duration = Duration::from_millis(200);

/// The longest first word of a command that is shown.
const WORD_MAX_CHARS: usize = 24;

/// What `kb-term turn` was asked to do.
#[derive(Debug)]
pub enum TurnArgs {
    List {
        json: bool,
    },
    Act {
        id: String,
        act: TurnAct,
    },
    Run {
        name: Option<String>,
        max_wait: Option<Duration>,
        /// The program and its arguments. Never empty.
        command: Vec<OsString>,
    },
}

/// Do it and answer the exit code.
pub fn run(args: TurnArgs) -> u8 {
    let queue = default_dir().map(|dir| Queue::at(dir, PathBuf::from("/proc")));
    match args {
        TurnArgs::List { json } => match queue.and_then(|q| q.look()) {
            Ok(all) => list(&all, json),
            Err(e) => failed(&e),
        },
        TurnArgs::Act { id, act } => {
            if !valid_id(&id) {
                eprintln!("kb-term: {id:?} is not the id of a job (see kb-term turn --list)");
                return EXIT_USAGE;
            }
            match queue.and_then(|q| q.act(&id, act)) {
                Ok(Some(_)) => 0,
                Ok(None) => {
                    eprintln!("kb-term: no job {id} is in the queue");
                    EXIT_NOT_FOUND
                }
                Err(e) => failed(&e),
            }
        }
        TurnArgs::Run {
            name,
            max_wait,
            command,
        } => {
            if is_inside_a_job(queue.as_ref()) {
                return job::become_command(&command);
            }
            match queue {
                Ok(queue) => take_turn(&queue, name.as_deref(), max_wait, &command),
                Err(e) => failed(&e),
            }
        }
    }
}

fn failed(e: &io::Error) -> u8 {
    eprintln!("kb-term: the queue of heavy jobs cannot be used: {e}");
    EXIT_FAILED
}

/// Whether a job that runs called this one. The id alone is not enough: a server
/// that was once started by a job hands the variable on for ever.
fn is_inside_a_job(queue: Result<&Queue, &io::Error>) -> bool {
    let Ok(id) = std::env::var(TURN_ID_ENV) else {
        return false;
    };
    match queue.map(Queue::look) {
        Ok(Ok(all)) => all
            .iter()
            .any(|t| t.id == id && t.state == TurnState::Running),
        // Nobody can tell. To wait for oneself would never end.
        _ => true,
    }
}

fn take_turn(
    queue: &Queue,
    name: Option<&str>,
    max_wait: Option<Duration>,
    command: &[OsString],
) -> u8 {
    let caller = Caller::now();
    let signals = match Signals::hold() {
        Ok(signals) => signals,
        Err(e) => return failed(&e),
    };
    let joined = Process::of(std::process::id()).and_then(|owner| {
        queue.join(NewTicket {
            owner,
            name: name
                .and_then(clean_label)
                .unwrap_or_else(|| default_name(command)),
            folder: folder(std::env::current_dir().ok().as_deref()),
            term_id: std::env::var("KB_TERM_ID").ok().filter(|id| valid_id(id)),
        })
    });
    let mut me = match joined {
        Ok(ticket) => ticket,
        Err(e) => return failed(&e),
    };
    let code = match wait_for_turn(queue, &mut me, &signals, &caller, max_wait) {
        Ok(guard) => job::run(queue, &me, &guard, &signals, &caller, command),
        Err(code) => code,
    };
    if let Err(e) = queue.leave(&me.id) {
        // Its process is about to be gone, so the ticket counts no more.
        eprintln!("kb-term: the ticket of this job could not be removed: {e}");
    }
    code
}

/// Wait until the job may start. The guard that comes back already leads the
/// command's group and is named in the ticket. `Err` is an exit code.
fn wait_for_turn(
    queue: &Queue,
    me: &mut Ticket,
    signals: &Signals,
    caller: &Caller,
    max_wait: Option<Duration>,
) -> Result<Guard, u8> {
    let allowed = allowed();
    let from = Instant::now();
    let mut news = News::default();
    let mut guard = None;
    loop {
        // Most looks change nothing and need no lock.
        let seen = queue.look();
        let mut trouble = seen.as_ref().err().map(io::Error::to_string);
        let all = seen.unwrap_or_default();
        let place = Place::of(&all, &me.id);
        let asked_to_end = all.iter().any(|t| t.id == me.id && t.stop);
        if asked_to_end || place.as_ref().is_none_or(|p| p.is_next(allowed)) {
            let ready = match guard.take() {
                Some(ready) => ready,
                None => Guard::start().map_err(|e| failed(&e))?,
            };
            match queue.try_start(me, ready.process(), allowed) {
                Ok(Step::Run) => {
                    if news.last.is_some() {
                        let waited = age(from.elapsed().as_secs());
                        eprintln!("kb-term: my turn after {waited}, it starts now");
                    }
                    return Ok(ready);
                }
                Ok(Step::Stopped) => {
                    eprintln!("{STOPPED}");
                    return Err(EXIT_STOPPED);
                }
                Ok(Step::Wait) => {}
                Err(e) => trouble = Some(e.to_string()),
            }
            guard = Some(ready);
        }
        let waited = from.elapsed();
        if max_wait.is_some_and(|max| waited >= max) {
            eprintln!(
                "kb-term: it is not my turn after {}, so nothing ran; try again later",
                age(waited.as_secs())
            );
            return Err(EXIT_NOT_NOW);
        }
        if caller.is_gone() {
            return Err(128 + libc::SIGHUP as u8);
        }
        news.tell(place.as_ref(), trouble);
        let before = place.as_ref().map_or(1, Place::before);
        let mut pause = LOOK * u32::try_from(before.clamp(1, 5)).unwrap_or(5);
        if let Some(max) = max_wait {
            pause = pause.min(max.saturating_sub(waited));
        }
        match signals.wait_for(pause) {
            None | Some(libc::SIGCHLD) => {}
            Some(sig) => return Err(128 + sig as u8),
        }
    }
}

/// What was said last while waiting, and when.
#[derive(Default)]
struct News {
    last: Option<(Heard, Instant)>,
}

/// What makes a new line worth it: another place, another job that runs, or
/// another trouble. The time that passes does not.
#[derive(PartialEq, Eq)]
struct Heard {
    before: usize,
    running: Vec<String>,
    trouble: Option<String>,
}

impl News {
    fn tell(&mut self, place: Option<&Place>, trouble: Option<String>) {
        let before = place.map_or(0, Place::before);
        if before == 0 && trouble.is_none() {
            return;
        }
        let running = place.map_or(Vec::new(), |p| {
            p.running.iter().map(|t| t.id.clone()).collect()
        });
        let heard = Heard {
            before,
            running,
            trouble,
        };
        if self
            .last
            .as_ref()
            .is_some_and(|(last, at)| *last == heard && at.elapsed() < SAY_AGAIN)
        {
            return;
        }
        match (&heard.trouble, place) {
            (Some(e), _) => eprintln!("kb-term: waiting: the queue cannot be used now: {e}"),
            (None, Some(p)) => eprintln!("kb-term: {}", waiting_line(p, unix_secs())),
            (None, None) => {}
        }
        self.last = Some((heard, Instant::now()));
    }
}

fn waiting_line(place: &Place, now: i64) -> String {
    let runs: Vec<String> = place
        .running
        .iter()
        .map(|t| format!("{} in {}, since {}", t.name, t.folder, since(t, now)))
        .collect();
    let before = place.before();
    if runs.is_empty() {
        format!("waiting: {before} before me")
    } else {
        format!("waiting: {before} before me, now runs: {}", runs.join("; "))
    }
}

fn since(t: &Ticket, now: i64) -> String {
    age(u64::try_from(now - t.since_unix).unwrap_or(0))
}

fn age(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs} s"),
        60..3600 => format!("{} min", secs / 60),
        _ => format!("{} h {} min", secs / 3600, secs % 3600 / 60),
    }
}

fn list(all: &[Ticket], json: bool) -> u8 {
    if json {
        return match serde_json::to_string(&data(all)) {
            Ok(text) => {
                println!("{text}");
                0
            }
            Err(e) => failed(&e.into()),
        };
    }
    if all.is_empty() {
        println!("No heavy jobs.");
    }
    let now = unix_secs();
    for t in all {
        let state = match (t.state, t.stop) {
            (_, true) => "ending",
            (TurnState::Running, _) => "runs",
            (TurnState::Waiting, _) => "waits",
        };
        let terminal = t.term_id.as_ref();
        println!(
            "{}  {state:<6}  {:>10}  {} ({}){}",
            t.id,
            since(t, now),
            t.name,
            t.folder,
            terminal.map_or(String::new(), |id| format!("  terminal {id}"))
        );
    }
    0
}

/// The program and the word after it (`cargo test`), never more: a command line
/// can hold a password. The word counts only right after the program, because
/// behind an option it may be that option's value, and only when it looks like
/// the name of a task.
fn default_name(command: &[OsString]) -> String {
    let program = Path::new(&command[0])
        .file_name()
        .map_or(String::new(), |n| n.to_string_lossy().into_owned());
    let word = command
        .get(1)
        .and_then(|w| w.to_str())
        .filter(|w| is_task_word(w));
    let name = match word {
        Some(word) => format!("{program} {word}"),
        None => program,
    };
    clean_label(&name).unwrap_or_else(|| "a job".to_string())
}

fn is_task_word(word: &str) -> bool {
    word.len() <= WORD_MAX_CHARS
        && word.starts_with(|c: char| c.is_ascii_alphanumeric())
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
}

/// The last part of the path only: the rest says more about the host than a list
/// needs.
fn folder(dir: Option<&Path>) -> String {
    dir.and_then(Path::file_name)
        .and_then(|n| clean_label(&n.to_string_lossy()))
        .unwrap_or_else(|| "/".to_string())
}

/// A `--max-wait` value: a number of seconds, or a number with `s`, `m` or `h`.
pub fn parse_duration(text: &str) -> Result<Duration, String> {
    let (number, unit) = match text.strip_suffix(|c: char| "smh".contains(c)) {
        Some(number) => (number, &text[number.len()..]),
        None => (text, "s"),
    };
    let secs = match unit {
        "h" => 3600,
        "m" => 60,
        _ => 1,
    };
    number
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(secs))
        .map(Duration::from_secs)
        .ok_or_else(|| format!("{text:?} is not a time like 90s, 10m or 2h"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(words: &[&str]) -> String {
        let command: Vec<OsString> = words.iter().map(OsString::from).collect();
        default_name(&command)
    }

    #[test]
    fn a_name_says_the_task_and_never_a_secret() {
        assert_eq!(named(&["/usr/bin/cargo", "test", "-p", "x"]), "cargo test");
        assert_eq!(named(&["npm", "run"]), "npm run");
        assert_eq!(named(&["make"]), "make");
        assert_eq!(named(&["make", "-j8", "all"]), "make");
        for secret in [
            &["curl", "https://user:hunter2@example.test/x"][..],
            &["curl", "-H", "hunter2"],
            &["env", "TOKEN=hunter2", "make"],
            &["sh", "-c", "hunter2"],
            &["tool", "--token", "hunter2", "build"],
            &["tool", "hunter2hunter2hunter2hunter2"],
        ] {
            assert!(!named(secret).contains("hunter2"), "{secret:?}");
        }
        assert_eq!(folder(Some(Path::new("/work/demo"))), "demo");
        assert_eq!(folder(Some(Path::new("/"))), "/");
    }

    #[test]
    fn a_wait_is_seconds_minutes_or_hours() {
        for (text, secs) in [("0", 0), ("90", 90), ("10m", 600), ("2h", 7200)] {
            let want = Ok(Duration::from_secs(secs));
            assert_eq!(parse_duration(text), want, "{text}");
        }
        for bad in ["", "m", "-1", "1.5h", "1d", "99999999999999999999h"] {
            assert!(parse_duration(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_waiting_line_says_the_place_and_what_runs() {
        let runs = Ticket {
            id: "abcd1234".to_string(),
            number: 1,
            owner: Process { pid: 1, start: 1 },
            guard: None,
            state: TurnState::Running,
            name: "cargo test".to_string(),
            folder: "demo".to_string(),
            term_id: None,
            since_unix: 1_000,
            stop: false,
        };
        let mut place = Place {
            running: vec![runs],
            ahead: 1,
        };
        assert_eq!(
            waiting_line(&place, 1_250),
            "waiting: 2 before me, now runs: cargo test in demo, since 4 min"
        );
        place.running.clear();
        assert_eq!(waiting_line(&place, 1_250), "waiting: 1 before me");
        assert_eq!([age(59), age(3_661)], ["59 s", "1 h 1 min"]);
    }
}
