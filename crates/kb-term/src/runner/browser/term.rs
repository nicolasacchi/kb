//! The browser of one terminal: who has it, what is shown, and everything the
//! person does with it. `docs/kb-term.md` "The shared browser" has the states.
//!
//! One task ([`Desk`]) does all of it, one thing after the other. Two things
//! happen outside, under one lock ([`Shared`]), because they must not wait for
//! it: a call of the agent is passed on only while nobody holds the browser, and
//! taking it over ends that at once.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, OwnedSemaphorePermit};
use tokio::time::Instant;

use super::cdp::{Agent, AgentCall, Cdp, CdpError, Event, Note};
use super::chrome::{attach, text, Chrome, StartError};
use super::input;
use super::profile::Folder;
use super::Browsers;
use crate::wire::{
    encode_browser_frame, BrowserEvent, BrowserField, BrowserFieldKind, BrowserFrameHead,
    BrowserGiveData, BrowserGone, BrowserInputData, BrowserLogins, BrowserPage, BrowserRefusal,
    BrowserServerFrame, BrowserSetup, BrowserState, BrowserStatus, BrowserTakeData, Hidden,
    BROWSER_ADDRESS_MAX_CHARS, BROWSER_AGENT_QUIET_SECS, BROWSER_CHOICES_MAX,
    BROWSER_CHOICE_MAX_CHARS, BROWSER_FPS_MAX, BROWSER_FRAME_JPEG, BROWSER_FRAME_MAX_BYTES,
    BROWSER_HELD_WORDS, BROWSER_JPEG_QUALITY, BROWSER_UNUSED_CLOSE_SECS, BROWSER_VIEWS_MAX,
};

const QUIET: Duration = Duration::from_secs(BROWSER_AGENT_QUIET_SECS);
const PACE: Duration = Duration::from_millis(1000 / BROWSER_FPS_MAX as u64 + 1);
/// How often the page is looked at while somebody watches.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// How often a browser that nobody watches is thought of.
const IDLE_EVERY: Duration = Duration::from_secs(5);
/// How long one op may take. kb-server waits 20 seconds.
const OP_WAIT: Duration = Duration::from_secs(15);
/// How long a page may take to load anew when the person takes over.
const LOAD_WAIT: Duration = Duration::from_secs(6);
/// What a page gets to react to an input before it is looked at.
const SETTLE: Duration = Duration::from_millis(60);
/// How often the fields are emptied before the give back is refused.
const EMPTY_ROUNDS: usize = 5;

const PAGE_JS: &str = include_str!("page.js");

/// What a view gets.
pub enum ToView {
    /// How the browser is.
    State(BrowserServerFrame),
    /// A picture with its header.
    Picture(Vec<u8>),
}

type Reply<T> = oneshot::Sender<Result<T, BrowserRefusal>>;

pub(super) enum Msg {
    /// An agent wants a browser. The answer is the browser, or words for it.
    Open(oneshot::Sender<Result<Arc<Cdp>, String>>),
    /// The agent called after it was quiet.
    Called,
    /// The agent used this page.
    Used(String),
    Take {
        fresh: bool,
        reply: Reply<bool>,
    },
    Give {
        hold: Hidden,
        reply: Reply<u32>,
    },
    Input {
        hold: Hidden,
        seq: u64,
        page: u32,
        events: Vec<BrowserEvent>,
        reply: Reply<BrowserInputData>,
    },
    Keep {
        keep: bool,
        reply: Reply<()>,
    },
    Forget {
        reply: Reply<()>,
    },
    View {
        size: (u16, u16),
        out: mpsc::UnboundedSender<ToView>,
        reply: Reply<String>,
    },
    Size {
        view: String,
        size: (u16, u16),
    },
    Got {
        view: String,
        frame: u32,
    },
    Left {
        view: String,
    },
    /// Close the browser; the door stays.
    Close(oneshot::Sender<()>),
    End(oneshot::Sender<()>),
}

/// The person drives.
struct Hold {
    word: Hidden,
    view: String,
    since: i64,
}

struct Shared {
    hold: Option<Hold>,
    /// A view is open.
    watched: bool,
    agents: Vec<Arc<Agent>>,
    cdp: Option<Arc<Cdp>>,
    last_call: Option<Instant>,
    /// The target of the page that is shown.
    shown: Option<String>,
    status: BrowserStatus,
}

/// The browser of one terminal, for everybody but its own task.
pub struct Term {
    /// The terminal.
    pub id: String,
    /// The secret in the path of its door.
    pub secret: String,
    /// Its project ([`super::profile::project_key`]).
    pub project: String,
    shared: Mutex<Shared>,
    tx: mpsc::UnboundedSender<Msg>,
}

fn agent_drives(last_call: Option<Instant>) -> bool {
    last_call.is_some_and(|at| at.elapsed() < QUIET)
}

fn now_unix() -> i64 {
    i64::try_from(crate::runner::kill::now_unix()).unwrap_or_default()
}

