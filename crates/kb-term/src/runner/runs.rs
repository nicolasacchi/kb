//! RUNS: the commands of an answer in a small terminal of their own.
//!
//! **Where they live.** A run is a tmux holder like the one of a session, but in
//! a run dir of its own, `<run-dir>/runs`, behind a second [`Runner`] that only
//! this module and the splice of `run_stream` reach. Everything that lists,
//! searches, pauses, restores, captures or records terminals works on the first
//! one and so never meets a run.
//!
//! **How they run.** The steps are files of mode 0600 in the folder of the run,
//! never arguments. [`DRIVER`], a constant, reads them into ONE shell with `.`,
//! in order, so `cd` and `export` carry over. It writes `start-N` before a step
//! and `end-N` with its number after it, and that is all this module knows about
//! what happens inside. When a step fails the shell waits on a fifo: a `run_go`
//! writes the number of the step to go on with into it.
//!
//! **The shell** starts neither as a login nor as an interactive one, so there
//! are no aliases and no functions of a profile. The environment is the
//! allow-list of a pane and nothing of a harness; only PATH also comes from the
//! login setup ([`Runs::path`]), and `run_programs` asks that same PATH.
//!
//! **What is typed** goes from the page through the splice into the terminal.
//! Nothing here reads it. [`waits_hidden`] only asks the terminal line how it is
//! set. Neither a command nor its output is logged.

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::profiles;
use crate::runner::config::SupervisorKind;
use crate::runner::supervisor::Supervisor;
use crate::runner::tmux::Tmux;
use crate::runner::{discovery, exec, grid, ids, kill, launch};
use crate::runner::{Runner, RunnerConfig, RunnerError};
use crate::wire::{
    is_run_block, is_run_name, ExecShell, Hidden, Look, RunCloseData, RunData, RunProgramsData,
    RunRefusal, RunState, RunStep, RunStepState, RunTextData, RunsData, RUNS_LIVE_MAX,
    RUNS_OPEN_MAX, RUN_KEEP_SECS, RUN_LINE_MAX_BYTES, RUN_NAMES_MAX, RUN_RESULT_LINES,
    RUN_RESULT_MAX_BYTES, RUN_STEPS_MAX, RUN_TEXT_MAX_BYTES,
};

/// How a run introduces itself to the tap.
pub const HARNESS: &str = "run";

/// Holds the shell until the tap watches, then starts it with nothing in its
/// environment but what follows and what tmux says about the terminal.
const GATE: &str = "T=$1; S=$2; shift 2; \"$T\" -S \"$S\" wait-for kbterm-go; \
exec env -i \"TERM=$TERM\" COLORTERM=truecolor \"$@\"";

/// Runs the steps: `$1` is the folder of the run, `$2` how many there are. Only
/// builtins, and nothing a step can change the meaning of by `noclobber`.
///
/// Ctrl-C never leads to the next step: a program that takes it and ends with 0
/// looks like one that went well, so the shell ends by the trap (set again before
/// each step, which may have changed it), and it looks for `stopped` too. And a
/// step runs inside this loop: what it does to the loop with a bare `continue` or
/// `break` counts as its failure (`__kb_o`: its end is not written yet).
const DRIVER: &str = r#"__kb_d=$1 __kb_n=$2 __kb_i=1 __kb_c=0 __kb_o=
shift 2
while :; do
  if [ -n "$__kb_o" ]; then
    __kb_o=
    printf '%s\n' "$__kb_c" >|"$__kb_d/end-$__kb_i"
    if [ "$__kb_c" -eq 0 ]; then
      __kb_i=$((__kb_i + 1))
    else
      trap - INT
      read -r __kb_i <"$__kb_d/go" || exit "$__kb_c"
    fi
  fi
  if [ "$__kb_i" -gt "$__kb_n" ]; then break; fi
  if [ -e "$__kb_d/stopped" ]; then exit 130; fi
  IFS= read -r __kb_c <"$__kb_d/head-$__kb_i"
  printf '\033[1m$ %s\033[0m\n' "$__kb_c"
  : >|"$__kb_d/start-$__kb_i"
  trap 'exit 130' INT
  __kb_o=1 __kb_c=1
  . "$__kb_d/step-$__kb_i"
  __kb_c=$?
done
if [ -n "$__kb_o" ]; then
  printf '%s\n' "$__kb_c" >|"$__kb_d/end-$__kb_i"
  exit "$__kb_c"
fi"#;

/// How long Ctrl-C has to end a command before it gets signals.
const INTERRUPT_WAIT: Duration = Duration::from_secs(3);
/// And how long each signal has.
const SIGNAL_WAIT: Duration = Duration::from_secs(1);
/// How long the login shell may take to tell its PATH, and how long that holds.
const PATH_WAIT: Duration = Duration::from_secs(5);
const PATH_KEEP: Duration = Duration::from_secs(300);
/// How long a shell may take to read a step without running it.
const SYNTAX_WAIT: Duration = Duration::from_secs(5);
/// A terminal line set to hide what is typed counts once it stays so.
const HIDDEN_SETTLED: Duration = Duration::from_millis(300);
/// Files of a start that a killed runner left half done go after so long.
const HALF_STARTED: Duration = Duration::from_secs(600);

/// What is known about a run from the start on (`run.json`).
#[derive(Serialize, Deserialize)]
struct Meta {
    term: String,
    block: String,
    shell: ExecShell,
    script: bool,
    cwd: PathBuf,
    steps: Vec<Hidden>,
    started_at: u64,
}

/// What the page asks to run.
pub struct Ask<'a> {
    pub block: &'a str,
    pub shell: ExecShell,
    pub script: bool,
    pub steps: &'a [Hidden],
    pub cols: u16,
    pub rows: u16,
    pub look: Option<Look>,
}

/// What a step left in the folder of its run.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Marks {
    started: Option<u64>,
    ended: Option<(u64, i32)>,
}

/// What the holder of a run says.
#[derive(Debug, Clone, PartialEq)]
enum Holder {
    /// There is none.
    Gone,
    /// It gave no answer in time.
    Quiet,
    /// The shell is alive: its pid and its terminal line.
    Alive { pid: u32, tty: String },
    /// The shell has ended.
    Dead {
        code: Option<i32>,
        signal: Option<i32>,
        at: Option<u64>,
    },
}

/// The small terminals of one runner.
pub struct Runs<S: Supervisor> {
    host: Runner<S>,
    /// Held while a run starts or goes on, so that the limits hold.
    starting: Mutex<()>,
    path: Mutex<Option<(Instant, OsString)>>,
    tap: Mutex<Option<(TapFile, bool)>>,
}

