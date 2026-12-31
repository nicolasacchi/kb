//! One running Chromium: how it is started, how it ends.
//!
//! It has no port: it speaks over its descriptors 3 and 4, which only this
//! process has the other ends of. So it also ends by itself when this process
//! does. It never gets `--no-sandbox`.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

use super::cdp::{Cdp, CdpError, Note};
use crate::runner::memory::{self, Roots};
use crate::runner::supervisor::systemctl_env;

/// The page of a new browser, in CSS pixels.
const PAGE: (i64, i64) = (1280, 720);
/// What the window takes above the page; put right after the start.
const WINDOW_EXTRA: i64 = 87;
/// How long a browser may take to answer for the first time.
const START_WAIT: Duration = Duration::from_secs(30);
/// How long it may take to end when it is asked to.
const CLOSE_WAIT: Duration = Duration::from_secs(5);
/// Memory for one browser with all its pages.
const MEMORY_MAX: &str = "MemoryMax=2G";
/// What of its error output is read, to know why it did not start.
const COMPLAINT_MAX: usize = 8 * 1024;

/// Standard input and output are the pipe; Chromium wants it at 3 and 4. No core
/// file: the memory holds what was typed.
const MOVE_PIPE: &str = "ulimit -c 0; exec \"$@\" 3<&0 4>&1 </dev/null >/dev/null";

const FLAGS: [&str; 16] = [
    "--headless",
    "--remote-debugging-pipe",
    "--no-first-run",
    "--no-default-browser-check",
    "--password-store=basic",
    // A page left behind would keep a typed password alive for "back".
    "--disable-back-forward-cache",
    "--disable-breakpad",
    "--disable-crash-reporter",
    "--disable-component-update",
    "--disable-component-extensions-with-background-pages",
    "--disable-extensions",
    "--disable-sync",
    "--disable-features=Translate",
    "--mute-audio",
    // A bar of the browser that comes late makes every page smaller.
    "--disable-infobars",
    "--disk-cache-size=104857600",
];

/// How to start one.
pub struct Start<'a> {
    /// The program.
    pub program: &'a Path,
    /// Its folder.
    pub folder: &'a Path,
    /// The name of its systemd scope; `None` starts it without one.
    pub scope: Option<String>,
    /// Where `/proc` and the cgroups are.
    pub roots: Roots,
}

/// Why it did not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartError {
    /// The host does not let it use its sandbox. Both have the end of what the
    /// browser said: no page was open yet, so there is nothing of one in it.
    NoSandbox(String),
    /// Anything else.
    Failed(String),
}

/// A running browser.
pub struct Chrome {
    /// The pipe.
    pub cdp: Arc<Cdp>,
    /// The runner's own session with the browser.
    pub base: String,
    child: Child,
    pid: u32,
    scope: Option<String>,
    events: Option<PathBuf>,
    memory: bool,
}

/// The environment of the browser: none of the runner's own but these. Its
/// settings folder is its own, so a file with extra flags of the person's
/// everyday Chromium is not read.
fn environment(folder: &Path) -> Vec<(String, String)> {
    let mut env = systemctl_env();
    for name in ["PATH", "LANG", "LC_ALL", "LC_CTYPE", "TZ"] {
        if let Ok(value) = std::env::var(name) {
            env.push((name.to_string(), value));
        }
    }
    env.push((
        "XDG_CONFIG_HOME".to_string(),
        folder.to_string_lossy().into_owned(),
    ));
    env
}

fn command(how: &Start<'_>) -> Command {
    let mut command = match &how.scope {
        None => Command::new("/bin/sh"),
        Some(name) => {
            let mut run = Command::new("systemd-run");
            run.args(["--user", "--scope", "--quiet"])
                .arg(format!("--unit={name}"))
                .args(["-p", MEMORY_MAX, "-p", "MemorySwapMax=0", "--", "/bin/sh"]);
            run
        }
    };
    let mut profile = std::ffi::OsString::from("--user-data-dir=");
    profile.push(how.folder);
    command
        .args(["-c", MOVE_PIPE, "sh"])
        .arg(how.program)
        .args(FLAGS)
        .arg(format!(
            "--window-size={},{}",
            PAGE.0,
            PAGE.1 + WINDOW_EXTRA
        ))
        .arg(profile)
        .arg("about:blank")
        .env_clear()
        .envs(environment(how.folder))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    command
}