impl Term {
    /// A terminal whose agent knows the door. No browser is started.
    pub(super) fn new(
        hub: Weak<Browsers>,
        id: String,
        secret: String,
        project: String,
    ) -> Arc<Self> {
        let (tx, rx) = mpsc::unbounded_channel();
        let term = Arc::new(Term {
            id,
            secret,
            project,
            shared: Mutex::new(Shared {
                hold: None,
                watched: false,
                agents: Vec::new(),
                cdp: None,
                last_call: None,
                shown: None,
                status: BrowserStatus {
                    state: BrowserState::None,
                    gone: None,
                    setup: BrowserSetup::Ready,
                    program: None,
                    page: None,
                    field: None,
                    logins: BrowserLogins::Temporary,
                    kept: false,
                    person_since_unix: None,
                },
            }),
            tx,
        });
        tokio::spawn(Desk::new(hub, term.clone(), rx).run());
        term
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn tell(&self, msg: Msg) {
        let _ = self.tx.send(msg);
    }

    async fn ask<T>(&self, msg: impl FnOnce(Reply<T>) -> Msg) -> Result<T, BrowserRefusal> {
        let (tx, rx) = oneshot::channel();
        self.tell(msg(tx));
        rx.await.unwrap_or(Err(BrowserRefusal::NoAnswer))
    }

    /// Who has the browser.
    pub fn state(&self) -> BrowserState {
        let shared = self.lock();
        match shared.status.state {
            BrowserState::Agent if !agent_drives(shared.last_call) => BrowserState::Idle,
            BrowserState::Idle if agent_drives(shared.last_call) => BrowserState::Agent,
            other => other,
        }
    }

    /// How the browser is.
    pub fn status(&self) -> BrowserStatus {
        let state = self.state();
        let mut status = self.lock().status.clone();
        status.state = state;
        status
    }

    fn holds(&self, hold: &Hidden) -> bool {
        self.lock().hold.as_ref().is_some_and(|h| h.word == *hold)
    }

    /// Whether a view is open.
    pub fn watched(&self) -> bool {
        self.lock().watched
    }

    /// Whether the person looks at it or drives it.
    pub fn in_use(&self) -> bool {
        let shared = self.lock();
        shared.watched || shared.hold.is_some()
    }

    /// The person drives, without a browser.
    #[cfg(test)]
    pub(crate) fn hold_for_tests(&self) {
        self.lock().hold = Some(Hold {
            word: Hidden(String::new()),
            view: String::new(),
            since: 1,
        });
    }

    /// What an agent reads while the person drives.
    pub fn held_words(&self) -> Option<String> {
        let shared = self.lock();
        shared.hold.as_ref()?;
        Some(match &shared.shown {
            Some(target) => format!("{BROWSER_HELD_WORDS} The page is target {target}."),
            None => BROWSER_HELD_WORDS.to_string(),
        })
    }

    /// The browser, if one runs.
    pub fn running(&self) -> Option<Arc<Cdp>> {
        self.lock().cdp.clone()
    }

    /// The browser, started if there is none.
    pub async fn open(&self) -> Result<Arc<Cdp>, String> {
        let (tx, rx) = oneshot::channel();
        self.tell(Msg::Open(tx));
        rx.await
            .unwrap_or_else(|_| Err("This terminal has ended.".to_string()))
    }

    /// Let an agent in whose own session is `root`. `false`: the person took
    /// over meanwhile.
    pub fn admit(
        &self,
        cdp: &Arc<Cdp>,
        agent: &Arc<Agent>,
        root: &str,
        page: Option<String>,
    ) -> bool {
        let mut shared = self.lock();
        let same = shared.cdp.as_ref().is_some_and(|c| Arc::ptr_eq(c, cdp));
        cdp.admit(agent, root, page);
        if shared.hold.is_some() || !same {
            cdp.cut(agent);
            return false;
        }
        shared.agents.push(agent.clone());
        true
    }

    /// An agent left.
    pub fn leave(&self, agent: &Agent) {
        let mut shared = self.lock();
        shared.agents.retain(|a| !a.is(agent));
        if let Some(cdp) = &shared.cdp {
            cdp.cut(agent);
        }
    }

    /// Pass a call of an agent on, or refuse it while the person drives. Under
    /// the lock that a take needs: nothing of the agent reaches the browser
    /// after it.
    pub fn pass_on(&self, agent: &Arc<Agent>, call: AgentCall) {
        if let Some(words) = self.held_words() {
            agent.refuse(&call, &words);
            return;
        }
        let used = super::door::page_used(agent, &call);
        let mut shared = self.lock();
        let known = shared.agents.iter().any(|a| a.is(agent));
        let Some(cdp) = shared.cdp.clone().filter(|_| known) else {
            agent.refuse(&call, "The browser was closed. Connect again.");
            return;
        };
        let was_quiet = !agent_drives(shared.last_call);
        shared.last_call = Some(Instant::now());
        let used = used.filter(|page| shared.shown.as_ref() != Some(page));
        cdp.forward(agent, call);
        drop(shared);
        if was_quiet {
            self.tell(Msg::Called);
        }
        if let Some(page) = used {
            self.tell(Msg::Used(page));
        }
    }

    /// The person drives from now on.
    pub async fn take(&self, view: String) -> Result<BrowserTakeData, BrowserRefusal> {
        let word = Hidden(super::secret().map_err(|_| BrowserRefusal::NoAnswer)?);
        let fresh = {
            let mut shared = self.lock();
            let cdp = match &shared.cdp {
                Some(cdp) if shared.status.page.is_some() => cdp.clone(),
                _ => return Err(BrowserRefusal::NotOpen),
            };
            let before = shared.hold.as_ref().map(|h| h.since);
            // Never the time of the hold before it: a page whose view came back
            // with another id sees by it that its own hold is over.
            let since = before.map_or_else(now_unix, |b| now_unix().max(b + 1));
            shared.hold = Some(Hold {
                word: word.clone(),
                view,
                since,
            });
            cdp.person.store(true, Ordering::Relaxed);
            for agent in shared.agents.drain(..) {
                cdp.cut(&agent);
            }
            before.is_none()
        };
        tracing::info!(id = self.id, "browser: the person took over");
        match self.ask(|reply| Msg::Take { fresh, reply }).await {
            Ok(reloaded) => Ok(BrowserTakeData {
                hold: word,
                reloaded,
                status: self.status(),
            }),
            Err(e) => {
                // A take that did not work leaves nobody locked out.
                if fresh {
                    let mut shared = self.lock();
                    if shared.hold.as_ref().is_some_and(|h| h.word == word) {
                        shared.hold = None;
                        if let Some(cdp) = &shared.cdp {
                            cdp.person.store(false, Ordering::Relaxed);
                        }
                    }
                    drop(shared);
                    // The views still show that he drives.
                    self.tell(Msg::Called);
                }
                Err(e)
            }
        }
    }

    /// Empty the secret fields and let the agent in again.
    pub async fn give(&self, hold: Hidden) -> Result<BrowserGiveData, BrowserRefusal> {
        let emptied = self.ask(|reply| Msg::Give { hold, reply }).await?;
        tracing::info!(id = self.id, "browser: the person gave it back");
        Ok(BrowserGiveData {
            emptied,
            status: self.status(),
        })
    }

    /// Do what the person did.
    pub async fn input(
        &self,
        hold: Hidden,
        seq: u64,
        page: u32,
        events: Vec<BrowserEvent>,
    ) -> Result<BrowserInputData, BrowserRefusal> {
        self.ask(|reply| Msg::Input {
            hold,
            seq,
            page,
            events,
            reply,
        })
        .await
    }

    /// Keep the logins for the project, or not.
    pub async fn keep(&self, keep: bool) -> Result<BrowserStatus, BrowserRefusal> {
        self.ask(|reply| Msg::Keep { keep, reply }).await?;
        Ok(self.status())
    }

    /// Close the browser and delete its logins.
    pub async fn forget(&self) -> Result<BrowserStatus, BrowserRefusal> {
        self.ask(|reply| Msg::Forget { reply }).await?;
        Ok(self.status())
    }

    /// Watch. Answers the id of the view.
    pub async fn view(
        &self,
        size: (u16, u16),
        out: mpsc::UnboundedSender<ToView>,
    ) -> Result<String, BrowserRefusal> {
        self.ask(|reply| Msg::View { size, out, reply }).await
    }

    /// The view has another size.
    pub fn view_size(&self, view: &str, size: (u16, u16)) {
        let view = view.to_string();
        self.tell(Msg::Size { view, size });
    }

    /// The view shows this picture.
    pub fn view_got(&self, view: &str, frame: u32) {
        let view = view.to_string();
        self.tell(Msg::Got { view, frame });
    }

    /// The view is gone.
    pub fn view_left(&self, view: &str) {
        let view = view.to_string();
        self.tell(Msg::Left { view });
    }

    /// Close the browser. The next call of the agent starts another one.
    pub async fn close(&self) {
        let (tx, rx) = oneshot::channel();
        self.tell(Msg::Close(tx));
        let _ = rx.await;
    }

    /// The terminal ends, and its browser with it.
    pub async fn end(&self) {
        let (tx, rx) = oneshot::channel();
        self.tell(Msg::End(tx));
        let _ = rx.await;
    }
}

/// What the person may read of an address: scheme, host and path.
pub fn address(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once(':') else {
        return String::new();
    };
    let shown = match rest.strip_prefix("//") {
        Some(rest) => {
            let rest = rest.split(['?', '#']).next().unwrap_or_default();
            let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
            let host = host.rsplit('@').next().unwrap_or_default();
            format!("{scheme}://{host}{path}")
        }
        None if scheme == "about" => url.split(['?', '#']).next().unwrap_or_default().to_string(),
        // `data:` and the like carry the page itself.
        None => format!("{scheme}:"),
    };
    shown
        .chars()
        .filter(char::is_ascii_graphic)
        .take(BROWSER_ADDRESS_MAX_CHARS)
        .collect()
}

/// A page of the browser.
struct Target {
    url: String,
    opener: Option<String>,
}

/// A page the runner has a session with.
struct Page {
    session: String,
    /// Its frames from other sites: session and target.
    frames: Vec<(String, String)>,
    /// Size in CSS pixels.
    css: (u16, u16),
}

struct View {
    out: mpsc::UnboundedSender<ToView>,
    size: (u16, u16),
    /// It showed the last picture and waits for the next.
    ready: bool,
    /// Pictures it got, and the one it got last.
    count: u32,
    seen: u64,
}

struct Picture {
    n: u64,
    css: (u16, u16),
    jpeg: Vec<u8>,
}

/// The pictures that are being made.
#[derive(Clone, PartialEq)]
struct Cast {
    session: String,
    size: (u32, u32),
    quality: u8,
}

/// The task of one terminal.
struct Desk {
    hub: Weak<Browsers>,
    term: Arc<Term>,
    rx: mpsc::UnboundedReceiver<Msg>,
    notes: mpsc::UnboundedReceiver<(u64, Note)>,
    notes_tx: mpsc::UnboundedSender<(u64, Note)>,
    /// Counts the browsers, so that nothing of an earlier one is believed.
    round: u64,
    chrome: Option<Chrome>,
    folder: Option<Folder>,
    slot: Option<OwnedSemaphorePermit>,
    gone: Option<BrowserGone>,
    /// The person drove it once: his login may be in it.
    driven: bool,
    used_at: Instant,
    targets: BTreeMap<String, Target>,
    pages: HashMap<String, Page>,
    shown: Option<String>,
    n: u32,
    front: Option<String>,
    loaded: bool,
    login: bool,
    field: Option<BrowserField>,
    /// Session and frame of the field with the focus.
    focus: Option<(String, String)>,
    reloaded: bool,
    seq: u64,
    /// What the batch `seq` was answered.
    answered: Option<Result<BrowserInputData, BrowserRefusal>>,
    views: BTreeMap<String, View>,
    told: Option<(BrowserStatus, Option<String>)>,
    cast: Option<Cast>,
    quality: u8,
    /// Pictures were too large even at the lowest quality: so much smaller.
    shrink: u32,
    pictures: u64,
    latest: Option<Picture>,
    acks: Vec<Value>,
    next_picture: Instant,
    looked_at: Instant,
}

impl Desk {
    fn new(hub: Weak<Browsers>, term: Arc<Term>, rx: mpsc::UnboundedReceiver<Msg>) -> Self {
        let (notes_tx, notes) = mpsc::unbounded_channel();
        let now = Instant::now();
        Desk {
            hub,
            term,
            rx,
            notes,
            notes_tx,
            round: 0,
            chrome: None,
            folder: None,
            slot: None,
            gone: None,
            driven: false,
            used_at: now,
            targets: BTreeMap::new(),
            pages: HashMap::new(),
            shown: None,
            n: 0,
            front: None,
            loaded: false,
            login: false,
            field: None,
            focus: None,
            reloaded: false,
            seq: 0,
            answered: None,
            views: BTreeMap::new(),
            told: None,
            cast: None,
            quality: BROWSER_JPEG_QUALITY,
            shrink: 1,
            pictures: 0,
            latest: None,
            acks: Vec::new(),
            next_picture: now,
            looked_at: now,
        }
    }

