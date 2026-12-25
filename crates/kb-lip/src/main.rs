//! `kb-lip --config <path>` — see `Cli`/`Config` for the full surface.

use clap::Parser;
use kb_lip::config::Config;
use kb_lip::server;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "kb-lip",
    about = "lip/1 — a generic LSP-to-HTTP adapter (design-lip.md, Track L1)"
)]
struct Cli {
    /// TOML config: lang_ids, command, workspace_root, port, [restart_backoff].
    #[arg(long)]
    config: PathBuf,

    /// IP address to listen on. kb-lip has no token: everybody who can reach
    /// this address can read the workspace and drive its language server. The
    /// default is loopback, this machine only. In a container, `0.0.0.0` is
    /// needed for a published port; publish it as `-p 127.0.0.1:PORT:PORT`.
    #[arg(long, value_name = "IP", default_value_t = IpAddr::V4(Ipv4Addr::LOCALHOST))]
    listen: IpAddr,
}

/// What to tell the operator who opened kb-lip beyond this machine.
fn reach_warning(listen: IpAddr) -> Option<String> {
    (!listen.is_loopback()).then(|| {
        format!(
            "listening on {listen}, not on loopback: there is no token, so everybody who can \
             reach this address can read the workspace and drive its language server"
        )
    })
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();
    let cli = Cli::parse();

    let config = match Config::load(&cli.config) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("kb-lip: {e}");
            std::process::exit(1);
        }
    };

    let bind_addr = SocketAddr::new(cli.listen, config.port);
    let (addr, supervisor, task) = match server::serve(config, bind_addr).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("kb-lip: bind {bind_addr}: {e}");
            std::process::exit(1);
        }
    };
    tracing::info!(%addr, "kb-lip listening (lip/1 adapter)");
    if let Some(warning) = reach_warning(addr.ip()) {
        tracing::warn!("{warning}");
    }

    shutdown_signal().await;
    tracing::info!("kb-lip shutting down (SIGTERM/Ctrl-C received)");
    // Stop the child LSP gracefully (shutdown/exit, then SIGTERM if it
    // doesn't exit on its own) before the process itself goes away.
    supervisor.shutdown().await;
    task.abort();
}

/// Resolves on SIGINT or SIGTERM (or, on non-unix, just Ctrl-C) — mirrors
/// kb-server's own `shutdown_signal` (crates/kb-server/src/lib.rs).
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listen(extra: &[&str]) -> Result<IpAddr, clap::Error> {
        let args = ["kb-lip", "--config", "x.toml"].iter().chain(extra);
        Cli::try_parse_from(args).map(|cli| cli.listen)
    }

    #[test]
    fn without_the_option_only_this_machine_can_connect() {
        let ip = listen(&[]).unwrap();
        assert!(ip.is_loopback(), "{ip}");
        assert_eq!(reach_warning(ip), None);
    }

    #[test]
    fn another_address_is_explicit_and_says_who_can_reach_it() {
        let ip = listen(&["--listen", "0.0.0.0"]).unwrap();
        assert_eq!(ip, IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        let warning = reach_warning(ip).expect("a warning");
        assert!(warning.contains("no token"), "{warning}");
        assert!(listen(&["--listen", "example.com"]).is_err());
    }
}
