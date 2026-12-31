//! The shared browser of each terminal (BROWSER): its agent uses it, and the
//! person can watch it, take it over and give it back. `docs/kb-term.md` "The
//! shared browser" is the contract.
//!
//! [`Browsers`] is all of them: the switch, the one door for every agent and the
//! secret of each terminal. [`term::Term`] is the browser of one terminal.
//!
//! Nothing of a page and nothing that was typed is ever logged here.

mod cdp;
mod chrome;
mod door;
pub mod find;
mod input;
mod profile;
pub mod term;
pub mod view;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tokio::time::Instant;

use crate::profiles::env::BROWSER_ENV;
use crate::profiles::LaunchPlan;
use crate::runner::config::{RunnerConfig, SupervisorKind};
use crate::runner::discovery;
use crate::runner::memory::Roots;
use crate::runner::supervisor::Supervisor;
use crate::runner::Runner;
use crate::wire::{
    BrowserEvent, BrowserLogins, BrowserRefusal, BrowserSetup, BrowserState, BrowserStatus,
};
use find::{Found, Sandbox};
use profile::Profiles;
use term::Term;

/// A host without a browser is looked at again after so long.
const LOOK_AGAIN: Duration = Duration::from_secs(60);
/// How long the browsers of a runner that died may take to end.
const OLD_ONES_END: Duration = Duration::from_secs(3);

/// The browsers of all terminals.
pub struct Browsers {
    on: bool,
    named: Option<PathBuf>,
    scoped: bool,
    /// The door's own memory: its port and the secret of each terminal.
    file: PathBuf,
    roots: Roots,
    uid: u32,
    slots: Arc<Semaphore>,
    profiles: Arc<Profiles>,
    terms: Mutex<HashMap<String, Arc<Term>>>,
    port: AtomicU16,
    found: Mutex<Option<(Instant, Option<Found>)>>,
    looking: tokio::sync::Mutex<()>,
    /// The programs that said that they cannot use their sandbox. True until
    /// the runner starts anew.
    no_sandbox: Mutex<Vec<PathBuf>>,
    quiet_from: Mutex<Instant>,
}

/// What the file of the door holds.
#[derive(Default, Serialize, Deserialize)]
struct Kept {
    port: u16,
    terms: HashMap<String, KeptTerm>,
}

#[derive(Serialize, Deserialize)]
struct KeptTerm {
    secret: String,
    project: String,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// 32 hex characters nobody can guess.
fn secret() -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(hex::encode(bytes))
}

/// `filter` without the library of the door: asked to say everything, it logs
/// whole messages, so what the agent does in a page and what is in it.
pub fn quiet(filter: tracing_subscriber::EnvFilter) -> tracing_subscriber::EnvFilter {
    ["tungstenite=off", "tokio_tungstenite=off"]
        .into_iter()
        .filter_map(|word| word.parse().ok())
        .fold(filter, tracing_subscriber::EnvFilter::add_directive)
}

/// Whether a batch of input is one, and within the limits.
pub fn is_input(seq: u64, events: &[BrowserEvent]) -> bool {
    seq > 0 && input::within_limits(events)
}

/// What a host that cannot have a browser refuses with.
fn refusal(setup: BrowserSetup) -> Option<BrowserRefusal> {
    match setup {
        BrowserSetup::Ready => None,
        BrowserSetup::Off => Some(BrowserRefusal::Off),
        BrowserSetup::NoBrowser => Some(BrowserRefusal::Missing),
        BrowserSetup::NoSandbox => Some(BrowserRefusal::NoSandbox),
        BrowserSetup::OldTerminal => Some(BrowserRefusal::OldTerminal),
    }
}

/// Tell the agent of a new terminal where its browser is: by the variable that
/// Playwright's MCP server reads and, for omp, in its overlay.
pub fn add_to(plan: &mut LaunchPlan, door: Option<&str>) -> std::io::Result<()> {
    use std::io::Write;
    let Some(door) = door else { return Ok(()) };
    if let Some(overlay) = &plan.overlay_path {
        let mut file = std::fs::OpenOptions::new().append(true).open(overlay)?;
        write!(file, "\nbrowser:\n  cdpUrl: '{door}'\n")?;
    }
    plan.env.push((BROWSER_ENV.to_string(), door.to_string()));
    plan.env.sort();
    Ok(())
}