/// Which file a tap is: another one is asked anew.
type TapFile = (u64, i64, u64);

/// The config of the second runner.
pub(crate) fn config(cfg: &RunnerConfig) -> RunnerConfig {
    RunnerConfig {
        run_dir: cfg.run_dir.join("runs"),
        browser: false,
        ..cfg.clone()
    }
}

/// The tap that watches the runs: the one of the flag, or the installed one.
pub(crate) fn tap_bin(cfg: &RunnerConfig) -> Option<PathBuf> {
    cfg.tap_bin.clone().or_else(|| {
        let home = std::env::var_os("HOME").filter(|_| cfg.supervisor == SupervisorKind::Systemd);
        home.map(|home| PathBuf::from(home).join(".local/bin/kb-tap"))
    })
}

impl<S: Supervisor> Runs<S> {
    pub(crate) fn new(host: Runner<S>) -> Self {
        Runs {
            host,
            starting: Mutex::default(),
            path: Mutex::default(),
            tap: Mutex::default(),
        }
    }

    /// The runner behind the terminals of the runs.
    pub fn host(&self) -> &Runner<S> {
        &self.host
    }

    fn dir(&self, run: &str) -> PathBuf {
        self.host.sessions_dir().join(run)
    }

    /// Whether programs of these names are on the PATH of a run.
    pub async fn programs(&self, names: &[String]) -> Result<RunProgramsData, RunnerError> {
        if !(1..=RUN_NAMES_MAX).contains(&names.len()) || !names.iter().all(|n| is_run_name(n)) {
            return Err(RunnerError::BadRequest(format!(
                "1 to {RUN_NAMES_MAX} names of programs, no paths"
            )));
        }
        let path = self.path().await;
        let found = names
            .iter()
            .map(|name| exec::on_path(name, &path).is_some())
            .collect();
        Ok(RunProgramsData { found })
    }

    /// Start `ask` under terminal `id`, whose launch folder is `cwd`.
    pub async fn start(
        &self,
        id: &str,
        cwd: PathBuf,
        ask: Ask<'_>,
    ) -> Result<RunData, RunnerError> {
        check(&ask)?;
        if !cwd.is_dir() {
            return Err(RunnerError::NotFound(
                "The folder of this terminal is gone.".to_string(),
            ));
        }
        if !self.tap_knows_runs().await {
            return Err(RunRefusal::TapTooOld.into());
        }
        let path = self.path().await;
        let shell = exec::on_path(ask.shell.as_str(), &path).ok_or(RunRefusal::NoShell)?;
        let _one = self.starting.lock().await;
        let open = self.all();
        if open.len() >= RUNS_OPEN_MAX {
            return Err(RunRefusal::TooManyOpen.into());
        }
        self.room_for_one(open).await?;
        make_private_dir(&self.host.cfg.run_dir)?;
        make_private_dir(&self.host.sessions_dir())?;
        let run = ids::generate_id(&self.host.sessions_dir())?;
        let begun = async {
            self.write_steps(&run, &ask)?;
            for n in 1..=ask.steps.len() {
                let step = self.dir(&run).join(format!("step-{n}"));
                if !reads_well(&shell, ask.shell, &step, &path).await {
                    return Err(RunRefusal::Syntax(n as u32).into());
                }
            }
            let meta = Meta {
                term: id.to_string(),
                block: ask.block.to_string(),
                shell: ask.shell,
                script: ask.script,
                cwd: cwd.clone(),
                steps: ask.steps.to_vec(),
                started_at: now_ms(),
            };
            launch::start_holder_and_wait(&self.host, &run).await?;
            self.open_shell(&run, &meta, &shell, &path, &ask).await?;
            Ok::<Meta, RunnerError>(meta)
        };
        let meta = match begun.await {
            Ok(meta) => meta,
            Err(e) => {
                self.remove(&run).await;
                return Err(e);
            }
        };
        tracing::info!(id, run, steps = ask.steps.len(), "run started");
        Ok(self.data(&run, &meta).await)
    }

    /// The runs of terminal `id`.
    pub async fn list(&self, id: &str) -> RunsData {
        let (mine, others): (Vec<_>, Vec<_>) =
            self.all().into_iter().partition(|(_, m)| m.term == id);
        let mut runs = Vec::new();
        for (run, meta) in &mine {
            runs.push(self.data(run, meta).await);
        }
        let mut elsewhere = Vec::new();
        for (run, meta) in others {
            if !elsewhere.contains(&meta.term)
                && self.data(&run, &meta).await.state == RunState::Running
            {
                elsewhere.push(meta.term);
            }
        }
        RunsData { runs, elsewhere }
    }

    /// Go on with step `from` in the shell that waits.
    pub async fn go(
        &self,
        id: &str,
        run: &str,
        from: u32,
        steps: &[Hidden],
    ) -> Result<RunData, RunnerError> {
        let _one = self.starting.lock().await;
        let lock = self.host.id_lock(run).await;
        let _held = lock.lock().await;
        let meta = self.of(id, run)?;
        let now = self.data(run, &meta).await;
        if now.state == RunState::Running {
            return Err(RunRefusal::AtWork.into());
        }
        let failed = now.go_on.ok_or(RunRefusal::ShellGone)?;
        if from < failed || from as usize > meta.steps.len() {
            return Err(RunnerError::BadRequest(
                "the run cannot go on from there".to_string(),
            ));
        }
        if steps != &meta.steps[from as usize - 1..] {
            return Err(RunRefusal::Changed.into());
        }
        self.room_for_one(self.all()).await?;
        let dir = self.dir(run);
        for n in from as usize..=meta.steps.len() {
            let _ = std::fs::remove_file(dir.join(format!("start-{n}")));
            let _ = std::fs::remove_file(dir.join(format!("end-{n}")));
        }
        if let Holder::Alive { tty, .. } = self.look_at(run).await {
            // A program that failed may have left the line in a mode of its own,
            // and what was typed for it is not for the next one.
            make_plain(&tty);
        }
        let went = launch::poll_until(
            Duration::from_secs(1),
            Duration::from_millis(50),
            || async { tell(&dir.join("go"), from).is_ok() },
        )
        .await;
        if !went {
            return Err(RunRefusal::ShellGone.into());
        }
        let started = dir.join(format!("start-{from}"));
        launch::poll_until(
            Duration::from_secs(2),
            Duration::from_millis(20),
            || async { started.exists() },
        )
        .await;
        tracing::info!(id, run, from, "run goes on");
        Ok(self.data(run, &meta).await)
    }

