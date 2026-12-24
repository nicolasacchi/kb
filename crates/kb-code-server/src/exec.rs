//! The limits on the `git` this daemon runs in a configured repository.
//!
//! [`crate::git::user_git`] builds the command and [`run`] is its only way to
//! start. Every run has a time limit, a limit on its output and a place it
//! waits for, and its whole process group is killed when a limit is reached
//! or when the request it works for has gone away. The loop around the child
//! is `review_store::proc`, which the review store's own git and `gh` use too.
//!
//! # Lanes
//!
//! A [`Gate`] has two lanes with places of their own, so neither can keep the
//! other waiting. **Pages** are what a request asks for: [`request_scope`]
//! marks the request, and [`spawn_blocking`] carries the mark onto the
//! blocking pool. **Background** is everything without that mark: the mirror,
//! the index, the workers, the review jobs, the command line. In each lane
//! cheap reads, expensive reads and writes have separate places
//! ([`Cost`]), and walks over a whole history have two that are nobody
//! else's: they last longest, and a review job must not wait for them.
//!
//! Only a request that reads (`GET`, `HEAD`) has the short page limits, a
//! bounded queue, and is stopped when its client leaves. A request that
//! changes something runs in the page places with the background limits and
//! always to its end: half a mutation is worse than a slow one. A git that
//! writes is never stopped by a leaving client either, and at its time limit
//! it is asked to end before it is killed, so it removes its lock files.
//!
//! # A limit is an answer in words
//!
//! Much of this crate reads "git failed" as "there is none": no base, no
//! rename, not dirty. That is right for a git that answered no, and wrong for
//! one that was stopped. So a limit is also noted on the request, and
//! [`request_scope`] sends a problem document instead of whatever the handler
//! made of it. A caller that reports the failure itself, in a place the wire
//! has for it, says so with [`told`]. One that keeps an answer for later
//! requests asks [`answer_is_cut`] first.

use crate::config::ServerSection;
use crate::review_store::{run_watched, RunSpec, Watch, TICK};
use crate::routes::ApiError;
use crate::state::SharedState;
use axum::{
    body::Body,
    http::{header, HeaderValue, Method, Request, Response, StatusCode},
    middleware::Next,
    response::IntoResponse,
};
use std::cell::RefCell;
use std::future::Future;
use std::io;
use std::pin::pin;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::{JoinError, JoinHandle};

/// `503`: every place was taken for as long as a page may wait.
pub const ERR_GIT_BUSY: &str = "urn:kb:errors:git-busy";
/// `504`: git ran longer than it may.
pub const ERR_GIT_TIMEOUT: &str = "urn:kb:errors:git-timeout";
/// `413`: git printed more than a page may hold.
pub const ERR_GIT_OUTPUT: &str = "urn:kb:errors:git-output-too-large";

/// Cheap reads all pages may have running. Each reads a ref or one object and
/// ends in milliseconds; the number is there for the day the disk is slow.
const PAGE_CHEAP: usize = 16;
/// Reads that may wait for a place. A waiting one holds a thread of the
/// blocking pool, which has 512 and also serves the database reads of every
/// page. Together these leave more than half of it free.
const PAGE_HEAVY_QUEUE: usize = 64;
const PAGE_CHEAP_QUEUE: usize = 128;
/// Writes to a clone, per lane. The operator starts them by hand.
const WRITES: usize = 4;
const BACKGROUND_CHEAP: usize = 4;
const BACKGROUND_HEAVY: usize = 4;
/// Walks over a whole history read most of the object store from the disk.
const WALKS: usize = 2;
/// What background work may read into memory from one git. The largest is the
/// file list of every commit in the history window, about 60 bytes a line.
const BACKGROUND_OUTPUT: usize = 256 << 20;
const STDERR_CAP: usize = 64 << 10;
/// How long a git that writes may take to put its files in order.
const WRITE_GRACE: Duration = Duration::from_secs(5);
const BUSY_RETRY_AFTER_SECS: &str = "5";

/// What a git call costs, which decides whose places it needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cost {
    /// Reads a ref, one object or one file.
    Cheap,
    /// Reads many: blame, a log, a diff between trees, the work tree's
    /// status.
    Heavy,
    /// Changes the repository.
    Write,
}