/// The beginning of what the browser says on its error output, once that is
/// closed. All of it is read, so that it never waits for a reader.
async fn complaint(mut from: tokio::process::ChildStderr) -> String {
    let mut seen = Vec::new();
    let mut chunk = [0u8; 4096];
    while let Ok(n @ 1..) = from.read(&mut chunk).await {
        let room = COMPLAINT_MAX.saturating_sub(seen.len());
        seen.extend_from_slice(&chunk[..n.min(room)]);
    }
    String::from_utf8_lossy(&seen).into_owned()
}

impl Chrome {
    /// Start one and wait until it answers. What it tells arrives at `notes`.
    pub async fn start(
        how: Start<'_>,
        notes: mpsc::UnboundedSender<Note>,
    ) -> Result<Chrome, StartError> {
        let mut child = command(&how)
            .spawn()
            .map_err(|e| StartError::Failed(e.to_string()))?;
        let pid = child.id().unwrap_or_default();
        let (Some(to), Some(from), Some(errors)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(StartError::Failed("no pipe".to_string()));
        };
        let complaint = tokio::spawn(complaint(errors));
        let cdp = Cdp::open(from, to, notes);
        let mut chrome = Chrome {
            cdp,
            base: String::new(),
            child,
            pid,
            scope: how.scope,
            events: None,
            memory: false,
        };
        if let Err(why) = chrome.greet().await {
            chrome.kill().await;
            let said = tokio::time::timeout(Duration::from_secs(1), complaint).await;
            let said = said.ok().and_then(Result::ok).unwrap_or_default();
            // Its own words for it: "No usable sandbox!", and for root "Running
            // as root without --no-sandbox is not supported".
            let sandbox = said.contains("No usable sandbox") || said.contains("--no-sandbox");
            let words: Vec<&str> = said.split_whitespace().collect();
            let end = words[words.len().saturating_sub(30)..].join(" ");
            return Err(if sandbox {
                StartError::NoSandbox(end)
            } else {
                StartError::Failed(format!("{why:?}: {end}"))
            });
        }
        if chrome.scope.is_some() {
            chrome.events = cgroup_of(&how.roots, pid).map(|dir| dir.join("memory.events"));
        }
        Ok(chrome)
    }

    async fn greet(&mut self) -> Result<(), CdpError> {
        let cdp = self.cdp.clone();
        cdp.call_within(START_WAIT, "", "Browser.getVersion", json!({}))
            .await?;
        let own = cdp
            .call_within(START_WAIT, "", "Target.attachToBrowserTarget", json!({}))
            .await?;
        self.base = text(&own, "sessionId").ok_or(CdpError::Refused)?;
        cdp.own(&self.base);
        cdp.call_within(
            START_WAIT,
            &self.base,
            "Target.setDiscoverTargets",
            json!({ "discover": true }),
        )
        .await?;
        // Best effort: a page of another height works too.
        let _ = self.fit_window().await;
        Ok(())
    }

    /// The window is as large as asked, the page in it is smaller by a bar of
    /// the browser. Every page after the first has the size of this window.
    async fn fit_window(&self) -> Result<(), CdpError> {
        let (cdp, base) = (&self.cdp, self.base.as_str());
        let all = cdp.call(base, "Target.getTargets", json!({})).await?;
        let first = all["targetInfos"]
            .as_array()
            .and_then(|all| all.iter().find(|t| t["type"] == "page"))
            .and_then(|t| text(t, "targetId"))
            .ok_or(CdpError::Refused)?;
        let session = attach(cdp, base, &first).await?;
        let size = cdp
            .call(&session, "Page.getLayoutMetrics", json!({}))
            .await?;
        cdp.fire(
            base,
            "Target.detachFromTarget",
            json!({ "sessionId": session }),
        );
        let view = &size["cssLayoutViewport"];
        let (Some(w), Some(h)) = (view["clientWidth"].as_i64(), view["clientHeight"].as_i64())
        else {
            return Err(CdpError::Refused);
        };
        if (w, h) == PAGE {
            return Ok(());
        }
        let window = cdp
            .call(
                base,
                "Browser.getWindowForTarget",
                json!({ "targetId": first }),
            )
            .await?;
        let bounds = &window["bounds"];
        let (Some(id), Some(ww), Some(wh)) = (
            window["windowId"].as_i64(),
            bounds["width"].as_i64(),
            bounds["height"].as_i64(),
        ) else {
            return Err(CdpError::Refused);
        };
        let bounds = json!({ "width": ww + PAGE.0 - w, "height": wh + PAGE.1 - h });
        cdp.call(
            base,
            "Browser.setWindowBounds",
            json!({ "windowId": id, "bounds": bounds }),
        )
        .await
        .map(|_| ())
    }

