//! The pipe to Chromium: JSON messages with a zero byte after each, and who
//! every answer and event is for.
//!
//! Two kinds of callers share one pipe. The runner's own calls are answered to
//! the task that made them. An agent has a browser session of its own
//! ([`Agent::root`]); what it sends is passed on inside it, and what comes from
//! its sessions goes back to it. A session belongs to exactly one of them.
//!
//! Nothing here is ever formatted for a log: a message can hold what the person
//! typed. That is why the types have no `Debug`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Map, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

/// How long a call of the runner waits. A page that hangs does not answer.
const CALL_WAIT: Duration = Duration::from_secs(3);
/// The largest message of Chromium: a picture of a very long page.
const MESSAGE_MAX: usize = 256 * 1024 * 1024;
/// So much may wait for one agent that does not read before it is cut off.
const AGENT_BACKLOG_MAX: usize = 256 * 1024 * 1024;

/// What Chromium tells the runner.
pub enum Note {
    /// An event of a session of the runner.
    Event(Event),
    /// The pipe closed: the browser is gone.
    Gone,
}

/// An event of a session of the runner.
pub struct Event {
    /// The session it is of.
    pub session: String,
    /// Its name.
    pub method: String,
    /// Its data.
    pub params: Value,
}

/// Why a call of the runner has no result. Says nothing of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CdpError {
    /// The browser is gone.
    Gone,
    /// It answered with an error.
    Refused,
    /// It did not answer in time.
    Slow,
}

/// One message of an agent.
#[derive(Deserialize)]
pub struct AgentCall {
    /// The agent's own number.
    pub id: Value,
    /// What it wants.
    pub method: String,
    /// With what.
    #[serde(default)]
    pub params: Option<Value>,
    /// In which of its sessions; its browser session without one.
    #[serde(default, rename = "sessionId")]
    pub session: Option<String>,
}

/// What goes to the socket of an agent.
pub enum ToAgent {
    /// A message.
    Text(String),
    /// Nothing more: close it.
    Close,
}

/// One connection of an agent.
pub struct Agent {
    n: u64,
    root: OnceLock<String>,
    out: mpsc::UnboundedSender<ToAgent>,
    backlog: AtomicUsize,
    /// Its sessions with a page, and the target of each.
    pages: Mutex<HashMap<String, String>>,
}

impl Agent {
    /// A connection that speaks through `out`.
    pub fn new(out: mpsc::UnboundedSender<ToAgent>) -> Arc<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Arc::new(Agent {
            n: NEXT.fetch_add(1, Ordering::Relaxed),
            root: OnceLock::new(),
            out,
            backlog: AtomicUsize::new(0),
            pages: Mutex::default(),
        })
    }

    /// Whether both are the same connection.
    pub fn is(&self, other: &Agent) -> bool {
        self.n == other.n
    }

    /// The page a session of it is in. An agent whose own session is that of a
    /// page has it under `None`.
    pub fn page_of(&self, session: Option<&str>) -> Option<String> {
        let session = session.or_else(|| self.root.get().map(String::as_str))?;
        lock(&self.pages).get(session).cloned()
    }

    /// Answer a call with an error the agent can read.
    pub fn refuse(&self, call: &AgentCall, words: &str) {
        let error = json!({ "code": -32000, "message": words });
        self.answer(&call.id, call.session.as_deref(), "error", error);
    }

    /// Answer a call.
    pub fn answer(&self, id: &Value, session: Option<&str>, key: &str, what: Value) {
        let mut out = Map::new();
        out.insert("id".to_string(), id.clone());
        out.insert(key.to_string(), what);
        self.send(out, session);
    }

    fn send(&self, mut message: Map<String, Value>, session: Option<&str>) {
        if let Some(session) = session.filter(|s| self.root.get().is_none_or(|root| root != s)) {
            message.insert("sessionId".to_string(), Value::from(session));
        }
        let text = Value::Object(message).to_string();
        let waiting = self.backlog.fetch_add(text.len(), Ordering::Relaxed);
        let much = waiting > AGENT_BACKLOG_MAX;
        let _ = self.out.send(if much {
            ToAgent::Close
        } else {
            ToAgent::Text(text)
        });
    }

    /// `bytes` of what waited are on their way.
    pub fn sent(&self, bytes: usize) {
        self.backlog.fetch_sub(bytes, Ordering::Relaxed);
    }

    /// End the connection.
    pub fn close(&self) {
        let _ = self.out.send(ToAgent::Close);
    }
}

/// Who a session belongs to.
#[derive(Clone)]
enum Owner {
    Runner,
    Agent(Arc<Agent>),
}

enum Waiting {
    Runner(oneshot::Sender<Result<Value, CdpError>>),
    Agent(Arc<Agent>, Value),
}