    /// Stop what is at work in a run. Its output stays.
    pub async fn stop(&self, id: &str, run: &str) -> Result<RunData, RunnerError> {
        let lock = self.host.id_lock(run).await;
        let _held = lock.lock().await;
        let meta = self.of(id, run)?;
        self.end(run).await?;
        let data = self.data(run, &meta).await;
        tracing::info!(id, run, still_running = data.still_running, "run stopped");
        Ok(data)
    }

    /// Stop a run if it is at work and forget it.
    pub async fn close(&self, id: &str, run: &str) -> Result<RunCloseData, RunnerError> {
        let lock = self.host.id_lock(run).await;
        let _held = lock.lock().await;
        let meta = self.of(id, run)?;
        self.end(run).await?;
        let closed = !self.data(run, &meta).await.still_running;
        if closed {
            self.remove(run).await;
        }
        Ok(RunCloseData { closed })
    }

    /// Close the runs of a terminal that was ended: no page shows them any more.
    pub async fn close_all_of(&self, id: &str) {
        for (run, meta) in self.all() {
            if meta.term == id {
                if let Err(e) = self.close(id, &run).await {
                    tracing::warn!(id, run, code = e.code(), "a run was not closed");
                }
            }
        }
    }

    /// Give the terminal of a run another size.
    pub async fn size(&self, id: &str, run: &str, size: (u16, u16)) -> Result<(), RunnerError> {
        self.of(id, run)?;
        grid::resize_legacy(&self.host, &self.host.tmux, run, size.0, size.1).await
    }

    /// The end of what a run wrote.
    pub async fn text(&self, id: &str, run: &str) -> Result<RunTextData, RunnerError> {
        self.of(id, run)?;
        let all = discovery::capture_pane(&self.host, run, true).await?;
        let (text, cut) = last_lines(&all);
        Ok(RunTextData {
            text: Hidden(text),
            cut,
        })
    }

    /// Refuse a run that is none of terminal `id`.
    pub fn known(&self, id: &str, run: &str) -> Result<(), RunnerError> {
        self.of(id, run).map(|_| ())
    }

    /// Close what ended a day ago, and what a killed runner left half started.
    pub async fn sweep(&self) {
        let keep = RUN_KEEP_SECS * 1000;
        for (run, meta) in self.all() {
            let data = self.data(&run, &meta).await;
            let ended = data.ended_at.unwrap_or(meta.started_at);
            if data.state != RunState::Running && now_ms().saturating_sub(ended) > keep {
                if let Err(e) = self.close(&meta.term, &run).await {
                    tracing::warn!(run, code = e.code(), "an old run was not closed");
                }
            }
        }
        let _one = self.starting.lock().await;
        let left = std::fs::read_dir(self.host.sessions_dir());
        for entry in left.into_iter().flatten().flatten() {
            let Ok(run) = entry.file_name().into_string() else {
                continue;
            };
            let old = |m: std::fs::Metadata| {
                let age = m.modified().ok().and_then(|t| t.elapsed().ok());
                m.is_dir() && age.is_some_and(|age| age > HALF_STARTED)
            };
            if ids::valid_id(&run)
                && !entry.path().join("run.json").exists()
                && entry.metadata().is_ok_and(old)
            {
                self.remove(&run).await;
            }
        }
    }

    /// Every run, the oldest first.
    fn all(&self) -> Vec<(String, Meta)> {
        let dirs = std::fs::read_dir(self.host.sessions_dir());
        let mut all: Vec<(String, Meta)> = dirs
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter_map(|run| self.meta(&run).map(|meta| (run, meta)))
            .collect();
        all.sort_by_key(|(_, meta)| meta.started_at);
        all
    }

    fn meta(&self, run: &str) -> Option<Meta> {
        if !ids::valid_id(run) {
            return None;
        }
        let raw = std::fs::read(self.dir(run).join("run.json")).ok()?;
        serde_json::from_slice(&raw).ok()
    }

    fn of(&self, id: &str, run: &str) -> Result<Meta, RunnerError> {
        self.meta(run)
            .filter(|meta| meta.term == id)
            .ok_or_else(|| RunnerError::NoSession("no such run".to_string()))
    }

    /// Refuse when [`RUNS_LIVE_MAX`] of `open` are at work.
    async fn room_for_one(&self, open: Vec<(String, Meta)>) -> Result<(), RunnerError> {
        let mut live = 0;
        for (run, meta) in open {
            live += usize::from(self.data(&run, &meta).await.state == RunState::Running);
        }
        if live >= RUNS_LIVE_MAX {
            return Err(RunRefusal::TooMany.into());
        }
        Ok(())
    }

