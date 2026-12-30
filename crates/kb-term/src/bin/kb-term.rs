//! `kb-term` operator-local client binary: `attach|new|ls|label|kill|pause` (the
//! local mirror — see [`kb_term::attach`]), `load` (who loads the host) and
//! `doctor` (host-local diagnostics).

// Every `print!`-family call in this binary: a closed pipe is a normal end.
#[macro_use(eprintln)]
extern crate kb_term;

use std::ffi::OsString;
use std::future::Future;
use std::time::Duration;

use clap::{Arg, ArgAction, ArgGroup, Command};

/// The closed harness set for `new <harness>`. Single source of truth:
/// [`kb_term::profiles::HARNESSES`] (the pinned copy of
/// `kb_core::sessions::HARNESSES` at
/// `crates/kb-core/src/sessions/constants.rs:29`, drift-tested in
/// kb-server; this crate has no kb-core edge).
const HARNESS_NAMES: [&str; 5] = kb_term::profiles::HARNESSES;

fn runner_sock_arg() -> Arg {
    Arg::new("runner-sock")
        .long("runner-sock")
        .value_name("PATH")
        .env("KB_TERM_RUNNER_SOCK")
        .help(
            "runner.sock path (also $KB_TERM_RUNNER_SOCK; default /run/kb-term/runner/runner.sock)",
        )
}