    async fn run(mut self) {
        self.publish();
        loop {
            let wake = self.next_wake();
            tokio::select! {
                msg = self.rx.recv() => match msg {
                    None => break,
                    Some(Msg::End(done)) => {
                        self.shut(None).await;
                        let _ = done.send(());
                        break;
                    }
                    Some(msg) => self.on_msg(msg).await,
                },
                note = self.notes.recv() => {
                    if let Some(note) = note {
                        self.on_note(note).await;
                    }
                }
                () = tokio::time::sleep_until(wake) => self.on_time().await,
            }
        }
    }

    fn held(&self) -> bool {
        self.term.lock().hold.is_some()
    }

    /// Somebody looks at the page, so the runner has a session with it.
    fn wanted(&self) -> bool {
        !self.views.is_empty() || self.held()
    }

    fn next_wake(&self) -> Instant {
        if self.chrome.is_none() {
            return Instant::now() + Duration::from_secs(3600);
        }
        let look = self.looked_at
            + if self.wanted() {
                LOOK_EVERY
            } else {
                IDLE_EVERY
            };
        let newest = self.latest.as_ref().map_or(0, |p| p.n);
        let hungry = self.views.values().filter(|v| v.ready);
        let picture = hungry.clone().any(|v| v.seen < newest)
            || (!self.acks.is_empty() && hungry.count() > 0);
        if picture {
            look.min(self.next_picture)
        } else {
            look
        }
    }

    async fn on_time(&mut self) {
        self.pictures_out();
        let every = if self.wanted() {
            LOOK_EVERY
        } else {
            IDLE_EVERY
        };
        if self.looked_at.elapsed() < every {
            return;
        }
        self.looked_at = Instant::now();
        let Some(chrome) = &mut self.chrome else {
            return;
        };
        if chrome.out_of_memory() {
            self.shut(Some(BrowserGone::Memory)).await;
            return;
        }
        if self.wanted() || agent_drives(self.term.lock().last_call) {
            self.used_at = Instant::now();
        } else if !self.driven
            && self.used_at.elapsed() >= Duration::from_secs(BROWSER_UNUSED_CLOSE_SECS)
        {
            self.shut(None).await;
            return;
        }
        if self.wanted() {
            self.settle().await;
            // A hold that nobody looks at costs nothing.
            if !self.views.is_empty() {
                self.probe().await;
            }
        }
        self.publish();
    }

    // ---- what is told