    /// The files the driver reads, and the fifo it waits on.
    fn write_steps(&self, run: &str, ask: &Ask<'_>) -> Result<(), RunnerError> {
        let dir = self.dir(run);
        make_private_dir(&dir)?;
        for (i, Hidden(text)) in ask.steps.iter().enumerate() {
            let n = i + 1;
            let mut lines = text.trim_start_matches('\n').lines();
            let first = lines.next().unwrap_or_default();
            let more = if lines.next().is_some() { " …" } else { "" };
            write_private(
                &dir.join(format!("step-{n}")),
                format!("{text}\n").as_bytes(),
            )?;
            let head = format!("{first}{more}\n");
            write_private(&dir.join(format!("head-{n}")), head.as_bytes())?;
        }
        let fifo = std::ffi::CString::new(dir.join("go").into_os_string().into_encoded_bytes())
            .map_err(|_| RunnerError::Internal("a NUL in a path".to_string()))?;
        // SAFETY: a NUL-terminated path that outlives the call.
        if unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) } != 0 {
            return Err(io("mkfifo", &std::io::Error::last_os_error()));
        }
        Ok(())
    }

    /// Open the pane with the shell in it, write down the run and let it go: a
    /// runner that is killed in between leaves no run without a terminal, and no
    /// command at work that nobody knows of.
    async fn open_shell(
        &self,
        run: &str,
        meta: &Meta,
        shell: &Path,
        path: &OsStr,
        ask: &Ask<'_>,
    ) -> Result<(), RunnerError> {
        let sock = self.host.holder_socket(run);
        let mut argv = environment(path);
        argv.push(shell.to_string_lossy().into_owned());
        argv.extend(plain_start(ask.shell).iter().map(ToString::to_string));
        argv.extend(["-c", DRIVER, "kb-run"].map(String::from));
        argv.push(self.dir(run).to_string_lossy().into_owned());
        argv.push(ask.steps.len().to_string());
        let args = launch::gate_argv(
            &self.host.cfg.tmux_bin,
            &sock,
            run,
            &meta.cwd,
            ask.cols,
            ask.rows,
            &Default::default(),
            &argv,
            GATE,
        );
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let said = ask.look.map_or("", Look::as_str);
        let options = [("@kb_harness", HARNESS), ("@kb_look", said)];
        let sets = options
            .iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(key, value)| vec!["set-option", "-g", *key, *value]);
        for args in std::iter::once(args).chain(sets) {
            let out = self.host.tmux.run(&sock, &args, None).await?;
            if !out.ok {
                // Not what tmux said: it can quote the arguments.
                return Err(RunnerError::TmuxFailed(
                    "The small terminal did not open.".to_string(),
                ));
            }
        }
        let bytes = serde_json::to_vec(meta)
            .map_err(|_| RunnerError::Internal("the run was not written".to_string()))?;
        write_private(&self.dir(run).join("run.json"), &bytes)?;
        launch::attach_and_release(&self.host, run, (ask.cols, ask.rows), ask.look).await?;
        let pid = launch::read_pane_pid(&self.host, &sock).await?;
        write_private(&self.dir(run).join("pid"), pid.to_string().as_bytes())
    }

    /// What is known about a run now.
    async fn data(&self, run: &str, meta: &Meta) -> RunData {
        let dir = self.dir(run);
        // The holder first: a step that ends between the two readings is then
        // seen as ended, never as one its living shell forgot.
        let holder = self.look_at(run).await;
        let marks: Vec<Marks> = (1..=meta.steps.len()).map(|n| marks(&dir, n)).collect();
        let stopped = dir.join("stopped").exists();
        let mut seen = derive(&marks, stopped, &holder);
        let mut password = false;
        if let (RunState::Running, Holder::Alive { tty, .. }) = (seen.state, &holder) {
            if waits_hidden(tty) {
                tokio::time::sleep(HIDDEN_SETTLED).await;
                password = waits_hidden(tty);
            }
        }
        let mut still_running = false;
        if stopped && seen.state != RunState::Running {
            still_running = match read_pid(&dir) {
                Some(pid) => !self.members(pid).is_empty(),
                None => false,
            };
            if !still_running {
                // Its number may belong to somebody else from now on.
                let _ = std::fs::remove_file(dir.join("pid"));
            }
        }
        for (step, Hidden(text)) in seen.steps.iter_mut().zip(&meta.steps) {
            step.text = Hidden(text.clone());
        }
        RunData {
            run: run.to_string(),
            term: meta.term.clone(),
            block: meta.block.clone(),
            shell: meta.shell,
            script: meta.script,
            cwd: meta.cwd.to_string_lossy().into_owned(),
            steps: seen.steps,
            state: seen.state,
            go_on: seen.go_on,
            password,
            still_running,
            started_at: meta.started_at,
            ended_at: seen.ended_at,
        }
    }

    async fn look_at(&self, run: &str) -> Holder {
        const ASKED: &str = "#{pane_pid}|#{pane_tty}|#{pane_dead}|#{pane_dead_status}|\
                             #{pane_dead_signal}|#{pane_dead_time}";
        let args = ["display-message", "-p", "-t", "kb", ASKED];
        let sock = self.host.holder_socket(run);
        if !sock.exists() {
            return Holder::Gone;
        }
        for again in [true, false] {
            let out = match self.host.tmux.run(&sock, &args, None).await {
                Ok(out) if out.ok => out.stdout,
                Ok(out) if kill::is_no_server_answer(&out.stderr) => return Holder::Gone,
                _ => return Holder::Quiet,
            };
            let holder = read_holder(&out, |pid| !self.is_over(pid));
            let unsaid = matches!(
                holder,
                Holder::Dead {
                    code: None,
                    signal: None,
                    ..
                }
            );
            if !(again && unsaid) {
                return holder;
            }
            // It ended this moment and tmux has not said how yet.
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Holder::Quiet
    }

    /// Whether the shell has ended. tmux calls a pane dead only once nobody has
    /// its line open, and a program the shell left behind may have.
    fn is_over(&self, pid: u32) -> bool {
        stat_of(&self.host.cfg.proc_root, pid).is_none_or(|(state, _)| state == 'Z')
    }

    /// The processes of the session that the shell `pid` leads.
    fn members(&self, pid: u32) -> Vec<u32> {
        let root = &self.host.cfg.proc_root;
        let all = std::fs::read_dir(root).into_iter().flatten().flatten();
        all.filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .filter(|p| stat_of(root, *p).is_some_and(|(state, sid)| sid == pid && state != 'Z'))
            .collect()
    }

    async fn all_over(&self, pid: u32, wait: Duration) -> bool {
        launch::poll_until(wait, Duration::from_millis(50), || async {
            self.members(pid).is_empty()
        })
        .await
    }

    /// End the shell of a run and what it started. Ctrl-C comes first, as typed:
    /// it reaches the program in front even when that runs as another user, and
    /// a signal of ours does not.
    async fn end(&self, run: &str) -> Result<(), RunnerError> {
        let dir = self.dir(run);
        let pid = match self.look_at(run).await {
            Holder::Alive { pid, .. } => pid,
            Holder::Quiet => {
                return Err(RunnerError::Busy(
                    "The small terminal does not answer. Try again.".to_string(),
                ))
            }
            Holder::Dead { .. } | Holder::Gone => return Ok(()),
        };
        write_private(&dir.join("stopped"), b"")?;
        let sock = self.host.holder_socket(run);
        let _ = self
            .host
            .tmux
            .run(&sock, &["send-keys", "-t", "kb", "C-c"], None)
            .await;
        let waits = || {
            (1..)
                .map(|n| marks(&dir, n))
                .take_while(|m| m.started.is_some())
        };
        launch::poll_until(INTERRUPT_WAIT, Duration::from_millis(50), || async {
            // The command took it and ended: only the shell is left.
            waits().last().is_none_or(|m| m.ended.is_some()) || self.members(pid).is_empty()
        })
        .await;
        for signal in [libc::SIGTERM, libc::SIGKILL] {
            for member in self.members(pid) {
                // SAFETY: a plain signal to a process of the run's own session.
                unsafe { libc::kill(member as i32, signal) };
            }
            if self.all_over(pid, SIGNAL_WAIT).await {
                // The holder tells how the shell ended once it has seen it.
                launch::poll_until(SIGNAL_WAIT, Duration::from_millis(50), || async {
                    !matches!(self.look_at(run).await, Holder::Alive { .. })
                })
                .await;
                return Ok(());
            }
        }
        // Somebody else's program: take its terminal away, that is all there is.
        self.stop_holder(run).await;
        Ok(())
    }

    async fn stop_holder(&self, run: &str) {
        let ctx = launch::teardown_stop_ctx(&self.host, run).await;
        self.host.close_viewers_for(run).await;
        drop(self.host.take_anchor(run).await);
        if let Err(e) = self.host.supervisor.stop(run, ctx).await {
            tracing::warn!(run, code = e.code(), "the holder of a run did not stop");
        }
    }

    async fn remove(&self, run: &str) {
        self.stop_holder(run).await;
        launch::remove_session_files(&self.host, run).await;
    }

    /// The PATH of the runs: the one of the login shell, then the runner's own.
    /// Nothing else is taken from the login setup.
    async fn path(&self) -> OsString {
        let mut kept = self.path.lock().await;
        if let Some((at, path)) = kept.as_ref() {
            if at.elapsed() < PATH_KEEP {
                return path.clone();
            }
        }
        let own = std::env::var_os("PATH").unwrap_or_default();
        let login = match std::env::var_os("SHELL").map(PathBuf::from) {
            Some(shell) if shell.is_absolute() => login_path(&shell).await,
            _ => None,
        };
        let path = join_paths(login.as_deref().unwrap_or_default(), &own);
        *kept = Some((Instant::now(), path.clone()));
        path
    }

    /// Whether the tap takes a run. One from before them ends with an error when
    /// it is told the name of the kind; without a session it does nothing else.
    async fn tap_knows_runs(&self) -> bool {
        if !self.host.cfg.require_tap {
            return true;
        }
        let Some(bin) = tap_bin(&self.host.cfg) else {
            return false;
        };
        let Ok(file) = std::fs::metadata(&bin).map(|m| (m.ino(), m.mtime(), m.len())) else {
            return false;
        };
        let mut kept = self.tap.lock().await;
        if let Some((of, knows)) = kept.as_ref() {
            if *of == file {
                return *knows;
            }
        }
        let mut cmd = tokio::process::Command::new(&bin);
        cmd.args(["--harness", HARNESS]).kill_on_drop(true);
        cmd.stdin(std::process::Stdio::null());
        match tokio::time::timeout(Duration::from_secs(10), cmd.output()).await {
            Ok(Ok(out)) => {
                *kept = Some((file, out.status.success()));
                out.status.success()
            }
            _ => false,
        }
    }
}