fn cli() -> Command {
    Command::new("kb-term")
        .version(kb_term::version::own_version())
        .about("kb-term operator-local client")
        .subcommand(
            Command::new("doctor")
                .about("host-local diagnostics for the terminal substrate")
                .arg(
                    Arg::new("json")
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("print the report as JSON"),
                )
                .arg(
                    Arg::new("strict")
                        .long("strict")
                        .action(ArgAction::SetTrue)
                        .help("exit 1 on WARN as well as FAIL"),
                ),
        )
        .subcommand(
            Command::new("attach")
                .about("attach to a session (the local mirror)")
                .long_about(
                    "Attach to a session: the session is mirrored into this \
                    terminal's native scrollback (seed, then the live stream).\n\n\
                    Keystrokes go to the session's hidden client. Detach with \
                    Ctrl-] then '.' (Ctrl-] followed by anything else sends both \
                    bytes; everything else, including Ctrl-C, goes to the harness).\
                    \n\nExit codes: 0 normal; 2 usage; 3 runner unreachable \
                    (the kb-termd user unit may not be running); 4 session not found.",
                )
                .arg(
                    Arg::new("id")
                        .value_name("ID")
                        .required(true)
                        .help("session id"),
                )
                .arg(
                    Arg::new("watch")
                        .long("watch")
                        .action(ArgAction::SetTrue)
                        .help("watch only: no take-size, no stdin"),
                )
                .arg(runner_sock_arg())
                .arg(
                    Arg::new("no-labels-dim")
                        .long("no-labels-dim")
                        .action(ArgAction::SetTrue)
                        .help("do not dim the picture labels"),
                ),
        )
        .subcommand(
            Command::new("new")
                .about("launch a new session (and attach, unless --no-attach)")
                .arg(
                    Arg::new("harness")
                        .value_name("HARNESS")
                        .required(true)
                        .value_parser(HARNESS_NAMES)
                        .help("harness to run (claude|codex|opencode|grok|omp)"),
                )
                .arg(Arg::new("resume").long("resume").value_name("SID").help(
                    "resume this harness session id (passed to the runner; \
                            it builds the resume argv)",
                ))
                .arg(
                    Arg::new("cwd")
                        .long("cwd")
                        .value_name("DIR")
                        .help("working directory (default: the current directory)"),
                )
                .arg(
                    Arg::new("cols")
                        .long("cols")
                        .value_name("N")
                        .value_parser(clap::value_parser!(u16))
                        .help("grid columns (runner default when omitted)"),
                )
                .arg(
                    Arg::new("rows")
                        .long("rows")
                        .value_name("N")
                        .value_parser(clap::value_parser!(u16))
                        .help("grid rows (runner default when omitted)"),
                )
                .arg(
                    Arg::new("look")
                        .long("look")
                        .value_name("LOOK")
                        .value_parser(["light", "dark"])
                        .help("tell the program its background is light or dark (default: say nothing)"),
                )
                .arg(
                    Arg::new("attach")
                        .long("attach")
                        .action(ArgAction::SetTrue)
                        .help("attach after launch (the default)"),
                )
                .arg(
                    Arg::new("no-attach")
                        .long("no-attach")
                        .action(ArgAction::SetTrue)
                        .help("print the new session id and exit"),
                )
                .group(ArgGroup::new("attach_policy").args(["attach", "no-attach"]))
                .arg(runner_sock_arg()),
        )
        .subcommand(
            Command::new("kill")
                .about("end a session through the runner (also reaps a stale entry)")
                .long_about(
                    "End a session through the runner's kill op: exit keys, then a \
                    whole-holder stop. If no holder answers for the id, the runner \
                    removes that session's leftover socket and directory instead. \
                    The user units are never stopped from here.\n\nExit codes: 0 \
                    done; 1 failure; 2 usage (bad id); 3 runner unreachable; 4 \
                    session not found.",
                )
                .arg(
                    Arg::new("id")
                        .value_name("ID")
                        .required(true)
                        .help("session id"),
                )
                .arg(
                    Arg::new("grace")
                        .long("grace")
                        .value_name("SECS")
                        .value_parser(clap::value_parser!(u64))
                        .help("seconds to wait for a graceful exit (runner default; max 60)"),
                )
                .arg(runner_sock_arg()),
        )
        .subcommand(
            Command::new("pause")
                .about("pause a session through the runner (guarded; host-local)")
                .long_about(
                    "Guarded graceful pause: the runner re-checks its guards, stops the \
                    holder and keeps the terminal's record so it can be resumed. Default is \
                    a manual pause by the operator (the viewer and input guards are off, \
                    the CPU, foreground and composer guards stay on); --policy records it \
                    as the memory policy's, with every guard on. Host-local, same trust as \
                    `kill`; it skips the daemon's warn window and keep pins. Prints the \
                    runner's reply as one JSON line.\n\nExit codes: 0 paused; 1 failure \
                    (including an unreachable runner); 2 usage (bad id); 3 a guard \
                    refused it (aborted:*, nothing changed).",
                )
                .arg(
                    Arg::new("id")
                        .value_name("ID")
                        .required(true)
                        .help("session id"),
                )
                .arg(
                    Arg::new("manual")
                        .long("manual")
                        .action(ArgAction::SetTrue)
                        .help("a manual pause by the operator (the default)"),
                )
                .arg(
                    Arg::new("policy")
                        .long("policy")
                        .action(ArgAction::SetTrue)
                        .help("record it as the memory policy's pause, every guard on"),
                )
                .group(ArgGroup::new("pause_by").args(["manual", "policy"]))
                .arg(
                    Arg::new("grace")
                        .long("grace")
                        .value_name("SECS")
                        .value_parser(clap::value_parser!(u64))
                        .help("seconds to wait for a graceful exit (runner default; max 60)"),
                )
                .arg(runner_sock_arg()),
        )
        .subcommand(
            Command::new("label")
                .about("set the label every device shows for a session")
                .long_about(
                    "Set the label of a session: the name the web app shows for it \
                    on every device and `ls` prints at the end of its row. It lives \
                    as long as the session does. The runner removes control and \
                    text-direction characters and cuts it at 40 characters; an \
                    empty label (\"\") clears it.\n\nExit codes: 0 done; 1 failure; \
                    2 usage (bad id); 3 runner unreachable; 4 session not found.",
                )
                .arg(
                    Arg::new("id")
                        .value_name("ID")
                        .required(true)
                        .help("session id"),
                )
                .arg(
                    Arg::new("label")
                        .value_name("LABEL")
                        .required(true)
                        .help("the new label (\"\" clears it; after `--` it may start with `-`)"),
                )
                .arg(runner_sock_arg()),
        )
        // The queue of heavy jobs, see [`kb_term::turns`].
        .subcommand(
            Command::new("turn")
                .about("run a heavy command when it is its turn")
                .long_about(
                    "Run a build, a big copy or a measurement when no other one runs. \
                    Every `kb-term turn` of this user waits in one queue; then the \
                    command runs here, with the same input, output, folder and \
                    environment, at low priority. Works without the runner and the \
                    daemon.\n\nWhile it waits it says on stderr where it stands, at \
                    least once a minute. A signal goes to the command and all it \
                    started. When whoever started this is gone the command is ended, \
                    unless it was started with nohup. A `kb-term turn` inside a job \
                    runs at once.\n\nOne job runs at a time. $KB_TERM_TURNS, or a \
                    number in ~/.local/share/kb-term/turns, allows more.\n\nExit \
                    codes: the command's own (128 + the signal that ended it, 126 or \
                    127 when it cannot start); 75 --max-wait is over and nothing ran; \
                    143 somebody ended it from the list; 1 the queue cannot be used; \
                    2 usage; 4 no job by that id.",
                )
                .arg(
                    Arg::new("name")
                        .long("name")
                        .value_name("TEXT")
                        .requires("command")
                        .help("what the list calls it (default: the program and its first word)"),
                )
                .arg(
                    Arg::new("max-wait")
                        .long("max-wait")
                        .value_name("TIME")
                        .requires("command")
                        .value_parser(kb_term::turns::cli::parse_duration)
                        .help("give up with exit code 75 after this long (90s, 10m, 2h)"),
                )
                .arg(
                    Arg::new("list")
                        .long("list")
                        .action(ArgAction::SetTrue)
                        .help("show what runs and what waits"),
                )
                .arg(
                    Arg::new("json")
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .requires("list")
                        .help("print the list as JSON"),
                )
                .arg(
                    Arg::new("first")
                        .long("first")
                        .value_name("ID")
                        .help("let this waiting job go before the others"),
                )
                .arg(
                    Arg::new("stop")
                        .long("stop")
                        .value_name("ID")
                        .help("end this job: TERM, and KILL after 10 seconds"),
                )
                .arg(
                    Arg::new("command")
                        .value_name("COMMAND")
                        .num_args(1..)
                        .last(true)
                        .value_parser(clap::value_parser!(OsString))
                        .help("the command and its arguments"),
                )
                .group(
                    ArgGroup::new("turn_what")
                        .args(["list", "first", "stop", "command"])
                        .required(true),
                ),
        )
        .subcommand(
            Command::new("record-exit")
                .about("write the exit record of a holder that failed (run by systemd)")
                .long_about(
                    "Run by the per-instance OnFailure= unit. Reads $MONITOR_SERVICE_RESULT, \
                    $MONITOR_EXIT_CODE and $MONITOR_EXIT_STATUS and writes one exit record \
                    for the session, never over an existing one. Always exits 0.",
                )
                .arg(
                    Arg::new("run-dir")
                        .long("run-dir")
                        .value_name("DIR")
                        .default_value("/run/kb-term")
                        .help("runtime directory"),
                )
                .arg(Arg::new("id").long("id").value_name("ID").required(true)),
        )
        .subcommand(
            Command::new("ls")
                .about("list sessions")
                .arg(
                    Arg::new("memory")
                        .long("memory")
                        .action(ArgAction::SetTrue)
                        .help("add a memory column and the host pressure line"),
                )
                .arg(
                    Arg::new("json")
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("print the raw RPC rows"),
                )
                .arg(runner_sock_arg()),
        )
        .subcommand(
            Command::new("load")
                .about("say how loaded this host is and who loads it")
                .long_about(
                    "Say whether the processor or the disks of this host are busy, and \
                    who keeps them busy: the five heaviest terminals, then containers, \
                    services and your other programs. Takes about a second.\n\n\
                    Busy means that programs waited for a disk in more than 40% of the \
                    last 10 seconds, or for the processor in more than 50%; it ends below \
                    half of that. While it is busy, start heavy work (a build, a test \
                    run, an index) later. To wait for a calm host:\n\n    \
                    while kb-term load >/dev/null; [ $? -eq 10 ]; do sleep 30; done\n\n\
                    Exit codes: 0 calm; 10 busy; 1 it cannot be told (an older runner, \
                    a kernel without pressure figures); 2 usage; 3 runner unreachable.",
                )
                .arg(
                    Arg::new("json")
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("print one JSON object: busy, pressure, terms, others"),
                )
                .arg(runner_sock_arg()),
        )
}