#[derive(Default)]
struct State {
    waiting: HashMap<u64, Waiting>,
    owners: HashMap<String, Owner>,
    over: bool,
}

/// The browser at the other end of the pipe.
pub struct Cdp {
    out: mpsc::UnboundedSender<Vec<u8>>,
    notes: mpsc::UnboundedSender<Note>,
    state: Mutex<State>,
    next: AtomicU64,
    /// The person drives: a window of the page that asks something (`alert`
    /// and the like) is answered at once, because no picture shows it and the
    /// page stands still until then.
    pub person: AtomicBool,
}

#[derive(Deserialize)]
struct Incoming {
    #[serde(default)]
    id: Option<u64>,
    #[serde(default, rename = "sessionId")]
    session: Option<String>,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    params: Option<Value>,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<Value>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl Cdp {
    /// Speak over the two ends of the pipe. What the runner should know arrives
    /// at `notes`, and last of all [`Note::Gone`].
    pub fn open<R, W>(from: R, to: W, notes: mpsc::UnboundedSender<Note>) -> Arc<Self>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (out, queue) = mpsc::unbounded_channel();
        let cdp = Arc::new(Cdp {
            out,
            notes,
            state: Mutex::default(),
            next: AtomicU64::new(1),
            person: AtomicBool::new(false),
        });
        tokio::spawn(write_all(to, queue));
        tokio::spawn(read_all(from, cdp.clone()));
        cdp
    }

    fn write(&self, id: u64, session: Option<&str>, method: &str, params: Value) {
        let mut message = Map::new();
        message.insert("id".to_string(), Value::from(id));
        message.insert("method".to_string(), Value::from(method));
        message.insert("params".to_string(), params);
        if let Some(session) = session {
            message.insert("sessionId".to_string(), Value::from(session));
        }
        let mut bytes = Value::Object(message).to_string().into_bytes();
        bytes.push(0);
        let _ = self.out.send(bytes);
    }