/// Refuse what the page never sends.
fn check(ask: &Ask<'_>) -> Result<(), RunnerError> {
    let bad = |why: &str| Err(RunnerError::BadRequest(why.to_string()));
    if !is_run_block(ask.block) {
        return bad("not the key of a block");
    }
    if !grid::valid_size(ask.cols, ask.rows) {
        return Err(RunnerError::BadSize("20..=500 x 5..=200".to_string()));
    }
    let most = if ask.script { 1 } else { RUN_STEPS_MAX };
    if !(1..=most).contains(&ask.steps.len()) {
        return bad("no commands, or too many");
    }
    if ask.steps.iter().map(|s| s.0.len()).sum::<usize>() > RUN_TEXT_MAX_BYTES {
        return Err(RunnerError::TooLarge(
            "The commands are too long.".to_string(),
        ));
    }
    for Hidden(text) in ask.steps {
        if text.trim().is_empty() || (!ask.script && text.len() > RUN_LINE_MAX_BYTES) {
            return bad("a command is empty or too long");
        }
        let refused = |c: char| exec::is_refused_char(c) && !(ask.script && c == '\n');
        if text.chars().any(refused) {
            return bad("a command holds a control or invisible character");
        }
    }
    Ok(())
}

/// How far a run is, without the texts.
struct Seen {
    steps: Vec<RunStep>,
    state: RunState,
    go_on: Option<u32>,
    ended_at: Option<u64>,
}

fn derive(marks: &[Marks], stopped: bool, holder: &Holder) -> Seen {
    let over = !matches!(holder, Holder::Alive { .. } | Holder::Quiet);
    let steps: Vec<RunStep> = marks
        .iter()
        .map(|m| {
            let (mut code, mut signal, mut ended_at) = (None, None, None);
            let state = match (m.started, m.ended) {
                (_, Some((at, with))) => {
                    (code, ended_at) = (Some(with), Some(at));
                    if with == 0 {
                        RunStepState::Done
                    } else {
                        RunStepState::Failed
                    }
                }
                (None, None) => RunStepState::Waiting,
                (Some(_), None) if !over => RunStepState::Running,
                // The shell ended inside this step.
                (Some(_), None) => match holder {
                    Holder::Dead {
                        code: with,
                        signal: by,
                        at,
                    } => {
                        (code, signal, ended_at) = (*with, *by, *at);
                        if stopped || *by == Some(libc::SIGINT) || *with == Some(130) {
                            RunStepState::Stopped
                        } else if *with == Some(0) {
                            RunStepState::Done
                        } else {
                            RunStepState::Failed
                        }
                    }
                    _ => RunStepState::Stopped,
                },
            };
            RunStep {
                text: Hidden(String::new()),
                state,
                code,
                signal,
                started_at: m.started,
                ended_at,
            }
        })
        .collect();
    // A step that failed and was passed over does not count any more.
    let last = steps.iter().rposition(|s| s.state != RunStepState::Waiting);
    let last_is = |state| last.is_some_and(|i| steps[i].state == state);
    let state = if last == Some(steps.len() - 1) && last_is(RunStepState::Done) {
        RunState::Done
    } else if stopped {
        if over {
            RunState::Stopped
        } else {
            RunState::Running
        }
    } else if *holder == Holder::Gone {
        RunState::Lost
    } else if last_is(RunStepState::Running) {
        RunState::Running
    } else if last_is(RunStepState::Failed) {
        RunState::Failed
    } else if over {
        RunState::Stopped
    } else {
        RunState::Running
    };
    let go_on = (state == RunState::Failed && matches!(holder, Holder::Alive { .. }))
        .then_some(last)
        .flatten()
        .map(|i| i as u32 + 1);
    let ended_at = match (state, holder) {
        (RunState::Running, _) => None,
        (RunState::Stopped, Holder::Dead { at: Some(at), .. }) => Some(*at),
        _ => steps.iter().filter_map(|s| s.ended_at).max(),
    };
    Seen {
        steps,
        state,
        go_on,
        ended_at,
    }
}

/// Read the answer of a holder; `alive` tells whether a shell still is.
fn read_holder(line: &str, alive: impl Fn(u32) -> bool) -> Holder {
    let fields: Vec<&str> = line.trim_end_matches('\n').split('|').collect();
    if fields.len() == 6 && fields.iter().all(|f| f.is_empty()) {
        // The server answers and has no terminal: nothing is at work in it.
        return Holder::Gone;
    }
    let [pid, tty, dead, code, signal, at] = fields[..] else {
        return Holder::Quiet;
    };
    let Ok(pid) = pid.parse() else {
        return Holder::Quiet;
    };
    if dead != "1" && alive(pid) {
        return Holder::Alive {
            pid,
            tty: tty.to_string(),
        };
    }
    Holder::Dead {
        code: code.parse().ok(),
        signal: signal.parse().ok().filter(|s| *s != 0),
        at: at.parse::<u64>().ok().map(|secs| secs * 1000),
    }
}

