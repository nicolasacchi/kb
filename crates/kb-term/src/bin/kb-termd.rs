//! `kb-termd`: the kb-term runner (runner.sock 0600, one private tmux
//! holder per session).

// Every `print!`-family call in this binary: a closed pipe is a normal end.
#[macro_use(eprintln)]
extern crate kb_term;

use std::sync::Arc;

use tokio::sync::broadcast;

use kb_term::runner::config::SupervisorKind;
use kb_term::runner::server::{bind_runner_socket, serve};
use kb_term::runner::{adopt_anchors, check_tmux_version, ensure_layout, Runner, RunnerError};

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::from_default_env();
    tracing_subscriber::fmt()
        .with_env_filter(kb_term::runner::browser::quiet(filter))
        .with_writer(std::io::stderr)
        .init();
}

/// Longest the end waits for work that is off the async workers. A separate copy
/// may take ten minutes there, and a runner that is told to stop does not wait for
/// it: the next one says that it was stopped (`runner::own_copy`).
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

fn main() {
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("kb-termd: {e}");
            std::process::exit(1);
        }
    };
    runtime.block_on(start());
    runtime.shutdown_timeout(STOP_WAIT);
}

async fn start() {
    // Stamp from compile-time env (the lib must not link kb-buildstamp).
    let version = kb_term::version::stamped_version(option_env!("KB_BUILD_VERSION"));
    kb_term::version::set_own_version(version);
    // Tracing first: anything config parsing logs must not be lost.
    // `--version`/`--help` exit inside `from_cli` and log nothing.
    init_tracing();
    let cfg = kb_term::runner::RunnerConfig::from_cli(version);
    if let Err(e) = run(cfg).await {
        // Error codes are part of the interface (e.g. `tmux-version`).
        eprintln!("kb-termd: {e}");
        std::process::exit(1);
    }
}

async fn run(cfg: kb_term::runner::RunnerConfig) -> Result<(), RunnerError> {
    match cfg.supervisor {
        SupervisorKind::Direct => run_mode(cfg, Runner::direct).await,
        SupervisorKind::Systemd => run_mode(cfg, Runner::systemd).await,
    }
}

async fn run_mode<S: kb_term::runner::supervisor::Supervisor + 'static>(
    cfg: kb_term::runner::RunnerConfig,
    build: fn(kb_term::runner::RunnerConfig) -> Runner<S>,
) -> Result<(), RunnerError> {
    ensure_layout(&cfg).await?;
    let runner = Arc::new(build(cfg));
    check_tmux_version(&runner.tmux, &runner.cfg.expected_tmux).await?;
    adopt_anchors(&runner).await?;
    let sock_path = runner.cfg.run_dir.join("runner").join("runner.sock");
    let listener = bind_runner_socket(&sock_path)
        .map_err(|e| RunnerError::Internal(format!("bind runner.sock: {e}")))?;
    let (tx, rx) = broadcast::channel::<()>(1);
    // SIGTERM/SIGINT: stop accepting, close anchor masters, remove
    // runner.sock, leave every holder alone.
    tokio::spawn(async move {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("SIGTERM handler");
        let mut int = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
            .expect("SIGINT handler");
        tokio::select! {
            _ = term.recv() => { let _ = tx.send(()); }
            _ = int.recv() => { let _ = tx.send(()); }
        }
    });
    serve(runner, listener, sock_path, rx)
        .await
        .map_err(|e| RunnerError::Internal(format!("serve: {e}")))?;
    Ok(())
}