impl Browsers {
    /// None runs, and the door is closed until [`Browsers::start`].
    pub fn new(cfg: &RunnerConfig) -> Arc<Self> {
        Arc::new(Browsers {
            on: cfg.browser,
            named: cfg.browser_bin.clone(),
            scoped: cfg.supervisor == SupervisorKind::Systemd,
            file: cfg.run_dir.join("runner").join("browser.json"),
            roots: Roots {
                proc: cfg.proc_root.clone(),
                cgroup: cfg.cgroup_root.clone(),
                block: cfg.block_root.clone(),
            },
            // SAFETY: `getuid` has no preconditions.
            uid: unsafe { libc::getuid() },
            slots: Arc::new(Semaphore::new(cfg.browser_max)),
            profiles: Arc::new(Profiles::new(cfg.browser_dir.clone())),
            terms: Mutex::default(),
            port: AtomicU16::new(0),
            found: Mutex::default(),
            looking: tokio::sync::Mutex::default(),
            no_sandbox: Mutex::default(),
            quiet_from: Mutex::new(Instant::now()),
        })
    }

    /// Open the door, the same as before a restart, for the terminals in `live`
    /// that knew it, and put away what an earlier runner left.
    pub async fn start(self: &Arc<Self>, live: &[String]) {
        let leftovers = self.profiles.leftovers();
        if !leftovers.is_empty() {
            *lock(&self.quiet_from) = Instant::now() + OLD_ONES_END;
            let hub = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep_until(hub.quiet_from()).await;
                let sweep = move || hub.profiles.sweep(&leftovers);
                let _ = tokio::task::spawn_blocking(sweep).await;
            });
        }
        if !self.on {
            return;
        }
        let kept: Kept = std::fs::read(&self.file)
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        let bind = |port: u16| tokio::net::TcpListener::bind(("127.0.0.1", port));
        let (listener, same) = match bind(kept.port).await {
            Ok(listener) => (listener, kept.port != 0),
            // Somebody else has the port: the agents of before know a door that
            // is not there any more.
            Err(_) => match bind(0).await {
                Ok(listener) => (listener, false),
                Err(e) => {
                    tracing::warn!(error = %e, "browser: the door cannot be opened");
                    return;
                }
            },
        };
        let port = listener.local_addr().map(|a| a.port()).unwrap_or_default();
        self.port.store(port, Ordering::Relaxed);
        if same {
            let mut terms = lock(&self.terms);
            for (id, t) in kept.terms {
                if live.contains(&id) {
                    let term = Term::new(Arc::downgrade(self), id.clone(), t.secret, t.project);
                    terms.insert(id, term);
                }
            }
        }
        self.save();
        tokio::spawn(door::serve(Arc::downgrade(self), listener));
        // So that the first launch does not wait for it.
        let hub = self.clone();
        tokio::spawn(async move {
            let _ = hub.look().await;
        });
    }

    fn save(&self) {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let kept = Kept {
            port: self.port(),
            terms: lock(&self.terms)
                .iter()
                .map(|(id, t)| {
                    let (secret, project) = (t.secret.clone(), t.project.clone());
                    (id.clone(), KeptTerm { secret, project })
                })
                .collect(),
        };
        let new = self.file.with_extension("new");
        let write = || {
            let raw = serde_json::to_vec(&kept)?;
            let _ = std::fs::remove_file(&new);
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&new)?
                .write_all(&raw)?;
            std::fs::rename(&new, &self.file)
        };
        if let Err(e) = write() {
            tracing::warn!(error = %e, "browser: the door is not remembered");
        }
    }

    fn port(&self) -> u16 {
        self.port.load(Ordering::Relaxed)
    }

    fn quiet_from(&self) -> Instant {
        *lock(&self.quiet_from)
    }

    // ---- the browser of this host

    /// The Chromium of this host, or why there is none to use.
    async fn look(&self) -> Result<Found, BrowserSetup> {
        if !self.on {
            return Err(BrowserSetup::Off);
        }
        let _one = self.looking.lock().await;
        let known = match &*lock(&self.found) {
            Some((_, Some(found))) => found.path.exists(),
            Some((at, None)) => at.elapsed() < LOOK_AGAIN,
            None => false,
        };
        if !known {
            let (named, proc) = (self.named.clone(), self.roots.proc.clone());
            let path = std::env::var("PATH").unwrap_or_default();
            let refused = lock(&self.no_sandbox).clone();
            let look = move || find::look(named.as_deref(), &path, &proc, &refused);
            let found = tokio::task::spawn_blocking(look).await.ok().flatten();
            *lock(&self.found) = Some((Instant::now(), found));
        }
        match self.host_setup() {
            BrowserSetup::Ready => self.found().ok_or(BrowserSetup::NoBrowser),
            other => Err(other),
        }
    }

    fn found(&self) -> Option<Found> {
        lock(&self.found).as_ref().and_then(|(_, f)| f.clone())
    }

    /// What is known of this host now.
    fn host_setup(&self) -> BrowserSetup {
        if !self.on {
            return BrowserSetup::Off;
        }
        match &*lock(&self.found) {
            Some((_, None)) => BrowserSetup::NoBrowser,
            Some((_, Some(f))) if f.sandbox == Sandbox::No => BrowserSetup::NoSandbox,
            _ => BrowserSetup::Ready,
        }
    }

    /// This one said that it cannot use its sandbox. The next one to try:
    /// AppArmor may know another program of this host.
    async fn no_sandbox(&self, program: &Path) -> Result<Found, BrowserSetup> {
        lock(&self.no_sandbox).push(program.to_path_buf());
        *lock(&self.found) = None;
        self.look().await
    }

    fn program(&self) -> Option<String> {
        self.found().map(|f| f.program)
    }

    async fn product(&self) -> String {
        let _ = self.look().await;
        self.found()
            .map_or_else(|| "Chrome/0".to_string(), |f| f.product())
    }

    fn start_of<'a>(&self, found: &'a Found, folder: &'a Path, id: &str) -> chrome::Start<'a> {
        // A scope that failed keeps its name for a while.
        let more = crate::runner::ids::random_id().unwrap_or_default();
        chrome::Start {
            program: &found.path,
            folder,
            scope: self.scoped.then(|| format!("kb-browser-{id}-{more}")),
            roots: self.roots.clone(),
        }
    }

    // ---- terminals

    /// The door for a terminal that starts now in `cwd`. `None` when there is no
    /// browser for it: its agent then does what it did without kb.
    pub async fn register(self: &Arc<Self>, id: &str, cwd: &Path) -> Option<String> {
        if self.port() == 0 || self.look().await.is_err() {
            return None;
        }
        self.end(id).await;
        let secret = secret().ok()?;
        let url = format!("http://127.0.0.1:{}/{secret}", self.port());
        let project = profile::project_key(cwd);
        let term = Term::new(Arc::downgrade(self), id.to_string(), secret, project);
        lock(&self.terms).insert(id.to_string(), term);
        self.save();
        Some(url)
    }

    /// The terminal ends, and its browser and its door with it.
    pub async fn end(&self, id: &str) {
        let term = lock(&self.terms).remove(id);
        if let Some(term) = term {
            term.end().await;
            self.save();
        }
    }

    /// Whether the person looks at the browser of `id` or drives it.
    pub fn in_use(&self, id: &str) -> bool {
        lock(&self.terms).get(id).is_some_and(|t| t.in_use())
    }

    /// The person drives the browser of `id`, without a browser.
    #[cfg(test)]
    pub(crate) fn hold_for_tests(self: &Arc<Self>, id: &str) {
        let (id, word) = (id.to_string(), String::new());
        let term = Term::new(Arc::downgrade(self), id.clone(), word.clone(), word);
        term.hold_for_tests();
        lock(&self.terms).insert(id, term);
    }

    /// The runner ends: close every browser, so that its logins are put where
    /// they belong. The doors stay in the file for the next runner.
    pub async fn close_all(&self) {
        let terms: Vec<_> = lock(&self.terms).values().cloned().collect();
        futures::future::join_all(terms.iter().map(|t| t.end())).await;
    }

    fn by_secret(&self, secret: &str) -> Option<Arc<Term>> {
        lock(&self.terms)
            .values()
            .find(|t| t.secret == secret)
            .cloned()
    }

    /// Whether `id` knows the door.
    pub fn knows(&self, id: &str) -> bool {
        lock(&self.terms).contains_key(id)
    }

    /// The browser of `id`, or why it can have none.
    pub async fn term(&self, id: &str) -> Result<Arc<Term>, BrowserRefusal> {
        let known = lock(&self.terms).get(id).cloned();
        match known {
            Some(term) => Ok(term),
            None => Err(self
                .look()
                .await
                .err()
                .and_then(refusal)
                .unwrap_or(BrowserRefusal::OldTerminal)),
        }
    }

    /// How the browser of `id` is.
    pub async fn status(&self, id: &str) -> BrowserStatus {
        let host = self.look().await.err();
        let known = lock(&self.terms).get(id).cloned();
        if let Some(term) = known {
            let mut status = term.status();
            status.setup = host.unwrap_or(BrowserSetup::Ready);
            status.program = self.program();
            return status;
        }
        BrowserStatus {
            state: BrowserState::None,
            gone: None,
            setup: host.unwrap_or(BrowserSetup::OldTerminal),
            program: self.program(),
            page: None,
            field: None,
            logins: BrowserLogins::Temporary,
            kept: false,
            person_since_unix: None,
        }
    }

    /// Who has the browser of `id`, for the list: `None` when none runs.
    pub fn state(&self, id: &str) -> Option<BrowserState> {
        let state = lock(&self.terms).get(id)?.state();
        (state != BrowserState::None).then_some(state)
    }
}