    /// Whether it ran into its memory limit. The kernel may have ended only one
    /// of its processes, so this is asked while it runs, too.
    pub fn out_of_memory(&mut self) -> bool {
        let events = self
            .events
            .as_ref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|text| memory::parse_kv(&text));
        self.memory |= events.is_some_and(|e| e.get("oom_kill").is_some_and(|n| *n > 0));
        self.memory
    }

    /// Ask it to close, which writes its logins to the folder, and wait.
    pub async fn close(mut self) {
        self.cdp.fire("", "Browser.close", json!({}));
        if tokio::time::timeout(CLOSE_WAIT, self.child.wait())
            .await
            .is_err()
        {
            self.kill().await;
        }
    }

    async fn kill(&mut self) {
        // The group exists for as long as the child was not waited for.
        if self.child.id().is_some() {
            crate::runner::kill_group(self.pid, libc::SIGKILL);
        }
        let _ = tokio::time::timeout(CLOSE_WAIT, self.child.wait()).await;
    }

    /// It ended by itself. Whether that was for the memory it took.
    pub async fn bury(mut self) -> bool {
        self.kill().await;
        let Some(unit) = self.scope.take().map(|name| format!("{name}.scope")) else {
            return self.memory;
        };
        let said = systemctl(&["show", "--property=Result", "--value", &unit]).await;
        // A scope that failed stays listed until somebody says it was seen.
        systemctl(&["reset-failed", &unit]).await;
        self.memory || said.trim() == "oom-kill"
    }
}

async fn systemctl(args: &[&str]) -> String {
    let run = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .envs(systemctl_env())
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(Duration::from_secs(5), run).await {
        Ok(Ok(out)) => String::from_utf8_lossy(&out.stdout).into_owned(),
        _ => String::new(),
    }
}

fn cgroup_of(roots: &Roots, pid: u32) -> Option<PathBuf> {
    let file = roots.proc.join(pid.to_string()).join("cgroup");
    let path = memory::parse_cgroup_path(&std::fs::read_to_string(file).ok()?)?;
    Some(roots.cgroup.join(path))
}

/// A text in an answer.
pub fn text(value: &Value, name: &str) -> Option<String> {
    value[name].as_str().map(str::to_string)
}

/// A session of the runner with a page or a frame.
pub async fn attach(cdp: &Cdp, base: &str, target: &str) -> Result<String, CdpError> {
    let answer = cdp
        .call(
            base,
            "Target.attachToTarget",
            json!({ "targetId": target, "flatten": true }),
        )
        .await?;
    text(&answer, "sessionId").ok_or(CdpError::Refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_browser_is_never_started_without_its_sandbox_or_with_a_port() {
        let how = |scope: Option<&str>| Start {
            program: Path::new("/opt/chromium"),
            folder: Path::new("/cache/one"),
            scope: scope.map(str::to_string),
            roots: Roots::system(),
        };
        let words = |c: &Command| -> Vec<String> {
            let c = c.as_std();
            std::iter::once(c.get_program())
                .chain(c.get_args())
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        let plain = words(&command(&how(None)));
        assert_eq!(plain[..3], ["/bin/sh", "-c", MOVE_PIPE]);
        assert!(plain.contains(&"--remote-debugging-pipe".to_string()));
        assert!(plain.contains(&"--user-data-dir=/cache/one".to_string()));
        for word in &plain {
            assert!(!word.contains("sandbox") && !word.contains("debugging-port"));
        }
        let scoped = words(&command(&how(Some("kb-browser-x"))));
        assert_eq!(scoped[0], "systemd-run");
        assert!(scoped.contains(&"--unit=kb-browser-x".to_string()));
        assert!(scoped.contains(&MEMORY_MAX.to_string()));
        assert!(scoped.ends_with(&plain));
        let own = command(&how(None));
        let settings = own
            .as_std()
            .get_envs()
            .find(|(k, _)| *k == "XDG_CONFIG_HOME");
        assert_eq!(settings.unwrap().1.unwrap(), "/cache/one");
    }
}