/// One call of [`run`] beside its command.
pub(crate) struct Job<'a> {
    /// For messages only.
    pub subcommand: &'a str,
    pub cost: Cost,
    /// Background work whoever asked for it, in places of its own.
    pub whole_history: bool,
    /// Instead of the lane's time limit.
    pub time: Option<Duration>,
    pub stdin: Option<Vec<u8>>,
}

// --- limits that were reached ---------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cut {
    Busy,
    Time(Duration),
    /// Bytes.
    Output(usize),
    /// The client closed the request.
    Gone,
}

/// The error inside the `io::Error` of a call that a limit stopped, or that
/// was not started because of one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stopped {
    subcommand: String,
    cut: Cut,
}

impl Stopped {
    /// `None` for an error of the operating system.
    pub(crate) fn of(e: &io::Error) -> Option<&Self> {
        e.get_ref()?.downcast_ref()
    }

    pub(crate) fn timed_out(&self) -> bool {
        matches!(self.cut, Cut::Time(_))
    }

    fn response(&self) -> Response<Body> {
        let (status, urn) = match self.cut {
            Cut::Busy | Cut::Gone => (StatusCode::SERVICE_UNAVAILABLE, ERR_GIT_BUSY),
            Cut::Time(_) => (StatusCode::GATEWAY_TIMEOUT, ERR_GIT_TIMEOUT),
            Cut::Output(_) => (StatusCode::PAYLOAD_TOO_LARGE, ERR_GIT_OUTPUT),
        };
        let mut res = ApiError::new(status, self.to_string())
            .with_problem_type(urn)
            .into_response();
        if self.cut == Cut::Busy {
            res.headers_mut().insert(
                header::RETRY_AFTER,
                HeaderValue::from_static(BUSY_RETRY_AFTER_SECS),
            );
        }
        res
    }
}

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sub = &self.subcommand;
        match self.cut {
            Cut::Busy => write!(
                f,
                "too many git commands are running, so `git {sub}` was not started; \
                 try again in a moment"
            ),
            Cut::Time(limit) => write!(
                f,
                "`git {sub}` did not finish within {} seconds and was stopped",
                limit.as_secs()
            ),
            Cut::Output(limit) => write!(
                f,
                "`git {sub}` printed more than {} MiB and was stopped; ask for a smaller part",
                limit >> 20
            ),
            Cut::Gone => write!(f, "`git {sub}` was stopped: its request is closed"),
        }
    }
}

impl std::error::Error for Stopped {}

// --- the gate ---------------------------------------------------------------

/// Places for one kind of call.
struct Places {
    free: Arc<Semaphore>,
    /// Page reads waiting now, and how many may.
    waiting: AtomicUsize,
    queue: usize,
}

impl Places {
    fn new(count: usize, queue: usize) -> Self {
        Self {
            free: Arc::new(Semaphore::new(count)),
            waiting: AtomicUsize::new(0),
            queue,
        }
    }

    /// Wait for a place on this thread, in order of arrival. With `patience`
    /// the wait has an end and the queue a length.
    fn take(
        &self,
        patience: Option<Duration>,
        gone: &dyn Fn() -> bool,
    ) -> Result<OwnedSemaphorePermit, Cut> {
        // Polled here and not handed to a runtime: the callers are pool
        // threads, plain threads and tests without one. Unconstrained, since
        // no scheduler refills a task budget in this loop.
        let mut place = pin!(tokio::task::coop::unconstrained(
            Arc::clone(&self.free).acquire_owned()
        ));
        let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
        let mut cx = Context::from_waker(&waker);
        let since = Instant::now();
        let mut queued = None;
        loop {
            if gone() {
                return Err(Cut::Gone);
            }
            if let Poll::Ready(got) = place.as_mut().poll(&mut cx) {
                // Nothing closes a gate.
                return got.map_err(|_| Cut::Busy);
            }
            if let Some(patience) = patience {
                let ahead = queued
                    .get_or_insert_with(|| Queued::join(&self.waiting))
                    .ahead;
                if ahead >= self.queue || since.elapsed() >= patience {
                    return Err(Cut::Busy);
                }
            }
            std::thread::park_timeout(TICK);
        }
    }
}

