//! The tmux driver: argv-only invocations of the pinned tmux binary.
//!
//! The environment is cleared (only `LANG` and `HOME` are set) so an id,
//! a path or user text can never be reinterpreted by a shell. Set-option
//! values pass as plain arguments (tmux 3.7c rejects `set-option` values
//! after `--`, so no separator is ever emitted).

use std::path::Path;
use std::time::Duration;

use tokio::process::Command;

use super::RunnerError;

/// The result of one tmux invocation.
#[derive(Debug, Clone)]
pub struct TmuxOut {
    /// Whether tmux exited 0.
    pub ok: bool,
    /// Captured stdout.
    pub stdout: String,
    /// Captured stderr.
    pub stderr: String,
}

/// tmux operations the runner needs. Async in the trait (Rust 1.91): the
/// production impl and the test fake both satisfy it.
pub trait Tmux: Send + Sync {
    /// Run the pinned tmux against `sock` with `args` (5 s default timeout
    /// in the real impl; `timeout` overrides for stale detection/slow polls).
    fn run<'a>(
        &'a self,
        sock: &'a Path,
        args: &'a [&'a str],
        timeout: Option<Duration>,
    ) -> impl std::future::Future<Output = Result<TmuxOut, RunnerError>> + Send + 'a;

    /// Run with an optional stdin payload (paste's `load-buffer -`).
    fn run_with_stdin<'a>(
        &'a self,
        sock: &'a Path,
        args: &'a [&'a str],
        _stdin: Option<&'a [u8]>,
    ) -> impl std::future::Future<Output = Result<TmuxOut, RunnerError>> + Send + 'a {
        let sock = sock.to_path_buf();
        let args: Vec<String> = args.iter().map(ToString::to_string).collect();
        async move {
            self.run(
                &sock,
                &args.iter().map(String::as_str).collect::<Vec<_>>(),
                None,
            )
            .await
        }
    }

    /// Run the pinned tmux with NO socket (used for `-V`).
    fn run_global<'a>(
        &'a self,
        args: &'a [&'a str],
    ) -> impl std::future::Future<Output = Result<TmuxOut, RunnerError>> + Send + 'a;

    /// The pinned tmux's `-V` output.
    fn version(&self) -> impl std::future::Future<Output = Result<String, String>> + Send {
        async move {
            let out = self.run_global(&["-V"]).await.map_err(|e| e.message())?;
            if out.ok {
                Ok(out.stdout)
            } else {
                Err(out.stderr)
            }
        }
    }
}

/// The production tmux driver: `<tmux-bin> -S <sock> <args>`, env cleared.
#[derive(Debug, Clone)]
pub struct RealTmux {
    bin: String,
}

impl RealTmux {
    /// The pinned tmux binary path.
    pub fn new(bin: String) -> Self {
        RealTmux { bin }
    }