    fn status(&self) -> BrowserStatus {
        let shared = self.term.lock();
        let hub = self.hub.upgrade();
        let state = if self.chrome.is_none() {
            self.gone.map_or(BrowserState::None, |_| BrowserState::Gone)
        } else if shared.hold.is_some() {
            BrowserState::Person
        } else if agent_drives(shared.last_call) {
            BrowserState::Agent
        } else {
            BrowserState::Idle
        };
        let held = state == BrowserState::Person;
        let (kept, elsewhere) = hub.as_ref().map_or((false, false), |hub| {
            let project = &self.term.project;
            (
                hub.profiles.has_kept(project),
                hub.profiles.elsewhere(project, &self.term.id),
            )
        });
        let keep = self.folder.as_ref().map_or(kept, |f| f.keep);
        let page = self.shown.as_ref().and_then(|t| self.targets.get(t));
        BrowserStatus {
            state,
            gone: self.gone.filter(|_| state == BrowserState::Gone),
            setup: hub
                .as_ref()
                .map_or(BrowserSetup::Off, |hub| hub.host_setup()),
            program: hub.and_then(|hub| hub.program()),
            page: page.map(|page| BrowserPage {
                n: self.n,
                address: Hidden(address(&page.url)),
                login: self.login,
            }),
            field: self.field.clone().filter(|_| held),
            logins: match (elsewhere, keep) {
                (true, _) => BrowserLogins::Elsewhere,
                (false, true) => BrowserLogins::Kept,
                (false, false) => BrowserLogins::Temporary,
            },
            kept,
            person_since_unix: shared.hold.as_ref().filter(|_| held).map(|h| h.since),
        }
    }

    /// Tell everybody who has not heard it how the browser is.
    fn publish(&mut self) {
        let status = self.status();
        let driver = {
            let mut shared = self.term.lock();
            shared.status = status.clone();
            shared.shown.clone_from(&self.shown);
            shared.watched = !self.views.is_empty();
            shared.hold.as_ref().map(|h| h.view.clone())
        };
        let news = Some((status, driver));
        if self.told == news {
            return;
        }
        self.told = news;
        for id in self.views.keys() {
            self.tell_view(id);
        }
    }

    fn tell_view(&self, id: &str) {
        let (Some(view), Some((status, driver))) = (self.views.get(id), &self.told) else {
            return;
        };
        let _ = view.out.send(ToView::State(BrowserServerFrame::State {
            view: id.to_string(),
            here: driver.as_deref() == Some(id),
            status: status.clone(),
        }));
    }

    // ---- messages

    async fn on_msg(&mut self, msg: Msg) {
        match msg {
            Msg::End(_) => {}
            Msg::Close(done) => {
                self.shut(None).await;
                let _ = done.send(());
            }
            Msg::Open(reply) => {
                let answer = self.open().await;
                self.publish();
                let _ = reply.send(answer);
            }
            Msg::Called => self.publish(),
            Msg::Used(target) => {
                // A take may have come first.
                if !self.held() && self.targets.contains_key(&target) {
                    self.show(Some(target)).await;
                }
                self.publish();
            }
            Msg::Take { fresh, reply } => {
                let answer = within(self.take(fresh)).await;
                self.publish();
                let _ = reply.send(answer);
            }
            Msg::Give { hold, reply } => {
                let answer = within(self.give(&hold)).await;
                self.settle().await;
                self.publish();
                let _ = reply.send(answer);
            }
            Msg::Input {
                hold,
                seq,
                page,
                events,
                reply,
            } => {
                let answer = within(self.input(&hold, seq, page, &events)).await;
                self.publish();
                let _ = reply.send(answer);
            }
            Msg::Keep { keep, reply } => {
                let answer = self.keep(keep);
                self.publish();
                let _ = reply.send(answer);
            }
            Msg::Forget { reply } => {
                let answer = self.forget().await;
                self.publish();
                let _ = reply.send(answer);
            }
            Msg::View { size, out, reply } => {
                let answer = self.view(size, out);
                let _ = reply.send(answer);
                self.settle().await;
                self.probe().await;
                self.publish();
                self.pictures_out();
            }
            Msg::Size { view, size } => {
                if let Some(view) = self.views.get_mut(&view) {
                    view.size = size;
                }
                self.settle().await;
            }
            Msg::Got { view, frame } => {
                if let Some(view) = self.views.get_mut(&view) {
                    view.ready |= view.count == frame;
                }
                self.pictures_out();
            }
            Msg::Left { view } => {
                self.views.remove(&view);
                self.settle().await;
                self.publish();
            }
        }
    }

    fn view(
        &mut self,
        size: (u16, u16),
        out: mpsc::UnboundedSender<ToView>,
    ) -> Result<String, BrowserRefusal> {
        if self.views.len() >= BROWSER_VIEWS_MAX {
            return Err(BrowserRefusal::TooManyViews);
        }
        let id = crate::runner::ids::random_id().map_err(|_| BrowserRefusal::NoAnswer)?;
        self.publish();
        self.views.insert(
            id.clone(),
            View {
                out,
                size,
                ready: true,
                count: 0,
                seen: 0,
            },
        );
        self.tell_view(&id);
        Ok(id)
    }

    // ---- start and end

    /// Where the next browser tells what happens. What an earlier one still
    /// says is of an older round.
    fn next_round(&mut self) -> mpsc::UnboundedSender<Note> {
        self.round += 1;
        let round = self.round;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let notes = self.notes_tx.clone();
        tokio::spawn(async move {
            while let Some(note) = rx.recv().await {
                if notes.send((round, note)).is_err() {
                    return;
                }
            }
        });
        tx
    }

    async fn open(&mut self) -> Result<Arc<Cdp>, String> {
        if let Some(chrome) = &self.chrome {
            return Ok(chrome.cdp.clone());
        }
        let hub = self.hub.upgrade().ok_or("This terminal has ended.")?;
        let refused = |r: BrowserRefusal| format!("{} Tell the person.", r.sentence());
        let mut found = match hub.look().await {
            Ok(found) => found,
            Err(setup) => return Err(super::refusal(setup).map(refused).unwrap_or_default()),
        };
        let Ok(slot) = hub.slots.clone().try_acquire_owned() else {
            return Err(
                "Too many browsers are open on this machine. Tell the person: one must be \
closed first (Forget, or end its terminal)."
                    .to_string(),
            );
        };
        let not_started = "The browser did not start. Tell the person: `kb-term doctor` on this \
machine says what is wrong.";
        // What an earlier runner left may still be about to end.
        tokio::time::sleep_until(hub.quiet_from()).await;
        let folder = match hub.profiles.open(&self.term.project, &self.term.id) {
            Ok(folder) => folder,
            Err(e) => {
                tracing::warn!(id = self.term.id, error = %e, "browser: no folder for it");
                self.gone = Some(BrowserGone::NotStarted);
                return Err(not_started.to_string());
            }
        };
        let chrome = loop {
            let tx = self.next_round();
            let how = hub.start_of(&found, &folder.path, &self.term.id);
            let failed = match Chrome::start(how, tx).await {
                Ok(chrome) => break chrome,
                Err(failed) => failed,
            };
            self.round += 1;
            let program = found.path.display();
            let (StartError::NoSandbox(why) | StartError::Failed(why)) = &failed;
            tracing::warn!(id = self.term.id, %program, why, "browser: it did not start");
            let said = match failed {
                StartError::Failed(_) => not_started.to_string(),
                StartError::NoSandbox(_) => match hub.no_sandbox(&found.path).await {
                    Ok(next) => {
                        found = next;
                        continue;
                    }
                    Err(_) => refused(BrowserRefusal::NoSandbox),
                },
            };
            self.gone = Some(BrowserGone::NotStarted);
            let _ = hub.profiles.close(folder, &self.term.id);
            return Err(said);
        };
        tracing::info!(id = self.term.id, "browser: started");
        let cdp = chrome.cdp.clone();
        self.chrome = Some(chrome);
        self.folder = Some(folder);
        self.slot = Some(slot);
        self.gone = None;
        self.driven = false;
        self.used_at = Instant::now();
        self.looked_at = Instant::now();
        self.term.lock().cdp = Some(cdp.clone());
        self.drain().await;
        Ok(cdp)
    }