struct Unpark(std::thread::Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// One reader in the queue of a [`Places`], until dropped.
struct Queued<'a> {
    waiting: &'a AtomicUsize,
    ahead: usize,
}

impl<'a> Queued<'a> {
    fn join(waiting: &'a AtomicUsize) -> Self {
        let ahead = waiting.fetch_add(1, Ordering::Relaxed);
        Self { waiting, ahead }
    }
}

impl Drop for Queued<'_> {
    fn drop(&mut self) {
        self.waiting.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct Counts {
    started: AtomicU64,
    running: AtomicU64,
    refused: AtomicU64,
    timed_out: AtomicU64,
    too_large: AtomicU64,
    abandoned: AtomicU64,
}

/// One lane's counters since boot; `running` is now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct LaneRuns {
    pub started: u64,
    pub running: u64,
    /// No place became free in time, or the queue was full.
    pub refused: u64,
    pub timed_out: u64,
    pub too_large: u64,
    /// The client left first.
    pub abandoned: u64,
}

impl Counts {
    fn snapshot(&self) -> LaneRuns {
        let read = |n: &AtomicU64| n.load(Ordering::Relaxed);
        LaneRuns {
            started: read(&self.started),
            running: read(&self.running),
            refused: read(&self.refused),
            timed_out: read(&self.timed_out),
            too_large: read(&self.too_large),
            abandoned: read(&self.abandoned),
        }
    }

    fn of_cut(&self, cut: Cut) -> &AtomicU64 {
        match cut {
            Cut::Busy => &self.refused,
            Cut::Time(_) => &self.timed_out,
            Cut::Output(_) => &self.too_large,
            Cut::Gone => &self.abandoned,
        }
    }
}

/// The git runner's counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct GitRuns {
    pub page: LaneRuns,
    pub background: LaneRuns,
}

struct Lane {
    cheap: Places,
    heavy: Places,
    write: Places,
    time: Duration,
    /// Bytes.
    output: usize,
    counts: Counts,
}

impl Lane {
    fn places(&self, cost: Cost) -> &Places {
        match cost {
            Cost::Cheap => &self.cheap,
            Cost::Heavy => &self.heavy,
            Cost::Write => &self.write,
        }
    }
}

/// The daemon's places and limits. See the module doc.
pub struct Gate {
    page: Lane,
    background: Lane,
    walks: Places,
}

impl Gate {
    pub fn from_config(server: &ServerSection) -> Self {
        let output = server.resolved_git_output_max();
        Self {
            page: Lane {
                cheap: Places::new(PAGE_CHEAP, PAGE_CHEAP_QUEUE),
                heavy: Places::new(server.resolved_git_fanout(), PAGE_HEAVY_QUEUE),
                write: Places::new(WRITES, 0),
                time: server.resolved_git_timeout(),
                output,
                counts: Counts::default(),
            },
            background: Lane {
                cheap: Places::new(BACKGROUND_CHEAP, 0),
                heavy: Places::new(BACKGROUND_HEAVY, 0),
                write: Places::new(WRITES, 0),
                time: server.resolved_git_background_timeout(),
                output: output.max(BACKGROUND_OUTPUT),
                counts: Counts::default(),
            },
            walks: Places::new(WALKS, 0),
        }
    }