    async fn exec(&self, argv: &[String], timeout: Duration) -> Result<TmuxOut, RunnerError> {
        let mut cmd = Command::new(&self.bin);
        cmd.args(argv);
        cmd.env_clear();
        cmd.env("LANG", "C.UTF-8");
        cmd.env("HOME", std::env::var("HOME").unwrap_or_default());
        cmd.kill_on_drop(true);
        let out = tokio::time::timeout(timeout, cmd.output())
            .await
            .map_err(|_| RunnerError::TmuxFailed("tmux command timed out".to_string()))?
            .map_err(|e| RunnerError::TmuxFailed(format!("spawn tmux: {e}")))?;
        Ok(TmuxOut {
            ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

impl RealTmux {
    async fn exec_stdin(
        &self,
        argv: &[String],
        payload: &[u8],
        timeout: Duration,
    ) -> Result<TmuxOut, RunnerError> {
        use std::process::Stdio;
        use tokio::io::AsyncWriteExt;
        let mut cmd = Command::new(&self.bin);
        cmd.args(argv);
        cmd.env_clear();
        cmd.env("LANG", "C.UTF-8");
        cmd.env("HOME", std::env::var("HOME").unwrap_or_default());
        cmd.kill_on_drop(true);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| RunnerError::TmuxFailed(format!("spawn tmux: {e}")))?;
        if let Some(stdin) = child.stdin.take() {
            let data = payload.to_vec();
            tokio::spawn(async move {
                let mut stdin = stdin;
                let _ = stdin.write_all(&data).await;
            });
        }
        let out = tokio::time::timeout(timeout, child.wait_with_output())
            .await
            .map_err(|_| RunnerError::TmuxFailed("tmux command timed out".to_string()))?
            .map_err(|e| RunnerError::TmuxFailed(format!("wait tmux: {e}")))?;
        Ok(TmuxOut {
            ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    async fn run_stdin_real(
        this: RealTmux,
        sock: std::path::PathBuf,
        args: Vec<String>,
        payload: Vec<u8>,
    ) -> Result<TmuxOut, RunnerError> {
        let mut argv = vec!["-S".to_string(), sock.to_string_lossy().into_owned()];
        argv.extend(args);
        this.exec_stdin(&argv, &payload, Duration::from_secs(5))
            .await
    }
}

impl Tmux for RealTmux {
    fn run<'a>(
        &'a self,
        sock: &'a Path,
        args: &'a [&'a str],
        timeout: Option<Duration>,
    ) -> impl std::future::Future<Output = Result<TmuxOut, RunnerError>> + Send + 'a {
        let sock = sock.to_path_buf();
        let args: Vec<String> = args.iter().map(ToString::to_string).collect();
        let this = self.clone();
        async move { self::run_real(this, sock, args, timeout).await }
    }

    fn run_with_stdin<'a>(
        &'a self,
        sock: &'a Path,
        args: &'a [&'a str],
        stdin: Option<&'a [u8]>,
    ) -> impl std::future::Future<Output = Result<TmuxOut, RunnerError>> + Send + 'a {
        let sock = sock.to_path_buf();
        let args: Vec<String> = args.iter().map(ToString::to_string).collect();
        let payload: Vec<u8> = stdin.unwrap_or(&[]).to_vec();
        let this = self.clone();
        async move { RealTmux::run_stdin_real(this, sock, args, payload).await }
    }

    fn run_global<'a>(
        &'a self,
        args: &'a [&'a str],
    ) -> impl std::future::Future<Output = Result<TmuxOut, RunnerError>> + Send + 'a {
        let args: Vec<String> = args.iter().map(ToString::to_string).collect();
        let this = self.clone();
        async move { self::run_global_real(this, args).await }
    }
}

async fn run_real(
    this: RealTmux,
    sock: std::path::PathBuf,
    args: Vec<String>,
    timeout: Option<Duration>,
) -> Result<TmuxOut, RunnerError> {
    let mut argv = vec!["-S".to_string(), sock.to_string_lossy().into_owned()];
    argv.extend(args);
    this.exec(&argv, timeout.unwrap_or(Duration::from_secs(5)))
        .await
}