    /// The browser ends: because it is asked to (`None`), or it is dead or dying.
    async fn shut(&mut self, gone: Option<BrowserGone>) {
        let Some(chrome) = self.chrome.take() else {
            return;
        };
        self.round += 1;
        {
            let mut shared = self.term.lock();
            shared.hold = None;
            shared.last_call = None;
            shared.cdp = None;
            for agent in shared.agents.drain(..) {
                chrome.cdp.cut(&agent);
            }
        }
        self.gone = match gone {
            None => {
                chrome.close().await;
                None
            }
            Some(why) => {
                let memory = chrome.bury().await;
                Some(if memory { BrowserGone::Memory } else { why })
            }
        };
        tracing::info!(id = self.term.id, gone = ?self.gone, "browser: ended");
        if let (Some(folder), Some(hub)) = (self.folder.take(), self.hub.upgrade()) {
            let id = self.term.id.clone();
            let done = tokio::task::spawn_blocking(move || hub.profiles.close(folder, &id)).await;
            if !matches!(done, Ok(Ok(()))) {
                tracing::warn!(id = self.term.id, "browser: its folder was not put away");
            }
        }
        self.slot = None;
        self.targets.clear();
        self.pages.clear();
        self.shown = None;
        self.front = None;
        self.login = false;
        self.field = None;
        self.focus = None;
        self.cast = None;
        self.latest = None;
        self.acks.clear();
        self.publish();
    }

    fn keep(&mut self, keep: bool) -> Result<(), BrowserRefusal> {
        let (Some(folder), Some(hub)) = (&mut self.folder, self.hub.upgrade()) else {
            return Err(BrowserRefusal::NotOpen);
        };
        match hub.profiles.set_keep(folder, &self.term.id, keep) {
            Ok(true) => Ok(()),
            Ok(false) => Err(BrowserRefusal::InUse),
            Err(_) => Err(BrowserRefusal::NoAnswer),
        }
    }

    async fn forget(&mut self) -> Result<(), BrowserRefusal> {
        let hub = self.hub.upgrade().ok_or(BrowserRefusal::NoAnswer)?;
        if hub.profiles.elsewhere(&self.term.project, &self.term.id) {
            return Err(BrowserRefusal::InUse);
        }
        if let Some(folder) = &mut self.folder {
            folder.keep = false;
        }
        self.shut(None).await;
        self.gone = None;
        let term = self.term.clone();
        let done =
            tokio::task::spawn_blocking(move || hub.profiles.forget(&term.project, &term.id)).await;
        match done {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => Err(BrowserRefusal::InUse),
            _ => Err(BrowserRefusal::NoAnswer),
        }
    }

    // ---- what Chromium tells

    /// Everything it told so far.
    async fn drain(&mut self) {
        while let Ok(note) = self.notes.try_recv() {
            self.on_note(note).await;
        }
    }

    async fn on_note(&mut self, (round, note): (u64, Note)) {
        if round != self.round {
            return;
        }
        match note {
            Note::Gone => self.shut(Some(BrowserGone::Crashed)).await,
            Note::Event(event) => self.on_event(event).await,
        }
    }

    async fn on_event(&mut self, event: Event) {
        let Some(cdp) = self.chrome.as_ref().map(|c| c.cdp.clone()) else {
            return;
        };
        let params = event.params;
        let info = &params["targetInfo"];
        match event.method.as_str() {
            "Page.screencastFrame" => self.picture_in(&cdp, &event.session, &params),
            "Target.targetCreated" if info["type"] == "page" => {
                let Some(id) = text(info, "targetId") else {
                    return;
                };
                let opener = text(info, "openerId");
                let follow = opener.is_none() || opener == self.shown;
                self.targets.insert(
                    id.clone(),
                    Target {
                        url: text(info, "url").unwrap_or_default(),
                        opener,
                    },
                );
                if follow {
                    self.show(Some(id)).await;
                }
                self.publish();
            }
            "Target.targetInfoChanged" => {
                let id = info["targetId"].as_str().unwrap_or_default();
                if let Some(target) = self.targets.get_mut(id) {
                    target.url = text(info, "url").unwrap_or_default();
                    self.publish();
                }
            }
            "Target.targetDestroyed" => {
                let id = params["targetId"].as_str().unwrap_or_default();
                let Some(old) = self.targets.remove(id) else {
                    return;
                };
                self.pages.remove(id);
                if self.shown.as_deref() == Some(id) {
                    let opener = old.opener.filter(|o| self.targets.contains_key(o));
                    let next = opener.or_else(|| self.targets.keys().next_back().cloned());
                    self.show(next).await;
                }
                if self.targets.is_empty() && self.held() {
                    // The last page closed under his hands. Without one he could
                    // neither go on nor give back.
                    let base = self.chrome.as_ref().map(|c| c.base.clone());
                    let blank = json!({ "url": "about:blank" });
                    cdp.fire(&base.unwrap_or_default(), "Target.createTarget", blank);
                }
                self.publish();
            }
            "Target.attachedToTarget" => {
                let Some(child) = text(&params, "sessionId") else {
                    return;
                };
                let page = self.pages.values_mut().find(|p| {
                    p.session == event.session
                        || p.frames
                            .iter()
                            .any(|(session, _)| *session == event.session)
                });
                if let Some(page) = page.filter(|_| info["type"] == "iframe") {
                    cdp.fire(&child, "Target.setAutoAttach", frames_too());
                    let target = text(info, "targetId").unwrap_or_default();
                    page.frames.push((child, target));
                }
            }
            "Target.detachedFromTarget" => {
                let child = params["sessionId"].as_str().unwrap_or_default();
                for page in self.pages.values_mut() {
                    page.frames.retain(|(session, _)| session != child);
                }
            }
            "Page.loadEventFired" => self.loaded = true,
            _ => {}
        }
    }