    fn run(&self, here: Option<&Here>, cmd: &mut Command, job: Job<'_>) -> io::Result<Output> {
        let page = here.filter(|_| !job.whole_history);
        let reader = page
            .map(|h| &*h.scope)
            .filter(|scope| scope.reads && job.cost != Cost::Write);
        // This page is already answered with an error; more git would only
        // keep others waiting.
        if let Some(stopped) = reader.and_then(|scope| scope.cut.lock().clone()) {
            return Err(io::Error::other(stopped));
        }
        let lane = if page.is_some() {
            &self.page
        } else {
            &self.background
        };
        let limits = if reader.is_some() {
            &self.page
        } else {
            &self.background
        };
        let subcommand = job.subcommand;
        let run = Run {
            counts: &lane.counts,
            places: if job.whole_history {
                Some(&self.walks)
            } else if page.is_some_and(|h| h.holds_place) {
                None
            } else {
                Some(lane.places(job.cost))
            },
            patience: reader.map(|_| limits.time),
            grace: (job.cost == Cost::Write).then_some(WRITE_GRACE),
            spec: RunSpec {
                timeout: job.time.unwrap_or(limits.time),
                stdout_cap: limits.output,
                stderr_cap: STDERR_CAP,
                stdin: job.stdin,
            },
        };
        let gone = || reader.is_some_and(|scope| scope.gone.load(Ordering::Relaxed));
        run.start(cmd, &gone).map_err(|failure| {
            let cut = match failure {
                Failure::Io(e) => return e,
                Failure::Cut(cut) => cut,
            };
            lane.counts.of_cut(cut).fetch_add(1, Ordering::Relaxed);
            let stopped = Stopped {
                subcommand: subcommand.to_string(),
                cut,
            };
            if cut == Cut::Gone {
                tracing::debug!("kb-code: {stopped}");
            } else {
                tracing::warn!(for_a_page = page.is_some(), "kb-code: {stopped}");
            }
            if let Some(h) = here.filter(|h| !h.told) {
                h.scope.cut.lock().get_or_insert_with(|| stopped.clone());
            }
            io::Error::other(stopped)
        })
    }
}

enum Failure {
    Cut(Cut),
    Io(io::Error),
}

/// One call with its limits settled.
struct Run<'a> {
    counts: &'a Counts,
    /// `None` when the caller holds a place for all of its calls.
    places: Option<&'a Places>,
    patience: Option<Duration>,
    grace: Option<Duration>,
    spec: RunSpec,
}

impl Run<'_> {
    fn start(self, cmd: &mut Command, gone: &dyn Fn() -> bool) -> Result<Output, Failure> {
        let _place = self
            .places
            .map(|places| places.take(self.patience, gone))
            .transpose()
            .map_err(Failure::Cut)?;
        if gone() {
            return Err(Failure::Cut(Cut::Gone));
        }
        self.counts.started.fetch_add(1, Ordering::Relaxed);
        let _running = Running::new(&self.counts.running);
        let watch = Watch {
            gone,
            stop_at_cap: true,
            grace: self.grace,
        };
        let got = run_watched(cmd, &self.spec, &watch).map_err(Failure::Io)?;
        if got.stdout_truncated {
            return Err(Failure::Cut(Cut::Output(self.spec.stdout_cap)));
        }
        match got.status {
            Some(status) => Ok(Output {
                status,
                stdout: got.stdout,
                stderr: got.stderr,
            }),
            None if got.timed_out => Err(Failure::Cut(Cut::Time(self.spec.timeout))),
            None => Err(Failure::Cut(Cut::Gone)),
        }
    }
}

struct Running<'a>(&'a AtomicU64);