fn main() {
    // Stamp from compile-time env (the lib must not link kb-buildstamp): a
    // tag build reports its tag, a main build `main-<sha12>`, a dev build
    // `0.0.0-dev`. The doctor compares the tap's version with this.
    kb_term::version::set_own_version(kb_term::version::stamped_version(option_env!(
        "KB_BUILD_VERSION"
    )));
    let matches = cli().get_matches();
    let code = match matches.subcommand() {
        Some(("doctor", sub)) => {
            kb_term::doctor::run(sub.get_flag("json"), sub.get_flag("strict")) as u8
        }
        Some(("turn", sub)) => kb_term::turns::cli::run(turn_args(sub)),
        Some(("attach", sub)) => {
            let args = kb_term::attach::AttachArgs {
                id: sub.get_one::<String>("id").cloned().unwrap_or_default(),
                watch: sub.get_flag("watch"),
                runner_sock: sub.get_one::<String>("runner-sock").cloned(),
                no_labels_dim: sub.get_flag("no-labels-dim"),
            };
            block_on(kb_term::attach::run_attach(args))
        }
        Some(("new", sub)) => {
            let args = kb_term::attach::NewArgs {
                harness: sub
                    .get_one::<String>("harness")
                    .cloned()
                    .unwrap_or_default(),
                resume_sid: sub.get_one::<String>("resume").cloned(),
                cwd: sub.get_one::<String>("cwd").cloned(),
                cols: sub.get_one::<u16>("cols").copied(),
                rows: sub.get_one::<u16>("rows").copied(),
                look: sub
                    .get_one::<String>("look")
                    .and_then(|s| kb_term::wire::Look::parse(s)),
                attach: !sub.get_flag("no-attach"),
                runner_sock: sub.get_one::<String>("runner-sock").cloned(),
            };
            // Cols/rows bounds (the runner re-checks; this keeps the
            // usage failure a 2, not a 1).
            for (v, name, lo, hi) in [
                (args.cols, "cols", 20u16, 500u16),
                (args.rows, "rows", 5, 200),
            ] {
                if let Some(n) = v {
                    if n < lo || n > hi {
                        eprintln!("kb-term: {name} must be {lo}..={hi}");
                        std::process::exit(2);
                    }
                }
            }
            block_on(kb_term::attach::run_new(args))
        }
        Some(("kill", sub)) => {
            let args = kb_term::attach::KillArgs {
                id: sub.get_one::<String>("id").cloned().unwrap_or_default(),
                grace_secs: sub.get_one::<u64>("grace").copied(),
                runner_sock: sub.get_one::<String>("runner-sock").cloned(),
            };
            block_on(kb_term::attach::run_kill(args))
        }
        Some(("pause", sub)) => {
            let args = kb_term::attach::PauseArgs {
                id: sub.get_one::<String>("id").cloned().unwrap_or_default(),
                policy: sub.get_flag("policy"),
                grace_secs: sub.get_one::<u64>("grace").copied(),
                runner_sock: sub.get_one::<String>("runner-sock").cloned(),
            };
            block_on(kb_term::attach::run_pause(args))
        }
        Some(("label", sub)) => {
            let args = kb_term::attach::LabelArgs {
                id: sub.get_one::<String>("id").cloned().unwrap_or_default(),
                label: sub.get_one::<String>("label").cloned().unwrap_or_default(),
                runner_sock: sub.get_one::<String>("runner-sock").cloned(),
            };
            block_on(kb_term::attach::run_label(args))
        }
        Some(("ls", sub)) => {
            let args = kb_term::attach::LsArgs {
                json: sub.get_flag("json"),
                memory: sub.get_flag("memory"),
                runner_sock: sub.get_one::<String>("runner-sock").cloned(),
            };
            block_on(kb_term::attach::run_ls(args))
        }
        Some(("load", sub)) => {
            let args = kb_term::load_cli::LoadArgs {
                json: sub.get_flag("json"),
                runner_sock: sub.get_one::<String>("runner-sock").cloned(),
            };
            block_on(kb_term::load_cli::run_load(args))
        }
        Some(("record-exit", sub)) => {
            record_exit(
                sub.get_one::<String>("run-dir")
                    .map_or("/run/kb-term", |s| s.as_str()),
                sub.get_one::<String>("id").map_or("", |s| s.as_str()),
            );
            0
        }
        _ => {
            eprintln!("kb-term: missing subcommand (see --help)");
            2
        }
    };
    std::process::exit(i32::from(code));
}