    // ---- the page that is shown

    async fn show(&mut self, target: Option<String>) {
        if self.shown == target {
            return;
        }
        self.shown = target;
        self.n += 1;
        self.login = false;
        self.field = None;
        self.focus = None;
        self.latest = None;
        // A picture of the page before must never stand under this one's address,
        // however long this one takes to come.
        self.acks.clear();
        if let (Some(old), Some(chrome)) = (self.cast.take(), &self.chrome) {
            let none = json!({});
            chrome.cdp.fire(&old.session, "Page.stopScreencast", none);
        }
        self.quality = BROWSER_JPEG_QUALITY;
        self.shrink = 1;
        self.publish();
        self.settle().await;
    }

    /// Bring the sessions and the pictures in line with who looks and what is
    /// shown. While the person drives, a page he was in keeps its session: it
    /// knows which fields held a password.
    async fn settle(&mut self) {
        let Some(chrome) = &self.chrome else { return };
        let (cdp, base) = (chrome.cdp.clone(), chrome.base.clone());
        let (held, wanted) = (self.held(), self.wanted());
        let shown = self.shown.clone();
        self.pages.retain(|target, page| {
            let stays = wanted && (held || Some(target) == shown.as_ref());
            if !stays {
                let session = json!({ "sessionId": page.session });
                cdp.fire(&base, "Target.detachFromTarget", session);
            }
            stays
        });
        if !wanted {
            self.front = None;
            self.cast = None;
            self.latest = None;
            self.acks.clear();
            return;
        }
        let Some(shown) = shown else { return };
        if !self.pages.contains_key(&shown) {
            match open_page(&cdp, &base, &shown).await {
                Ok(page) => self.pages.insert(shown.clone(), page),
                // It went away meanwhile, or it hangs: the next look tries again.
                Err(_) => return,
            };
        }
        let session = self.pages[&shown].session.clone();
        if self.front.as_ref() != Some(&shown) {
            // A page behind another one is not painted.
            let _ = cdp.call(&session, "Page.bringToFront", json!({})).await;
            self.front = Some(shown);
        }
        let size = self.views.values().fold((0, 0), |(w, h), v| {
            (w.max(u32::from(v.size.0)), h.max(u32::from(v.size.1)))
        });
        let cast = (size != (0, 0)).then_some(Cast {
            session,
            size: (size.0 / self.shrink, size.1 / self.shrink),
            quality: self.quality,
        });
        if self.cast == cast {
            return;
        }
        if let Some(old) = self.cast.take() {
            cdp.fire(&old.session, "Page.stopScreencast", json!({}));
        }
        self.acks.clear();
        if let Some(cast) = &cast {
            let how = json!({
                "format": "jpeg",
                "quality": cast.quality,
                "maxWidth": cast.size.0,
                "maxHeight": cast.size.1,
            });
            cdp.fire(&cast.session, "Page.startScreencast", how);
        }
        self.cast = cast;
    }

    // ---- pictures

    fn picture_in(&mut self, cdp: &Cdp, session: &str, params: &Value) {
        let ack = params["sessionId"].clone();
        if self.cast.as_ref().is_none_or(|c| c.session != session) {
            let ack = json!({ "sessionId": ack });
            cdp.fire(session, "Page.screencastFrameAck", ack);
            return;
        }
        self.acks.push(ack);
        let data = params["data"].as_str().unwrap_or_default();
        let jpeg = base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap_or_default();
        if jpeg.is_empty() {
            return;
        }
        if jpeg.len() > BROWSER_FRAME_MAX_BYTES {
            // The next look starts the pictures again, smaller.
            if self.quality > 30 {
                self.quality -= 20;
            } else {
                self.shrink += 1;
            }
            self.looked_at -= LOOK_EVERY;
            return;
        }
        let side = |name: &str| {
            let n = params["metadata"][name].as_f64().unwrap_or_default();
            n.round().clamp(1.0, f64::from(u16::MAX)) as u16
        };
        let css = (side("deviceWidth"), side("deviceHeight"));
        if let Some(page) = self.pages.values_mut().find(|p| p.session == session) {
            page.css = css;
        }
        self.pictures += 1;
        self.latest = Some(Picture {
            n: self.pictures,
            css,
            jpeg,
        });
        self.pictures_out();
    }

    /// Send the newest picture to the views that wait for one, at the pace of
    /// the contract, and ask for the next only while somebody waits for it.
    fn pictures_out(&mut self) {
        let Some(chrome) = &self.chrome else { return };
        if Instant::now() < self.next_picture {
            return;
        }
        let mut sent = false;
        if let Some(picture) = &self.latest {
            for view in self.views.values_mut() {
                if !view.ready || view.seen >= picture.n {
                    continue;
                }
                let head = BrowserFrameHead {
                    kind: BROWSER_FRAME_JPEG,
                    frame: view.count + 1,
                    page: self.n,
                    css_w: picture.css.0,
                    css_h: picture.css.1,
                };
                if let Ok(frame) = encode_browser_frame(&head, &picture.jpeg) {
                    let _ = view.out.send(ToView::Picture(frame));
                    view.count += 1;
                    view.seen = picture.n;
                    view.ready = false;
                    sent = true;
                }
            }
        }
        if sent {
            self.next_picture = Instant::now() + PACE;
        } else if self.views.values().any(|v| v.ready) {
            if let Some(cast) = &self.cast {
                for ack in self.acks.drain(..) {
                    let ack = json!({ "sessionId": ack });
                    chrome
                        .cdp
                        .fire(&cast.session, "Page.screencastFrameAck", ack);
                }
            }
        }
    }

    // ---- looking into the page

    /// Every session of the page that is shown.
    fn sessions(&self) -> Vec<String> {
        let page = self.shown.as_ref().and_then(|t| self.pages.get(t));
        page.map_or_else(Vec::new, |page| {
            std::iter::once(&page.session)
                .chain(page.frames.iter().map(|(session, _)| session))
                .cloned()
                .collect()
        })
    }

    /// Which field has the focus, and whether a password field is there.
    async fn probe(&mut self) {
        // The frames of other sites say that they are there.
        self.drain().await;
        let Some(cdp) = self.chrome.as_ref().map(|c| c.cdp.clone()) else {
            return;
        };
        let mut login = false;
        let mut best: Option<(bool, BrowserField, (String, String))> = None;
        for session in self.sessions() {
            let Ok(frames) = frames_of(&cdp, &session).await else {
                continue;
            };
            for frame in frames {
                let said = match run(&cdp, &session, &frame, "probe", 0).await {
                    Ok(said) => said,
                    // It hangs: the other frames of it would, too.
                    Err(CdpError::Slow) => break,
                    Err(_) => continue,
                };
                login |= said["login"] == true;
                let focus = said["focus"] == true;
                let Some(field) = field_of(&said) else {
                    continue;
                };
                if best.as_ref().is_none_or(|(sure, ..)| focus && !sure) {
                    best = Some((focus, field, (session.clone(), frame)));
                }
            }
        }
        self.login = login;
        let none = BrowserField {
            kind: BrowserFieldKind::None,
            choices: Vec::new(),
            chosen: None,
        };
        let (field, focus) = match best {
            Some((_, field, focus)) => (field, Some(focus)),
            None => (none, None),
        };
        self.field = Some(field);
        self.focus = focus;
    }