/// Close the browsers of the terminals that ended by themselves: nobody told
/// the runner. When only the program of the terminal has ended, its browser goes
/// once no view shows it.
pub async fn end_lost<S: Supervisor>(runner: &Runner<S>) {
    let terms: Vec<_> = lock(&runner.browsers.terms).values().cloned().collect();
    for term in terms.iter().filter(|t| t.running().is_some()) {
        // Taken: it starts, pauses or ends right now.
        let lock = runner.id_lock(&term.id).await;
        let Some(_held) = lock.try_lock() else {
            continue;
        };
        let is = discovery::describe_session(runner, &term.id).await;
        match is.map(|d| d.entry) {
            // It proves nothing.
            Some(e) if e.unresponsive => {}
            Some(e) if !e.stale => {
                if e.pane_dead && !term.watched() {
                    term.close().await;
                }
            }
            _ => runner.browsers.end(&term.id).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::{plan, PlanRequest};

    #[test]
    fn both_agents_are_told_where_the_browser_is_and_nobody_without_one() {
        let door = "http://127.0.0.1:4242/00ff";
        for harness in ["claude", "omp"] {
            let dir = tempfile::tempdir().unwrap();
            let mut plan = plan(&PlanRequest {
                harness,
                term_id: "abc123",
                resume_sid: None,
                handoff_from: None,
                renderer: None,
                cwd: "/w",
                job_ulid: None,
                run_dir: dir.path(),
                base_env: &[],
                extra_passthrough: &[],
                rules: None,
                model: None,
                auto_theme: true,
            })
            .unwrap();
            let before = plan.env.clone();
            add_to(&mut plan, None).unwrap();
            assert_eq!(plan.env, before);
            add_to(&mut plan, Some(door)).unwrap();
            assert!(plan.env.is_sorted());
            let told = (BROWSER_ENV.to_string(), door.to_string());
            assert!(plan.env.contains(&told), "{harness}");
            if let Some(overlay) = plan.overlay_path {
                let text = std::fs::read_to_string(overlay).unwrap();
                let own = format!("\nbrowser:\n  cdpUrl: '{door}'\n");
                assert!(text.ends_with(&own), "{text}");
                assert_eq!(text.matches("\nbrowser:").count(), 1);
            }
        }
    }
}