impl<'a> Running<'a> {
    fn new(running: &'a AtomicU64) -> Self {
        running.fetch_add(1, Ordering::Relaxed);
        Self(running)
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

// --- which request a thread works for ---------------------------------------

struct Scope {
    gate: Arc<Gate>,
    /// The request only reads.
    reads: bool,
    /// Its client has left.
    gone: AtomicBool,
    /// The first limit reached that no caller has [`told`] about.
    cut: parking_lot::Mutex<Option<Stopped>>,
}

/// What the running code belongs to.
#[derive(Clone)]
struct Here {
    scope: Arc<Scope>,
    /// One expensive place is held for everything this closure runs.
    holds_place: bool,
    told: bool,
}

tokio::task_local! {
    static REQUEST: Arc<Scope>;
}

thread_local! {
    static HERE: RefCell<Option<Here>> = const { RefCell::new(None) };
}

fn here() -> Option<Here> {
    HERE.with(|h| h.borrow().clone()).or_else(|| {
        REQUEST
            .try_with(|scope| Here {
                scope: Arc::clone(scope),
                holds_place: false,
                told: false,
            })
            .ok()
    })
}

/// Run `f` as part of `here`, and give the thread back as it was: the pool
/// reuses it, also after a panic.
fn within<R>(here: Option<Here>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Here>);
    impl Drop for Restore {
        fn drop(&mut self) {
            HERE.with(|h| *h.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(HERE.with(|h| h.replace(here)));
    f()
}

/// `tokio::task::spawn_blocking` for this crate: git started in `f` belongs to
/// the request the caller serves. Outside a request it is background work.
pub(crate) fn spawn_blocking<F, R>(f: F) -> JoinHandle<R>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let here = here();
    tokio::task::spawn_blocking(move || within(here, f))
}

/// [`spawn_blocking`] for a closure that runs many git calls one after the
/// other. It waits for one expensive place first, as a task and not on a pool
/// thread, and holds it for all of them.
pub(crate) async fn fan_out<F, R>(gate: &Gate, f: F) -> Result<R, JoinError>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let place = Arc::clone(&gate.page.heavy.free)
        .acquire_owned()
        .await
        .expect("nothing closes a gate");
    let here = here().map(|h| Here {
        holds_place: true,
        ..h
    });
    tokio::task::spawn_blocking(move || {
        let _place = place;
        within(here, f)
    })
    .await
}

/// Run `f`, whose result says in the reply itself that a git call failed. A
/// limit reached inside does not turn the reply into an error.
pub(crate) fn told<R>(f: impl FnOnce() -> R) -> R {
    within(here().map(|h| Here { told: true, ..h }), f)
}

/// Has a limit already spoiled what the current request is putting together?
/// Then nothing derived from it may be kept.
pub(crate) fn answer_is_cut() -> bool {
    let Some(h) = here() else {
        return false;
    };
    let cut = h.scope.cut.lock().is_some();
    cut || h.scope.gone.load(Ordering::Relaxed)
}

/// Run one git command under the limits of whatever this thread works for.
pub(crate) fn run(cmd: &mut Command, job: Job<'_>) -> io::Result<Output> {
    match here() {
        Some(here) => here.scope.gate.run(Some(&here), cmd, job),
        None => background().run(None, cmd, job),
    }
}

static BACKGROUND: OnceLock<Arc<Gate>> = OnceLock::new();

/// Make `gate` the one that work outside a request uses. The first daemon of
/// a process wins; only a test has a second.
pub(crate) fn serve_background(gate: &Arc<Gate>) {
    let _ = BACKGROUND.set(Arc::clone(gate));
}

/// Without a daemon (the command line, a unit test): the default limits.
fn background() -> &'static Arc<Gate> {
    BACKGROUND.get_or_init(|| Arc::new(Gate::from_config(&ServerSection::default())))
}

pub(crate) fn git_runs() -> GitRuns {
    let background = background();
    let page = here().map_or_else(|| Arc::clone(background), |h| Arc::clone(&h.scope.gate));
    GitRuns {
        page: page.page.counts.snapshot(),
        background: background.background.counts.snapshot(),
    }
}

/// The innermost `/api` layer: everything the handler starts belongs to this
/// request. See the module doc.
pub async fn request_scope(
    axum::extract::State(state): axum::extract::State<SharedState>,
    req: Request<Body>,
    next: Next,
) -> Response<Body> {
    let reads = matches!(req.method(), &Method::GET | &Method::HEAD);
    serve(Arc::clone(&state.git_gate), reads, next.run(req)).await
}

async fn serve(
    gate: Arc<Gate>,
    reads: bool,
    answer: impl Future<Output = Response<Body>>,
) -> Response<Body> {
    /// Dropped with the future of a request whose client has left.
    struct Leaving(Option<Arc<Scope>>);
    impl Drop for Leaving {
        fn drop(&mut self) {
            if let Some(scope) = self.0.take() {
                scope.gone.store(true, Ordering::Relaxed);
            }
        }
    }
    let scope = Arc::new(Scope {
        gate,
        reads,
        gone: AtomicBool::new(false),
        cut: parking_lot::Mutex::new(None),
    });
    let mut leaving = Leaving(reads.then(|| Arc::clone(&scope)));
    let res = REQUEST.scope(Arc::clone(&scope), answer).await;
    leaving.0 = None;
    let cut = scope.cut.lock().take();
    match cut {
        // A change that succeeded is reported as such: the client would try
        // it again.
        Some(stopped) if reads || !res.status().is_success() => instead_of(&res, &stopped),
        _ => res,
    }
}

fn instead_of(res: &Response<Body>, stopped: &Stopped) -> Response<Body> {
    let mut out = stopped.response();
    // Some reads are for kb's own page on another origin; without these the
    // browser would keep the words from it.
    for (name, value) in res.headers() {
        if name == header::VARY || name.as_str().starts_with("access-control-") {
            out.headers_mut().append(name.clone(), value.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// A gate with `heavy` expensive places for pages and `queue` readers
    /// waiting for them.
    fn gate(heavy: usize, queue: usize, time: Duration) -> Arc<Gate> {
        let mut gate = Gate::from_config(&ServerSection::default());
        gate.page.heavy = Places::new(heavy, queue);
        gate.page.time = time;
        Arc::new(gate)
    }

    fn sh(script: impl AsRef<str>) -> Command {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(script.as_ref());
        cmd
    }

    fn job(cost: Cost) -> Job<'static> {
        Job {
            subcommand: "log",
            cost,
            whole_history: false,
            time: None,
            stdin: None,
        }
    }

    fn page(gate: &Arc<Gate>) -> Here {
        Here {
            scope: Arc::new(Scope {
                gate: Arc::clone(gate),
                reads: true,
                gone: AtomicBool::new(false),
                cut: parking_lot::Mutex::new(None),
            }),
            holds_place: false,
            told: false,
        }
    }

    fn cut(result: io::Result<Output>) -> Cut {
        let e = result.expect_err("a limit must have stopped it");
        Stopped::of(&e).unwrap_or_else(|| panic!("{e}")).cut
    }

    /// A program with a child, which writes the child's pid to `pid` once
    /// both are up. Neither ends by itself.
    fn endless(pid: &Path) -> Command {
        sh(format!(
            "sleep 600 & echo $! > {0}.new; mv {0}.new {0}; sleep 600",
            pid.display()
        ))
    }

    /// Wait until `done` holds. Only a failure takes the ten seconds.
    async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < until, "still not: {what}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// The process in `pid` is gone, or a zombie nobody has collected yet.
    async fn child_ends(pid: &Path) {
        let pid = std::fs::read_to_string(pid).unwrap();
        let stat = format!("/proc/{}/stat", pid.trim());
        let dead = || {
            let Ok(s) = std::fs::read_to_string(&stat) else {
                return true;
            };
            let state = s.rsplit(')').next().unwrap_or("").trim_start();
            state.starts_with('Z')
        };
        eventually("the child is dead", dead).await;
    }

    fn idle(gate: &Gate) -> bool {
        gate.page.counts.snapshot().running == 0
    }

    async fn problem(res: Response<Body>) -> serde_json::Value {
        let status = res.status();
        let body = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["status"], status.as_u16(), "{v}");
        v
    }

    #[tokio::test]
    async fn a_git_that_never_ends_is_killed_with_its_children_and_the_page_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let pid = dir.path().join("pid");
        let gate = gate(4, 4, Duration::from_secs(2));
        let mut cmd = endless(&pid);
        let res = serve(Arc::clone(&gate), true, async move {
            let got = spawn_blocking(move || run(&mut cmd, job(Cost::Heavy))).await;
            // The caller this is for: it reads any failure as "none".
            let rows = if got.unwrap().is_ok() { "[1]" } else { "[]" };
            rows.into_response()
        })
        .await;
        assert_eq!(res.status(), StatusCode::GATEWAY_TIMEOUT);
        let body = problem(res).await;
        assert_eq!(body["type"], ERR_GIT_TIMEOUT);
        assert_eq!(
            body["error"],
            "`git log` did not finish within 2 seconds and was stopped"
        );
        child_ends(&pid).await;
        let runs = gate.page.counts.snapshot();
        assert_eq!((runs.started, runs.running, runs.timed_out), (1, 0, 1));
    }

    #[tokio::test]
    async fn a_reader_that_leaves_takes_its_git_along() {
        let dir = tempfile::tempdir().unwrap();
        let pid = dir.path().join("pid");
        let gate = gate(4, 4, Duration::from_secs(600));
        let mut cmd = endless(&pid);
        let mut request = Box::pin(serve(Arc::clone(&gate), true, async move {
            let _ = spawn_blocking(move || run(&mut cmd, job(Cost::Heavy))).await;
            StatusCode::OK.into_response()
        }));
        tokio::select! {
            _ = &mut request => panic!("the program does not end by itself"),
            () = eventually("the program is up", || pid.exists()) => {}
        }
        drop(request);
        child_ends(&pid).await;
        let noted = || gate.page.counts.snapshot().abandoned == 1;
        eventually("it counts as abandoned", noted).await;
        assert!(idle(&gate));
    }

    /// Half a change is worse than a slow one.
    #[tokio::test]
    async fn a_change_is_finished_when_its_client_leaves() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| dir.path().join(name);
        let (up, go, done) = (file("up"), file("go"), file("done"));
        let gate = gate(4, 4, Duration::from_secs(600));
        let mut cmd = sh(format!(
            ": > {}; while [ ! -e {} ]; do sleep 0.01; done; : > {}",
            up.display(),
            go.display(),
            done.display()
        ));
        let mut request = Box::pin(serve(Arc::clone(&gate), false, async move {
            let _ = spawn_blocking(move || run(&mut cmd, job(Cost::Heavy))).await;
            StatusCode::OK.into_response()
        }));
        tokio::select! {
            _ = &mut request => panic!("the program waits for a file"),
            () = eventually("the program is up", || up.exists()) => {}
        }
        drop(request);
        std::fs::write(&go, "").unwrap();
        eventually("the program finished", || done.exists()).await;
        eventually("the call returned", || idle(&gate)).await;
        assert_eq!(gate.page.counts.snapshot().abandoned, 0);
    }