async fn run_global_real(this: RealTmux, args: Vec<String>) -> Result<TmuxOut, RunnerError> {
    this.exec(&args, Duration::from_secs(5)).await
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use std::sync::Mutex;

    /// A fake [`Tmux`] that records every call and answers from a script.
    ///
    /// The grid owner option `@kb_owner_grid` and the window size are
    /// tracked statefully (set-option / resize-window / show-options /
    /// display-message consult the tracked state before the canned
    /// script) so `grid::take_size` / `release_size` run end-to-end.
    #[derive(Default)]
    pub struct FakeTmux {
        /// `(socket, args)` per call, in order.
        pub calls: Mutex<Vec<(String, Vec<String>)>>,
        /// Canned stdout per first-arg key (e.g. `"display-message"`).
        pub canned: Mutex<std::collections::HashMap<String, String>>,
        /// Canned `-V` output.
        pub version_out: Mutex<String>,
        /// When true, every call "times out".
        pub timeout: bool,
        /// Stdin payloads in call order (paste's `load-buffer -`).
        pub stdin_log: Mutex<Vec<Vec<u8>>>,
        /// Tracked `@kb_owner_grid` value.
        pub owner: Mutex<Option<String>>,
        /// Tracked window size `(cols, rows)`.
        pub size: Mutex<(u16, u16)>,
    }

    impl FakeTmux {
        /// A fake that answers `show-options` etc. with empty success.
        pub fn new() -> Self {
            FakeTmux {
                version_out: Mutex::new("tmux 3.7c\n".to_string()),
                size: Mutex::new((100, 30)),
                ..FakeTmux::default()
            }
        }

        /// Record one call and compute its canned answer.
        fn answer(
            &self,
            sock: &Path,
            args: &[&str],
            _timeout: Option<Duration>,
        ) -> Result<TmuxOut, RunnerError> {
            self.calls.lock().unwrap().push((
                sock.to_string_lossy().into_owned(),
                args.iter().map(ToString::to_string).collect(),
            ));
            if self.timeout {
                return Err(RunnerError::TmuxFailed(
                    "tmux command timed out".to_string(),
                ));
            }
            let key = args.first().copied().unwrap_or("");
            // Stateful grid behaviour first (owner + size survive
            // set-option / resize-window); other keys fall back to the
            // canned script.
            match key {
                "show-options" if args.contains(&"@kb_owner_grid") => {
                    let owner = self.owner.lock().unwrap().clone().unwrap_or_default();
                    return Ok(TmuxOut {
                        ok: true,
                        stdout: format!("{owner}\n"),
                        stderr: String::new(),
                    });
                }
                "set-option" if args.contains(&"@kb_owner_grid") => {
                    let val = args.last().copied().unwrap_or("");
                    let mut owner = self.owner.lock().unwrap();
                    *owner = if val.is_empty() {
                        None
                    } else {
                        Some(val.to_string())
                    };
                    return Ok(TmuxOut {
                        ok: true,
                        stdout: String::new(),
                        stderr: String::new(),
                    });
                }
                "resize-window" => {
                    if let (Some(x), Some(y)) = (
                        args.iter().position(|a| *a == "-x"),
                        args.iter().position(|a| *a == "-y"),
                    ) {
                        let cols: u16 =
                            args.get(x + 1).and_then(|s| (*s).parse().ok()).unwrap_or(0);
                        let rows: u16 =
                            args.get(y + 1).and_then(|s| (*s).parse().ok()).unwrap_or(0);
                        *self.size.lock().unwrap() = (cols, rows);
                    }
                    return Ok(TmuxOut {
                        ok: true,
                        stdout: String::new(),
                        stderr: String::new(),
                    });
                }
                "display-message"
                    if args.iter().any(|a| a.contains("window_width"))
                        && !self.canned.lock().unwrap().contains_key("display-message") =>
                {
                    let (cols, rows) = *self.size.lock().unwrap();
                    // The pane-facts query (discovery's TAB-separated
                    // format, `#{pane_dead_status}` empty for a live pane)
                    // answers as tmux 3.7c does; the grid's own
                    // `<cols> <rows>` query keeps its space-separated form.
                    let stdout = if args.iter().any(|a| a.contains("pane_pid")) {
                        format!("4242\t0\t\t{cols}\t{rows}\t0\thost-1\t\t\thost-1\n")
                    } else {
                        format!("{cols} {rows}\n")
                    };
                    return Ok(TmuxOut {
                        ok: true,
                        stdout,
                        stderr: String::new(),
                    });
                }
                _ => {}
            }
            let out = self
                .canned
                .lock()
                .unwrap()
                .get(key)
                .cloned()
                .unwrap_or_default();
            Ok(TmuxOut {
                ok: true,
                stdout: out,
                stderr: String::new(),
            })
        }
    }

    impl Tmux for FakeTmux {
        fn run<'a>(
            &'a self,
            sock: &'a Path,
            args: &'a [&'a str],
            timeout: Option<Duration>,
        ) -> impl std::future::Future<Output = Result<TmuxOut, RunnerError>> + Send + 'a {
            // The answer is computed synchronously; the future is only
            // scheduled, so the !Send Mutex guards never cross an await.
            let out = self.answer(sock, args, timeout);
            async move { out }
        }

        fn run_with_stdin<'a>(
            &'a self,
            sock: &'a Path,
            args: &'a [&'a str],
            stdin: Option<&'a [u8]>,
        ) -> impl std::future::Future<Output = Result<TmuxOut, RunnerError>> + Send + 'a {
            if let Some(payload) = stdin {
                self.stdin_log.lock().unwrap().push(payload.to_vec());
            }
            let out = self.answer(sock, args, None);
            async move { out }
        }

        fn run_global<'a>(
            &'a self,
            _args: &'a [&'a str],
        ) -> impl std::future::Future<Output = Result<TmuxOut, RunnerError>> + Send + 'a {
            let out = TmuxOut {
                ok: true,
                stdout: self.version_out.lock().unwrap().clone(),
                stderr: String::new(),
            };
            async move { Ok(out) }
        }
    }
}