fn marks(dir: &Path, n: usize) -> Marks {
    let when = |name: &str| {
        let time = std::fs::metadata(dir.join(format!("{name}-{n}")));
        time.and_then(|m| m.modified()).ok().map(ms)
    };
    let code = std::fs::read_to_string(dir.join(format!("end-{n}")))
        .ok()
        .and_then(|raw| raw.trim().parse().ok());
    Marks {
        started: when("start"),
        ended: when("end").zip(code),
    }
}

/// State and session of a process.
fn stat_of(proc_root: &Path, pid: u32) -> Option<(char, u32)> {
    let raw = std::fs::read_to_string(proc_root.join(pid.to_string()).join("stat")).ok()?;
    // `pid (name) state ppid pgrp session`, and a name may hold anything.
    let mut fields = raw.rsplit(')').next()?.split_whitespace();
    let state = fields.next()?.chars().next()?;
    Some((state, fields.nth(2)?.parse().ok()?))
}

fn read_pid(dir: &Path) -> Option<u32> {
    let raw = std::fs::read_to_string(dir.join("pid")).ok()?;
    raw.parse().ok().filter(|pid| *pid > 1)
}

/// The settings of a terminal line.
fn with_line<T>(tty: &str, then: impl FnOnce(i32, libc::termios) -> T) -> Option<T> {
    if !tty.starts_with("/dev/") {
        return None;
    }
    let line = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
        .open(tty)
        .ok()?;
    // SAFETY: a zeroed termios is a valid out-parameter for an open descriptor.
    let mut set: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(line.as_raw_fd(), &mut set) } != 0 {
        return None;
    }
    Some(then(line.as_raw_fd(), set))
}

/// Whether the line takes whole lines without showing them. A pager, an editor
/// and a shell that edits its line hide what is typed too, but take single keys.
pub fn waits_hidden(tty: &str) -> bool {
    with_line(tty, |_, set| {
        set.c_lflag & libc::ECHO == 0 && set.c_lflag & libc::ICANON != 0
    })
    .unwrap_or(false)
}

/// Put the line back as a shell expects it and drop what nobody read.
fn make_plain(tty: &str) {
    with_line(tty, |fd, mut set| {
        set.c_lflag |= libc::ICANON | libc::ECHO | libc::ECHOE | libc::ISIG | libc::IEXTEN;
        set.c_iflag |= libc::ICRNL | libc::BRKINT;
        set.c_oflag |= libc::OPOST | libc::ONLCR;
        // SAFETY: an open descriptor and settings it gave itself.
        unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &set) }
    });
}

/// Tell the shell that waits on `fifo` where to go on. Fails when none waits.
fn tell(fifo: &Path, from: u32) -> std::io::Result<()> {
    let mut fifo = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(fifo)?;
    fifo.write_all(format!("{from}\n").as_bytes())
}

/// The flags of a shell that reads nothing the person set up for himself.
fn plain_start(shell: ExecShell) -> &'static [&'static str] {
    match shell {
        ExecShell::Sh => &[],
        ExecShell::Bash => &["--noprofile", "--norc"],
        ExecShell::Zsh => &["-f"],
    }
}

/// `NAME=value` for each variable of a run.
fn environment(path: &OsStr) -> Vec<String> {
    let own: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect();
    let mut env: Vec<String> = profiles::env::filter_env(&own)
        .into_iter()
        .filter(|(name, _)| name != "PATH")
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    env.push(format!("PATH={}", path.to_string_lossy()));
    env
}

/// Whether `shell` can read the whole of `step`. It runs nothing.
async fn reads_well(shell: &Path, kind: ExecShell, step: &Path, path: &OsStr) -> bool {
    let mut cmd = tokio::process::Command::new(shell);
    cmd.args(plain_start(kind)).arg("-n").arg(step);
    cmd.env_clear().env("PATH", path).env("LC_ALL", "C");
    cmd.stdin(std::process::Stdio::null()).kill_on_drop(true);
    match tokio::time::timeout(SYNTAX_WAIT, cmd.output()).await {
        // A heredoc without its end is only a warning.
        Ok(Ok(out)) => {
            out.status.success() && !String::from_utf8_lossy(&out.stderr).contains("here-document")
        }
        _ => false,
    }
}

/// The PATH `shell` has after its login setup, or `None` when it does not say.
async fn login_path(shell: &Path) -> Option<String> {
    const MARK: &str = "kb-run-path:";
    let own: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect();
    let mut cmd = tokio::process::Command::new(shell);
    cmd.args(["-l", "-c", &format!("printf '\\n%s%s\\n' {MARK} \"$PATH\"")]);
    cmd.env_clear().envs(profiles::env::filter_env(&own));
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .kill_on_drop(true);
    let child = cmd.spawn().ok()?;
    let group = child.id();
    let out = tokio::time::timeout(PATH_WAIT, child.wait_with_output()).await;
    if let (Err(_), Some(group)) = (&out, group) {
        crate::runner::kill_group(group, libc::SIGKILL);
    }
    let out = String::from_utf8(out.ok()?.ok()?.stdout).ok()?;
    let line = out.lines().rev().find_map(|l| l.strip_prefix(MARK))?;
    Some(line.to_string())
}

/// The absolute folders of both, each once.
fn join_paths(first: &str, then: &OsStr) -> OsString {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for dir in std::env::split_paths(first).chain(std::env::split_paths(then)) {
        if dir.is_absolute() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

/// The last lines of a screen that fit, and whether there were more.
fn last_lines(screen: &str) -> (String, bool) {
    let screen = screen.trim_end();
    let mut from = screen.len();
    for (taken, line) in screen.rsplit('\n').enumerate() {
        let start = from - line.len() - usize::from(taken > 0);
        if taken == RUN_RESULT_LINES || screen.len() - start > RUN_RESULT_MAX_BYTES {
            break;
        }
        from = start;
    }
    if from == screen.len() && !screen.is_empty() {
        // One line that is too long by itself.
        from = (screen.len() - RUN_RESULT_MAX_BYTES..screen.len())
            .find(|i| screen.is_char_boundary(*i))
            .unwrap_or(screen.len());
    }
    (screen[from..].to_string(), from > 0)
}

fn make_private_dir(dir: &Path) -> Result<(), RunnerError> {
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(io("mkdir", &e)),
        _ => Ok(()),
    }
}

fn write_private(file: &Path, bytes: &[u8]) -> Result<(), RunnerError> {
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(file)
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|e| io("write", &e))
}