    #[test]
    fn output_over_the_limit_is_refused_and_never_handed_over_in_part() {
        let mut gate = Gate::from_config(&ServerSection::default());
        gate.page.output = 4096;
        let gate = Arc::new(gate);
        let here = page(&gate);
        let t0 = Instant::now();
        // It prints for ever, so waiting for its end would take the time
        // limit.
        let got = gate.run(Some(&here), &mut Command::new("yes"), job(Cost::Cheap));
        assert_eq!(cut(got), Cut::Output(4096));
        assert!(t0.elapsed() < Duration::from_secs(60));

        let here = page(&gate);
        let mut fits = sh("head -c 4096 /dev/zero");
        let got = gate.run(Some(&here), &mut fits, job(Cost::Cheap)).unwrap();
        assert_eq!(got.stdout.len(), 4096);
    }

    /// Each program notes itself, counts the notes and takes its own away
    /// again, so no count can pass the number that really ran at once.
    #[test]
    fn no_more_run_at_once_than_there_are_places() {
        const PLACES: usize = 2;
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(PLACES, 64, Duration::from_secs(60));
        let script = format!(
            "cd {} && : > $$; ls | wc -l; sleep 0.05; rm $$",
            dir.path().display()
        );
        let seen: Vec<usize> = std::thread::scope(|threads| {
            let runs: Vec<_> = (0..10)
                .map(|_| {
                    threads.spawn(|| {
                        let here = page(&gate);
                        let got = gate
                            .run(Some(&here), &mut sh(&script), job(Cost::Heavy))
                            .unwrap();
                        let count = String::from_utf8(got.stdout).unwrap();
                        count.trim().parse::<usize>().unwrap()
                    })
                })
                .collect();
            runs.into_iter().map(|run| run.join().unwrap()).collect()
        });
        assert_eq!(seen.len(), 10);
        assert!(seen.iter().all(|&n| n <= PLACES), "{seen:?}");
    }