/// What `kb-term turn` was asked to do. clap made sure that it is one thing.
fn turn_args(sub: &clap::ArgMatches) -> kb_term::turns::cli::TurnArgs {
    use kb_term::turns::cli::TurnArgs;
    use kb_term::wire::TurnAct;
    let act = |name: &str, act: TurnAct| {
        let id = sub.get_one::<String>(name).cloned()?;
        Some(TurnArgs::Act { id, act })
    };
    if sub.get_flag("list") {
        return TurnArgs::List {
            json: sub.get_flag("json"),
        };
    }
    act("first", TurnAct::First)
        .or_else(|| act("stop", TurnAct::Stop))
        .unwrap_or_else(|| TurnArgs::Run {
            name: sub.get_one::<String>("name").cloned(),
            max_wait: sub.get_one::<Duration>("max-wait").copied(),
            command: sub
                .get_many::<OsString>("command")
                .into_iter()
                .flatten()
                .cloned()
                .collect(),
        })
}

/// The failure handler body. Best effort and silent on failure: it must never
/// make a failed unit look worse, so the exit code is always 0.
fn record_exit(run_dir: &str, id: &str) {
    use kb_term::runner::records;
    let env = records::MonitorEnv {
        service_result: std::env::var("MONITOR_SERVICE_RESULT").ok(),
        exit_code: std::env::var("MONITOR_EXIT_CODE").ok(),
        exit_status: std::env::var("MONITOR_EXIT_STATUS").ok(),
        oom_kills: None,
        managed_oom_kills: None,
    };
    let unit = format!("kb-term@{id}.service");
    let memory = std::process::Command::new("systemctl")
        .args([
            "--user",
            "show",
            "-p",
            "MemoryPeak",
            "-p",
            "MemoryCurrent",
            "-p",
            "MemorySwapCurrent",
            &unit,
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| records::parse_systemctl_memory(&String::from_utf8_lossy(&o.stdout)));
    // The holder is still failed here, so its kill counters are readable. A
    // failed `show` leaves them unknown and never stops the record.
    let (oom_kills, managed_oom_kills) = std::process::Command::new("systemctl")
        .args([
            "--user",
            "show",
            "-p",
            "OOMKills",
            "-p",
            "ManagedOOMKills",
            &unit,
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map_or((None, None), |o| {
            records::parse_systemctl_oom_kills(&String::from_utf8_lossy(&o.stdout))
        });
    let env = records::MonitorEnv {
        oom_kills,
        managed_oom_kills,
        ..env
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let sessions = std::path::Path::new(run_dir).join("s");
    match records::record_exit(&sessions, id, &env, memory, now) {
        Ok(outcome) => eprintln!("kb-term: exit record for {id}: {outcome:?}"),
        Err(e) => eprintln!("kb-term: exit record for {id} not written: {e}"),
    }
}

/// Build a current-thread runtime and block on `fut`.
fn block_on<F>(fut: F) -> u8
where
    F: Future<Output = u8>,
{
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt build");
    rt.block_on(fut)
}
