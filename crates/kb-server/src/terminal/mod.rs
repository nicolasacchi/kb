//! The SPA-only terminal relay (`[terminal]`, T11).
//!
//! kb-server is only a relay: the `kb-termd` runner owns every terminal
//! on the host (tmux, the tap, the responder) and speaks one-JSON-line
//! RPCs over its unix socket. kb-server holds no terminal state except
//! the in-memory ticket table in [`ticket`]. Nothing here is persisted
//! (LF-7); a ticket never survives a restart.
//!
//! [`gate`] is the handler-level gate (exact Origin, intent header, no
//! loopback bypass, caller class); [`runner_client`] is the per-request
//! unix-socket client built from the live config; [`wire`] is the
//! serde mirror of the runner JSON types.

pub(crate) mod after_start;
pub mod agents;
pub mod agents_about;
pub(crate) mod agents_facts;
pub mod agents_read;
pub(crate) mod ask;
pub(crate) mod asks;
pub mod binding;
pub mod browser;
pub mod browser_routes;
pub mod browser_ws;
pub mod clones;
pub mod command_store;
pub mod commands;
pub mod conv_tail;
pub mod conv_tail_back;
pub mod conv_tail_cache;
pub mod conv_tail_words;
pub mod deflate;
pub mod dir_refresh;
pub mod events;
pub mod exec;
pub mod file_delete;
pub mod files_diff;
pub mod files_read;
pub mod folders;
pub mod gate;
pub mod go_on;
pub(crate) mod grid_browser;
pub mod groups;
pub(crate) mod holders;
mod hours;
pub(crate) mod idea_queue;
pub mod ideas;
pub mod input_turn;
pub mod keep_left;
pub mod keys_allow;
pub mod launch_guard;
pub mod launches;
#[cfg(test)]
mod links_tests;
pub mod look;
pub mod looked;
pub mod media;
pub(crate) mod move_in;
pub(crate) mod open_terms;
pub mod operator_input;
pub mod order;
pub mod own_copies;
pub mod pause;
pub mod pause_rows;
pub mod pause_tick;
pub(crate) mod places;
pub mod prompts;
pub mod pulls;
pub mod push;
pub mod rebind;
pub mod restart;
pub mod restart_api;
pub mod rules;
pub mod runner_client;
pub mod runs;
pub mod runs_routes;
pub mod runs_ws;
pub(crate) mod say;
pub mod search;
pub mod search_past;
pub mod share_file;
pub mod starts;
pub mod tell;
pub mod ticket;
pub(crate) mod timers;
pub mod turns;
pub(crate) mod unsaved;
pub mod upload;
pub mod usage_by_session;
pub mod usage_limits;
pub(crate) mod way;
pub(crate) mod when_done;
pub mod window_app;
pub mod wire;
pub mod ws;