    // ---- what the person does

    async fn take(&mut self, fresh: bool) -> Result<bool, BrowserRefusal> {
        self.driven = true;
        self.seq = 0;
        self.answered = None;
        self.settle().await;
        self.drain().await;
        let session = self.sessions().into_iter().next();
        let (Some(session), Some(chrome)) = (session, &self.chrome) else {
            return Err(BrowserRefusal::NoAnswer);
        };
        if !fresh {
            self.probe().await;
            return Ok(self.reloaded);
        }
        let cdp = chrome.cdp.clone();
        // A question of the page that waited for the agent waits for nobody now.
        cdp.fire(
            &session,
            "Page.handleJavaScriptDialog",
            json!({ "accept": false }),
        );
        self.reloaded = self.may_reload(&cdp, &session).await;
        if self.reloaded {
            self.reload(&cdp, &session).await;
        }
        self.probe().await;
        Ok(self.reloaded)
    }

    /// Whether loading the page anew loses nothing: it did not come from a form,
    /// and nobody filled a field of it.
    async fn may_reload(&self, cdp: &Cdp, session: &str) -> bool {
        let Ok(history) = cdp
            .call(session, "Page.getNavigationHistory", json!({}))
            .await
        else {
            return false;
        };
        let at = history["currentIndex"].as_u64().unwrap_or_default() as usize;
        if history["entries"][at]["transitionType"] == "form_submit" {
            return false;
        }
        for session in self.sessions() {
            for frame in frames_of(cdp, &session).await.unwrap_or_default() {
                match run(cdp, &session, &frame, "filled", 0).await {
                    Ok(Value::Bool(false)) | Err(CdpError::Refused) => {}
                    _ => return false,
                }
            }
        }
        true
    }

    /// Past the caches and past the site's own background script, which the
    /// agent could have reached.
    async fn reload(&mut self, cdp: &Cdp, session: &str) {
        self.loaded = false;
        cdp.fire(session, "Page.reload", json!({ "ignoreCache": true }));
        let until = Instant::now() + LOAD_WAIT;
        while !self.loaded && self.chrome.is_some() {
            match tokio::time::timeout_at(until, self.notes.recv()).await {
                Ok(Some(note)) => self.on_note(note).await,
                _ => return,
            }
        }
    }

    async fn give(&mut self, hold: &Hidden) -> Result<u32, BrowserRefusal> {
        if !self.term.holds(hold) {
            return Err(BrowserRefusal::NotDriving);
        }
        let Some(chrome) = &self.chrome else {
            return Err(BrowserRefusal::NotDriving);
        };
        let (cdp, base) = (chrome.cdp.clone(), chrome.base.clone());
        let mut emptied = 0;
        let mut clean = false;
        for _ in 0..EMPTY_ROUNDS {
            self.drain().await;
            match self.empty_all(&cdp, &base).await {
                Ok(0) => {
                    clean = true;
                    break;
                }
                Ok(n) => emptied = emptied.max(n),
                // A page that hangs would only be waited for again.
                Err(CdpError::Slow | CdpError::Gone) => break,
                Err(CdpError::Refused) => {}
            }
            tokio::time::sleep(SETTLE).await;
        }
        if !clean {
            return Err(BrowserRefusal::NotEmptied);
        }
        // What was typed must not come back with "back" either.
        for page in self.pages.values() {
            cdp.fire(&page.session, "Page.resetNavigationHistory", json!({}));
        }
        cdp.person.store(false, Ordering::Relaxed);
        let mut shared = self.term.lock();
        shared.hold = None;
        shared.last_call = None;
        Ok(emptied)
    }

    /// Empty the secret fields of every frame of every page once. Says how many
    /// held something. A frame that cannot be looked into is an error.
    async fn empty_all(&self, cdp: &Cdp, base: &str) -> Result<u32, CdpError> {
        let all = cdp.call(base, "Target.getTargets", json!({})).await?;
        let mut targets = Vec::new();
        for info in all["targetInfos"].as_array().into_iter().flatten() {
            let inner = info["url"]
                .as_str()
                .is_some_and(|u| u.starts_with("chrome-extension:") || u.starts_with("devtools:"));
            let page = info["type"] == "page" || info["type"] == "iframe";
            if let Some(id) = text(info, "targetId").filter(|_| page && !inner) {
                targets.push(id);
            }
        }
        let mut emptied = 0;
        for target in &targets {
            // The session it has already, where there is one: it is the one that
            // saw which field was a password before it was shown.
            let own = self.session_of(target);
            let session = match &own {
                Some(session) => session.clone(),
                None => attach(cdp, base, target).await?,
            };
            let count = empty_one(cdp, &session, target, &targets).await;
            if own.is_none() {
                let session = json!({ "sessionId": session });
                cdp.fire(base, "Target.detachFromTarget", session);
            }
            emptied += count?;
        }
        Ok(emptied)
    }

    /// The runner's session with a page or a frame of another site.
    fn session_of(&self, target: &str) -> Option<String> {
        if let Some(page) = self.pages.get(target) {
            return Some(page.session.clone());
        }
        let mut frames = self.pages.values().flat_map(|p| &p.frames);
        let frame = frames.find(|(_, frame)| frame == target);
        frame.map(|(session, _)| session.clone())
    }

    /// Refuse a batch. It has used its number, and asked again it is refused
    /// again.
    fn refuse(&mut self, seq: u64, why: BrowserRefusal) -> BrowserRefusal {
        self.seq = seq;
        self.answered = Some(Err(why));
        why
    }