    /// Ask, and wait [`CALL_WAIT`] for the answer. `session` is empty for the
    /// browser itself.
    pub async fn call(
        &self,
        session: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, CdpError> {
        self.call_within(CALL_WAIT, session, method, params).await
    }

    /// [`Cdp::call`] with another patience.
    pub async fn call_within(
        &self,
        wait: Duration,
        session: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, CdpError> {
        let (tx, rx) = oneshot::channel();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        {
            let mut state = lock(&self.state);
            if state.over {
                return Err(CdpError::Gone);
            }
            state.waiting.insert(id, Waiting::Runner(tx));
        }
        self.write(id, Some(session).filter(|s| !s.is_empty()), method, params);
        match tokio::time::timeout(wait, rx).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(CdpError::Gone),
            Err(_) => {
                lock(&self.state).waiting.remove(&id);
                Err(CdpError::Slow)
            }
        }
    }

    /// Ask and do not wait.
    pub fn fire(&self, session: &str, method: &str, params: Value) {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.write(id, Some(session).filter(|s| !s.is_empty()), method, params);
    }

    /// `session` is one of the runner.
    pub fn own(&self, session: &str) {
        lock(&self.state)
            .owners
            .insert(session.to_string(), Owner::Runner);
    }

    /// Let `agent` in: `root` is its own session, in `page` when that is a page.
    pub fn admit(&self, agent: &Arc<Agent>, root: &str, page: Option<String>) {
        let _ = agent.root.set(root.to_string());
        if let Some(page) = page {
            lock(&agent.pages).insert(root.to_string(), page);
        }
        lock(&self.state)
            .owners
            .insert(root.to_string(), Owner::Agent(agent.clone()));
    }

    /// Pass a call of `agent` on. It reaches only sessions that are its own.
    pub fn forward(&self, agent: &Arc<Agent>, call: AgentCall) {
        let session = call.session.as_deref().or(agent.root.get().map(|r| &**r));
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        {
            let mut state = lock(&self.state);
            let owned = session
                .and_then(|s| state.owners.get(s))
                .is_some_and(|o| matches!(o, Owner::Agent(a) if a.is(agent)));
            if !owned || state.over {
                drop(state);
                agent.refuse(&call, "Session with given id not found.");
                return;
            }
            state
                .waiting
                .insert(id, Waiting::Agent(agent.clone(), call.id));
        }
        self.write(
            id,
            session,
            &call.method,
            call.params.unwrap_or_else(|| json!({})),
        );
    }

    /// Cut `agent` off. Its sessions end in Chromium too, and with them what it
    /// had switched on in the pages; nothing more of theirs reaches it.
    pub fn cut(&self, agent: &Agent) {
        {
            let mut state = lock(&self.state);
            state
                .owners
                .retain(|_, o| !matches!(o, Owner::Agent(a) if a.is(agent)));
            state
                .waiting
                .retain(|_, w| !matches!(w, Waiting::Agent(a, _) if a.is(agent)));
        }
        if let Some(root) = agent.root.get() {
            self.fire("", "Target.detachFromTarget", json!({ "sessionId": root }));
        }
        agent.close();
    }

    fn take_in(&self, raw: &[u8]) {
        let Ok(message) = serde_json::from_slice::<Incoming>(raw) else {
            return;
        };
        if let Some(id) = message.id {
            let waiting = lock(&self.state).waiting.remove(&id);
            match waiting {
                Some(Waiting::Runner(tx)) => {
                    let answer = match (message.result, message.error) {
                        (Some(result), None) => Ok(result),
                        _ => Err(CdpError::Refused),
                    };
                    let _ = tx.send(answer);
                }
                Some(Waiting::Agent(agent, own_id)) => {
                    let (key, what) = match message.error {
                        Some(error) => ("error", error),
                        None => ("result", message.result.unwrap_or_else(|| json!({}))),
                    };
                    agent.answer(&own_id, message.session.as_deref(), key, what);
                }
                None => {}
            }
            return;
        }
        let Some(method) = message.method else { return };
        let session = message.session.unwrap_or_default();
        let params = message.params.unwrap_or(Value::Null);
        let owner = {
            let mut state = lock(&self.state);
            let Some(owner) = state.owners.get(&session).cloned() else {
                return;
            };
            let other = params["sessionId"].as_str();
            match (method.as_str(), other) {
                ("Target.attachedToTarget", Some(new)) => {
                    state.owners.insert(new.to_string(), owner.clone());
                    let info = &params["targetInfo"];
                    if let (Owner::Agent(agent), "page", Some(target)) = (
                        &owner,
                        info["type"].as_str().unwrap_or_default(),
                        info["targetId"].as_str(),
                    ) {
                        lock(&agent.pages).insert(new.to_string(), target.to_string());
                    }
                }
                ("Target.detachedFromTarget", Some(old)) => {
                    state.owners.remove(old);
                    if let Owner::Agent(agent) = &owner {
                        lock(&agent.pages).remove(old);
                    }
                }
                _ => {}
            }
            owner
        };
        match owner {
            Owner::Agent(agent) => {
                let mut out = Map::new();
                out.insert("method".to_string(), Value::from(method));
                out.insert("params".to_string(), params);
                agent.send(out, Some(&session));
            }
            Owner::Runner => {
                if method == "Page.javascriptDialogOpening" && self.person.load(Ordering::Relaxed) {
                    // A question of the page is answered with "Cancel".
                    let kind = params["type"].as_str().unwrap_or_default();
                    let accept = matches!(kind, "alert" | "beforeunload");
                    self.fire(
                        &session,
                        "Page.handleJavaScriptDialog",
                        json!({ "accept": accept }),
                    );
                    return;
                }
                let _ = self.notes.send(Note::Event(Event {
                    session,
                    method,
                    params,
                }));
            }
        }
    }

    fn end(&self) {
        let state = {
            let mut state = lock(&self.state);
            state.over = true;
            State {
                waiting: std::mem::take(&mut state.waiting),
                owners: std::mem::take(&mut state.owners),
                over: true,
            }
        };
        for owner in state.owners.values() {
            if let Owner::Agent(agent) = owner {
                agent.close();
            }
        }
        // Dropped here: whoever waits for an answer learns that none comes.
        drop(state);
        let _ = self.notes.send(Note::Gone);
    }
}

async fn write_all<W: AsyncWrite + Unpin>(mut to: W, mut queue: mpsc::UnboundedReceiver<Vec<u8>>) {
    while let Some(bytes) = queue.recv().await {
        if to.write_all(&bytes).await.is_err() || to.flush().await.is_err() {
            return;
        }
    }
}

async fn read_all<R: AsyncRead + Unpin>(mut from: R, cdp: Arc<Cdp>) {
    let mut chunk = vec![0u8; 64 * 1024];
    let mut held: Vec<u8> = Vec::new();
    while let Ok(n) = from.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        let mut rest = &chunk[..n];
        while let Some(at) = rest.iter().position(|b| *b == 0) {
            held.extend_from_slice(&rest[..at]);
            cdp.take_in(&held);
            held.clear();
            // One long picture must not keep its room for good.
            held.shrink_to(1024 * 1024);
            rest = &rest[at + 1..];
        }
        held.extend_from_slice(rest);
        if held.len() > MESSAGE_MAX {
            break;
        }
    }
    cdp.end();
}