/// The in-memory terminal relay state on [`KbHandles`](crate::state::KbHandles).
/// One field here, not on `KbHandles`, so T12/T13 extend this struct
/// rather than growing the handles struct.
#[derive(Debug, Default)]
pub struct TerminalState {
    pub(crate) tickets: ticket::TicketStore,
    /// T13 — the terminal <-> session directory (id -> pane_pid) refreshed
    /// from the runner's `list` reply. In memory only (LF-7).
    pub(crate) term_dir: binding::TermDirectory,
    /// T13 — at most one detached directory-refresh task at a time.
    pub(crate) refresh_inflight: std::sync::atomic::AtomicBool,
    /// T13 — the minimum interval between directory-refresh spawns.
    pub(crate) refresh_min: std::sync::Mutex<Option<std::time::Instant>>,
    /// DISPBIND2 — a refresh was skipped (in flight or inside the minimum
    /// interval): exactly one more list runs afterwards. In memory only.
    pub(crate) refresh_pending: std::sync::atomic::AtomicBool,
    /// DISPREBIND — single-flight + short-lived answer reuse for the lazy
    /// rebind of a binding a daemon restart erased. In memory only (LF-7).
    pub(crate) rebind: rebind::RebindState,
    /// What the runner said last of the programs that hold a session, and the
    /// sessions started a moment ago. In memory only; see [`holders`].
    pub(crate) holders: holders::HoldersState,
    /// The sessions that move here from outside kb, and how the last moves went.
    /// In memory only; see [`move_in`].
    pub(crate) moves: move_in::MovesBook,
    /// What the sessions said of themselves since this daemon began. In memory
    /// only; see [`after_start`].
    pub(crate) after_start: after_start::AfterStartState,
    /// T12 — live WebSocket socket count (`ws::MAX_TERM_SOCKETS`) and
    /// the `term.ended` id dedup set (`events::EndedSet`). In memory
    /// only (LF-7).
    pub(crate) sockets: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    pub(crate) ended: events::EndedSet,
    /// BROWSER: the open views of the browsers of the agents
    /// (`browser::MAX_BROWSER_SOCKETS`).
    pub(crate) browser_sockets: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// RUNS: the open sockets of the small terminals (`runs::MAX_RUN_SOCKETS`).
    pub(crate) run_sockets: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// kbt2 PQSTORE — the ONE daemon-wide lock around every prompt-queue
    /// load-modify-write (`prompts::mutate`). Held across nothing but the
    /// synchronous file work and the event emit.
    pub(crate) prompts_lock: tokio::sync::Mutex<()>,
    /// kbt2 CMDSTORE — the ONE daemon-wide lock around every command-overlay
    /// load-modify-write (`command_store::mutate`). Held across the
    /// blocking-pool file work and the event emit, and nothing else.
    pub(crate) commands_lock: tokio::sync::Mutex<()>,
    /// The ONE daemon-wide lock around every saved-launches load-modify-write
    /// (`launches::mutate`), held like `prompts_lock`.
    pub(crate) launches_lock: tokio::sync::Mutex<()>,
    /// Which questions of the agents are over, as their terminals show it. In
    /// memory only; see [`asks`].
    pub(crate) asks: asks::AsksBook,
    /// Wakes the task that starts the saved launches with a timer. See
    /// [`timers`].
    pub(crate) timers: timers::Timers,
    /// The ONE daemon-wide lock around every load-modify-write of what was
    /// looked at (`looked::write`), held like `prompts_lock`.
    pub(crate) looked_lock: tokio::sync::Mutex<()>,
    /// The ONE daemon-wide lock around every load-modify-write of the ideas
    /// (`ideas::change`), held like `prompts_lock`.
    pub(crate) ideas_lock: tokio::sync::Mutex<()>,
    /// The named groups of terminals: the ONE daemon-wide lock around every
    /// load-modify-write, and the file as it was read last. See [`groups`].
    pub(crate) groups: groups::GroupsBook,
    /// The operator's own order of the terminals: the ONE daemon-wide lock around
    /// every load-modify-write, and the file as it was read last. See [`order`].
    pub(crate) order: order::OrderBook,
    /// Which session was opened from which: the ONE daemon-wide lock around the
    /// ledger, and what it and the captures said last. See
    /// [`session_links`](crate::session_links).
    pub(crate) links: crate::session_links::LinksBook,
    /// What the last restart of the machine closed, and how far it was opened
    /// again. See [`restart`].
    pub(crate) restart: restart::RestartBook,
    /// The last change of each terminal's conversation, and the lock that lets
    /// one act of a conversation run at a time. In memory only; see [`way`].
    pub(crate) ways: way::WaysBook,
    /// The look a page named last, for the launches no page asks for. In memory
    /// only; see [`look`].
    pub(crate) last_look: look::LastLook,
    /// Wakes the task that starts the ideas in line, and why it starts none. In
    /// memory only; see [`idea_queue`].
    pub(crate) idea_queue: idea_queue::IdeaQueueState,
    /// The ONE daemon-wide lock around every load-modify-write of the rules of
    /// new sessions (`rules::write`), held like `prompts_lock`.
    pub(crate) rules_lock: tokio::sync::Mutex<()>,
    /// The ONE daemon-wide lock around every load-modify-write of the devices
    /// that get push messages (`push::change`), held like `prompts_lock`.
    pub(crate) push_lock: tokio::sync::Mutex<()>,
    /// What the agents told the operator within the last hour: times and
    /// hashes. In memory only; held while one is sent. See [`tell`].
    pub(crate) tells: tokio::sync::Mutex<tell::TellBook>,
    /// kbt2 HUBGUARD — the ONE daemon-wide lock serialising the launch
    /// route's `list` -> count -> `launch` so concurrent launches cannot
    /// both pass the `max_terms` check. Held across those runner calls
    /// only; never across the terminal's lifetime.
    pub(crate) launch_lock: tokio::sync::Mutex<()>,
    /// SEARCH — held while one search over all terminals runs; a second one
    /// is refused, never queued.
    pub(crate) search_lock: tokio::sync::Mutex<()>,
    /// Which browser took each terminal's size last, and whether it is still
    /// there. In memory only; see [`grid_browser`].
    pub(crate) grid_browsers: std::sync::Arc<grid_browser::GridBrowsers>,
    /// Whose turn it is to type into a terminal over REST: one fair lock per
    /// terminal in use. In memory only; see [`input_turn`].
    pub(crate) input_turns: input_turn::InputTurns,
    /// TAILCORE — the per-terminal Conversation-tail state
    /// (`conv_tail_cache`): scrubbed interpretation + the last composed
    /// answer, a 16-slot LRU. In memory only (LF-7); NOT the `/live` cache.
    pub(crate) conv_tail: conv_tail_cache::ConvTailCache,
    /// AGENTS: per terminal, what the files of the session's agents say, and
    /// beside it the turns of the few agents somebody reads. In memory only
    /// (LF-7), bounded; see [`agents_read`].
    pub(crate) agents: agents_read::AgentsBook,
    /// LIVEWORDS — what the omp session of a terminal somebody looks at is
    /// writing now, scrubbed. In memory only (LF-7), bounded, short-lived; see
    /// [`conv_tail_words`].
    pub(crate) words: conv_tail_words::WordsBook,
    /// WAYS-LEFT: the go-backs omp reported and has not written down. Ids only,
    /// in memory only; see [`conv_tail_back`].
    pub(crate) went_back: conv_tail_back::WentBackBook,
    /// DRAFTQ — last operator input per terminal, stamped by the WebSocket
    /// relay and the composer routes. In memory only (LF-7); see
    /// [`operator_input`].
    pub(crate) operator_input: operator_input::OperatorInputBook,
    /// What the daemon knows about the messages marked "send when done": which
    /// queues hold one, why each waits, whose turn is over. In memory only; the
    /// marks are in the prompt queue. See [`when_done`].
    pub(crate) when_done: when_done::WhenDoneBook,
    /// When the turns of each session ended, and whether a capture brought
    /// them. In memory only; see [`unsaved`].
    pub(crate) unsaved: unsaved::UnsavedBook,
    /// Around the list of the merges the operator waits for; see [`pulls`].
    pub(crate) merges: pulls::Merges,
    /// Which terminals go on by themselves after a turn that failed, and how the
    /// last turn of each did. Kept in one small file; see [`go_on`].
    pub(crate) go_on: go_on::GoOnBook,
    /// BPH-S2 — the pause policy's in-memory state (monitor, warning
    /// windows, the lazily opened ledger). The ledger is the record; this is
    /// rebuilt on restart.
    pub(crate) pause: pause::PauseState,
    /// Held by whoever answers an agent's question with a key, around its
    /// read, its compare and its write. In memory only (LF-7); see [`ask`].
    pub(crate) answers: ask::AnswerLocks,
    /// What Claude Code's status line last said about its plan. In memory
    /// only (LF-7); see [`usage_limits`].
    pub(crate) claude_windows: usage_limits::ClaudeWindows,
    /// Where the folders of the terminals stand in git, as the runner said. In
    /// memory only (LF-7); see [`places`].
    pub(crate) places: places::Places,
    /// The repositories the runner fetches for new projects, as it said last, and
    /// what wakes the task that starts their sessions. In memory only; see
    /// [`clones`].
    pub(crate) clones: clones::ClonesBook,
}