    #[test]
    fn a_full_queue_and_a_long_wait_are_refused() {
        fn call(gate: &Arc<Gate>) -> io::Result<Output> {
            gate.run(Some(&page(gate)), &mut sh(":"), job(Cost::Heavy))
        }
        let gate = gate(1, 1, Duration::from_millis(200));
        let held = Arc::clone(&gate.page.heavy.free)
            .try_acquire_owned()
            .unwrap();
        // One may wait, and gives up after the time limit.
        assert_eq!(cut(call(&gate)), Cut::Busy);
        assert_eq!(gate.page.heavy.waiting.load(Ordering::Relaxed), 0);

        // With one waiting already, the next is not even queued.
        let ahead = Queued::join(&gate.page.heavy.waiting);
        assert_eq!(cut(call(&gate)), Cut::Busy);
        drop(ahead);
        let runs = gate.page.counts.snapshot();
        assert_eq!((runs.started, runs.refused), (0, 2));

        drop(held);
        assert!(call(&gate).unwrap().status.success());
    }

    /// Every place of one side is taken; the other side does not notice.
    #[test]
    fn pages_background_work_and_history_walks_do_not_wait_for_each_other() {
        fn hold(places: [&Places; 3]) -> Vec<OwnedSemaphorePermit> {
            let mut held = Vec::new();
            for places in places {
                while let Ok(place) = Arc::clone(&places.free).try_acquire_owned() {
                    held.push(place);
                }
            }
            held
        }
        // Background work waits without an end, so a wrong gate would hang
        // here and not fail.
        fn finishes(gate: &Arc<Gate>, here: Option<Here>, job: Job<'static>) -> bool {
            let gate = Arc::clone(gate);
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let got = gate.run(here.as_ref(), &mut sh(":"), job);
                let _ = tx.send(got.is_ok());
            });
            rx.recv_timeout(Duration::from_secs(10)).unwrap_or(false)
        }
        let walk = || Job {
            whole_history: true,
            ..job(Cost::Heavy)
        };
        let gate = gate(4, 4, Duration::from_secs(5));
        let costs = [Cost::Cheap, Cost::Heavy, Cost::Write];

        let pages = hold([&gate.page.cheap, &gate.page.heavy, &gate.page.write]);
        for cost in costs {
            assert!(finishes(&gate, None, job(cost)), "{cost:?}");
        }
        assert!(finishes(&gate, None, walk()));
        drop(pages);

        let _background = hold([
            &gate.background.cheap,
            &gate.background.heavy,
            &gate.background.write,
        ]);
        for cost in costs {
            assert!(finishes(&gate, Some(page(&gate)), job(cost)), "{cost:?}");
        }
        assert!(finishes(&gate, None, walk()), "a walk has its own places");
        // Whoever asks for it, a walk leaves the places of pages alone.
        assert!(finishes(&gate, Some(page(&gate)), walk()));
        assert!(gate.background.counts.snapshot().started > 0);
    }

    /// With a single place, a closure that holds it and then asked for
    /// another one would wait for itself.
    #[tokio::test]
    async fn a_fan_out_runs_all_its_calls_in_the_place_it_holds() {
        let gate = gate(1, 0, Duration::from_secs(5));
        let g = Arc::clone(&gate);
        let res = serve(Arc::clone(&gate), true, async move {
            let inner = Arc::clone(&g);
            let ok = fan_out(&g, move || {
                assert_eq!(inner.page.heavy.free.available_permits(), 0);
                (0..3).all(|_| run(&mut sh(":"), job(Cost::Heavy)).is_ok())
            })
            .await
            .unwrap();
            assert!(ok);
            StatusCode::OK.into_response()
        })
        .await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(gate.page.heavy.free.available_permits(), 1);
    }

    #[tokio::test]
    async fn only_a_limit_the_reply_does_not_mention_replaces_it() {
        let gate = gate(1, 0, Duration::from_secs(5));
        let _held = Arc::clone(&gate.page.heavy.free)
            .try_acquire_owned()
            .unwrap();
        let refused = || run(&mut sh(":"), job(Cost::Heavy)).is_err();

        // Noted by the caller: its own reply stays.
        let res = serve(Arc::clone(&gate), true, async {
            assert!(told(refused));
            assert!(!answer_is_cut());
            "{\"git\":\"unavailable\"}".into_response()
        })
        .await;
        assert_eq!(res.status(), StatusCode::OK);

        // Swallowed: the reply is replaced, cross-origin headers stay, and
        // nothing derived from it may be remembered.
        let res = serve(Arc::clone(&gate), true, async {
            assert!(refused());
            assert!(answer_is_cut());
            let allow = [(header::ACCESS_CONTROL_ALLOW_ORIGIN, "https://kb.example")];
            (allow, "[]").into_response()
        })
        .await;
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(res.headers().contains_key(header::RETRY_AFTER));
        assert_eq!(
            res.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
            "https://kb.example"
        );
        assert_eq!(problem(res).await["type"], ERR_GIT_BUSY);
    }
}