fn io(what: &str, e: &std::io::Error) -> RunnerError {
    RunnerError::Io(format!("{what}: {}", e.kind()))
}

fn ms(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn now_ms() -> u64 {
    ms(SystemTime::now())
}

/// Adopt the runs a runner before this one left, then keep them in order.
pub(crate) async fn keep_forever<S: Supervisor>(runner: std::sync::Weak<Runner<S>>) {
    if let Some(runs) = runner.upgrade().and_then(|r| r.runs.clone()) {
        if let Err(e) = crate::runner::adopt_anchors(&runs.host).await {
            tracing::warn!(code = e.code(), "the runs were not adopted");
        }
    }
    loop {
        let Some(runs) = runner.upgrade().and_then(|r| r.runs.clone()) else {
            return;
        };
        runs.host.close_idle_viewers().await;
        runs.sweep().await;
        drop(runs);
        tokio::time::sleep(crate::viewer::IDLE_CHECK_EVERY).await;
    }
}

impl From<RunRefusal> for RunnerError {
    fn from(why: RunRefusal) -> Self {
        RunnerError::Run(why)
    }
}

/// Which runs this runner has, or why it has none.
pub(crate) fn of<S: Supervisor>(runner: &Runner<S>) -> Result<&Arc<Runs<S>>, RunnerError> {
    let none = || RunnerError::Internal("this runner has no runs".to_string());
    runner.runs.as_ref().ok_or_else(none)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALIVE: Holder = Holder::Alive {
        pid: 9,
        tty: String::new(),
    };

    fn ended(code: i32) -> Marks {
        Marks {
            started: Some(1),
            ended: Some((2, code)),
        }
    }

    const OPEN: Marks = Marks {
        started: Some(1),
        ended: None,
    };

    fn dead(code: Option<i32>, signal: Option<i32>) -> Holder {
        Holder::Dead {
            code,
            signal,
            at: Some(7),
        }
    }

    /// State, `go_on` and the states of the steps.
    fn seen(
        marks: &[Marks],
        stopped: bool,
        holder: &Holder,
    ) -> (RunState, Option<u32>, Vec<RunStepState>) {
        let seen = derive(marks, stopped, holder);
        let steps = seen.steps.iter().map(|s| s.state).collect();
        (seen.state, seen.go_on, steps)
    }

    #[test]
    fn a_run_is_what_its_steps_and_its_shell_say() {
        use RunStepState::{Done, Failed, Running, Stopped, Waiting};
        let not_yet = Marks::default();
        for (marks, stopped, holder, want) in [
            (
                [not_yet, not_yet],
                false,
                &ALIVE,
                (RunState::Running, None, vec![Waiting, Waiting]),
            ),
            (
                [ended(0), OPEN],
                false,
                &ALIVE,
                (RunState::Running, None, vec![Done, Running]),
            ),
            (
                [ended(3), not_yet],
                false,
                &ALIVE,
                (RunState::Failed, Some(1), vec![Failed, Waiting]),
            ),
            // The shell that waited has ended: only a new start is left.
            (
                [ended(3), not_yet],
                false,
                &dead(None, Some(2)),
                (RunState::Failed, None, vec![Failed, Waiting]),
            ),
            // Passed over by the person, and the rest went well.
            (
                [ended(3), ended(0)],
                false,
                &dead(Some(0), None),
                (RunState::Done, None, vec![Failed, Done]),
            ),
            (
                [ended(0), ended(0)],
                false,
                &dead(Some(0), None),
                (RunState::Done, None, vec![Done, Done]),
            ),
            // `exit 4`, `exit 0` and a kill inside a step.
            (
                [OPEN, not_yet],
                false,
                &dead(Some(4), None),
                (RunState::Failed, None, vec![Failed, Waiting]),
            ),
            (
                [OPEN, not_yet],
                false,
                &dead(Some(0), None),
                (RunState::Stopped, None, vec![Done, Waiting]),
            ),
            (
                [OPEN, not_yet],
                false,
                &dead(None, Some(9)),
                (RunState::Failed, None, vec![Failed, Waiting]),
            ),
            // Ctrl-C typed by the person, and Stop.
            (
                [OPEN, not_yet],
                false,
                &dead(None, Some(2)),
                (RunState::Stopped, None, vec![Stopped, Waiting]),
            ),
            (
                [OPEN, not_yet],
                true,
                &ALIVE,
                (RunState::Running, None, vec![Running, Waiting]),
            ),
            (
                [OPEN, not_yet],
                true,
                &dead(None, Some(15)),
                (RunState::Stopped, None, vec![Stopped, Waiting]),
            ),
            (
                [OPEN, not_yet],
                true,
                &Holder::Gone,
                (RunState::Stopped, None, vec![Stopped, Waiting]),
            ),
            (
                [OPEN, not_yet],
                false,
                &Holder::Gone,
                (RunState::Lost, None, vec![Stopped, Waiting]),
            ),
            (
                [ended(0), OPEN],
                false,
                &Holder::Quiet,
                (RunState::Running, None, vec![Done, Running]),
            ),
        ] {
            assert_eq!(seen(&marks, stopped, holder), want, "{marks:?} {holder:?}");
        }
    }

    #[test]
    fn a_shell_that_ended_is_over_even_while_somebody_has_its_line_open() {
        let line = "41|/dev/pts/9|0|||\n";
        assert_eq!(
            read_holder(line, |_| true),
            Holder::Alive {
                pid: 41,
                tty: "/dev/pts/9".to_string()
            }
        );
        assert_eq!(
            read_holder(line, |_| false),
            Holder::Dead {
                code: None,
                signal: None,
                at: None
            }
        );
        assert_eq!(
            read_holder("41||1|3|0|1790000000\n", |_| true),
            Holder::Dead {
                code: Some(3),
                signal: None,
                at: Some(1_790_000_000_000)
            }
        );
        assert_eq!(read_holder("no\n", |_| true), Holder::Quiet);
        // A server without a terminal.
        assert_eq!(read_holder("|||||\n", |_| true), Holder::Gone);
    }

    #[test]
    fn the_result_is_the_end_and_whole_lines_where_it_can_be() {
        assert_eq!(last_lines("a\nb\n\n\n"), ("a\nb".to_string(), false));
        assert_eq!(last_lines("\n"), (String::new(), false));
        let many: Vec<String> = (0..RUN_RESULT_LINES + 5).map(|n| n.to_string()).collect();
        let (text, cut) = last_lines(&many.join("\n"));
        assert_eq!((text.lines().count(), cut), (RUN_RESULT_LINES, true));
        assert!(text.starts_with("5\n"));
        let wide = vec!["x".repeat(1000); 20].join("\n");
        let (text, cut) = last_lines(&wide);
        assert!(cut && text.len() <= RUN_RESULT_MAX_BYTES);
        assert!(text.lines().all(|l| l.len() == 1000));
        let (text, cut) = last_lines(&"é".repeat(9000));
        assert!(cut && text.len() <= RUN_RESULT_MAX_BYTES && text.len() > 7000);
    }

    #[test]
    fn a_path_has_absolute_folders_each_once_and_the_login_ones_first() {
        let path = join_paths("/opt/a:/usr/bin::rel", OsStr::new("/usr/bin:/bin:."));
        assert_eq!(path, OsStr::new("/opt/a:/usr/bin:/bin"));
        assert_eq!(join_paths("", OsStr::new("/bin")), OsStr::new("/bin"));
    }

    #[test]
    fn the_environment_of_a_run_has_nothing_of_a_harness() {
        for var in environment(OsStr::new("/bin")) {
            let name = var.split('=').next().unwrap();
            assert!(profiles::env::is_allowed_name(name), "{name}");
            assert_ne!(name, "KB_TERM_ID");
        }
        let paths = environment(OsStr::new("/bin"));
        let paths: Vec<_> = paths.iter().filter(|v| v.starts_with("PATH=")).collect();
        assert_eq!(paths, ["PATH=/bin"]);
    }

    fn ask<'a>(script: bool, steps: &'a [Hidden]) -> Ask<'a> {
        Ask {
            block: "t-1:0",
            shell: ExecShell::Bash,
            script,
            steps,
            cols: 80,
            rows: 20,
            look: None,
        }
    }

    #[test]
    fn only_a_script_has_lines_and_nothing_has_hidden_characters() {
        let one = |text: &str| vec![Hidden(text.to_string())];
        assert!(check(&ask(false, &one("npm test\t-q"))).is_ok());
        assert!(check(&ask(true, &one("a <<X\n# keep\n\nX"))).is_ok());
        for (script, text) in [
            (false, "a\nb"),
            (true, "a\r\nb"),
            (true, "a\u{1b}[2Jb"),
            (false, "rm\u{a0}-rf"),
            (true, "ls\u{ad}"),
            (false, "  "),
        ] {
            let err = check(&ask(script, &one(text))).unwrap_err();
            assert_eq!(err.code(), "bad-request", "{text:?}");
            assert!(!err.message().contains(text), "{}", err.message());
        }
        assert!(check(&ask(false, &one(&"a".repeat(RUN_LINE_MAX_BYTES + 1)))).is_err());
        assert!(check(&ask(false, &[])).is_err());
        let two = [one("a"), one("b")].concat();
        assert!(check(&ask(false, &two)).is_ok() && check(&ask(true, &two)).is_err());
        let many = vec![Hidden("a".to_string()); RUN_STEPS_MAX + 1];
        assert!(check(&ask(false, &many)).is_err());
        let mut small = ask(false, &two);
        small.cols = 3;
        assert_eq!(check(&small).unwrap_err().code(), "bad-size");
    }

    fn fixture(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let file = dir.join(name);
        crate::write_script::write_script(&file, body).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        file
    }

    #[tokio::test]
    async fn only_path_is_taken_from_the_login_shell() {
        let dir = tempfile::tempdir().unwrap();
        // A profile that talks, and one that never ends.
        let body = "#!/bin/sh\necho welcome\nPATH=/opt/tools:/bin\neval \"$3\"\necho bye\n";
        let shell = fixture(dir.path(), "talks", body);
        assert_eq!(login_path(&shell).await.as_deref(), Some("/opt/tools:/bin"));
        let shell = fixture(dir.path(), "fails", "#!/bin/sh\nexit 1\n");
        assert_eq!(login_path(&shell).await, None);
    }

    #[tokio::test]
    async fn a_command_the_shell_cannot_read_is_found_before_anything_runs() {
        let dir = tempfile::tempdir().unwrap();
        let step = dir.path().join("step-1");
        let sh = Path::new("/bin/sh");
        for (text, good) in [
            ("touch made\n", true),
            ("echo 'open\n", false),
            ("if true; then\n", false),
        ] {
            std::fs::write(&step, text).unwrap();
            let read = reads_well(sh, ExecShell::Sh, &step, OsStr::new("/bin")).await;
            assert_eq!(read, good, "{text}");
        }
        assert!(!dir.path().join("made").exists());
    }

    /// The tap of before exits with 2 at a kind it does not know.
    #[tokio::test]
    async fn an_old_tap_is_told_apart_and_asked_again_once_it_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let tap = fixture(
            dir.path(),
            "tap",
            "#!/bin/sh\n[ \"$2\" != run ] || exit 2\n",
        );
        let mut cfg = RunnerConfig::test_config(
            dir.path().join("run"),
            "/bin/false".to_string(),
            PathBuf::from("/dev/null"),
        );
        cfg.require_tap = true;
        cfg.tap_bin = Some(tap);
        let runner = Runner::direct(cfg);
        let runs = runner.runs.as_ref().unwrap();
        assert!(!runs.tap_knows_runs().await);
        fixture(
            dir.path(),
            "tap",
            "#!/bin/sh\n[ \"$*\" = \"--harness run\" ]\n",
        );
        assert!(runs.tap_knows_runs().await);
    }

    #[tokio::test]
    async fn names_are_answered_yes_or_no_and_a_path_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = RunnerConfig::test_config(
            dir.path().to_path_buf(),
            "/bin/false".to_string(),
            PathBuf::from("/dev/null"),
        );
        let runner = Runner::direct(cfg);
        let runs = runner.runs.as_ref().unwrap();
        let ask = |names: &[&str]| names.iter().map(ToString::to_string).collect::<Vec<_>>();
        let found = runs.programs(&ask(&["sh", "zz-no-such-program"])).await;
        assert_eq!(found.unwrap().found, [true, false]);
        for bad in [ask(&[]), ask(&["/bin/sh"]), vec!["a".to_string(); 65]] {
            assert_eq!(runs.programs(&bad).await.unwrap_err().code(), "bad-request");
        }
    }

    #[test]
    fn a_waiting_shell_is_told_where_to_go_on_and_a_gone_one_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("go");
        let name = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(tell(&fifo, 2).is_err());
        let waits = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&fifo)
            .unwrap();
        tell(&fifo, 2).unwrap();
        assert_eq!(std::io::read_to_string(waits).unwrap(), "2\n");
    }
}