    async fn input(
        &mut self,
        hold: &Hidden,
        seq: u64,
        page: u32,
        events: &[BrowserEvent],
    ) -> Result<BrowserInputData, BrowserRefusal> {
        if !self.term.holds(hold) {
            return Err(BrowserRefusal::NotDriving);
        }
        if seq == self.seq && seq > 0 {
            // Its answer was lost: it was done already.
            let answer = self.answered.clone();
            let mut answer = answer.unwrap_or(Err(BrowserRefusal::NoAnswer))?;
            answer.status = self.status();
            return Ok(answer);
        }
        if seq < self.seq {
            return Err(BrowserRefusal::OutOfOrder);
        }
        if seq != self.seq + 1 {
            return Err(self.refuse(seq, BrowserRefusal::OutOfOrder));
        }
        self.drain().await;
        let Some(shown) = self.shown.clone() else {
            return Err(BrowserRefusal::NotOpen);
        };
        if self.n != page {
            return Err(self.refuse(seq, BrowserRefusal::PageChanged));
        }
        self.settle().await;
        let (Some(chrome), Some(at)) = (&self.chrome, self.pages.get(&shown)) else {
            return Err(BrowserRefusal::NoAnswer);
        };
        let (cdp, session, css) = (chrome.cdp.clone(), at.session.clone(), at.css);
        self.seq = seq;
        self.answered = None;
        let mut done = 0;
        for event in events {
            // The next one goes to whatever has the focus after this one. A
            // password field is known before "show password" is pressed.
            if done > 0 && matches!(event, BrowserEvent::Choose { .. }) {
                self.probe().await;
                if self.n != page {
                    break;
                }
            }
            match event {
                BrowserEvent::Choose { index } => {
                    if let Some((session, frame)) = &self.focus {
                        let _ = run(&cdp, session, frame, "choose", *index).await;
                    }
                }
                other => input::send(&cdp, &session, css, other).await,
            }
            done += 1;
            self.drain().await;
            if self.n != page {
                break;
            }
        }
        tokio::time::sleep(SETTLE).await;
        self.drain().await;
        self.probe().await;
        let answer = BrowserInputData {
            seq,
            done,
            status: self.status(),
        };
        self.answered = Some(Ok(answer.clone()));
        Ok(answer)
    }
}

async fn within<T>(
    work: impl std::future::Future<Output = Result<T, BrowserRefusal>>,
) -> Result<T, BrowserRefusal> {
    tokio::time::timeout(OP_WAIT, work)
        .await
        .unwrap_or(Err(BrowserRefusal::NoAnswer))
}

/// Sessions for the frames of other sites as well, and for nothing else.
fn frames_too() -> Value {
    json!({
        "autoAttach": true,
        "waitForDebuggerOnStart": false,
        "flatten": true,
        "filter": [{ "type": "iframe", "exclude": false }, { "exclude": true }],
    })
}

async fn open_page(cdp: &Cdp, base: &str, target: &str) -> Result<Page, CdpError> {
    let session = attach(cdp, base, target).await?;
    cdp.fire(&session, "Page.enable", json!({}));
    cdp.fire(&session, "Target.setAutoAttach", frames_too());
    let size = cdp
        .call(&session, "Page.getLayoutMetrics", json!({}))
        .await?;
    let side = |name: &str| {
        let n = size["cssLayoutViewport"][name].as_u64().unwrap_or(1);
        u16::try_from(n).unwrap_or(u16::MAX)
    };
    Ok(Page {
        css: (side("clientWidth"), side("clientHeight")),
        frames: Vec::new(),
        session,
    })
}

/// The frames a session reaches: those of other sites are not among them.
async fn frames_of(cdp: &Cdp, session: &str) -> Result<Vec<String>, CdpError> {
    let tree = cdp.call(session, "Page.getFrameTree", json!({})).await?;
    let mut out = Vec::new();
    let mut open = vec![&tree["frameTree"]];
    while let Some(node) = open.pop() {
        out.extend(text(&node["frame"], "id"));
        open.extend(node["childFrames"].as_array().into_iter().flatten());
    }
    Ok(out)
}

/// Run one op of `page.js` in a frame, in a world the page does not see.
async fn run(cdp: &Cdp, session: &str, frame: &str, op: &str, arg: u16) -> Result<Value, CdpError> {
    let world = cdp
        .call(
            session,
            "Page.createIsolatedWorld",
            json!({ "frameId": frame, "worldName": "kb" }),
        )
        .await?;
    let script = PAGE_JS
        .replace("ops.OP()", &format!("ops.{op}()"))
        .replace("ARG", &arg.to_string());
    let answer = cdp
        .call(
            session,
            "Runtime.evaluate",
            json!({
                "expression": script,
                "contextId": world["executionContextId"],
                "returnByValue": true,
            }),
        )
        .await?;
    if answer.get("exceptionDetails").is_some() {
        return Err(CdpError::Refused);
    }
    Ok(answer["result"]["value"].clone())
}

/// Empty the secret fields of every frame of one session. A frame that is a
/// target of its own is looked into there.
async fn empty_one(
    cdp: &Cdp,
    session: &str,
    own: &str,
    targets: &[String],
) -> Result<u32, CdpError> {
    let mut emptied = 0;
    for frame in frames_of(cdp, session).await? {
        match run(cdp, session, &frame, "empty", 0).await {
            Ok(n) => {
                let n = n.as_u64().ok_or(CdpError::Refused)?;
                emptied += u32::try_from(n).unwrap_or(u32::MAX);
            }
            Err(CdpError::Refused) if frame != own && targets.contains(&frame) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(emptied)
}

/// The field in an answer of `probe`. The words in it are the page's.
fn field_of(said: &Value) -> Option<BrowserField> {
    let kind = serde_json::from_value(said["kind"].clone()).ok()?;
    let choices = said["choices"].as_array().into_iter().flatten();
    Some(BrowserField {
        kind,
        choices: choices
            .take(BROWSER_CHOICES_MAX)
            .map(|c| {
                let words = c.as_str().unwrap_or_default().chars();
                let plain = words.filter(|c| !c.is_control());
                Hidden(plain.take(BROWSER_CHOICE_MAX_CHARS).collect())
            })
            .collect(),
        chosen: said["chosen"].as_u64().and_then(|n| u16::try_from(n).ok()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_shows_the_site_and_never_a_secret() {
        for (url, want) in [
            (
                "https://shop.example/login?token=abc#x",
                "https://shop.example/login",
            ),
            (
                "https://me:pw@shop.example:8443/a/b",
                "https://shop.example:8443/a/b",
            ),
            ("https://shop.example?x=@evil", "https://shop.example"),
            ("about:blank", "about:blank"),
            ("data:text/html,<b>words</b>", "data:"),
            ("file:///srv/a.html", "file:///srv/a.html"),
            ("", ""),
        ] {
            assert_eq!(address(url), want, "{url}");
        }
        let long = format!("https://shop.example/{}", "a".repeat(2000));
        assert_eq!(address(&long).len(), BROWSER_ADDRESS_MAX_CHARS);
    }

    #[test]
    fn the_field_is_read_from_the_page_and_its_words_are_cut() {
        let said = json!({
            "kind": "choice",
            "choices": ["one", "t\nwo", "x".repeat(500)],
            "chosen": 1,
        });
        let field = field_of(&said).unwrap();
        assert_eq!(field.kind, BrowserFieldKind::Choice);
        assert_eq!(field.choices[1], Hidden("two".to_string()));
        assert_eq!(field.choices[2].0.len(), BROWSER_CHOICE_MAX_CHARS);
        assert_eq!(field.chosen, Some(1));
        assert!(field_of(&json!({ "login": true })).is_none());
        assert!(field_of(&json!({ "kind": "made-up" })).is_none());
    }
}
