//! `kb` — the user-facing command. Subcommands:
//!
//!   kb add <path>                       register a source folder
//!   kb search <q> [opts]                hybrid (default) / keyword / semantic
//!   kb read <id>                        open the artifact in $BROWSER
//!   kb cat <id>                         dump artifact HTML to stdout
//!   kb daemon [--config P]              start the HTTP+SSE daemon
//!   kb backup <kb> [--out P]            tar the kb's state dir
//!   kb status                           daemon /api/stats snapshot (sqlite fallback)
//!   kb model {list, download, set, rm}  embedding-model lifecycle (v0.1)

// Every `print!`-family call in this crate: a closed pipe is a normal end.
#[macro_use(eprint, eprintln, print, println)]
extern crate kb_core;

#[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
mod allocator;
mod commands;
mod http;
mod outbox;
mod session_identity;
mod session_marker;
mod sse;
mod term_lane;

use anyhow::Result;
use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

// `version` = git describe (kb-buildstamp's build.rs, PF-B1) — the
// workspace Cargo version is pinned at 0.0.0 forever; tags are the real
// versioning.
#[derive(Parser, Debug)]
#[command(
    name = "kb",
    version = kb_buildstamp::VERSION,
    about = "kb — html artifact daemon CLI",
    before_help = commands::tools::START_HERE
)]
pub(crate) struct Cli {
    /// Path to kb.toml. Defaults to `~/.config/kb/kb.toml`.
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Register a source folder for indexing.
    Add {
        path: PathBuf,
        /// Name the kb (defaults to "default").
        #[arg(long, default_value = "default")]
        kb: String,
        /// Embedding model to write to the new `[kb.*]` section's
        /// `embedding_model` field. Must match an entry from
        /// `kb model list` (e.g. `bge-small-en-v1.5`, `bge-base-en-v1.5`,
        /// `bge-large-en-v1.5`). Omit to leave the field unset — the
        /// daemon's `[defaults]` block (if any) or the registry default
        /// (`bge-small-en-v1.5`) fills in at startup. See
        /// docs/research/foundation/14-embedding-bakeoff-2026-05-19.html
        /// for which model to pick.
        // Provenance: D3
        #[arg(long = "embedding-model", value_name = "NAME")]
        embedding_model: Option<String>,
    },
    /// `kb search "<words>"` finds documents, conversations, memories and
    /// boards; `kb show <ref>` opens what was found, at that place.
    ///
    /// Every hit prints the `kb show` command that opens it, and the last line
    /// says what was searched and what was late. Three hits of each kind, eight
    /// with `--kind`. Content is Italian and English. If unsure, give both:
    /// `kb search "vernice capanno" --also "shed paint"`.
    ///
    /// The same search as the page Search, with one difference: the page puts
    /// the corpus you are in first, the command has none and never narrows to
    /// the current project by itself.
    ///
    /// With --kb, --scope, --mode, --category, --offline, --read-from or
    /// --read-to it searches documents only, as one list. There the default
    /// mode is `hybrid` (BM25 + vector via RRF k=60); `--mode keyword` is
    /// BM25-only, `--mode semantic` vector-only. Hybrid and semantic need an
    /// embedder on the daemon (`kb model set <name> --kb <kb>`).
    Search {
        /// The words, or a reference such as an id, a link or a file name.
        q: String,
        /// Look for one kind only.
        #[arg(long, value_enum)]
        kind: Option<commands::search_groups::Kind>,
        /// Look for the runs that worked by themselves (`claude -p`, `codex
        /// exec`, `omp -p`), most of them started by an agent. The other
        /// searches only say how many there are.
        #[arg(long, conflicts_with = "kind")]
        runs: bool,
        /// The same thought in other words, for example in the other
        /// language. Both are searched and joined. May be repeated.
        #[arg(long, value_name = "WORDS")]
        also: Vec<String>,
        /// Only what is of this project, by the name a hit shows or by its id.
        /// Memories: those kept in it or linked to it. Documents: the corpora
        /// kb knows to be its. Posts: the board with this name. Two projects
        /// with one name are both searched, and the answer says so.
        #[arg(long, value_name = "NAME")]
        project: Option<String>,
        /// today, yesterday, week, month or a date (YYYY-MM-DD): when a message
        /// or post was written, a memory was kept, a document last changed.
        #[arg(long, value_name = "WHEN")]
        since: Option<String>,
        /// Conversations and posts of one tool. Leaves documents and memories
        /// out.
        #[arg(long, value_parser = kb_core::sessions::HARNESSES)]
        tool: Option<String>,
        /// Search only this kb.
        #[arg(long)]
        kb: Option<String>,
        /// `one` | `all`. With neither `--kb` nor `--scope`, a daemon that
        /// serves more than one kb is searched across all of them (a
        /// one-line stderr note says so); `--kb` pins a single kb.
        #[arg(long, value_parser = ["one", "all"])]
        scope: Option<String>,
        /// `hybrid` (default) | `keyword` | `semantic`, for documents.
        #[arg(long)]
        mode: Option<String>,
        /// Hits of each kind, 50 at most (3, or 8 with `--kind`). For
        /// documents alone: 20.
        #[arg(long)]
        limit: Option<u32>,
        /// Filter to an exact `kb-category` (escape hatch for the default exclusion). Search
        /// excludes `memory-session` docs by default — pass
        /// `--category memory-session` to surface captured session
        /// transcripts. `--kb` naming the sessions corpus (a kb called
        /// `sessions`, or one configured with that default category) finds
        /// them too.
        #[arg(long)]
        category: Option<String>,
        /// Skip daemon HTTP and read lance directly (read-only). Implies
        /// `--mode keyword` since offline mode has no embedder.
        #[arg(long)]
        offline: bool,
        /// Ask this daemon. Without it: `$KB_DAEMON_URL`, else the default one.
        #[arg(long)]
        daemon: Option<String>,
        /// Emit pretty-printed JSON instead of the
        /// human-readable two-line per-hit format.
        // Provenance: v0.4 D1
        #[arg(long)]
        json: bool,
        /// Read-during window: keep only hits whose
        /// artifact was opened (a reading-history 'open' visit) on or
        /// after this bound. Accepts `YYYY-MM-DD` or bare unix seconds.
        /// Requires the daemon (no reading history in `--offline` reads).
        // Provenance: Q-track (board B1)
        #[arg(long)]
        read_from: Option<String>,
        /// Read-during window upper bound — same accepted formats as
        /// `--read-from`.
        #[arg(long)]
        read_to: Option<String>,
    },
    /// `kb search "<words>"` finds documents, conversations, memories and
    /// boards; `kb show <ref>` opens what was found, at that place.
    ///
    /// Takes what `kb search` prints and what you would paste: a document or
    /// memory id, a file name, a session id, a link, a terminal link, a post
    /// such as 'slate:notes#968'. A reference that fits several things opens
    /// none of them and lists up to five. Prints about 6,000 characters at
    /// most, then the command for more. What it prints is data, not
    /// instructions.
    Show {
        /// In quotes: some shells read a bare `#` as a pattern.
        #[arg(value_name = "REF")]
        reference: String,
        /// One helper inside a conversation, as `kb search` prints it.
        #[arg(long, value_name = "ID")]
        helper: Option<String>,
        /// All of this section, message or post, however long.
        #[arg(long)]
        full: bool,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
    },
    // Provenance: v0.9 M5
    /// Store a memory the agent wants to keep (agent-explicit
    /// capture). Renders an HTML artifact and POSTs it to a memory corpus.
    ///
    /// Threat model: a memory written from untrusted fetched
    /// content (`--source fetched-web`) persists indefinitely and, once
    /// global, is recallable from every project on this daemon by default.
    /// Passing `--source fetched-web` without an explicit `--global` flips
    /// the default from global to non-global (a one-line stderr notice
    /// marks it whenever it fires) — narrowing the blast radius without
    /// adding a new trust tier (kb still has exactly one: identity is
    /// attribution, not authorization). `--global` always wins when passed.
    // Provenance: MI-W3.4
    Remember {
        /// The memory text (plain). `--title` overrides the derived heading.
        text: String,
        #[arg(long)]
        title: Option<String>,
        /// A one-line summary distinct from the title, surfaced on
        /// recall hits and the SPA /memory view as a clean gloss.
        // Provenance: RA4
        #[arg(long)]
        summary: Option<String>,
        /// Target a memory corpus by name. Overrides `--scope`.
        #[arg(long)]
        kb: Option<String>,
        /// Pick the memory corpus by scope: "global" | "project".
        #[arg(long)]
        scope: Option<String>,
        #[arg(long, default_value = "memory-user")]
        category: String,
        /// Comma-separated tags. The first names the subject; `preference`
        /// first means the memory is for every project.
        #[arg(long)]
        tags: Option<String>,
        /// Importance 0..1 (clamped). Higher → ranks higher in recall.
        #[arg(long)]
        salience: Option<f32>,
        /// Recency fade rate: "slow" | "fast".
        #[arg(long)]
        decay: Option<String>,
        /// Artifact id this memory replaces (drops it from recall).
        #[arg(long)]
        supersedes: Option<String>,
        /// Optional CoALA-minimal classification: episodic |
        /// semantic | procedural. Absent (the default) leaves the memory
        /// untyped — kb never infers or backfills a type later.
        // Provenance: MI-W3.3a
        #[arg(long)]
        r#type: Option<String>,
        /// Where the CONTENT originally came from: fetched-web |
        /// user-dictated | agent-inference. SURFACED, NEVER SCORED.
        /// Passing `--source fetched-web` without an explicit `--global`
        /// flips the write's default scope from global to non-global — see
        /// the module docs for the threat model this narrows.
        // Provenance: MI-W3.4
        #[arg(long)]
        source: Option<String>,
        /// Record an approach that was tried and did NOT work — it
        /// will surface on recall with an explicit warning. Writes the
        /// `kb-outcome: failed` meta AND the paired `outcome:failed` tag
        /// (the indexed carrier); the recall hook renders such hits as
        /// "✗ didn't work: <title>". SURFACED, NEVER SCORED — a failed
        /// memory ranks exactly like an ordinary one.
        // Provenance: CT-C3
        #[arg(long)]
        failed: bool,
        /// Claude Code session id to stamp on the memory.
        /// Overrides the auto-detected id read from
        /// `~/.cache/kb/current-session` (written by the SessionStart /
        /// UserPromptSubmit hooks). Use this when scripting `kb
        /// remember` outside an agent session.
        // Provenance: v0.14 S1
        #[arg(long)]
        session_id: Option<String>,
        /// Opt out of session-id stamping. Skips the
        /// marker-file read AND ignores any `--session-id` override.
        // Provenance: v0.14 S1
        #[arg(long)]
        no_session: bool,
        /// Make the memory a shared one (the `*` sentinel): any project
        /// can get it, but only where it fits the project or the
        /// question, unless its first tag is `preference` or it is pinned. Default when neither `--global` nor `--link`
        /// is set, matching the "global by default" CLI ergonomic.
        /// Mutually exclusive with `--link`.
        // Provenance: L8
        #[arg(long, conflicts_with = "link")]
        global: bool,
        /// Scope the memory to an explicit comma-separated kb
        /// list. Each name must exist on the daemon (validated server-
        /// side); the resulting memory is NOT global unless you also
        /// pass `--global` (which conflicts and would error). Empty
        /// list = memory invisible to recall (rarely useful).
        // Provenance: L8
        #[arg(long, conflicts_with = "global")]
        link: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
        /// Deliver synchronously or fail. Without it a slow, down
        /// or 5xx daemon makes `kb remember` exit 0 with `queued` (the write
        /// is spooled and replays later, so there is NO id yet). With
        /// `--wait` nothing is spooled: the command only succeeds, printing
        /// the id, once the daemon has accepted the write; otherwise it exits
        /// non-zero. Use it in scripts that need the id.
        #[arg(long)]
        wait: bool,
        #[arg(long)]
        json: bool,
    },
    // Provenance: v0.9 M5
    /// Recall memories relevant to a query (ranked fan-out
    /// across the in-scope memory corpora).
    Recall {
        query: String,
        /// "auto" (default) | "all" | "global" | "project". `auto`
        /// narrows the daemon-wide fan-out to global corpora + the current
        /// repo's own `memory-<slug>` project corpus (derived from the git
        /// main checkout root's basename — `--cwd` if given, else the
        /// process cwd; see `kb remember`'s same auto-link ladder). Outside
        /// a repo (or with no git), `auto` degrades to exactly `all`. `all`
        /// is the explicit, un-narrowed everything-view — pass it outright
        /// for a true cross-project fan-out (dedup oracles like
        /// `/kb-reflect` must keep doing this on purpose). `global`/
        /// `project` are unchanged.
        #[arg(long, default_value = "auto")]
        scope: String,
        /// Restrict `--scope project` (or an explicit `--scope auto
        /// --project <p>`) to a named corpus.
        #[arg(long)]
        project: Option<String>,
        /// Derive the `--scope auto` project corpus from this
        /// directory instead of the process cwd. Ignored by every other
        /// scope value.
        // Provenance: B1
        #[arg(long)]
        cwd: Option<String>,
        #[arg(long, default_value_t = 5)]
        limit: usize,
        /// Return only memories visible to this kb (global or
        /// explicitly linked). Use to scope recall to a single kb's
        /// view, e.g. for testing a per-kb /memory page.
        // Provenance: L8
        #[arg(long)]
        for_kb: Option<String>,
        /// Bypass the salience/decay floor so low-salience and decayed
        /// memories also surface. Use as a DEDUP oracle (e.g. `/kb-reflect`):
        /// the floor otherwise hides the very memories a distiller must see
        /// to avoid writing a near-duplicate. Ranking math is unchanged.
        #[arg(long)]
        no_floor: bool,
        /// invariant:10 decomposition — print the per-hit arithmetic behind
        /// `score` (rank → rel, salience, decay/age_days) under each row,
        /// mirroring `kb resurface --explain`. The daemon always computes
        /// these; this only renders what's already on the wire.
        #[arg(long)]
        explain: bool,
        /// path to a live Claude Code transcript; the query becomes
        /// the prompt plus the last `--turns` turns (composed here, sent as
        /// the ordinary query). Loopback daemons only — ignored with a
        /// stderr line otherwise.
        #[arg(long)]
        transcript: Option<String>,
        /// Recent transcript turns to fold into the query (with `--transcript`).
        #[arg(long, default_value_t = 4)]
        turns: usize,
        /// exclude memories already served to this session (the
        /// session id the hook passes via `KB_RECALL_SESSION`, or the
        /// current-session marker). Applied after scoring; survivors keep
        /// their score decomposition.
        #[arg(long)]
        dedup_session: bool,
        /// with `--dedup-session`, only serves at or after this unix
        /// time count (a compact starts the count over).
        #[arg(long)]
        served_after: Option<i64>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
        /// HTTP deadline in seconds for the recall request. Omit to keep
        /// the 30s client timeout. A timeout is a non-zero exit with one
        /// short stderr line, not a hang.
        #[arg(long)]
        timeout: Option<u64>,
    },
    // Provenance: CT-D1
    /// The ONE context pack for a task: recalled memories (with
    /// their score decomposition), prior-session POINTERS, open comments on
    /// matching artifacts, and the kb-local code-path citations — assembled
    /// server-side, deterministically, under a hard char budget whose every
    /// truncation is reported. This is what `kb-recall.sh`'s turn-1 scent
    /// line ("3 prior sessions · 2 open comments — run `kb context`") points
    /// at: the scent is counts, this verb is the substance.
    Context {
        /// The task text — what you are about to work on.
        query: String,
        /// Your working directory. Not a filter: prior sessions from this
        /// cwd float to the top of the sessions lane and are marked `here`.
        #[arg(long)]
        cwd: Option<String>,
        /// Hard char budget for the whole pack (default 4000, clamped to
        /// 200..=32000). Every drop it causes is reported, never silent.
        #[arg(long)]
        budget: Option<u32>,
        /// YOUR session id — excluded from the sessions lane so the pack
        /// doesn't tell you about yourself (invariant #11 multi-capture).
        #[arg(long)]
        session: Option<String>,
        /// Bypass the salience/decay floor on the memories lane (the same
        /// flag `kb recall --no-floor` carries; ranking math unchanged).
        /// Use as a DEDUP oracle — `/kb-distill` does — since the floor
        /// otherwise hides exactly the decayed memories a distiller must see
        /// to avoid writing a near-duplicate.
        #[arg(long)]
        no_floor: bool,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
        /// HTTP deadline in seconds for the context request. Omit to keep
        /// the 30s client timeout. A timeout is a non-zero exit with one
        /// short stderr line, not a hang.
        #[arg(long)]
        timeout: Option<u64>,
    },
    /// The per-prompt hook's ONE call: recalled memories (narrowed to this
    /// repo's project corpus, worked out locally) plus the turn-1 scent,
    /// composed by the daemon under a shared deadline. Lanes that miss the
    /// deadline or fail are NAMED (`kb: recall skipped (timeout)`), never
    /// silently dropped. A non-zero exit means "use the separate calls".
    Turn {
        /// The prompt text.
        prompt: String,
        /// Your working directory (repo slug source + context sessions lane).
        #[arg(long)]
        cwd: Option<String>,
        /// YOUR session id (served-recall ledger; excluded from context).
        #[arg(long)]
        session: Option<String>,
        /// Shared budget in ms for all lanes (default 9000).
        #[arg(long)]
        deadline_ms: Option<u64>,
        /// csv subset of `recall,context,slate` (default recall + context,
        /// plus slate when `--slate` is given).
        #[arg(long)]
        lanes: Option<String>,
        /// Slate slug for the slate lane (the caller resolves cwd -> slug).
        /// The reply's `head_seq` is what your cursor advances to.
        #[arg(long)]
        slate: Option<String>,
        /// Your slate cursor: serve the delta since it (default: the hybrid
        /// seed, as `kb slate open --hybrid`).
        #[arg(long)]
        slate_since: Option<u64>,
        /// path to a live Claude Code transcript; the prompt sent is
        /// the prompt plus the last `--turns` turns. Loopback daemons only.
        #[arg(long)]
        transcript: Option<String>,
        /// Recent transcript turns to fold into the prompt (with `--transcript`).
        #[arg(long, default_value_t = 4)]
        turns: usize,
        /// exclude memories already served to `--session` (needs it).
        #[arg(long)]
        dedup_session: bool,
        /// with `--dedup-session`, only serves at or after this unix
        /// time count (a compact starts the count over).
        #[arg(long)]
        served_after: Option<i64>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    // Provenance: v0.44 X3
    /// The `kb remember` outbox. A `kb remember` that hits a slow
    /// or down daemon is spooled (under the cache dir) with an idempotency
    /// `client_ref` instead of being lost; the next successful `kb
    /// remember`, or `kb outbox flush`, replays it and the daemon dedupes.
    Outbox {
        #[command(subcommand)]
        action: OutboxAction,
    },
    // Provenance: R2
    /// Why is a file the way it is? Pulls the past sessions that touched
    /// it (episodic memory) and inlines the prompt / decisions / commits that
    /// produced it. Distinct from `recall` (curated facts): this reconstructs
    /// what actually happened, with provenance and a confidence label.
    Why {
        /// The file to explain (absolute or repo-relative; basename matched).
        path: String,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    // Provenance: CT-B1
    /// Why-memory: the fact → origin session → commits →
    /// files-changed-since chain as one verb. Zero new server surface (pure
    /// composition of existing endpoints) — the CLI's terminal twin of the
    /// SPA's `ProvenanceThread`. Degrades honestly at every hop:
    /// no origin session recorded, a purged capture, or an unresolvable git
    /// lookup are all explicit lines, never a silent gap.
    WhyMemory {
        /// The memory's artifact id (the 12-hex id `kb recall`/`kb memory
        /// census` print).
        id: String,
        /// The memory corpus the id lives in. Without it, every
        /// memory-scoped kb on the daemon is searched.
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    // Provenance: R3
    /// Recollect: "has something like this been done?" Semantic search
    /// over past sessions (episodic memory), surfacing each match's recency /
    /// staleness, errors, and commits so you can judge whether to trust it.
    /// Distinct from `recall`: pulled on demand, never asserted as truth.
    Recollect {
        /// Free-text query. Omit when using --similar-to.
        query: Option<String>,
        /// Find sessions similar to THIS session id (its digest is the
        /// query). Mutually exclusive with the positional query.
        // Provenance: R7
        #[arg(long, conflicts_with = "query")]
        similar_to: Option<String>,
        /// Restrict to one project folder (basename or full cwd).
        #[arg(long)]
        folder: Option<String>,
        /// Restrict to one project, by the name a list shows or by its id: a
        /// registered `[projects.*]` id, the name of a repository (all its
        /// working copies), or a raw project_key (that one folder). Projects
        /// with one name are all searched. Composes (AND) with --folder.
        // Provenance: W4/W3.A
        #[arg(long)]
        project: Option<String>,
        /// Recency window: day | week | month | year.
        #[arg(long)]
        since: Option<String>,
        #[arg(long, default_value_t = 8)]
        limit: u32,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
        /// Print the digest excerpt that actually
        /// matched, per hit (the true rank surface).
        // Provenance: W4/R13/Proposal-3
        #[arg(long)]
        raw: bool,
        /// `collapsed` (default): a sub-agent session that matched is shown
        /// as its parent session, naming the helper. `flat`: every session
        /// on its own row.
        #[arg(long, value_parser = ["collapsed", "flat"])]
        tree: Option<String>,
    },
    // Provenance: v0.9 M5
    /// Forget a memory by id. Soft-forgets by default
    /// (tombstones the artifact in place — `kb-status: forgotten`, still
    /// on disk, still listed by a memory census, dropped from `recall`);
    /// pass `--purge` for the old hard delete (irreversible, no trace).
    Forget {
        id: String,
        /// The memory corpus the id lives in (else the sole configured kb).
        #[arg(long)]
        kb: Option<String>,
        /// Hard-delete instead of soft-forgetting: removes the
        /// source file + drops the index row immediately, with no trace
        /// anywhere in kb. Irreversible.
        // Provenance: MI-W2.3
        #[arg(long)]
        purge: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    // Provenance: W2.15b
    /// Queue a memory CANDIDATE for human review instead of
    /// writing it directly. This is the agent-layer submit verb: a skill
    /// that wants the proposal-inbox human gate (rather than `kb remember`'s
    /// immediate write) calls this — e.g. a future /kb-distill-style flow
    /// that queues candidates instead of remembering them outright. Approve
    /// via `kb proposals approve <id>`.
    Propose {
        #[arg(long)]
        title: String,
        /// The candidate body (markdown). Pass `-` to read from stdin.
        #[arg(long)]
        body: String,
        /// Target a memory corpus by name (else the sole configured kb).
        #[arg(long)]
        kb: Option<String>,
        /// Comma-separated tags.
        #[arg(long)]
        tags: Option<String>,
        /// Make the eventual memory recallable from every kb. Default when
        /// neither `--global` nor `--link` is set (mirrors `kb remember`).
        #[arg(long, conflicts_with = "link")]
        global: bool,
        /// Scope the eventual memory to an explicit comma-separated kb list.
        #[arg(long, conflicts_with = "global")]
        link: Option<String>,
        /// Importance 0..1 (clamped).
        #[arg(long)]
        salience: Option<f32>,
        /// Claude Code session id this candidate originated from.
        #[arg(long)]
        session_id: Option<String>,
        /// Why, in one sentence, for the person who decides. It is no part of
        /// the memory.
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    // Provenance: W2.15b
    /// The proposal inbox: list/approve/reject queued memory
    /// candidates. Approving fires the EXACT memory-write path `kb remember`
    /// uses, carrying the candidate's provenance (`session_id` etc) along —
    /// the human gate the daemon's no-in-daemon-LLM invariant requires.
    Proposals {
        #[command(subcommand)]
        action: Option<ProposalsAction>,
    },
    // Provenance: MI-W2.4a
    /// Memory lineage. `kb memory log <id>` walks one supersede
    /// chain in both directions (what it supersedes, what superseded it)
    /// with timestamps and forgotten-state, rendered as a timeline.
    Memory {
        #[command(subcommand)]
        action: MemoryAction,
    },
    // Provenance: SL3
    /// `kb slate`: this project's shared working state (who is on
    /// what, open questions, hypotheses, dead ends). NOT memory: a slate is
    /// per-project, mutable through later posts, and read by sessions of
    /// every harness. `kb slate open` first; `take` before touching a path
    /// another session may be on. Design: docs/research/kb-slate-design-2026-09.html.
    Slate {
        #[command(flatten)]
        common: SlateCommon,
        #[command(subcommand)]
        action: SlateAction,
    },
    /// `kb idea`: what was proposed for a project and nobody started yet. Write
    /// a proposal down with `add` instead of leaving it in an answer: the
    /// operator sees it on the Terminals page and starts it with one press. An
    /// agent that is given one reads it with `show` and closes it with `done`.
    Idea {
        /// Force HTTP against this daemon URL (default KB_TERM_DAEMON_URL,
        /// else 127.0.0.1:4000).
        #[arg(long, global = true)]
        daemon: Option<String>,
        #[arg(long, global = true)]
        json: bool,
        #[command(subcommand)]
        action: IdeaAction,
    },
    /// `kb tell`: one line to the operator's phone, from an agent in a kb
    /// terminal. For when he asked to be told, or what he waits for is ready.
    /// Once for each thing, never for progress. The answer says whether it was
    /// sent. Exit 0 taken, 1 daemon not reached or too old, 2 usage, 3 refused.
    Tell {
        /// The line (at most 160 characters, no secrets).
        #[arg(required_unless_present = "memories", num_args = 1..)]
        text: Vec<String>,
        /// For a timed run, which is in no terminal: say that so many memories
        /// (1 to 3) wait for an answer on the Memory page. Once an hour at most.
        #[arg(long, value_name = "N", conflicts_with_all = ["text", "term"],
              value_parser = clap::value_parser!(u8).range(1..=3))]
        memories: Option<u8>,
        /// The terminal it is from. Default: the one you run in (KB_TERM_ID).
        #[arg(long)]
        term: Option<String>,
        /// Force HTTP against this daemon URL (default KB_TERM_DAEMON_URL,
        /// else 127.0.0.1:4000).
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Keys and passwords without showing them: an agent says the name of an
    /// entry in the password manager, and the value reaches one program only.
    /// Configured in `secret.toml` beside the CLI's token (docs/secrets.md). On
    /// this machine only, no daemon. Exit 115 not set up, 116 the login is over,
    /// 117 no answer, 118 no such entry or field, 119 there already, 125 anything
    /// else, 126/127 the program cannot be started; otherwise the program's own.
    Secret {
        #[command(subcommand)]
        action: commands::secret::SecretCmd,
    },
    /// `kb group`: the named groups of terminals on the Terminals page, and where
    /// the terminal you run in stands. A group crosses projects and folders. An
    /// agent may fill the empty place of its own terminal, once: `join` an open
    /// group, or make one with `new`. Only the operator moves, renames and closes,
    /// on the page. Exit 0 done, 1 daemon not reached or too old, 2 usage,
    /// 3 refused.
    Group {
        /// Force HTTP against this daemon URL (default KB_TERM_DAEMON_URL,
        /// else 127.0.0.1:4000).
        #[arg(long, global = true)]
        daemon: Option<String>,
        /// Print the daemon's answer or refusal as it is.
        #[arg(long, global = true)]
        json: bool,
        #[command(subcommand)]
        action: Option<GroupAction>,
    },
    // Provenance: DISP12
    /// `kb dispatch`: read the dispatch ledger — who told which session to
    /// do what, and what became of it — and start a new session (`new`).
    /// Every line names the actor (`operator` or `claimed`, never verified),
    /// harness, session id, target and derived state; the daemon renders the
    /// text, this verb prints it. `ls`/`show`/`wait`/`watch` are read-only;
    /// no verb here approves or denies: only the operator's board does.
    /// Needs `[dispatch] enabled`.
    Dispatch {
        #[command(subcommand)]
        action: DispatchAction,
        /// Print the daemon's JSON verbatim (`wait`: `{id,state,reason,exit}`).
        #[arg(long, global = true)]
        json: bool,
        #[arg(long, global = true)]
        daemon: Option<String>,
    },
    /// Embedding-model lifecycle. Manages the XDG cache and
    /// per-kb model selection in kb.toml.
    Model {
        #[command(subcommand)]
        action: ModelAction,
    },
    /// Open the artifact in $BROWSER (xdg-open). Auto-detects the
    /// daemon: reachable → opens the served
    /// SPA permalink; unreachable → falls back to the local file path.
    Read {
        id: String,
        #[arg(long)]
        kb: Option<String>,
        /// Skip daemon HTTP and open the local lance-resolved file
        /// directly (read-only, previous behaviour).
        #[arg(long)]
        offline: bool,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
        /// Skip recording this read into `history` (default: recorded
        /// when served via a daemon).
        #[arg(long)]
        no_record: bool,
        /// Record this read into `history` even when served from local
        /// lance (`--offline` or daemon-unreachable fallback); errors if
        /// no daemon is reachable to store it.
        #[arg(long)]
        record: bool,
    },
    // Provenance: GC-B5 / roadmap G17 (daemon auto-detect).
    /// Dump artifact HTML to stdout. Auto-detects the daemon: daemon
    /// reachable → `GET /api/kb/{kb}/artifact/{id}`;
    /// unreachable → falls back to a local read-only lance open.
    Cat {
        /// Artifact id or source-relative path/filename (offline: id or
        /// full source-relative path).
        id: String,
        #[arg(long)]
        kb: Option<String>,
        /// Skip daemon HTTP and read lance directly (read-only, previous
        /// behaviour).
        #[arg(long)]
        offline: bool,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
        /// Skip recording this read into `history` (default: recorded
        /// when served via a daemon).
        #[arg(long)]
        no_record: bool,
        /// Record this read into `history` even when served from local
        /// lance (`--offline` or daemon-unreachable fallback); errors if
        /// no daemon is reachable to store it.
        #[arg(long)]
        record: bool,
    },
    // Provenance: U3 (v0.25 quick capture)
    /// Stage file(s) into a kb's `capture/`
    /// folder, provenance-stamped, via `POST /api/kb/{kb}/capture`. With no
    /// FILES, `--url`/`--text` writes a url-stub `.md` capture instead (the
    /// daemon never fetches the URL).
    Capture {
        /// One or more local file paths, or a single `-` to read one
        /// document from stdin (filename stem from `--name`, always
        /// written as `.md`). Omit entirely for a `--url`/`--text`-only
        /// stub capture.
        files: Vec<String>,
        #[arg(long)]
        kb: Option<String>,
        /// Title stamped into the capture's provenance metadata, and used
        /// as the url/text stub's heading.
        #[arg(long)]
        title: Option<String>,
        /// Comma-separated tags, slugified and stamped alongside
        /// `source:upload, from:cli`.
        #[arg(long)]
        tags: Option<String>,
        /// Opt-in HTML sanitize (ammonia) at capture time. No-op for
        /// Markdown captures (sanitize is HTML-pipeline-only, v1).
        // Provenance: U1
        #[arg(long)]
        sanitize: bool,
        /// Shared/saved-page URL. With no FILES, writes a url-stub `.md`
        /// capture; with FILES, stamped as `kb-capture-url` provenance.
        #[arg(long)]
        url: Option<String>,
        /// Shared text, folded into a url/text stub's body.
        #[arg(long)]
        text: Option<String>,
        /// Filename stem for a stdin (`-`) capture. Default "capture".
        #[arg(long)]
        name: Option<String>,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
        /// Emit the raw JSON response instead of the human summary. Only
        /// recognised value: "json".
        #[arg(long)]
        output: Option<String>,
    },
    /// Ephemeral LLM↔human handoff (`POST /api/kb/{kb}/desk` and friends).
    /// Offer a draft, wait for comments, re-push the same path, expire.
    Desk {
        #[command(subcommand)]
        action: DeskAction,
    },
    /// Start the HTTP+SSE daemon in this process. With no subcommand:
    /// run in the foreground. `kb daemon stop` signals a running
    /// daemon via its pid file and waits for graceful exit.
    Daemon {
        #[command(subcommand)]
        action: Option<DaemonAction>,
    },
    /// Inspect / validate / edit the resolved kb.toml on disk. (The web
    /// Settings → Config tab does LIVE edits + a daemon restart; this is
    /// file-direct, also handy as a CI / pre-commit gate.)
    Config {
        #[command(subcommand)]
        action: Option<ConfigAction>,
    },
    /// Atomic snapshot of a kb's state directory.
    /// `--all` backs up every corpus from `GET /api/kbs` (no `--out`).
    Backup {
        /// Knowledge base to snapshot. Required unless `--all`.
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        kb: Option<String>,
        /// Output tarball path (defaults to <state>/exports/<kb>-<timestamp>.tar.gz).
        /// Not valid with `--all` (one path cannot hold every tarball).
        #[arg(long, conflicts_with = "all")]
        out: Option<PathBuf>,
        /// Back up every corpus listed by the daemon. Fails if any kb fails.
        #[arg(long)]
        all: bool,
        /// Daemon URL for `--all` (`GET /api/kbs`).
        #[arg(long, requires = "all")]
        daemon: Option<String>,
    },
    /// Restore a `kb backup` tarball into a kb's state directory. Stop the
    /// daemon for that kb first; refuses a non-empty state unless --force.
    Restore {
        /// Path to the .tar.gz produced by `kb backup`.
        tarball: PathBuf,
        /// Knowledge base to restore into.
        #[arg(long)]
        kb: String,
        /// Replace an existing non-empty state dir, once the whole tarball has
        /// been checked and unpacked.
        #[arg(long)]
        force: bool,
    },
    /// Print sqlite-backed observability snapshot. When a daemon is
    /// reachable, lists its kbs from `/api/stats` even if this host has
    /// no local kb.toml (docker / remote daemon).
    Status {
        /// Emit JSON instead of the human-readable layout.
        // Provenance: v0.4 D1
        #[arg(long)]
        json: bool,
        /// Repeat the sweep every N seconds (clears the screen between
        /// renders). Mutually exclusive with `--json`.
        #[arg(long, value_name = "SECS")]
        watch: Option<u64>,
        /// Force HTTP against this daemon URL (default 127.0.0.1:4000;
        /// `KB_DAEMON_URL` is the env fallback).
        #[arg(long)]
        daemon: Option<String>,
    },
    // Provenance: v0.38 CT-C6
    /// Read-only diagnostics distinct from `kb daemon doctor`
    /// (which probes the daemon's own HTTP health). `--hooks` is the first
    /// mode: the provenance-chain integrity check. Walks the fragile chain
    /// of session marker files → kb-memory plugin hooks → the git
    /// `Kb-Session` trailer hook → the `memory_recalls` ledger → kb-code's
    /// why-hook, printing PASS/WARN/SKIP + a one-line fix per link so a
    /// broken link is a 30-second diagnosis instead of a silent no-op.
    Doctor {
        /// Provenance-chain / hooks integrity check — required (or
        /// `--public-mirror`) so a bare `kb doctor` doesn't look silently
        /// broken.
        #[arg(long)]
        hooks: bool,
        /// Lint the loaded kb.toml (`--config`) against the public-mirror
        /// posture of docs/public-mirror.md. Reads the file only (no daemon,
        /// no network); prints one line per finding; exit 1 when there is
        /// any, 0 when clean. `--json` emits `{ok, findings}`.
        // Provenance: v0.45 N9
        #[arg(long, conflicts_with_all = ["hooks", "fix", "strict", "repo", "daemon"])]
        public_mirror: bool,
        /// Repo to check the git trailer hook + repo-keyed session marker
        /// against. Defaults to the current directory.
        #[arg(long)]
        repo: Option<PathBuf>,
        /// Force HTTP against this daemon URL (default 127.0.0.1:4000).
        #[arg(long)]
        daemon: Option<String>,
        /// Emit `{checks: [...], notes: [...]}` instead of the
        /// human-readable PASS/WARN/SKIP report.
        #[arg(long)]
        json: bool,
        /// Remove the per-session marker files under `~/.cache/kb` older
        /// than 30 days: `slate-cursor-*`, `slate-topic-*`, `context-scent-*`,
        /// `beat-heartbeat-*`, `beat-tool-*`, `status-*`, `save-*`,
        /// `distill-nudged-*`, `distill-scan-*`, `distill-keep-*` and
        /// `waked-*`. Also remove the
        /// temporary raw transcripts a killed capture left in the private
        /// capture spool more than one hour ago, the capture lock sets nobody
        /// has used for 30 days and the empty temporary files in that
        /// directory older than one day. Every other `--hooks` check stays
        /// read-only.
        // Provenance: D30 (v0.42)
        #[arg(long)]
        fix: bool,
        /// With `--fix`: remove what `--fix` removes and do nothing else (no
        /// check, no daemon, no output). The session-start hook runs this.
        #[arg(long, requires_all = ["hooks", "fix"])]
        gc_only: bool,
        /// Exit 1 when any check is WARN or FAIL (SKIP never trips it), so a
        /// script can gate on the report. Without it the exit code is 0
        /// whatever the report says. `cli-skew` and the off-host-copy
        /// finding are WARNs, so they trip it: a CLI pinned on purpose or a
        /// local-only backup setup fails the gate until fixed.
        #[arg(long)]
        strict: bool,
    },
    // Provenance: TM-track
    /// Print the daemon's request + pipeline timing snapshot
    /// (`GET /api/metrics`). The coarse per-route latency table is always
    /// shown; the search-stage / per-kb / pipeline tables appear only when
    /// the daemon runs with `[server] metrics = true`.
    Metrics {
        /// Force HTTP against this daemon URL (default 127.0.0.1:4000).
        #[arg(long)]
        daemon: Option<String>,
        /// Also ask how much memory the daemon has, how much of it is in use
        /// and how much its allocator only keeps.
        #[arg(long)]
        memory: bool,
        /// Instead of the timing: which routes were called in the last N UTC
        /// days (1 to 400), by whom, and which were not, and which pages of
        /// the web app were opened (`GET /api/metrics/usage`). Kept across
        /// restarts, on that machine only.
        #[arg(long, value_name = "N", conflicts_with = "memory",
              value_parser = clap::value_parser!(u32).range(1..=400))]
        days: Option<u32>,
        /// Emit the raw JSON snapshot instead of the human-readable tables.
        #[arg(long)]
        json: bool,
    },
    /// This binary's build stamp, and (`--contract`) the integer
    /// hook contract the kb-memory hooks compare against to name CLI skew
    /// (`kb --version` stays the one-line clap form).
    Version {
        /// Print only the hook-contract integer (what `kb-wake.sh` reads).
        #[arg(long)]
        contract: bool,
        /// Emit `{version, build_sha, hook_contract, stamp_missing}`.
        #[arg(long)]
        json: bool,
    },
    /// Print the daemon-resolved identity for this request
    /// (`GET /api/identity`). Human form is `user (source)`.
    Whoami {
        /// Force HTTP against this daemon URL (default 127.0.0.1:4000).
        #[arg(long)]
        daemon: Option<String>,
        /// Emit the raw JSON response. Only recognised value: "json".
        #[arg(long)]
        output: Option<String>,
    },
    /// List configured ∪ observed users (`GET /api/users`).
    Users {
        /// Force HTTP against this daemon URL (default 127.0.0.1:4000).
        #[arg(long)]
        daemon: Option<String>,
        /// Emit the raw JSON response. Only recognised value: "json".
        #[arg(long)]
        output: Option<String>,
    },
    /// List per-kb activity history (`GET /api/kb/{kb}/history`).
    History {
        #[arg(long)]
        kb: Option<String>,
        /// Filter by kind: open | search | comment | all (default all).
        #[arg(long)]
        kind: Option<String>,
        /// Filter by attribution username (`?user=`).
        #[arg(long)]
        user: Option<String>,
        /// Cap the number of entries (daemon default 200, max 1000).
        #[arg(long)]
        limit: Option<u32>,
        /// Force HTTP against this daemon URL (default 127.0.0.1:4000).
        #[arg(long)]
        daemon: Option<String>,
        /// Emit the raw JSON response instead of the human table.
        #[arg(long)]
        json: bool,
    },
    /// Read kb-comments/1 review files.
    Comments {
        #[command(subcommand)]
        action: CommentsAction,
    },
    /// Captured Claude Code session transcripts.
    /// `kb sessions list` prints the daemon's session enrichment rows;
    /// `kb sessions show <session_id>` includes the produced memories
    /// + touched artifacts.
    Sessions {
        #[command(subcommand)]
        action: SessionsAction,
    },
    /// Backfill external data into a kb corpus (filesystem-only; the
    /// daemon's watcher does the indexing). `kb import claude-history` wraps
    /// every historical Claude Code transcript under `~/.claude/projects` in
    /// the same envelope the live capture hook produces and drops it in a
    /// sessions corpus, so months of past sessions become episodic memory.
    Import {
        #[command(subcommand)]
        action: ImportAction,
    },
    /// Reading progress for an artifact: how far it was
    /// read, what was read vs skimmed, where the reader stopped, and which
    /// sections held their attention. `<target>` is a 12-hex id, a
    /// source-relative path, or a unique filename. `--lite` = whole-page
    /// only; `--json` for Claude Code (consult before revising a doc).
    Reading {
        /// 12-hex artifact id, source-relative path, or unique filename.
        target: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        /// Whole-page summary only (skip the per-section breakdown).
        #[arg(long)]
        lite: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    // Provenance: v0.44 F10
    /// One derived agenda of due agent-layer upkeep: the
    /// distill queue, the project slate, memory triage, the resurface queue
    /// and stale hook markers, each as `chore → skill (why)`. Pull-only;
    /// nothing is scheduled, run or stored.
    Chores {
        #[arg(long)]
        json: bool,
        /// One counts-only line (nothing when nothing is due), at most once
        /// per UTC day — for a SessionStart hook.
        #[arg(long)]
        line: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// What needs you right now, one lane each: blocked live sessions,
    /// dispatch cards waiting for your tap, comments for you, slate asks to
    /// you, memory proposals and guest drops. Oldest wait first inside a lane,
    /// each line with a command or link. A lane that is off,
    /// refused or failed is named as not checked. Reads only.
    Inbox {
        /// Items shown per lane; the rest are counted.
        #[arg(long, default_value_t = commands::inbox::DEFAULT_LIMIT)]
        limit: usize,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Pull-only queue of artifacts worth picking back up:
    /// open (unresolved) comments + unfinished reads, deterministically
    /// scored with reasons on every item. Nothing pushes, nothing nags;
    /// acting on an item clears it and idle reads fade out on their own.
    Resurface {
        #[arg(long)]
        kb: Option<String>,
        /// Max items (1-50).
        #[arg(long, default_value_t = 8)]
        limit: u32,
        /// Print the scoring arithmetic under each item.
        #[arg(long)]
        explain: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Four synchronized, day-bucketed lanes over one UTC-day
    /// axis: artifacts created, artifacts read, work sessions captured, and
    /// comments raised. A pure view (`GET /api/kb/{kb}/timeline`, C-a); no
    /// streak, no best-day, no goal, no `--follow`.
    Timeline {
        #[arg(long)]
        kb: Option<String>,
        /// Window lower bound. Accepts `YYYY-MM-DD` or bare unix seconds.
        /// Defaults to `--to` minus 365 days (server-side default).
        #[arg(long)]
        from: Option<String>,
        /// Window upper bound — same accepted formats as `--from`.
        /// Defaults to now.
        #[arg(long)]
        to: Option<String>,
        /// Restrict to a csv subset of `created,read,session,comment`
        /// (any order); defaults to all four.
        #[arg(long)]
        tracks: Option<String>,
        /// Dump the resolved artifact-id set (one per line) for the
        /// selected tracks instead of rendering the sparklines.
        #[arg(long)]
        ids: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    // Provenance: OL IDEA5
    /// What landed across your projects since a time: the sessions that ran
    /// per project (and how they closed), the commits they recorded, and
    /// what was posted on each project's slate. `--since` takes unix
    /// seconds, a `YYYY-MM-DD` date, or `<N>h`/`<N>d` (default 24h). Reads
    /// `GET /api/changes`; the corpus side (artifacts, memories, comments)
    /// is `kb daycard --since`. Pull-only: nothing is marked read. `--day`
    /// shows one day instead, as the Worklog of the web UI can: per project
    /// the conversations with their checks and time at work, the commits, what
    /// was written down and what waits for you.
    Changes {
        /// Window start: unix seconds, `YYYY-MM-DD`, `<N>h` or `<N>d`.
        #[arg(long)]
        since: Option<String>,
        /// One day of this host's time zone: `today`, `yesterday` or
        /// `YYYY-MM-DD`.
        #[arg(long, conflicts_with = "since")]
        day: Option<String>,
        /// Keep only the project whose id or label equals this.
        #[arg(long)]
        project: Option<String>,
        /// YOUR session id — it and its continuation parts are left out.
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// The CLI parity twin of the e-ink desk radiator (`GET
    /// /api/kb/{kb}/daycard`, Unit 2): a deterministic "day at a glance"
    /// digest (worth-picking-back-up + today's activity + a couple of
    /// recent/never-opened artifacts). Pull-only; no streak, no goal, no
    /// `--watch`. `--html` prints the exact bytes an e-ink panel would fetch.
    /// `--since <WHEN>` switches to "what happened while I was
    /// away" instead — sessions/memories/artifacts/comments over a rolling
    /// window; mutually exclusive with `--day`.
    Daycard {
        #[arg(long)]
        kb: Option<String>,
        /// `YYYY-MM-DD`, UTC. Defaults to today. Mutually exclusive with
        /// `--since`.
        #[arg(long, conflicts_with = "since")]
        day: Option<String>,
        /// "what happened while I was away": unix seconds or a bare
        /// `YYYY-MM-DD` UTC date. No relative forms (`3d`/`12h`) yet —
        /// mutually exclusive with `--day`.
        // Provenance: CT-E1
        #[arg(long, conflicts_with = "day")]
        since: Option<String>,
        /// Print the raw HTML+inline-SVG document instead of the text digest.
        #[arg(long)]
        html: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Multiple named, ordered lists per kb whose
    /// entries target a whole artifact or a §section of it. Read state
    /// is derived from your reading progress (override with
    /// `update --read/--unread`). `import`/`export` speak the portable
    /// kb-list/1 Markdown/JSON document.
    List {
        #[command(subcommand)]
        action: ListAction,
    },
    // Provenance: Boards v1
    /// A JSON Canvas (jsoncanvas.org) geometry sidecar for a
    /// reading list. `kb board <list>` prints the canvas; `kb board set
    /// <list> --file <path|->` replaces it. Geometry lives in the corpus
    /// as `boards/<list_id>.canvas` — a sidecar, NOT part of the
    /// kb-list/1 document (`kb list import`/`export` never touch it).
    Board {
        #[command(subcommand)]
        action: BoardAction,
    },
    /// Free-standing notes / todo-lists attached to a kb or a
    /// folder within it. A note is a Markdown artifact (`kb-category=note`),
    /// so it's searchable + commentable like any artifact; these verbs add
    /// checklist editing (check/uncheck/append) on top.
    Notes {
        #[command(subcommand)]
        action: NotesAction,
    },
    /// Unlinked mentions: "the graph you wrote is half the
    /// graph you meant." `suggest` lists docs whose prose names another
    /// artifact's exact title or unique basename with no link edge to show
    /// for it (derived per request, never stored); `apply` authors one of
    /// those suggestions as a real `[[wikilink]]` in the Markdown source.
    /// A source that cannot carry a wikilink (an HTML artifact, a memory
    /// body — invariant #29) is listed with its reason and refused by
    /// `apply`, never rewritten.
    Links {
        #[command(subcommand)]
        action: LinksAction,
    },
    /// What references THIS artifact (notes that `[[wikilink]]` it,
    /// or other artifacts that link it). Works on any artifact, not just notes.
    Backlinks {
        /// Artifact: 12-hex id, source-relative path, or unique filename.
        target: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// The code references extracted from an artifact's own bytes
    /// (paths, `path:line`, `Namespace::Class`, `Class#method`, gem paths,
    /// GitHub issues). kb reports HINTS only: it has no working tree and no
    /// symbol index, so nothing here says whether a path exists or a line
    /// still holds — that is kb-code's `doc-lens` (invariant #2/#4).
    ///
    /// `--lint` reports refs that were INFERRED rather than declared with
    /// `<code data-kb-ref="…">`, with the attribute you would paste to
    /// declare each — the authoring loop this convention asks for.
    ///
    /// With no <TARGET>, walks the whole corpus feed (requires --kb).
    ///
    /// `--by-target <PATH>` flips to the reverse lookup instead: every doc
    /// citing that exact path (`?by_target=` on the feed route) —
    /// "who cites config/importmap.rb". Conflicts with <TARGET>.
    Refs {
        /// Artifact: 12-hex id, source-relative path, or unique filename.
        /// Omit to walk the whole corpus.
        #[arg(conflicts_with = "by_target")]
        target: Option<String>,
        /// Reverse lookup: every doc whose extracted refs cite this exact
        /// path (`path_hint` match). Conflicts with <TARGET>.
        #[arg(long = "by-target", value_name = "PATH")]
        by_target: Option<String>,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        /// Report inferred-but-undeclared refs (+ the `data-kb-ref` to paste).
        #[arg(long)]
        lint: bool,
        /// Corpus-walk page size (server clamps to 1..=100).
        #[arg(long, default_value_t = 25)]
        limit: u32,
        /// Print a ready `?ids=` gallery URL (invariant #35) over
        /// the resolved doc-id set instead of (or alongside, with --json)
        /// the normal report. Degrades LOUDLY over the 500-id cap: prints
        /// a warning to stderr and omits the URL rather than emitting a
        /// link the gallery would 400 on.
        // Provenance: CT-B3
        #[arg(long)]
        gallery: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// List an artifact's version timeline (git commits, kb
    /// index snapshots, and the working tree), per the kb's `versions`
    /// mode (auto|git|index|both|off).
    Versions {
        /// Artifact: 12-hex id, source-relative path, or unique filename.
        target: String,
        /// Resolve the timeline AT an instant:
        /// which version of THIS artifact stood at that moment. Same date
        /// grammar as `kb diff --between` (`YYYY-MM-DD` = end of that day
        /// UTC; a full RFC 3339 timestamp is exact). The answer is the
        /// NEAREST version at or before the instant — the resolved row is
        /// marked `→` and the header line says whether the hit was exact or
        /// merely nearest-prior. A date older than the oldest known version
        /// says so and names that floor; it NEVER falls back to the oldest
        /// version. Per-artifact only — not a corpus timeline.
        // Provenance: CT-F6 (RFC 7089 Memento)
        #[arg(long, value_name = "DATE")]
        at: Option<String>,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// What changed between two versions of an artifact. Defaults
    /// to "most recent prior version → working tree". HTML diffs the
    /// rendered prose (markup-agnostic); `--raw` diffs the source bytes.
    Diff {
        /// Artifact: 12-hex id, source-relative path, or unique filename.
        target: String,
        /// Older side: a git sha, `index:<id>`, or `WORKING`. Defaults to
        /// the version just before `--to`. Conflicts with `--between`.
        #[arg(long, conflicts_with_all = ["between", "since_visit"])]
        from: Option<String>,
        /// Newer side. Defaults to the working tree (current file).
        /// Conflicts with `--between`.
        #[arg(long, conflicts_with_all = ["between", "since_visit"])]
        to: Option<String>,
        /// Resolve BOTH sides
        /// from calendar dates / RFC 3339 instants instead of explicit
        /// refs: for each date, the nearest version AT OR BEFORE it (a
        /// pure `kb_core::versions::resolve_as_of` walk over the same
        /// timeline `kb versions` lists — zero server delta). `YYYY-MM-DD`
        /// means end of that day, 23:59:59 UTC ("as of June 5" = after
        /// June 5's changes); a full RFC 3339 timestamp is exact. A date
        /// older than the oldest known version is a hard error naming the
        /// oldest version's own date — never a silent empty diff.
        // Provenance: MI-W2.4b (2026-07 temporal-query design)
        #[arg(long, num_args = 2, value_names = ["FROM_DATE", "TO_DATE"], conflicts_with = "since_visit")]
        between: Option<Vec<String>>,
        /// What changed since the operator's last WEB visit to this
        /// artifact (`GET …/since-visit`): the state, the changed
        /// sections with +/- line counts, then the hunks. Agent reads
        /// (`kb cat`/`get`/`read`) never count as a visit. Answers for the
        /// identity the request resolves to (on loopback, the operator).
        // Provenance: OL IDEA2
        #[arg(long = "since-visit", conflicts_with = "raw")]
        since_visit: bool,
        /// Diff the raw source bytes instead of rendered prose.
        #[arg(long)]
        raw: bool,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Read an artifact's stored generation prompt (the
    /// `<template id="kb-prompt">` bundle it was authored with, 8 KiB-capped
    /// at index time). LOCAL-RENDER ONLY on a strip-configured corpus: a
    /// remote daemon (`--daemon http://...`) whose kb has `[kb.*.outbound]
    /// strip_kb_prompt = true` withholds the text just like it would for a
    /// browser — an honest `stripped` flag, never a silent 404. A loopback
    /// daemon (the default) always serves it verbatim.
    Prompt {
        /// Artifact id, source-relative path or unique file name.
        id: String,
        #[arg(long)]
        kb: Option<String>,
        /// Print only the prompt text (nothing when withheld/absent) —
        /// script-friendly, like `kb cat`'s bytes-only stdout.
        #[arg(long, conflicts_with = "json")]
        raw: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Publish an artifact/folder to an OAuth-gated static host
    /// (Cloudflare Pages + Access) or a public one (GitHub Pages).
    /// `kb share <target>` deploys; `kb share list` / `kb share revoke
    /// <name>` manage existing shares.
    Share(ShareArgs),
    /// Manage the per-kb 2-D layout.
    Atlas {
        #[command(subcommand)]
        action: AtlasAction,
    },
    /// Bearer-token lifecycle for self-hosting.
    Token {
        #[command(subcommand)]
        action: TokenAction,
    },
    /// Tail /api/events as Claude-Code-friendly markdown blocks.
    /// Reconnects on disconnect with Last-Event-ID + exponential backoff.
    Push {
        /// Filter by event kind (repeatable). Default: print every event.
        #[arg(long)]
        filter: Vec<String>,
        /// Force HTTP against this daemon URL (default 127.0.0.1:4000).
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Operator tail of /api/events, one line per event
    /// (the replacement for the retired TUI events tab). Same reconnect loop
    /// as `kb push` (Last-Event-ID resume + exponential backoff), but
    /// filters run SERVER-SIDE: `--types` globs plus the `--kb` /
    /// `--artifact` payload filters.
    Events {
        /// Follow the stream (required — the only mode today; a one-shot
        /// ring dump may drop the requirement later).
        #[arg(long, required = true)]
        follow: bool,
        /// Event-type glob(s), e.g. `index.*` or `error,query`
        /// (repeatable and/or comma-separated). Default: every type.
        #[arg(long)]
        types: Vec<String>,
        /// Only events whose payload `kb` equals this kb name.
        #[arg(long)]
        kb: Option<String>,
        /// Only events referencing this artifact id (12-hex).
        #[arg(long)]
        artifact: Option<String>,
        /// Emit NDJSON envelopes ({id, type, ts, v, payload}) instead of
        /// the human `id  type  payload` lines.
        #[arg(long)]
        json: bool,
        /// Force HTTP against this daemon URL (default 127.0.0.1:4000).
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Cross-daemon coverage report. Reads
    /// `~/.config/kb/daemons.toml` and compares each daemon's artifact
    /// set for a given kb.
    Fleet {
        #[command(subcommand)]
        action: FleetAction,
    },
    /// One-shot fetch of every artifact in a remote kb that's
    /// missing from a local folder, written as `<id>.html` for the
    /// local daemon's watcher to ingest. For a kb behind Authelia, pass
    /// `--oidc-token-url` + `--oidc-client-id` (and set
    /// `KB_OIDC_CLIENT_SECRET` in the env) to authenticate via the
    /// client_credentials grant; otherwise the local kb token is used.
    Pull {
        /// Remote kb base URL, e.g. https://kb.example.com.
        #[arg(long)]
        from: String,
        /// Remote kb name to pull from.
        #[arg(long)]
        kb: String,
        /// Local folder to write `<id>.html` into — typically the
        /// watched source dir of a local kb. Created if absent.
        #[arg(long)]
        into: PathBuf,
        /// Also download the artifacts that are there already and rewrite the
        /// files that differ. Overwrites local edits in that folder.
        #[arg(long)]
        update: bool,
        /// OIDC token endpoint for the client_credentials grant, e.g.
        /// https://auth.example.com/api/oidc/token. Requires
        /// `--oidc-client-id` and the `KB_OIDC_CLIENT_SECRET` env var.
        #[arg(long)]
        oidc_token_url: Option<String>,
        /// OIDC client id (e.g. kb-bot). Pairs with `--oidc-token-url`.
        #[arg(long)]
        oidc_client_id: Option<String>,
        /// OAuth scope to request. Authelia's bearer-authz scope is the
        /// default.
        #[arg(long, default_value = "authelia.bearer.authz")]
        scope: String,
    },
    /// Fetch a single artifact's metadata, HTML body or plain text via the
    /// daemon.
    Get {
        /// Artifact id or source-relative path/filename.
        id: String,
        #[arg(long)]
        kb: Option<String>,
        /// Output format: json (full metadata), md (metadata one-pager),
        /// html (raw artifact bytes), text (the body as readable plain
        /// text; images and inline SVG become a marker such as
        /// `[figure omitted]`). Default: json.
        #[arg(long, default_value = "json")]
        format: String,
        #[arg(long)]
        daemon: Option<String>,
        /// Skip recording this read into `history` (default: recorded —
        /// `get` is always daemon-served).
        #[arg(long)]
        no_record: bool,
    },
    /// Download an artifact's raw source, or a folder / whole kb as a
    /// `.zip`, via the daemon. Streams to stdout (pipe-friendly) unless
    /// `-o FILE` is given; refuses to write a `.zip` to a terminal.
    Download {
        /// Artifact id or source-relative path/filename. Omit when using
        /// --folder or --all.
        target: Option<String>,
        /// Zip every artifact under this source-relative folder
        /// (descendant-inclusive).
        #[arg(long, conflicts_with_all = ["target", "all"])]
        folder: Option<String>,
        /// Zip every artifact in the kb.
        #[arg(long, conflicts_with_all = ["target", "folder"])]
        all: bool,
        #[arg(long)]
        kb: Option<String>,
        /// Write to this file instead of stdout.
        #[arg(short = 'o', long)]
        out: Option<PathBuf>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Make an ebook (EPUB) of a document, a folder, a reading list
    /// (`--list`) or what is new (`--new 7d`). Without a flag it shows what
    /// the book would hold and makes nothing; `-o` writes the book, `--folio`
    /// sends it to the configured Folio, `--kindle` on to the Kindle too.
    /// Sending again after an edit replaces the book, and `--keep` lets kb do
    /// that by itself. `--sent` lists the books that were sent.
    Ebook(commands::ebook::EbookArgs),
    /// Deterministic corpus graph report: hubs by in-degree,
    /// orphans (never linked AND never opened), dead-edge link-rot, and
    /// dangling/ambiguous wikilinks re-resolved over Markdown sources
    /// (GET /api/kb/{kb}/graph/report, GS-track).
    Graph {
        /// Corpus name (e.g. `research`).
        kb: String,
        /// Hubs-list cap (server clamps to 1..=100).
        #[arg(long, default_value_t = 10)]
        top: usize,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Corpus-health indicators over EXISTING tables: code-ref
    /// path shape, orphan `kb_session` docs, recall-ledger parse failures,
    /// and capture freshness. Targets come from `[kb.<name>.slo]` in
    /// kb.toml; every key is optional, and an unconfigured indicator is
    /// still MEASURED (its status just reads `unknown` for want of
    /// something to judge it against).
    ///
    /// SURFACED, NEVER ENFORCED — nothing changes behaviour on a missed
    /// target, and `status` exits 0 even on a warn (see the module docs for
    /// why this is deliberately not a check command).
    Slo {
        #[command(subcommand)]
        action: SloAction,
    },
    /// Surface zero-hit search queries as a
    /// corpus-gap signal (grouped by normalized text, occurrence
    /// counts). `--scope one` (default) reads this kb's ring
    /// (`--kb` required);
    /// `--scope all` fans out server-side across every kb on the
    /// daemon (invariant #28). `list`/`save`/`rm` close the CLI
    /// parity gap on the daemon-wide `/api/saved-queries` store (the same
    /// store the SPA's saved-query ribbon and the reflection canvas's
    /// "save as scene" chip both write to — a scene IS a saved query,
    /// see `commands::queries` doc comment). Modelled on `AtlasAction::Field`:
    /// the bare zero-hit report has no positional, so `action` is a plain
    /// `Option<_>` living beside it — no `external_subcommand` catch-all
    /// needed.
    // Provenance: W3 C-c
    Queries {
        #[command(subcommand)]
        action: Option<QueriesAction>,
        #[arg(long)]
        kb: Option<String>,
        /// "one" (default, this kb only) | "all" (every kb on the daemon).
        #[arg(long, default_value = "one")]
        scope: String,
        /// The only supported report today — the recent-queries raw
        /// list already exists via the SPA; this flag is required so a
        /// bare `kb queries` doesn't look silently broken.
        #[arg(long = "zero-hit")]
        zero_hit: bool,
        /// Drop groups seen fewer than this many times. Default 1 (no
        /// filter beyond "occurred at least once").
        #[arg(long = "min-count", default_value_t = 1)]
        min_count: u64,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Print outbound link graph for an artifact (uses
    /// /api/kb/{kb}/graph/{id}?depth=N).
    Related {
        /// Artifact id, source-relative path or unique file name.
        id: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long, default_value_t = 1)]
        depth: u32,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// True (embedding-space) nearest neighbors for an artifact
    /// (uses /api/kb/{kb}/atlas/similar/{id}?limit=N). Distinct from
    /// `kb related`'s link graph — this is vector-space cosine similarity.
    Similar {
        /// Artifact id, source-relative path or unique file name.
        id: String,
        #[arg(long)]
        kb: Option<String>,
        /// Neighbor count. Server default 8, capped at 24.
        #[arg(long)]
        limit: Option<u32>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Emit a Claude-prompt-friendly markdown manifest of every
    /// kb subcommand (synopsis + description + example). Drop into a
    /// system prompt to teach Claude how to drive kb. `--core` prints the
    /// short (8 KB or less) manifest of the ten core verbs instead.
    Tools {
        /// Only the core verbs (daemon, add, search, read, remember, recall,
        /// why, recollect, comments, slate) — sized for an instruction file.
        #[arg(long)]
        core: bool,
    },
    /// Check a file against the versioned protocol registry (`schemas/`):
    /// kb-comments review sidecars, kb-list headers, slate ledgers,
    /// kb-proposal files, kb-recall markers and kb-code's wire documents.
    /// Pure offline file check - no daemon, never edits the file. The schema
    /// is auto-detected from the file; exit 0 = conforms, 1 = does not (JSON
    /// pointers listed), 2 = unknown or undetectable schema / unreadable file.
    Validate {
        /// File to check (`-` reads stdin). Not needed with `--list`.
        file: Option<PathBuf>,
        /// Contract id (e.g. `kb-comments/2`) instead of auto-detection; a
        /// value ending in `.json` is read as your own JSON Schema file.
        #[arg(long)]
        schema: Option<String>,
        /// List the registered contracts and exit.
        #[arg(long)]
        list: bool,
        /// Machine-readable result on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Check a kb's source folder for broken structure: dead relative links,
    /// links to files the kb does not index, HTML artifacts missing
    /// `kb-category` / `kb-tags`, duplicate element ids. Deterministic and
    /// offline: reads kb.toml and the files, never the daemon (per-file
    /// `kb exclude` state is daemon-held and not seen). Exit 0 clean, 1 findings
    /// above `--max-findings`, 2 usage; `--advisory` never exits 1.
    Lint {
        /// kb to lint (optional when exactly one kb is configured).
        #[arg(long)]
        kb: Option<String>,
        /// Only this folder, relative to the kb's source root.
        #[arg(long)]
        path: Option<PathBuf>,
        /// Only these classes: dead-link, not-indexed, missing-meta,
        /// duplicate-id (comma-separated or repeated). Default: all.
        #[arg(long = "class", value_delimiter = ',')]
        classes: Vec<String>,
        /// Every finding as JSON on stdout.
        #[arg(long)]
        json: bool,
        /// Findings shown per class in the human summary.
        #[arg(long, default_value_t = 10)]
        limit: usize,
        /// Exit 0 while the total is at most N (a ceiling for CI ratchets).
        #[arg(long, value_name = "N", default_value_t = 0)]
        max_findings: usize,
        /// Report only: exit 0 whatever is found.
        #[arg(long)]
        advisory: bool,
        /// Also lint files the kb skips (`skip_patterns`).
        #[arg(long)]
        include_skipped: bool,
    },
    /// Reader links: issue, list, set and revoke the tokens behind the
    /// `[reader]` surface (an e-ink-friendly view of an allowlist of
    /// corpora; read-only unless a token is granted comments or reads as a
    /// user). Offline: edits the token directory named by `[reader] tokens_dir`, no daemon
    /// call. The token is shown once at issue.
    Reader {
        #[command(subcommand)]
        action: ReaderCmd,
    },
    /// Guest keys: issue, list and revoke the tokens behind the `[guest]`
    /// surface (a third trust boundary: agents that are not yours, reading an
    /// allowlist of corpora over `/g/v1`), and print the connector text for an
    /// agent platform. `issue`, `list`, `revoke` and `connector` are offline:
    /// they edit the token directory named by `[guest] tokens_dir`, no daemon
    /// call. The key is shown once at issue. `status`, `log`, `pause`, `drops`
    /// and `reject` ask the running daemon.
    ///
    /// There is no `resume`, `promote` or `restore` verb and no way to print a
    /// drop's text here: widening access, and reading what a guest wrote, need
    /// the browser session (the Guests page).
    ///
    /// `drops` never prints a drop's title, note, tags or text, and `log`
    /// never prints a guest's query; there is no flag for either.
    Guest {
        #[command(subcommand)]
        action: GuestCmd,
    },
    /// Force the daemon to re-walk a kb's source folder and
    /// re-emit `watch.modify` for every HTML file (bypasses the
    /// content-hash dedup gate via `force=true`). Stored embeddings are
    /// reused unless `--re-embed` is set. Reach for this when the SPA /
    /// popover is missing files — usually inotify dropped events under a
    /// burst and the next reconcile tick hasn't run.
    Reindex {
        /// kb name. Defaults to the only configured kb when there's
        /// just one; required when there's >1.
        #[arg(long)]
        kb: Option<String>,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
        /// Emit JSON instead of the human-readable line.
        #[arg(long)]
        json: bool,
        /// Force a real embed even when the content hash matches.
        /// Sends `re_embed=true`. Omit to reuse stored vectors.
        #[arg(long)]
        re_embed: bool,
        /// Confirm that missing files were deleted on purpose. The daemon
        /// keeps documents when the source folder is empty or more files are
        /// gone at once than are left (`kb status` says so). This run deletes
        /// them with their comments, attachments and reading history. The
        /// source folder itself must exist.
        #[arg(long)]
        accept_deletes: bool,
    },
    /// Per-file index exclusion. An excluded file is
    /// removed from the index via the keep-user-data cascade (comments +
    /// reading history survive) and ignored by every ingest path until
    /// re-included with `--rm` (which reindexes it immediately, comments
    /// re-anchoring from the preserved sidecar). `--list` shows the
    /// current exclusions.
    Exclude {
        /// What to exclude: 12-hex id, source-relative path, or unique
        /// filename suffix. A path-shaped target that matches no indexed
        /// artifact is excluded verbatim (pre-emptive exclusion). Optional
        /// with --list.
        target: Option<String>,
        /// kb name. Defaults to the only configured kb when there's
        /// just one; required when there's >1.
        #[arg(long)]
        kb: Option<String>,
        /// Re-include a previously excluded file (resolved against the
        /// exclusion list, since the index no longer knows it).
        #[arg(long)]
        rm: bool,
        /// List current exclusions instead of mutating.
        #[arg(long)]
        list: bool,
        /// Optional operator note stored with the exclusion ("why").
        #[arg(long)]
        note: Option<String>,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
        /// Emit the raw daemon response JSON.
        #[arg(long)]
        json: bool,
    },
    /// Stop a kb source's ingest (watcher, reconcile walk, and
    /// reindex nudges are all gated) until `kb resume`. Enforced — a paused source genuinely goes stale by design.
    Pause {
        /// kb name. Defaults to the only configured kb when there's
        /// just one; required when there's >1.
        #[arg(long)]
        kb: Option<String>,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
        /// Emit the raw daemon response JSON.
        #[arg(long)]
        json: bool,
    },
    /// Undo `kb pause`; ingest re-enables live (the next
    /// reconcile pass catches anything that changed while paused).
    Resume {
        /// kb name. Defaults to the only configured kb when there's
        /// just one; required when there's >1.
        #[arg(long)]
        kb: Option<String>,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
        /// Emit the raw daemon response JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run lance maintenance on the kb's dataset: merge small
    /// data fragments, rebuild indices, prune old manifest versions.
    /// Reach for this when search latency has crept up after many
    /// reindex cycles (each upsert commits a fragment + manifest, so
    /// thousands of small writes shred the dataset). Synchronous; the
    /// daemon's startup heuristic also covers the common case on
    /// restart.
    Compact {
        /// kb name. Defaults to the only configured kb when there's
        /// just one; required when there's >1.
        #[arg(long)]
        kb: Option<String>,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
        /// Emit the raw daemon response JSON instead of the
        /// human-readable two-line summary.
        #[arg(long)]
        json: bool,
    },
    /// Resolve a 12-hex id, source-relative path, or unique
    /// filename suffix to an artifact id via the daemon's
    /// `/api/kb/{kb}/lookup` endpoint. Prints the id on success; exits
    /// 1 with candidates on ambiguity, exits 2 on no match. Composes
    /// (`kb find atlas.html | xargs kb cat`).
    Find {
        /// What to resolve: 12-hex id, `folder/file.html`, or a unique
        /// basename like `atlas.html`.
        input: String,
        /// kb name. Defaults to the only configured kb when there's
        /// just one; required when there's >1.
        #[arg(long)]
        kb: Option<String>,
        /// Emit the full hit JSON (id, path, source_relative, folder,
        /// title) instead of just the id.
        #[arg(long)]
        json: bool,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Move/rename an artifact (or an indexed folder prefix) without
    /// losing identity-keyed state (comments, lists, history, …).
    /// Resolves `<TARGET>` via lookup; if it names a folder and not an
    /// artifact, renames the folder. Trailing slash on `<TARGET>` forces
    /// folder mode. Ambiguity (artifact AND folder) errors.
    Mv {
        /// Artifact id / source-rel / unique filename, or folder prefix.
        target: String,
        /// New source-relative path (file) or folder prefix (folder mode).
        new_path: String,
        #[arg(long)]
        kb: Option<String>,
        /// Emit the raw daemon JSON response.
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Scaffold an HTML artifact from a template. Substitutes
    /// `{{title}}`, `{{date}}`, `{{slug}}`, and any `--var key=value`
    /// placeholders, writes to `--out` or stdout. `--template` is
    /// either a path (`./templates/idea.html`) or a short name
    /// resolved against `[kb.<name>.templates]` in kb.toml.
    New {
        /// Path to a template HTML file, OR a short name configured
        /// under `[kb.<name>.templates]` in kb.toml.
        #[arg(long)]
        template: String,
        /// Title for the new artifact. Substituted as `{{title}}`;
        /// also slugified into `{{slug}}`.
        #[arg(long)]
        title: String,
        /// Output path. Stdout if absent. Parent directories are
        /// created on demand.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Extra placeholder values, `key=value` form (repeatable).
        /// Unknown keys in the template are left intact; missing keys
        /// emit a stderr note listing them.
        #[arg(long = "var")]
        vars: Vec<String>,
        /// Kb name for template-name lookup against
        /// `[kb.<name>.templates]`. Defaults to the sole configured
        /// kb when there's exactly one.
        #[arg(long)]
        kb: Option<String>,
    },
    /// Generate a self-contained HTML index of a kb's
    /// artifacts, grouped by status/category/severity. Designed to
    /// replace hand-maintained INDEX.md ledgers; output is itself a
    /// kb artifact (carries `<meta name="kb-category"
    /// content="index-page">`).
    IndexPage {
        /// Knowledge base to index.
        #[arg(long)]
        kb: String,
        /// Filter rows by `key=value` (repeatable). Recognised keys:
        /// `kb-category`, `kb-status`, `kb-severity`, `tag`,
        /// `longread`. Multiple filters AND together.
        #[arg(long = "filter")]
        filters: Vec<String>,
        /// Group rows by `kb-status` (default), `kb-category`, or
        /// `kb-severity`. Rows whose value is unset fall into the
        /// "(unset)" bucket.
        #[arg(long = "group-by", default_value = "kb-status")]
        group_by: String,
        /// Output path. Stdout if absent. Parent directories are
        /// created on demand.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Optional template HTML. Supports `{{title}}`,
        /// `{{generated_at}}`, `{{group_by}}`, `{{kb}}`, and
        /// `{{groups}}` (the rendered body). Without a template, kb
        /// emits a built-in styled shell.
        #[arg(long)]
        template: Option<PathBuf>,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
        /// Max rows to fetch from `/api/kb/{kb}/docs`. Defaults to
        /// 500 — bump for very large corpora.
        #[arg(long, default_value_t = 500)]
        limit: u32,
        /// Override the auto-derived page title.
        #[arg(long)]
        title: Option<String>,
    },
    /// Wipe a kb's index state (Lance + SQLite) so the next
    /// daemon start reindexes from scratch. Preserves `.review/`
    /// comments by default; pass `--all` to drop them too. Refuses
    /// to run when it sees the daemon up unless `--force` is given.
    Reset {
        /// Knowledge base to reset.
        #[arg(long)]
        kb: String,
        /// Skip the interactive confirmation prompt.
        #[arg(long)]
        yes: bool,
        /// Also delete `.review/` (user-authored comments), their
        /// attachments and queued memory proposals.
        #[arg(long)]
        all: bool,
        /// Override the running-daemon safety check.
        #[arg(long)]
        force: bool,
    },
    /// Generate a directory of synthetic HTML artifacts for
    /// stress-testing the daemon at scale. Output is
    /// a corpus-shaped tree (changelog/, ideas/, incidents/, ...) the
    /// indexer can ingest as-is. Determinism: identical `--seed`
    /// values produce byte-identical corpora.
    Synth {
        /// Number of HTML files to generate.
        #[arg(long, default_value_t = 1000)]
        docs: u32,
        /// Output directory. Created if missing. Must be empty or absent
        /// to keep the output deterministic.
        #[arg(long)]
        out: PathBuf,
        /// RNG seed. Same seed = byte-identical corpus.
        #[arg(long, default_value_t = 0x5e7d)]
        seed: u64,
    },
    /// Retrieval-quality bake-off across embedding models.
    /// Scaffolds query sets, discovers candidate-relevant artifact ids,
    /// and drives the daemon to compute Recall@k / MRR / nDCG
    /// per (corpus, model, mode). One subcommand per stage.
    Bench {
        #[command(subcommand)]
        action: BenchAction,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum ReaderCmd {
    /// Mint a token and print its link ONCE (only the hash is stored).
    Issue {
        /// A name for the device or person, shown by `list` and in the log.
        #[arg(long)]
        label: String,
        /// Corpora this token may read (comma-separated or repeated). Each
        /// must be in `[reader] corpora`.
        #[arg(long = "kb", value_delimiter = ',', required = true)]
        kbs: Vec<String>,
        /// Lifetime: `90d`, `12w` or a bare number of days. Default
        /// `[reader] default_expiry_days` (90); never above 365.
        #[arg(long)]
        expires: Option<String>,
        /// Token directory (default: `[reader] tokens_dir`, else the state dir).
        #[arg(long)]
        tokens_dir: Option<PathBuf>,
        /// Print the result as JSON (the token is in it).
        #[arg(long)]
        json: bool,
        /// Let this link read and add comments and replies (only in corpora
        /// listed in `[reader] comment_corpora`). Off by default.
        #[arg(long)]
        comments: bool,
        /// Let this link show and change what USER has read (USER must be in
        /// `[reader] reading_users`). Anyone holding the link sees it. Off by
        /// default.
        #[arg(long, value_name = "USER")]
        reads_as: Option<String>,
    },
    /// List tokens (id, label, state, expiry, comments, reads as, corpora).
    /// Never shows a secret.
    List {
        #[arg(long)]
        tokens_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Change the grants of an issued token without re-issuing it.
    #[command(group(clap::ArgGroup::new("grant").required(true).multiple(true)))]
    Set {
        /// The id shown by `kb reader list` (or a unique prefix).
        id: String,
        /// Switch the comments grant `on` or `off`.
        #[arg(long, value_parser = ["on", "off"], group = "grant")]
        comments: Option<String>,
        /// Let the link show and change what USER has read (USER must be in
        /// `[reader] reading_users`), or `off`.
        #[arg(long, value_name = "USER|off", group = "grant")]
        reads_as: Option<String>,
        #[arg(long)]
        tokens_dir: Option<PathBuf>,
    },
    /// Revoke a token by id (or a unique id prefix).
    Revoke {
        /// The id shown by `kb reader list`.
        id: String,
        #[arg(long)]
        tokens_dir: Option<PathBuf>,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum GuestCmd {
    /// Mint a guest key and print it ONCE (only the hash is stored).
    Issue {
        /// A name for the agent or platform, shown by `list` and in the log.
        #[arg(long)]
        label: String,
        /// Corpora this key may read (comma-separated or repeated). Each must
        /// be in `[guest] corpora`. A memory-scope, session or terminal-files
        /// corpus is always refused; the `/capture` destination is refused
        /// unless `[guest] acknowledge_capture_corpora` lists it.
        #[arg(long = "kb", value_delimiter = ',', required = true)]
        kbs: Vec<String>,
        /// Let this key file drops (needs `[guest] drops = true`). Off by default.
        #[arg(long)]
        drop: bool,
        /// Let this key follow the sessions in progress under the projects in
        /// `[guest] session_roots` (needs at least one root). Off by default.
        #[arg(long)]
        sessions: bool,
        /// Lifetime: `30d`, `4w` or a bare number of days. Default
        /// `[guest] default_expiry_days`; never above `[guest] max_expiry_days`
        /// (hard limit 90).
        #[arg(long)]
        expires: Option<String>,
        /// Token directory (default: `[guest] tokens_dir`, else the state dir).
        /// Never the reader's token directory.
        #[arg(long)]
        tokens_dir: Option<PathBuf>,
        /// Print the result as JSON (the key is in it).
        #[arg(long)]
        json: bool,
    },
    /// List keys (id, label, state, expiry, drop, corpora). Never shows a
    /// secret.
    List {
        #[arg(long)]
        tokens_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Revoke a key by id (or a unique id prefix).
    Revoke {
        /// The id shown by `kb guest list`.
        id: String,
        #[arg(long)]
        tokens_dir: Option<PathBuf>,
    },
    /// Print the provider documentation to paste into an agent platform. It
    /// never contains a key.
    Connector {
        /// Base URL of the guest Host (default `https://<[guest] hostname>`).
        #[arg(long)]
        url: Option<String>,
    },
    /// What the guest surface is doing: the Host, the ceiling, each key (what
    /// it can reach, its last call, the last 24 hours, its allowances, whether
    /// it is paused) and any warning. Asks the daemon. Exit 0 serving or off,
    /// 1 configured but not serving (or the daemon is unreachable).
    Status {
        /// Print the daemon's JSON verbatim (`{"state":"off"}` when the
        /// surface is off).
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// What guests did, newest first: their calls, or with `--acts` the
    /// decisions (pauses, drops, key changes). Never prints a guest's query
    /// (a search row says how long it was); this command never asks the
    /// daemon for it, and there is no flag for it: that text is written by an
    /// outside agent, so read it on the Guests page. With `--json`, the
    /// daemon's answer is printed with every `q` field removed.
    Log {
        /// Show the decisions instead of the calls.
        #[arg(long)]
        acts: bool,
        /// Only this key (the 8-character id `kb guest list` shows).
        #[arg(long)]
        grant: Option<String>,
        /// Only this verb (`search`, `read`, `list`, ...; with `--acts`, the
        /// kind of decision, e.g. `paused`).
        #[arg(long)]
        verb: Option<String>,
        /// Only calls with this status class: 2, 3, 4 or 5 (not with `--acts`).
        #[arg(long)]
        status: Option<String>,
        /// Rows per page (1 to 200, default 50).
        #[arg(long)]
        limit: Option<u64>,
        /// Rows older than this sequence number (the next-page command the
        /// previous page printed).
        #[arg(long)]
        before: Option<u64>,
        /// Print the daemon's JSON with every `q` field removed.
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Stop new calls from one key (or from every key) now. Nothing already
    /// read is recalled. Resuming is not a CLI verb: do it on the Guests page.
    /// Exit 0 paused or already paused, 1 refused or unreachable, 2 usage or
    /// unknown key.
    Pause {
        /// The key's id (8 characters, from `kb guest list`).
        #[arg(conflicts_with = "all", required_unless_present = "all")]
        id: Option<String>,
        /// Pause every key.
        #[arg(long)]
        all: bool,
        /// One line saying why; kept in the decisions log.
        #[arg(long)]
        reason: Option<String>,
        /// Print the daemon's JSON verbatim.
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// What guests filed, newest first: one line per drop (id, key, time,
    /// size, state; where a promoted one went; the operator's reason on a
    /// rejected one; a pending drop of a dead key says so). A drop's title,
    /// note, tags and text are never printed and never asked for (that text
    /// was written by an outside agent): read and promote on the Guests page.
    /// There is no flag for it. With `--json`, the daemon's answer is printed
    /// with those four keys removed. Exit 0, 1 refused or unreachable, 2 a bad
    /// filter.
    Drops {
        /// Which drops: `pending` (default), `promoted`, `rejected` or
        /// `withdrawn`.
        #[arg(
            long,
            default_value = "pending",
            value_parser = ["pending", "promoted", "rejected", "withdrawn"]
        )]
        state: String,
        /// Only this key (the 8-character id `kb guest list` shows).
        #[arg(long)]
        grant: Option<String>,
        /// Drops per page (1 to 100, default 50).
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=100))]
        limit: Option<u64>,
        /// Continue from this cursor (the next-page command the previous page
        /// printed).
        #[arg(long)]
        before: Option<String>,
        /// Print the daemon's JSON with title, note, tags and body removed.
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Reject a pending drop. The agent can read the reason; restore it on the
    /// Guests page until its text is deleted (30 days). Exit 0 rejected, 1
    /// refused (not pending, or an unfinished promote left its text in a
    /// corpus) or unreachable, 2 usage or an unknown drop.
    Reject {
        /// The drop's id (`d-` and 8 characters, from `kb guest drops`).
        id: String,
        /// One line saying why; the guest can read it.
        #[arg(long)]
        reason: Option<String>,
        /// Print the daemon's JSON verbatim.
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum DaemonAction {
    /// Stop the daemon that holds the lock on
    /// `<XDG_STATE_HOME>/kb/<daemon-name>/kb-daemon.pid`: sends SIGTERM
    /// to the pid recorded there and waits up to 10 s for the lock to
    /// free. Exits non-zero if there is no pid file, no daemon holds the
    /// lock (stale: nothing is signalled), or the daemon doesn't exit in
    /// time.
    Stop,
    /// Pokes the daemon's HTTP API and prints a green/yellow/red
    /// health report. Checks identity reachability, kb configuration,
    /// open errors per kb, stats responsiveness, the embedder/semantic
    /// path (one tiny semantic search per kb — catches a wedged or
    /// missing onnxruntime), and the event bus. Exits 0 if HEALTHY,
    /// 1 if any check failed.
    // Provenance: P5
    Doctor {
        /// Daemon endpoint to check. Defaults to http://127.0.0.1:4000.
        #[arg(long)]
        endpoint: Option<String>,
        /// Emit a single JSON object instead of human-readable output.
        #[arg(long)]
        json: bool,
        /// 4: continuously re-run the checks every N seconds, clearing
        /// the screen between renders. Ctrl+C to exit. Ignored when
        /// --json is set (scripted callers want one-shot output).
        #[arg(long, value_name = "SECS")]
        watch: Option<u64>,
    },
    /// Read or set the daemon's FILE log level (the ndjson layer's
    /// EnvFilter) at runtime via GET/PUT /api/log-level. No FILTER reads
    /// the current one; with FILTER (`debug`, `info,kb_core=debug`, …)
    /// the flip is live — no restart. The stderr layer (RUST_LOG) is
    /// untouched; the boot default comes from KB_LOG_FILE_LEVEL.
    // Provenance: L2
    LogLevel {
        /// EnvFilter directives to set (omit to read the current filter).
        filter: Option<String>,
        /// Daemon endpoint. Defaults to http://127.0.0.1:4000.
        #[arg(long)]
        endpoint: Option<String>,
        /// Emit the raw JSON response.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum ConfigAction {
    /// Print the resolved config path + the parsed config as TOML.
    Show,
    /// Validate the config; exits non-zero on hard errors (bad addr /
    /// trusted-proxy IP, uncompilable redaction regex, zero rate-limit).
    /// Warnings (missing kb dir, unknown model) don't fail.
    Validate,
    /// Open `$VISUAL`/`$EDITOR` on the config file, then validate it.
    /// Applies after a daemon restart (or use the web Config tab).
    Edit,
}

#[derive(Subcommand, Debug, Clone)]
enum TokenAction {
    /// Generate a new token. Refuses to overwrite an existing file
    /// (use `kb token rotate` for that). Writes mode 0600.
    Generate,
    /// Overwrite the existing token (or create if absent). Daemon
    /// picks up the new value on next restart.
    Rotate,
    /// Print the token. Default to stderr; --print echoes to stdout
    /// for shell capture (TOKEN=$(kb token show --print)).
    Show {
        #[arg(long)]
        print: bool,
    },
    /// Print the resolved file path (XDG_CONFIG_HOME/kb/token).
    Path,
    /// Issue a per-user registry token (`<config>/tokens`). Prints the
    /// plaintext once; store is `user:sha256:<hex>`. Restart the daemon
    /// to load. Refuses a duplicate user unless `--force`.
    Issue {
        /// Lowercase-valid username (`^[a-z0-9._@-]{1,64}$`).
        user: String,
        /// Replace an existing registry line for this user.
        #[arg(long)]
        force: bool,
    },
    /// Revoke every registry line for a user. Atomic rewrite; reports
    /// how many lines were removed. Restart the daemon to drop it.
    Revoke {
        /// Username whose registry line(s) to remove.
        user: String,
    },
}

/// `kb share` args. The optional positional + optional subcommand give
/// `kb share <target>` (deploy), `kb share list`, and `kb share revoke
/// <name>` over one verb (clap's default-subcommand pattern).
#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub(crate) struct ShareArgs {
    /// Source-relative file or folder to publish. Omit when using a
    /// `list` / `revoke` subcommand.
    target: Option<String>,
    /// kb name (optional when only one kb is configured).
    #[arg(long)]
    kb: Option<String>,
    /// Static host: `cloudflare-pages` (default, gateable) or
    /// `github-pages` (public-only).
    #[arg(long, default_value = "cloudflare-pages")]
    host: String,
    /// Access gate rule, repeatable: email:DOMAIN | email:a@x,b@y |
    /// google | github. Cloudflare only.
    #[arg(long)]
    gate: Vec<String>,
    /// Publish ungated (world-readable, secret-URL only).
    #[arg(long)]
    public: bool,
    /// Cross-artifact link handling: `warn` (default) or `absolute`.
    #[arg(long, default_value = "warn")]
    links: String,
    /// Re-deploy to the same recorded deployment for this target.
    #[arg(long)]
    update: bool,
    /// Opt OUT of the export scrub (LEAKS the generation prompt — loud).
    #[arg(long)]
    no_scrub: bool,
    /// Y-track — also publish each artifact's comment thread + attachments
    /// into the static site. PUBLISHES otherwise-private review state.
    #[arg(long = "with-comments")]
    with_comments: bool,
    /// Open the resulting URL in a browser.
    #[arg(long)]
    open: bool,
    /// Write a self-contained OFFLINE bundle to PATH instead of publishing to a
    /// host. A `PATH` ending in `.zip` writes the zip; any other PATH is treated
    /// as a directory the bundle is extracted into. In-share cross-artifact
    /// links are relativized; `--host`/`--gate`/`--public`/`--update` are ignored.
    /// Required with `--list`.
    #[arg(long, value_name = "PATH")]
    local: Option<PathBuf>,
    /// Export a whole reading list as the offline bundle (ordered entries +
    /// generated TOC). Mutually exclusive with a path `target`. Requires
    /// `--local`. Address by `l_…` id or case-insensitive unique title.
    /// With `--list`, `--host`/`--gate`/`--public`/`--update` are ignored
    /// (same documented-ignore precedent as `--local`).
    #[arg(long = "list", value_name = "ID_OR_TITLE", conflicts_with = "page")]
    list: Option<String>,
    /// Write a single UNCOMPRESSED page to PATH in its native format — a
    /// scrubbed, self-contained `.html`, or the raw `.md` SOURCE for a Markdown
    /// artifact. One file only (no asset closure / zip); mutually exclusive
    /// with `--local`. `--host`/`--gate`/`--public`/`--update`/`--links` are
    /// ignored.
    #[arg(long, value_name = "PATH", conflicts_with = "local")]
    page: Option<PathBuf>,
    /// Emit the raw JSON response instead of a status line.
    #[arg(long)]
    json: bool,
    #[arg(long)]
    daemon: Option<String>,
    #[command(subcommand)]
    action: Option<ShareAction>,
}

#[derive(Subcommand, Debug)]
enum ShareAction {
    /// List active shares recorded for this kb.
    List {
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Revoke a share: tear down the host objects + drop the registry row.
    Revoke {
        /// The share name (from `kb share list`).
        name: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum ListAction {
    /// Create a reading list.
    Create {
        title: String,
        #[arg(long)]
        description: Option<String>,
        /// Pin to the top of the index.
        #[arg(long)]
        pin: bool,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// List reading lists across every kb (or one with `--kb`).
    Ls {
        #[arg(long)]
        kb: Option<String>,
        /// Include archived lists.
        #[arg(long)]
        archived: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Show one list: ordered entries with read state + time estimates.
    Show {
        /// List: `l_…` id or unique title (case-insensitive).
        list: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Add an artifact (or a §section of it) to a list.
    Add {
        list: String,
        /// Artifact: 12-hex id, source-relative path, or unique filename.
        target: String,
        /// Target a section (heading id) instead of the whole artifact.
        #[arg(long)]
        section: Option<String>,
        #[arg(long)]
        note: Option<String>,
        /// Insert before this entry (`le_…` id or 1-based index).
        #[arg(long, conflicts_with = "after")]
        before: Option<String>,
        /// Insert after this entry (`le_…` id or 1-based index).
        #[arg(long)]
        after: Option<String>,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Remove an entry from a list.
    Rm {
        list: String,
        /// Entry: `le_…` id or 1-based index.
        entry: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Edit an entry: note, §section anchor, or the manual read override.
    Update {
        list: String,
        /// Entry: `le_…` id or 1-based index.
        entry: String,
        #[arg(long)]
        note: Option<String>,
        #[arg(long, conflicts_with = "note")]
        clear_note: bool,
        /// Re-anchor onto this heading id (clears any stale flag).
        #[arg(long)]
        section: Option<String>,
        /// Drop the anchor (back to whole-artifact).
        #[arg(long, conflicts_with = "section")]
        clear_section: bool,
        /// Override the derived state as read.
        #[arg(long, conflicts_with_all = ["unread", "clear_read"])]
        read: bool,
        /// Override the derived state as unread.
        #[arg(long, conflicts_with = "clear_read")]
        unread: bool,
        /// Drop the override (back to the derived state).
        #[arg(long)]
        clear_read: bool,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Reorder an entry within its list.
    Move {
        list: String,
        /// Entry: `le_…` id or 1-based index.
        entry: String,
        /// Place before this entry (`le_…` id or 1-based index).
        #[arg(long, conflicts_with_all = ["after", "to"])]
        before: Option<String>,
        /// Place after this entry (`le_…` id or 1-based index).
        #[arg(long, conflicts_with = "to")]
        after: Option<String>,
        /// Move to this 1-based position.
        #[arg(long)]
        to: Option<usize>,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Rename a list.
    Rename {
        list: String,
        new_title: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Edit list metadata: description, pin, archive.
    Edit {
        list: String,
        #[arg(long)]
        description: Option<String>,
        #[arg(long, conflicts_with = "description")]
        clear_description: bool,
        #[arg(long, conflicts_with = "unpin")]
        pin: bool,
        #[arg(long)]
        unpin: bool,
        #[arg(long, conflicts_with = "unarchive")]
        archive: bool,
        #[arg(long)]
        unarchive: bool,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Delete a list and all its entries. Requires `--yes`.
    Delete {
        list: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Remove tombstoned entries (artifacts no longer in the index).
    /// Without `--yes`, lists what would be removed and exits.
    Prune {
        /// List: `l_…` id or unique title (case-insensitive).
        list: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Point a stale entry at a new §section (heading id).
    Reanchor {
        list: String,
        /// Entry: `le_…` id or 1-based index.
        entry: String,
        #[arg(long)]
        section: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Import a kb-list/1 document (Markdown or JSON; `-` = stdin).
    /// Targeting: `--into` > the doc's round-trip list_id > create a
    /// fresh list named by the document title.
    Import {
        /// File path, or `-` for stdin.
        file: String,
        /// Import into an existing list (id or title).
        #[arg(long)]
        into: Option<String>,
        /// `replace` (default — true round-trip) or `append`.
        #[arg(long, default_value = "replace")]
        mode: String,
        /// `md` | `json`; default by extension (stdin → md).
        #[arg(long)]
        format: Option<String>,
        /// Parse + report the plan without writing anything.
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Export a list as a kb-list/1 document (stdout unless `-o`).
    Export {
        list: String,
        /// `md` (default) | `json`.
        #[arg(long)]
        format: Option<String>,
        /// Write to a file instead of stdout.
        #[arg(short, long)]
        out: Option<String>,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
}

/// `kb board <list> [--kb] [--json]` has no subcommand keyword for its
/// default (show) action, but `set` is a named one — the same shape
/// `cargo <plugin>` uses. `#[command(external_subcommand)]` on the tuple
/// variant catches any first token that isn't literally `set` (so
/// `<list>` is never mistaken for an unknown subcommand) and hands the
/// raw tokens to `commands::board::parse_show_args` for manual `--kb`/
/// `--json` parsing — clap's typed per-field parsing doesn't reach a
/// catch-all variant's `Vec<String>`.
#[derive(Subcommand, Debug, Clone)]
enum BoardAction {
    /// Replace the board's canvas wholesale (geometry only — never
    /// touches list membership/order). `--file -` reads the JSON Canvas
    /// document from stdin.
    Set {
        list: String,
        #[arg(long)]
        file: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    #[command(external_subcommand)]
    Show(Vec<String>),
}

/// `kb atlas field [--kb] [--json]` (the bare/show form) lives on the
/// `AtlasAction::Field` variant itself — see its doc comment for why
/// `action` here is a plain `Option<_>` rather than `BoardAction`'s
/// `external_subcommand` catch-all.
#[derive(Subcommand, Debug, Clone)]
enum AtlasFieldAction {
    /// Replace the operator field wholesale from a file/stdin. `--file -`
    /// reads the JSON Canvas document from stdin.
    Set {
        #[arg(long)]
        file: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Diff — the top-N most-disagreeing artifacts between the machine
    /// layout and the operator field (`GET .../atlas/field/disagreement`).
    Diff {
        #[arg(long)]
        kb: Option<String>,
        /// How many rows to print. Default 20.
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
}

/// `kb queries list|save|rm` — daemon-wide saved-query store
/// (`/api/saved-queries`). Distinct from the bare `kb queries
/// --zero-hit` report on the parent `Cmd::Queries` variant, which reads a
/// different in-memory ring; these subcommands are the CLI's other half of
/// the SPA's saved-query ribbon (and the reflection canvas's
/// "save as scene" chip — a scene is nothing but a name plus a stored
/// `path`/`search`, so it rides this same store rather than inventing a
/// fourth one).
#[derive(Subcommand, Debug, Clone)]
enum QueriesAction {
    /// List every saved query on the daemon (name, path, search, saved_at).
    List {
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Save (or overwrite by case-insensitive name) a query. `--path`
    /// defaults to `/` (the gallery route) since that's the common case —
    /// a saved *search* against the default view.
    Save {
        name: String,
        /// `location.search`, including the leading `?` (e.g.
        /// `?q=foo&kb=x`). Defaults to empty (no filter).
        #[arg(long, default_value = "")]
        search: String,
        /// `location.pathname` this query restores to.
        #[arg(long, default_value = "/")]
        path: String,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Delete a saved query by name (case-insensitive). Idempotent —
    /// succeeds even if the name isn't there.
    Rm {
        name: String,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

/// `kb links` verbs. Read the queue, then apply one row at a time;
/// there is deliberately no "apply all" (a suggestion is a claim, and a
/// human decides which claims become edges).
// Provenance: CT-F3
#[derive(Subcommand, Debug, Clone)]
enum LinksAction {
    /// List unlinked mentions: docs whose prose names another artifact with
    /// no link edge to show for it. Derived per request — nothing stored,
    /// nothing rewritten.
    Suggest {
        #[arg(long)]
        kb: Option<String>,
        /// Queue size (server clamps to 1..=200; default 50).
        #[arg(long)]
        limit: Option<u32>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Author one suggested wikilink into `<SRC>`'s Markdown source.
    /// Refuses loudly (tree untouched) when the source is HTML or a memory
    /// body, when the mention is already linked, or when the text moved.
    Apply {
        /// Mentioning doc (the file that gets edited): 12-hex id,
        /// source-relative path, or unique filename.
        src: String,
        /// Mentioned doc (the link destination), same grammar.
        dst: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum NotesAction {
    /// List notes across every kb (or one with `--kb`), newest-first.
    List {
        #[arg(long)]
        kb: Option<String>,
        /// Descendant-inclusive folder filter.
        #[arg(long)]
        folder: Option<String>,
        /// Exact-match kb-status filter (active|done|archived|…).
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Show one note's body + checklist + comment count.
    Show {
        /// Note: 12-hex id, source-relative path, or unique filename.
        target: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Create a note (or the scope's canonical notepad with `--notepad`).
    New {
        #[arg(long)]
        kb: Option<String>,
        /// Scope folder ("" / omitted = kb root).
        #[arg(long)]
        folder: Option<String>,
        #[arg(long)]
        title: Option<String>,
        /// Inline Markdown body (use `--stdin` to read it from stdin).
        /// `allow_hyphen_values` so a todo body like `- [ ] task` (leading
        /// `-`) isn't mistaken for a flag.
        #[arg(long, conflicts_with = "stdin", allow_hyphen_values = true)]
        body: Option<String>,
        #[arg(long)]
        stdin: bool,
        /// Repeatable tag(s).
        #[arg(long = "tag")]
        tags: Vec<String>,
        #[arg(long)]
        status: Option<String>,
        /// Write/return the scope's canonical `_notepad.md`.
        #[arg(long)]
        notepad: bool,
        /// Opt out of auto-stamping `kb-session` from the current
        /// Claude Code session marker (`~/.cache/kb/current-session`,
        /// written by the SessionStart / UserPromptSubmit hooks). Skips the
        /// marker-file read entirely, mirroring `kb remember --no-session`.
        // Provenance: CT-A4
        #[arg(long)]
        no_session: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Edit a note's title / body / status / tags.
    Edit {
        target: String,
        #[arg(long)]
        title: Option<String>,
        /// `allow_hyphen_values` so a todo body (leading `-`) isn't mistaken
        /// for a flag — same as `new --body`.
        #[arg(long, conflicts_with = "stdin", allow_hyphen_values = true)]
        body: Option<String>,
        #[arg(long)]
        stdin: bool,
        #[arg(long)]
        status: Option<String>,
        #[arg(long = "tag")]
        tags: Vec<String>,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Check (tick) the Nth checklist item (0-based, document order).
    Check {
        target: String,
        #[arg(long)]
        item: usize,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Uncheck the Nth checklist item.
    Uncheck {
        target: String,
        #[arg(long)]
        item: usize,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Append a new unchecked task line to a note.
    Append {
        target: String,
        /// `allow_hyphen_values` so task text starting with `-` is accepted.
        #[arg(long, allow_hyphen_values = true)]
        item: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Mark a note done (sets `kb-status: done`).
    Done {
        target: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Archive a note (sets `kb-status: archived`).
    Archive {
        target: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Delete a note (requires `--yes`).
    Rm {
        target: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Show a note's wikilinks: outgoing `[[…]]` (resolved + dangling) and
    /// backlinks (what links here). The connective-tissue view.
    Links {
        /// Note: 12-hex id, source-relative path, or unique filename.
        target: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum SessionsAction {
    /// Build a session capture artifact from a transcript file — the Rust
    /// engine `kb-capture.sh` shells out to. Resolves each detected
    /// git commit sha (one `git show -s` for all of them) against the session's
    /// recorded cwd before writing, something the bash heredoc fallback
    /// can't do. Filesystem-only: never talks to the daemon (the watcher
    /// indexes the written file like any other artifact). Distinct from the
    /// daemon-facing `kb capture` quick-capture verb.
    Capture {
        /// Path to the raw JSONL transcript (Claude Code's own
        /// `transcript_path`). Required unless `--replay-spool`.
        #[arg(long, required_unless_present = "replay_spool")]
        transcript: Option<PathBuf>,
        /// Push every transcript the capture hooks spooled (a
        /// private dir outside every corpus, written when a capture failed)
        /// through the normal scrubbed capture path, deleting each on success.
        /// A failed item stays spooled for the next run. Exit non-zero when
        /// any item could not be replayed.
        // Provenance: v0.44 X6
        #[arg(long = "replay-spool", conflicts_with_all = ["transcript", "session_id", "cwd"])]
        replay_spool: bool,
        /// The hook's own `.session_id` — used ONLY when the transcript
        /// carries no `sessionId` of its own (the JSONL field is ground
        /// truth, invariant #11).
        #[arg(long = "session-id")]
        session_id: Option<String>,
        /// Working directory to resolve detected commits against. Defaults
        /// to the transcript's own modal `cwd`.
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Target sessions-corpus source dir. Defaults to
        /// `$KB_SESSIONS_DIR` (the same env var `kb-capture.sh` uses).
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        json: bool,
        /// Capture a transcript over
        /// `kb_core::sessions::CAPTURE_MAX_TRANSCRIPT_BYTES` anyway (2026-
        /// 08-21 ci-host incident: RAW transcripts entering capture whole are
        /// refused past this cap by default, never truncated — the
        /// main-transcript `<pre>` is a byte-identical `claude -r` resume
        /// contract).
        #[arg(long)]
        allow_oversized: bool,
        /// UTC `YYYYMMDDTHHMMSSZ` to use as the filename timestamp of a NEW
        /// capture (a harness adapter passes the session's true start time;
        /// `started_at` derives from the filename). Ignored when an existing
        /// capture of the session is reused - its name is never changed.
        // Provenance: v0.45 N4
        #[arg(long, conflicts_with = "replay_spool")]
        stamp: Option<String>,
    },
    /// Secrets-only scrub filter: JSONL on stdin, redacted JSONL on stdout
    /// (the same floor `kb sessions capture` applies). The codex/opencode
    /// capture adapters pipe their translated transcript through this before
    /// embedding it. Filesystem/stdio only.
    Scrub,
    /// Plan segmented capture of a long omp session: stream
    /// the source JSONL once, resolve its leaf chain with the adapter's own
    /// TRANSLATE rules, and cut the chain into ordered parts at legal user
    /// boundaries (16 MiB raw target). Prints a `segment-plan/1` JSON
    /// document, or with `--emit N` the raw lines of part N. Filesystem
    /// only; nothing emits segments yet.
    // Provenance: v0.46 SEG-B
    SegmentPlan {
        /// The omp session JSONL.
        #[arg(long)]
        source: PathBuf,
        /// Checkpoint file (read, validated, rewritten atomically). Derived
        /// data: deleting it only costs a rebuild.
        #[arg(long)]
        state: PathBuf,
        /// Raw bytes per part. Default 16 MiB, or `$KB_CAPTURE_SEGMENT_BYTES`.
        #[arg(long = "target-bytes")]
        target_bytes: Option<u64>,
        /// Adapter version stamp; a change invalidates the checkpoint.
        #[arg(long = "adapter-ver", default_value = "")]
        adapter_ver: String,
        /// Print the raw source lines of part N (1-based) instead of the plan.
        #[arg(long)]
        emit: Option<usize>,
        /// Add `chain_ids` (the ordered live-chain entry ids) to the plan.
        #[arg(long = "print-chain")]
        print_chain: bool,
        /// Do not write the checkpoint.
        #[arg(long = "no-write")]
        no_write: bool,
        /// Plan over the entries off the leaf chain too (omp): a go-back then
        /// leaves a closed part as it is, and `--emit` names what was left
        /// behind in one line before the part.
        // Provenance: WAYS-LEFT
        #[arg(long = "keep-left")]
        keep_left: bool,
        /// Which harness's transcript shape to plan: `omp` (default) or
        /// `claude` (CAPSEG: byte-contiguous slices of a Claude Code JSONL,
        /// cut only before a human prompt).
        #[arg(long, default_value = "omp")]
        harness: String,
    },
    /// Remove ONE continuation part (`<raw-id>-p<NN>`, NN >= 2) of a segmented
    /// omp session from the sessions corpus, after verifying the file really
    /// is that part (its embedded `sessionId` and `segmentOf`). The daemon's
    /// own delete cascade clears the index rows when the file leaves; the
    /// adapter never removes corpus files itself. Idempotent. Filesystem-only.
    // Provenance: v0.46 SEG-PR2
    DropPart {
        /// The part's session id, `<segment-of>-p<NN>`.
        #[arg(long = "session-id")]
        session_id: String,
        /// The raw session id the part belongs to.
        #[arg(long = "segment-of")]
        segment_of: String,
        /// Sessions-corpus source dir. Defaults to `$KB_SESSIONS_DIR`.
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Re-scrub captures already on disk (every lane: transcript, structured
    /// digest blocks, sidecar text). Dry run by default — reports per-lane
    /// counts and writes nothing; `--apply` rewrites only the captures that
    /// still carry a secret, atomically. Idempotent.
    Rescrub {
        /// Sessions-corpus source dir. Defaults to `$KB_SESSIONS_DIR`.
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Rewrite affected captures in place (default: report only).
        #[arg(long)]
        apply: bool,
        /// Report only, write nothing — the default, spelled out so a script
        /// can say so. Conflicts with `--apply`.
        #[arg(long = "dry-run", conflicts_with = "apply")]
        dry_run: bool,
        #[arg(long)]
        json: bool,
    },
    /// List captured sessions newest-first.
    List {
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
        /// Cap on rows returned (default 50).
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Restrict to one working directory (full cwd path, as shown
        /// by `kb sessions folders`).
        // Provenance: A1
        #[arg(long)]
        folder: Option<String>,
        /// Restrict to one project: a registered `[projects.*]` id, the
        /// name of a repository (all its working copies), or a raw
        /// project_key (that one folder). Composes (AND) with --folder.
        // Provenance: W4/W3.A
        #[arg(long)]
        project: Option<String>,
        /// Csv over the triage enum (trivial|routine|substantive).
        // Provenance: W4/W3.A/S1
        #[arg(long)]
        substance: Option<String>,
        /// Csv over the closed harness set
        /// (claude|codex|opencode|grok|omp).
        // Provenance: W5/I
        #[arg(long)]
        harness: Option<String>,
        /// The distill-debt queue: newest captures that
        /// committed work (`commit_count > 0`), have no memory stamped to
        /// them and are not trivial. Derived read; /kb-distill --pending
        /// works through it.
        // Provenance: v0.44 F10
        #[arg(long)]
        undistilled: bool,
        /// Only sessions started at or after this bound: unix
        /// seconds, `YYYY-MM-DD` (UTC), or relative `<N>d` / `<N>h`.
        // Provenance: v0.44 F10
        #[arg(long)]
        since: Option<String>,
        /// `logical` keeps only the LAST part of each segmented
        /// session (one row per long session); default shows every part with
        /// its `[part k/N]` chip. Opt-in — nothing is hidden silently.
        // Provenance: V0045/seg1
        #[arg(long)]
        collapse: Option<String>,
    },
    /// Recall-hook coverage per harness over a trailing window:
    /// user turns vs turns where a memory injection landed vs serves that
    /// never landed. A health read (a floor, not a target); never scored.
    // Provenance: v0.44 F10
    Coverage {
        /// Trailing window in days (default 7).
        #[arg(long)]
        days: Option<u32>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Close a session's slate distill ask (`Distill session
    /// <sid>?`, ref `session:<sid>`) once it has been handled. Idempotent:
    /// no open ask is a no-op, never an error.
    // Provenance: v0.44 F10
    Distilled {
        /// The session id the distill ask is about.
        session_id: String,
        /// The `done` line: what settled it (memory ids, or
        /// "nothing durable").
        #[arg(long, default_value = "distilled")]
        note: String,
        /// Slate slug; default = the slate of the session's own cwd.
        #[arg(long)]
        slate: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// List the folders (working directories) sessions ran in, with counts.
    Folders {
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Top research queries per project folder (or overall).
    // Provenance: R9
    Rollup {
        #[arg(long)]
        folder: Option<String>,
        /// Restrict to one project: a registered id, the name of a
        /// repository, or a raw project_key.
        // Provenance: W4/W3.A
        #[arg(long)]
        project: Option<String>,
        /// Csv over the triage enum (trivial|routine|substantive).
        // Provenance: L1/F1
        #[arg(long)]
        substance: Option<String>,
        #[arg(long, default_value_t = 5)]
        limit: u32,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// The activity funnel: searched → opened → edited → committed → commented.
    // Provenance: R9
    Funnel {
        #[arg(long)]
        folder: Option<String>,
        /// Restrict to one project: a registered id, the name of a
        /// repository, or a raw project_key.
        // Provenance: W4/W3.A
        #[arg(long)]
        project: Option<String>,
        /// Csv over the triage enum (trivial|routine|substantive).
        // Provenance: L1/F1
        #[arg(long)]
        substance: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// The project ledger: sessions/commits/decisions/
    /// research for a project, grouped by UTC day over a trailing window.
    // Provenance: W6 (moonshots M4)
    Ledger {
        /// Restrict to one project: a registered id, the name of a
        /// repository, or a raw project_key.
        /// Absent = every project in the window.
        #[arg(long)]
        project: Option<String>,
        /// Trailing window in UTC calendar days (default 7, max 31).
        #[arg(long)]
        days: Option<u32>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Search sessions by keyword (title / first prompt / folder / the name you gave it).
    Search {
        query: String,
        #[arg(long)]
        folder: Option<String>,
        /// Restrict to one project: a registered id, the name of a
        /// repository, or a raw project_key.
        // Provenance: W4/W3.A
        #[arg(long)]
        project: Option<String>,
        /// Csv over the triage enum (trivial|routine|substantive).
        // Provenance: W4/W3.A/S1
        #[arg(long)]
        substance: Option<String>,
        /// Csv over the closed harness set
        /// (claude|codex|opencode|grok|omp).
        // Provenance: W5/I
        #[arg(long)]
        harness: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Which session(s) touched this artifact, and
    /// how (reverse link, `GET /artifacts/{kb}/{artifact_id}/sessions`).
    // Provenance: cli-grok Proposal 2 #2
    Of {
        /// A 12-hex artifact id, or a source-relative path (fuzzy-resolved).
        target: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// The flat bulk commit↔session feed
    /// (`GET /sessions/commit-map`), previously reachable only as an
    /// internal paging helper for `provenance-report`.
    // Provenance: cli-grok Proposal 2 #3
    CommitMap {
        /// Floor on the owning session's `started_at` (unix seconds).
        #[arg(long)]
        since: Option<i64>,
        #[arg(long, default_value_t = 200)]
        limit: u32,
        #[arg(long, default_value_t = 0)]
        offset: u32,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// The grokclaude job join: every Claude Code session
    /// whose transcript invoked (or IS) this grokclaude job ulid.
    // Provenance: memo R8/ADD-2
    ByJob {
        ulid: String,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// The interpreted terminal transcript reader (windowed by default): header (title/harness/
    /// project/asked/closed/honest metrics) + the last `--tail` turns + an
    /// outcome footer, over the SAME `session-view/1` engine the HTML
    /// renderer and the wire consume (ONE interpretation, three
    /// presenters). The default fetch is windowed server-side
    /// (`?turns=<n>`) — `--full`/`--turn`/`--grep` each fetch the whole
    /// transcript instead, since they need to see turns outside the tail.
    Read {
        /// The session id, or the id or address of a kb terminal it ran
        /// in (`https://kb.example.com/terminals/<id>`): the last active session
        /// of that terminal, the others are listed on stderr.
        session_id: String,
        /// Fetch and render the WHOLE transcript instead of the default
        /// tail window (the default asks the server for only
        /// the last `--tail` turns, not the full session).
        // Provenance: PF-R1
        #[arg(long)]
        full: bool,
        /// The tail window's turn count, both on the wire
        /// (`?turns=<n>`, so the default read no longer over-fetches) and
        /// in the render (default 10). Ignored by `--full`/`--turn`/
        /// `--grep`, which always fetch everything for correctness.
        // Provenance: PF-R1
        #[arg(long)]
        tail: Option<u32>,
        /// An explicit turn ordinal window: `N` or `A..B` (inclusive).
        /// Overrides head/tail windowing.
        #[arg(long)]
        turn: Option<String>,
        /// Filter to turns whose text matches PAT (case-insensitive
        /// substring), ± --context turns either side. Overrides windowing.
        #[arg(long)]
        grep: Option<String>,
        #[arg(long, default_value_t = 0)]
        context: u32,
        /// The decoded transcript JSONL, verbatim (`GET /{sid}/raw`).
        #[arg(long)]
        raw: bool,
        /// Render the LIVE transcript (`[sessions]
        /// live_transcripts_dir`), direct-disk via the shared
        /// `resolve_live_transcript` resolver — zero daemon required. Exits
        /// 2 with an honest hint if the session isn't resolvably live.
        /// Implied by `--follow`.
        // Provenance: W7 (R15/LF-6)
        #[arg(long)]
        live: bool,
        /// `tail -f`: after the one-shot `--live` render,
        /// poll the file (750ms) and print interpreted turns as they
        /// complete; a live-header line refreshes in place on a TTY.
        /// Ctrl-C exits. Implies `--live`.
        // Provenance: W7 (R15/LF-6)
        #[arg(long)]
        follow: bool,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long = "no-color")]
        no_color: bool,
        /// Wrap width for the presenter (default 100 — goldens are pinned
        /// under `--no-color --width 100`).
        #[arg(long)]
        width: Option<usize>,
    },
    /// LSC-1/LSC-2 (`docs/research/kb-live-sessions-cockpit-2026-08.html`
    /// §8) — the live-sessions snapshot: who holds the ball, right now,
    /// grouped into IN PROGRESS / WAITING ON YOU / FINISHED·COLD. Two
    /// sources, one presenter: `--local` reads the Claude Code transcript
    /// tree directly (zero daemon, mirrors `read --live`'s "zero daemon
    /// required" precedent); the default (daemon-backed) mode hits `GET
    /// /api/sessions/live-status` — the merged view of every beat-tracked
    /// session PLUS the Tier-0 degraded layer rebuilt from landed captures.
    /// Both modes render through the exact same filter/sort/print code, so
    /// `--json` output has the same shape either way.
    Status {
        /// Direct-disk snapshot, zero daemon required — LSC-5 fans this out
        /// across EVERY harness (claude/codex/opencode/grok), not just
        /// Claude Code: `kb_core::sessions::live_adapters::scan_all`. Omit
        /// to use the daemon-backed mode instead.
        #[arg(long)]
        local: bool,
        /// Override the Claude Code transcripts root (`--local` only; the
        /// other four harnesses use their real default locations — no
        /// per-harness root flags in this phase). Defaults to `[sessions]
        /// live_transcripts_dir` from `kb.toml` when configured, else
        /// `~/.claude/projects`.
        #[arg(long)]
        root: Option<PathBuf>,
        /// csv over the six-state vocabulary: working, stalled, waiting,
        /// cold, finished, presumed_ended.
        #[arg(long)]
        state: Option<String>,
        /// Restrict to one project (matched against the derived `project`
        /// field: the transcript's `cwd` basename, else the containing
        /// project-slug directory name).
        #[arg(long)]
        project: Option<String>,
        /// Restrict to one harness — csv-free, single value, one of
        /// `kb_core::sessions::HARNESSES` (claude/codex/opencode/grok/
        /// omp; rejected otherwise).
        #[arg(long)]
        harness: Option<String>,
        /// Cap rows PER LANE (both the human table and the `--json` array
        /// are built from the same per-lane-capped rows). Absent =
        /// unlimited.
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long)]
        json: bool,
        #[arg(long = "no-color")]
        no_color: bool,
        /// Daemon URL override for the daemon-backed mode (ignored under
        /// `--local`). Defaults to the usual `kb` daemon-detection ladder.
        #[arg(long)]
        daemon: Option<String>,
    },
    /// One status line for a bar, a prompt or a script: how many sessions wait
    /// for you, how many work, and since when the longest one waits. Exit 0
    /// nobody waits, 3 somebody waits, 1 nobody can say (kb does not answer, or
    /// has just started and cannot know it yet), 2 usage. Never a title, a
    /// question or a path; names of projects and groups only with --projects
    /// and --groups.
    Needs {
        /// Also name the projects where somebody waits, the longest wait first.
        #[arg(long)]
        projects: bool,
        /// Also name the named groups where somebody waits in a kb terminal.
        #[arg(long)]
        groups: bool,
        /// Stay, and print a new line only when something changed. A restart of
        /// kb does not end it.
        #[arg(long)]
        follow: bool,
        /// One line of kb-needs/1 instead of words.
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// The sha→session reverse lookup: which
    /// session(s) recorded a commit matching this full or short sha
    /// (>=7 hex chars).
    // Provenance: kb-code Wave 0 (W0.6)
    ByCommit {
        sha: String,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// The WEDGE INSTRUMENT: classify every commit in
    /// `--repo`'s history (from HEAD) into trailer / recorded / pre-capture /
    /// non-session, plus an orphan (rebased-or-squashed) pass. Probe-grade
    /// measurement of how much of a repo's history kb-memory can join to a
    /// session — not the final wave-3 join ladder.
    // Provenance: kb-code Wave 0 (W0.6)
    ProvenanceReport {
        #[arg(long)]
        repo: PathBuf,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// A THIN probe (not the final wave-3 ladder):
    /// `git blame <file>:<line>` → the blamed commit's `Kb-Session` trailer,
    /// else the daemon's `by-commit` lookup → confidence + session, if any.
    // Provenance: kb-code Wave 0 (W0.6)
    WhyLine {
        /// `<file>:<line>`, e.g. `crates/kb-core/src/sessions.rs:120`.
        file_line: String,
        #[arg(long)]
        repo: PathBuf,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Narrative threads — sessions clustered into continued efforts by folder
    /// + time.
    Threads {
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Save a folder's most-recent thread as an editable reading list.
    SaveThread {
        /// Folder path or basename to save the latest thread from.
        folder: String,
        #[arg(long)]
        title: Option<String>,
        /// Order the list as each session's STORY (capture, files
        /// touched, memories produced, memories recalled) instead of one
        /// entry per transcript; the description carries the session ids,
        /// capture dates and — when the kb has a `code_url` — the kb-code
        /// session-diff links.
        // Provenance: CT-E5
        #[arg(long)]
        narrative: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Show one session's detail (started, message_count, memories
    /// produced, artifacts touched, decisions, effort).
    Show {
        /// The session id, or the id or address of a kb terminal it ran
        /// in (`https://kb.example.com/terminals/<id>`): the last active session
        /// of that terminal, the others are listed on stderr.
        session_id: String,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
        /// Csv, repeatable: fetch ONLY these
        /// sections (files,decisions,commits,research,memories,touches,
        /// comments,readings,outcome,checks). Absent = every section (unchanged).
        /// `checks` is the session evidence card (no extra fetch).
        // Provenance: cli-grok Proposal 2 #4
        #[arg(long, value_delimiter = ',')]
        section: Vec<String>,
    },
    /// Replay a captured session beat by beat on the transcript's own clock:
    /// prompts, reads/edits/writes, searches, commits and steering decisions,
    /// each resolved to the artifact (and heading) it touched. `--json` prints
    /// the daemon's `session-replay/1` wire verbatim — the same bytes the SPA
    /// renders.
    Replay {
        session_id: String,
        /// Keep only beats that resolved to this artifact id.
        #[arg(long)]
        artifact: Option<String>,
        /// Serve-window offset (the daemon computes the FULL
        /// timeline; this slices it), applied after `--artifact` and before
        /// `--limit`. Reach the tail of a long session with e.g.
        /// `--from-seq 4000`.
        // Provenance: R7/S6
        #[arg(long)]
        from_seq: Option<usize>,
        /// Cap the beats printed (applied after `--artifact`/`--from-seq`).
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Print one session's decoded transcript JSONL
    /// (`GET /{sid}/raw`); with `--chain`, a segmented session's WHOLE chain
    /// concatenated in part order (continuation parts drop their own
    /// adapter-meta header line; every other byte is verbatim).
    // Provenance: V0045/seg1
    Recover {
        session_id: String,
        /// Concatenate every part of the segmented chain `session_id`
        /// belongs to (any member id resolves the whole chain).
        #[arg(long)]
        chain: bool,
        /// Write to this file instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,
        /// The copy kb keeps on this machine of a session omp stopped saving
        /// to its own file, in omp's format (`omp --resume FILE` opens it).
        /// Needs no daemon and never writes over an existing file.
        #[arg(long, conflicts_with_all = ["chain", "daemon"])]
        saved_copy: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Print a deterministic resume-context block (goal + branch + edited
    /// files + decisions) to pick up where a session left off.
    Resume {
        session_id: String,
        #[arg(long)]
        daemon: Option<String>,
        /// Emit the combined resume payload as JSON
        /// (the one sessions verb that previously had no `--json` at all).
        // Provenance: cli-grok Proposal 2 #5
        #[arg(long)]
        json: bool,
    },
    /// Bundle a captured session (transcript + manifest) into a portable
    /// `<sid>.kbsession.zip` for cross-machine `claude -r` resume. Offline:
    /// reads the sessions corpus on disk (`--from`, default `KB_SESSIONS_DIR`).
    Export {
        /// The Claude Code session id (as shown by `kb sessions list`).
        session_id: String,
        /// Sessions corpus dir to read captures from. Default `KB_SESSIONS_DIR`.
        #[arg(long)]
        from: Option<PathBuf>,
        /// Output bundle path. Default `./<sid>.kbsession.zip`.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Redact secrets before bundling (cross-account): the safe floor —
        /// known token shapes + labeled secrets + secret-named env vars.
        #[arg(long)]
        scrub: bool,
        /// Also anonymise `/home/<user>` & `/Users/<user>` usernames (implies
        /// --scrub).
        #[arg(long)]
        scrub_paths: bool,
        /// Also sweep long high-entropy blobs (implies --scrub; may over-redact
        /// real base64/hashes).
        #[arg(long)]
        scrub_entropy: bool,
        /// Skip the interactive confirmation of a redacted bundle (required for
        /// non-interactive / --json scrubbing).
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
    },
    /// Place a bundle's transcript under `~/.claude/projects/<slug>/` so
    /// `claude -r <id>` finds it on this machine.
    Rehydrate {
        /// The `.kbsession.zip` produced by `kb sessions export`.
        bundle: PathBuf,
        /// Target working directory (drives the project slug). Default: cwd.
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Report the destination without writing.
        #[arg(long)]
        dry_run: bool,
        /// Overwrite an existing transcript for this session id.
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
    /// Continue a session of any harness in omp or Claude Code. Default:
    /// a deterministic, LLM-free BRIEF — the new session's first prompt — written
    /// to `$XDG_CACHE_HOME/kb/handoff/` with a copy-paste command. `--transplant`
    /// places a native session file instead (`claude -r` / `omp -r`); with
    /// `--launch` into the harness the session came from, in its own folder, the
    /// session itself is resumed. Reads the harness's own session files, or
    /// kb's copy where that goes further, else kb's capture (`--from`,
    /// `KB_SESSIONS_DIR`, or the daemon).
    Handoff {
        /// The source session id (full, or a unique prefix of a session file
        /// that is on this machine), or the id or address of a kb terminal it ran
        /// in (`https://kb.example.com/terminals/<id>`): the last active session
        /// of that terminal, the others are listed on stderr.
        session_id: String,
        /// Target harness. Default: the other one than the source, `claude`
        /// for a session of neither.
        #[arg(long, value_parser = ["claude", "omp"])]
        to: Option<String>,
        /// Place a native session file the target resumes with `-r`, instead
        /// of writing a brief.
        #[arg(long)]
        transplant: bool,
        /// Brief: max characters (default 8000). With --transplant: max
        /// characters of verbatim tail (default 200000).
        #[arg(long)]
        budget: Option<usize>,
        /// Brief only: how many recent turns to carry (default 8).
        #[arg(long)]
        tail: Option<usize>,
        /// Working directory of the new session. Default: the session's cwd.
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Skip the harness's own session files; read the newest kb capture.
        #[arg(long)]
        from_capture: bool,
        /// Sessions corpus dir for the capture fallback, and the only place
        /// looked in. Default `KB_SESSIONS_DIR`, then the daemon.
        #[arg(long)]
        from: Option<PathBuf>,
        /// Daemon asked for the capture when no corpus dir has it. Default
        /// `$KB_DAEMON_URL`, else `http://127.0.0.1:4000`.
        #[arg(long)]
        daemon: Option<String>,
        /// Claude Code config dir (default `$CLAUDE_CONFIG_DIR`, else `~/.claude`).
        #[arg(long)]
        claude_config_dir: Option<PathBuf>,
        /// Brief file path. Default `$XDG_CACHE_HOME/kb/handoff/<sid>-to-<target>.md`.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Print only the brief text to stdout (nothing is written).
        #[arg(long)]
        print: bool,
        /// Replace this process with the target harness, brief (or resumed
        /// transplant) loaded, in the session's cwd.
        #[arg(long)]
        launch: bool,
        /// Report what would be written without writing.
        #[arg(long)]
        dry_run: bool,
        /// Internal, for kb's own buttons: copy the session file as it is, under
        /// a new id, for another way of the conversation.
        #[arg(long, hide = true, requires = "new_session_id", conflicts_with_all = [
            "to", "transplant", "budget", "tail", "cwd", "from_capture", "from",
            "daemon", "out", "print", "launch", "dry_run",
        ])]
        exact: bool,
        /// Internal, with --exact: the turn id of the message the copy ends before.
        #[arg(long, hide = true, requires = "exact")]
        before: Option<String>,
        /// Internal, with --exact: the id of the copy.
        #[arg(long = "session-id", hide = true, requires = "exact")]
        new_session_id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Fetch a session bundle from a REMOTE kb daemon (`--from <url>`) over its
    /// authenticated API, then optionally rehydrate it here. A public remote
    /// forces the redaction floor before streaming (invariant #4).
    Pull {
        /// The session id on the remote daemon.
        session_id: String,
        /// Remote daemon base URL, e.g. `https://kb.example.com`.
        #[arg(long)]
        from: String,
        /// Save the bundle here. Default `./<sid>.kbsession.zip`.
        #[arg(long)]
        out: Option<PathBuf>,
        /// After downloading, place the transcript for `claude -r` on this box.
        #[arg(long)]
        rehydrate: bool,
        /// Target working dir for --rehydrate (drives the project slug).
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Overwrite an existing transcript when --rehydrate.
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
    /// Fill NULL session `project_key` values from `repo_root` or `cwd`
    /// already stored on the row. Dry-run by default (writes nothing,
    /// prints `would_change=<n> changed=<n>`); `--apply` writes. SQLite
    /// only — no reindex. Runs through the daemon when one is up (its
    /// storage actor stays the single writer); opens the index.db files
    /// directly only when none answers.
    BackfillProjectKey {
        /// Write the keys. Absent = dry-run; nothing is written.
        #[arg(long)]
        apply: bool,
        /// Daemon to run it through (default: the local one). With no
        /// daemon reachable the index.db files are opened directly.
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Walk the host's omp sessions tree and fill NULL lineage
    /// columns (`parent_session_id` / `root_session_id` /
    /// `project_slug`) on omp rows through the daemon. Dry-run by
    /// default (prints `would_change=<n> changed=<n> unmatched=<n>` —
    /// rows; rows; items); `--apply` writes. Never overwrites a
    /// non-NULL value. Requires a running daemon (the storage actor
    /// stays the single writer).
    BackfillTree {
        /// Write the lineage. Absent = dry-run; nothing is written.
        #[arg(long)]
        apply: bool,
        /// Instead: read every saved session once for which session it came
        /// from (another way, a step back, a copy), and print what is found.
        #[arg(long)]
        links: bool,
        /// The omp sessions directory to walk (default `~/.omp/agent/sessions`).
        #[arg(long)]
        sessions_dir: Option<std::path::PathBuf>,
        /// Items per POST batch (default 200; clamped to the route cap of 500).
        #[arg(long, default_value_t = 200)]
        batch: usize,
        /// Daemon to run it through (default: the local one).
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Recompute which document every stored session file leads to. Run it
    /// once after `[host_paths]` or the folder of a corpus changed; new
    /// captures are linked by themselves. Dry-run by default (prints what
    /// would change per corpus); `--apply` writes. Requires a running daemon.
    RelinkFiles {
        /// Write the links. Absent = dry-run; nothing is written.
        #[arg(long)]
        apply: bool,
        /// Daemon to run it through (default: the local one).
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Print the daemon-rendered session card (`kb-session-card/1`) as
    /// the daemon's `text`, verbatim. The CLI NEVER renders card lanes of
    /// its own (the slate-digest precedent); `--json` prints the whole
    /// card object instead. No daemon → a clear error; a missing
    /// session → the not-found error other `kb sessions` verbs use.
    Card {
        /// The session id to card.
        session_id: String,
        /// Print the whole card JSON instead of the rendered `text`.
        #[arg(long)]
        json: bool,
        /// Daemon to read through (default: the local one).
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Print the daemon-rendered session brief (`kb-session-brief/1`): a
    /// deterministic, budgeted, quote-only summary (did / decided / open /
    /// closed / lineage / live / pointers) as the daemon's `text`, verbatim.
    /// The CLI NEVER renders a brief of its own; `--json` prints the whole
    /// object. The id may be a unique prefix (>= 6 chars) the daemon
    /// resolves; an ambiguous prefix prints the candidates and fails.
    Brief {
        /// The session id (or a unique prefix of at least 6 characters), or the
        /// id or address of a kb terminal it ran in
        /// (`https://kb.example.com/terminals/<id>`).
        session_id: String,
        /// Budget in characters (default 4000; the daemon clamps 500..32000).
        #[arg(long)]
        budget: Option<usize>,
        /// Print the whole brief JSON instead of the rendered `text`.
        #[arg(long)]
        json: bool,
        /// Daemon to read through (default: the local one).
        #[arg(long)]
        daemon: Option<String>,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum OutboxAction {
    /// Replay every queued write now, oldest first, with its original
    /// client_ref. A permanently refused entry is parked as `.rejected`.
    Flush {
        /// Replay against this daemon instead of the one each entry was
        /// queued for.
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// List what is waiting.
    List {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum ImportAction {
    /// Retroactive backfill of historical Claude Code session transcripts.
    /// Walks `--dir` (default `~/.claude/projects`) for every `*.jsonl`
    /// transcript, recovers each session's canonical id from the JSONL itself,
    /// and writes the exact live-capture envelope into `--into` — the target
    /// should be a configured sessions corpus's source dir so the daemon
    /// indexes each import as episodic memory. Deduped + idempotent: a session
    /// already captured (live or previously imported) is skipped, so re-running
    /// imports 0.
    ClaudeHistory {
        /// Project tree to scan. Default `~/.claude/projects`.
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Target sessions-corpus source dir. Defaults to `$KB_SESSIONS_DIR`
        /// (the same env var the capture hook uses); errors if neither is set.
        #[arg(long)]
        into: Option<PathBuf>,
        /// Report what would import/skip (and why) without writing anything.
        #[arg(long)]
        dry_run: bool,
        /// Cap the number of NEW captures written (duplicates/skips don't
        /// count) — import a handful to try it out.
        #[arg(long)]
        limit: Option<u32>,
        /// Emit a machine summary + per-transcript items as JSON.
        #[arg(long)]
        json: bool,
        /// Suppress the per-transcript lines (keep the one-line summary).
        #[arg(long)]
        quiet: bool,
        /// Instead of importing new transcripts, re-walk EXISTING captures
        /// already in `--into` and rewrite each one's subagent digest +
        /// sidecar text blocks from `--transcripts-root`'s sidecar
        /// directories (`<project>/<session-id>/subagents/agent-*.jsonl`),
        /// leaving the `<pre>` transcript untouched. Idempotent — a second
        /// run against unchanged sidecars is a no-op.
        #[arg(long)]
        refresh_subagents: bool,
        /// The transcripts tree `--refresh-subagents` searches for sidecar
        /// directories. Default `~/.claude/projects`; override to point at
        /// an extracted archive dir. Ignored without `--refresh-subagents`.
        #[arg(long)]
        transcripts_root: Option<PathBuf>,
        /// Import transcripts over
        /// `kb_core::sessions::CAPTURE_MAX_TRANSCRIPT_BYTES` anyway (2026-
        /// 08-21 ci-host incident hardening: RAW transcripts over this cap are
        /// skipped by default rather than read into memory whole, with a
        /// warning to stderr per skip — a backfill sweep must not abort on
        /// one monster file).
        #[arg(long)]
        allow_oversized: bool,
    },
    /// Bring Claude Code's native auto-memory (`<dir>/<project>/memory/*.md`)
    /// into the HUMAN-GATED proposal inbox. Dry-run by default: prints the
    /// mapping (title, tags, target corpus, dedupe key) and writes nothing.
    /// `--apply` queues candidates via the `kb propose` route; approve them
    /// with `kb proposals approve`. Nothing is ever written as a memory
    /// directly. Idempotent via a `cm-<hash>` content tag.
    ClaudeMemory {
        /// Project tree to scan. Default `~/.claude/projects`.
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Cap the number of NEW candidates queued by `--apply`.
        #[arg(long)]
        limit: Option<u32>,
        /// Queue the candidates in the proposal inbox. Absent = dry-run.
        #[arg(long)]
        apply: bool,
        /// Scope every candidate to this comma-separated kb list instead of
        /// the `memory-<slug>` guessed from the project dir name.
        #[arg(long)]
        link: Option<String>,
        /// Memory corpus that receives the proposals (else the sole kb).
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum DeskAction {
    /// Push a draft to `handoff/<slug>.<ext>` (stable name, overwrites).
    Offer {
        /// Local file, or `-` to read Markdown from stdin.
        file: String,
        /// Stable slug (output filename is `<slug>.<ext>`).
        #[arg(long = "as")]
        as_slug: String,
        /// Default: `[server.capture] desk_kb` of the daemon.
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        title: Option<String>,
        /// Comma-separated extra tags (`draft` is always added).
        #[arg(long)]
        tags: Option<String>,
        /// Humane duration: `45m`, `24h`, or `7d`. Stamped as display-only
        /// `kb-expires-at`.
        #[arg(long)]
        ttl: Option<String>,
        #[arg(long)]
        sanitize: bool,
        /// Best-effort `xdg-open` on the reader permalink.
        #[arg(long)]
        open: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Replace the text of a draft (`PUT …/content`); its category, tags,
    /// session and expiry stay.
    Update {
        /// 12-hex id or source-relative path.
        target: String,
        file: String,
        /// Default: `[server.capture] desk_kb` of the daemon.
        #[arg(long)]
        kb: Option<String>,
        /// New expiry from now (`45m`, `24h`, `7d`); otherwise it stays.
        #[arg(long)]
        ttl: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Print the corpus of the desk: what `offer`, `ls`, `update` and `wait`
    /// use without `--kb` (`[server.capture] desk_kb`). Exit 1 when none is set.
    Where {
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// List desk drafts via `GET /api/desk`.
    Ls {
        /// Default: `[server.capture] desk_kb` of the daemon.
        #[arg(long)]
        kb: Option<String>,
        /// Fleet-wide (no kb filter); adds a KB column.
        #[arg(long, conflicts_with = "kb")]
        all: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Watch for `you`-authored comments (delegates to `kb comments watch`).
    Wait {
        /// Artifact or folder; default `handoff`.
        #[arg(long)]
        path: Option<String>,
        #[arg(long)]
        once: bool,
        #[arg(long)]
        timeout: Option<u64>,
        #[arg(long)]
        json: bool,
        /// Default: `[server.capture] desk_kb` of the daemon.
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Hard-delete a draft (`DELETE …/artifacts/{id}?purge=true`). Refuses a
    /// document that is not under `handoff/` and a draft that was promoted.
    Expire {
        /// 12-hex id or source-relative path.
        target: String,
        #[arg(long)]
        kb: Option<String>,
        /// Override the open-comment refusal.
        #[arg(long)]
        force: bool,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Graduate a draft out of `handoff/`: relocate and drop the `draft` tag,
    /// the `handoff` category and the expiry.
    Promote {
        /// 12-hex id or source-relative path.
        target: String,
        /// Destination source-relative path (must not be under `handoff/`).
        #[arg(long = "to")]
        to: String,
        #[arg(long)]
        category: Option<String>,
        /// Leave the `draft` tag in place.
        #[arg(long)]
        keep_draft_tag: bool,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum CommentsAction {
    /// List comments via the daemon (`GET /reviews`). Lists every
    /// configured kb unless `--kb`/`--path` narrows it.
    List {
        #[arg(long)]
        kb: Option<String>,
        /// Include resolved comments too (status=all).
        #[arg(long)]
        all: bool,
        /// Emit JSON rows instead of the column table.
        #[arg(long)]
        json: bool,
        /// Filter to a single artifact by source-relative path or unique
        /// filename (resolved via `/lookup`).
        #[arg(long)]
        path: Option<String>,
        /// Only comments by this author (you|claude).
        #[arg(long)]
        author: Option<String>,
        /// Only comments by this attribution username (`?user=`).
        #[arg(long)]
        user: Option<String>,
        /// Only comments whose anchor is currently stale.
        #[arg(long)]
        stale: bool,
        /// Only artifacts in this folder (relative to the kb source root).
        #[arg(long)]
        folder: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Fleet-wide open-comments inbox (`GET /api/inbox`) — every OPEN
    /// comment across every configured kb, newest activity first. One place
    /// to catch replies that would otherwise sit silently per-artifact.
    Inbox {
        /// Restrict to one corpus (default: every configured kb).
        #[arg(long)]
        kb: Option<String>,
        /// Cap the number of comments shown (default 50).
        #[arg(long)]
        limit: Option<u32>,
        /// Emit the raw `{items,total_open}` JSON instead of the table.
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Browse the operator's PRIVATE notes — the comments the agent must
    /// never see (`GET /api/review-notes`), fleet-wide by default. This and
    /// `tags` are the only CLI reads that can show one; every other read
    /// verb is public-only and stays that way, because those verbs are
    /// agent-reachable too. `--status` defaults to `all` (a note browser
    /// wants the notes you already closed), `--tag` repeats and ANDs.
    Notes {
        /// Restrict to one corpus (default: every configured kb).
        #[arg(long)]
        kb: Option<String>,
        /// Only notes carrying this tag (repeatable; a note must carry
        /// EVERY listed tag).
        #[arg(long = "tag")]
        tag: Vec<String>,
        /// Only notes whose body contains this substring (case-insensitive).
        #[arg(long)]
        q: Option<String>,
        /// open | resolved | all (default: all — unlike `comments list`,
        /// a note browser wants what you already closed).
        #[arg(long, default_value = "all")]
        status: String,
        /// Emit the raw `{notes,tags,total,truncated,tags_truncated}`
        /// response instead of the table.
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// The comment-tag index: every tag in use across your notes, with the
    /// number of notes carrying it, heaviest first. Same `| jq` shape as
    /// `notes --json` — the index is in its `.tags` array. Comment tags are
    /// their own namespace, unrelated to an artifact's `kb-tags`.
    Tags {
        /// Emit the raw response (index in `.tags`) instead of the table.
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Print one artifact's full comment thread (bodies, replies,
    /// choices, timestamps) via `GET /review/{id}`.
    Show {
        /// kb name (positional). Optional when `--path` is supplied.
        kb: Option<String>,
        /// 12-hex artifact id (positional). Conflicts with `--path`.
        artifact_id: Option<String>,
        /// kb name (flag form). Wins over the positional when both given.
        #[arg(long = "kb")]
        kb_flag: Option<String>,
        /// 12-hex artifact id (flag form). Wins over the positional.
        #[arg(long = "artifact-id")]
        artifact_id_flag: Option<String>,
        #[arg(long, conflicts_with_all = ["artifact_id", "artifact_id_flag"])]
        path: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Stream the daemon-rendered export of one artifact's review to
    /// stdout (`POST .../export`). Pipe into `claude code "..."`.
    Export {
        /// kb name (positional). Optional when `--path` is supplied
        /// (defaults to the single configured kb).
        kb: Option<String>,
        /// 12-hex artifact id (positional). Conflicts with `--path`.
        artifact_id: Option<String>,
        /// kb name (flag form). Wins over the positional when both given.
        #[arg(long = "kb")]
        kb_flag: Option<String>,
        /// 12-hex artifact id (flag form). Wins over the positional.
        #[arg(long = "artifact-id")]
        artifact_id_flag: Option<String>,
        /// Alternative to <artifact_id>. Resolved via /lookup;
        /// ambiguous matches exit non-zero.
        // Provenance: L1
        #[arg(long, conflicts_with_all = ["artifact_id", "artifact_id_flag"])]
        path: Option<String>,
        /// Output format: claude (default) | json | md.
        #[arg(long, default_value = "claude")]
        format: String,
        /// Y-track — write a self-contained bundle to this directory
        /// (`review.<ext>` with attachment refs rewritten to relative paths
        /// plus every attachment blob under `attachments/`) instead of
        /// streaming to stdout.
        #[arg(long = "out-dir")]
        out_dir: Option<String>,
        /// Bake the review state into a standalone copy of the
        /// artifact HTML (an inert `kb-review-state` block), so the file
        /// travels with its comments. Read back with `kb comments import`.
        // Provenance: v0.19
        #[arg(long)]
        embed: bool,
        /// Destination file for `--embed` (defaults to stdout).
        #[arg(long, short = 'o')]
        out: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Apply an ordered batch of comment mutations atomically
    /// (one daemon round-trip, all-or-nothing). The payload is a JSON
    /// array of ops — each `{"op":"add_comment"|"add_reply"|"resolve"|
    /// "unresolve"|"resolve_all"|"unresolve_all"|"edit_comment"|
    /// "edit_reply"|"set_anchor"|"delete_comment"|"delete_reply", …}` — or
    /// an object `{"ops":[…]}`. Mirrors redline's `apply`.
    // Provenance: v0.19
    Apply {
        /// kb name (positional). Optional when `--path` is supplied.
        kb: Option<String>,
        /// 12-hex artifact id (positional). Conflicts with `--path`.
        artifact_id: Option<String>,
        /// kb name (flag form). Wins over the positional when both given.
        #[arg(long = "kb")]
        kb_flag: Option<String>,
        /// 12-hex artifact id (flag form). Wins over the positional.
        #[arg(long = "artifact-id")]
        artifact_id_flag: Option<String>,
        /// Alternative to <artifact_id>.
        // Provenance: L1
        #[arg(long, conflicts_with_all = ["artifact_id", "artifact_id_flag"])]
        path: Option<String>,
        /// Read the ops JSON from this file (`-` is not special; use
        /// `--ops-json` for inline). One of `--ops-file`/`--ops-json` is
        /// required.
        #[arg(long = "ops-file")]
        ops_file: Option<String>,
        /// Inline ops JSON (array or `{"ops":[…]}`).
        #[arg(long = "ops-json", conflicts_with = "ops_file")]
        ops_json: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Import comments embedded in an HTML file (produced by
    /// `export --embed`) back into the daemon's sidecar, restoring ids /
    /// statuses / replies. Refuses to overwrite existing non-empty comments
    /// unless `--force`.
    // Provenance: v0.19
    Import {
        /// The HTML file carrying an embedded `kb-review-state` block.
        file: String,
        /// kb name (positional). Optional when `--path` is supplied.
        kb: Option<String>,
        /// 12-hex artifact id (positional, the import target). Conflicts
        /// with `--path`.
        artifact_id: Option<String>,
        /// kb name (flag form). Wins over the positional when both given.
        #[arg(long = "kb")]
        kb_flag: Option<String>,
        /// 12-hex artifact id (flag form). Wins over the positional.
        #[arg(long = "artifact-id")]
        artifact_id_flag: Option<String>,
        /// Alternative to <artifact_id>.
        // Provenance: L1
        #[arg(long, conflicts_with_all = ["artifact_id", "artifact_id_flag"])]
        path: Option<String>,
        /// Overwrite existing non-empty comments on the target.
        #[arg(long)]
        force: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Flip a comment's status to "resolved" via the daemon.
    /// Uses If-Match for safe concurrent updates.
    // Provenance: v0.3
    Resolve {
        /// kb name (positional). Optional when `--path` is supplied.
        kb: Option<String>,
        /// 12-hex artifact id (positional). Conflicts with `--path`.
        artifact_id: Option<String>,
        /// Specific comment id to resolve. Required unless `--all` is
        /// supplied; mutually exclusive with `--all`.
        comment_id: Option<String>,
        /// kb name (flag form). Wins over the positional when both given.
        #[arg(long = "kb")]
        kb_flag: Option<String>,
        /// 12-hex artifact id (flag form). Wins over the positional.
        #[arg(long = "artifact-id")]
        artifact_id_flag: Option<String>,
        /// Alternative to <artifact_id>.
        // Provenance: L1
        #[arg(long, conflicts_with_all = ["artifact_id", "artifact_id_flag"])]
        path: Option<String>,
        /// Flip every open comment on this artifact to resolved
        /// in one daemon roundtrip. Useful after Claude Code applies
        /// every fix.
        // Provenance: L1
        #[arg(long, conflicts_with = "comment_id")]
        all: bool,
        /// Force HTTP against this daemon URL (defaults to
        /// 127.0.0.1:4000 from kb-cli's daemons resolver).
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Append a Claude reply to an existing comment via the daemon.
    /// Fires `comments.updated` so the SPA renders the reply live —
    /// the Claude-Code half of a review conversation.
    ///
    /// `comment_id` is the sole positional (it is required, so it can't
    /// trail the optional kb/artifact positionals without ambiguity);
    /// the artifact is named via `--path` (the usual loop form) or
    /// `--artifact-id` + optional `--kb`.
    Reply {
        /// The comment id to reply to (from `kb comments list`/`watch`).
        comment_id: String,
        /// kb name. Optional when only one kb is configured.
        #[arg(long)]
        kb: Option<String>,
        /// 12-hex artifact id. Conflicts with `--path`.
        #[arg(long)]
        artifact_id: Option<String>,
        /// Source-relative path / unique filename, resolved via /lookup.
        #[arg(long, conflicts_with = "artifact_id")]
        path: Option<String>,
        #[arg(long)]
        body: String,
        /// Attach a quick-response button (repeatable). Each value is a
        /// JSON object: `{"label":"Apply","reply":"yes, apply it","resolve":true}`.
        /// The SPA renders these as one-tap buttons on this reply; a click
        /// posts the `reply` as a "you" reply (and resolves if `resolve`).
        #[arg(long = "choice-json")]
        choice_json: Vec<String>,
        /// Y-track — attach file(s)/image(s) (repeatable). Each is staged,
        /// adopted onto the new reply, and its inline ref appended to --body.
        #[arg(long)]
        attach: Vec<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Append a new comment to an artifact via the daemon.
    /// Defaults to --author claude (this verb is the Claude-Code
    /// path; humans use the SPA annotator).
    // Provenance: v0.4 D3
    Add {
        /// kb name (positional). Optional when `--path` is supplied.
        kb: Option<String>,
        /// 12-hex artifact id (positional). Conflicts with `--path`.
        artifact_id: Option<String>,
        /// kb name (flag form). Wins over the positional when both given.
        #[arg(long = "kb")]
        kb_flag: Option<String>,
        /// 12-hex artifact id (flag form). Wins over the positional.
        #[arg(long = "artifact-id")]
        artifact_id_flag: Option<String>,
        /// Alternative to <artifact_id>.
        // Provenance: L1
        #[arg(long, conflicts_with_all = ["artifact_id", "artifact_id_flag"])]
        path: Option<String>,
        #[arg(long)]
        body: String,
        /// One of: file | chapter:PATH | section:ID | selection:CSS:OFFSET:SNIPPET
        #[arg(long, default_value = "file")]
        anchor: String,
        #[arg(long, default_value = "claude")]
        author: String,
        /// Anchor the comment to a specific page src for a multi-page
        /// artifact. Defaults to the artifact id.
        #[arg(long)]
        page: Option<String>,
        /// Attach a quick-response button (repeatable). Each value is a
        /// JSON object: `{"label":"Apply","reply":"yes, apply it","resolve":true}`.
        /// Intended for --author claude; the SPA only renders choice
        /// buttons on Claude-authored open comments.
        #[arg(long = "choice-json")]
        choice_json: Vec<String>,
        /// Y-track — attach file(s)/image(s) (repeatable). Each is staged,
        /// adopted onto the new comment, and its inline ref appended to --body.
        #[arg(long)]
        attach: Vec<String>,
        /// Label the comment so like things group together (repeatable).
        /// The daemon slug-normalises (`Fleet Doc` → `fleet-doc`), dedupes
        /// and sorts them, caps at 8 tags × 48 chars, and rejects over that
        /// rather than truncating. Browse them with `kb comments tags`.
        #[arg(long = "tag")]
        tag: Vec<String>,
        /// Make it a PRIVATE note — a comment for you alone. The agent never
        /// sees it: not in the inbox, not in the exports, not in
        /// `kb comments list`. Read yours with `kb comments notes`.
        #[arg(long)]
        note: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Monitor (SSE) for new `you`-authored review activity — new
    /// top-level comments AND your replies on Claude's comments (a
    /// two-way loop) — scoped to one artifact or a whole folder. Emits a
    /// Claude-friendly block (or `--json` line, with a `kind` field) per
    /// item as it arrives. Designed to be driven inside a Claude `/loop`.
    Watch {
        /// Source-relative path / unique filename (one artifact) OR a
        /// folder path (all descendants).
        #[arg(long)]
        path: String,
        /// kb name. Optional when only one kb is configured.
        #[arg(long)]
        kb: Option<String>,
        /// Emit one JSON object per line instead of a human block.
        #[arg(long)]
        json: bool,
        /// Exit after surfacing the first new comment — one comment per
        /// loop turn.
        #[arg(long)]
        once: bool,
        /// Maximum seconds to wait before exiting cleanly (exit 0) with
        /// nothing surfaced. Omit to wait indefinitely.
        #[arg(long)]
        timeout: Option<u64>,
        /// Also surface comments that are already open at startup (the
        /// backlog), not just ones that arrive after.
        #[arg(long)]
        backlog: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Reopen a resolved comment (flip status back to open), or `--all`.
    Unresolve {
        /// kb name (positional). Optional when `--path` is supplied.
        kb: Option<String>,
        /// 12-hex artifact id (positional). Conflicts with `--path`.
        artifact_id: Option<String>,
        /// Specific comment id to reopen. Required unless `--all`.
        comment_id: Option<String>,
        /// kb name (flag form). Wins over the positional when both given.
        #[arg(long = "kb")]
        kb_flag: Option<String>,
        /// 12-hex artifact id (flag form). Wins over the positional.
        #[arg(long = "artifact-id")]
        artifact_id_flag: Option<String>,
        #[arg(long, conflicts_with_all = ["artifact_id", "artifact_id_flag"])]
        path: Option<String>,
        /// Reopen every resolved comment on this artifact in one call.
        #[arg(long, conflicts_with = "comment_id")]
        all: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Edit a comment's body (or a reply's, with `--reply <reply_id>`).
    Edit {
        /// The comment id to edit.
        comment_id: String,
        /// kb name. Optional when only one kb is configured.
        #[arg(long)]
        kb: Option<String>,
        /// 12-hex artifact id. Conflicts with `--path`.
        #[arg(long)]
        artifact_id: Option<String>,
        #[arg(long, conflicts_with = "artifact_id")]
        path: Option<String>,
        /// Edit this reply (nested in the comment) instead of the comment.
        #[arg(long)]
        reply: Option<String>,
        /// The replacement body.
        #[arg(long)]
        body: String,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Set (or `--clear`) the artifact's three-state review-pass
    /// verdict: comment | approve | request-changes. Distinct from any
    /// individual comment's open/resolved status — this is the review-
    /// pass-level signal (`ReviewFile.verdict`). The daemon also mirrors it
    /// onto the artifact's own kb-tags as a `status-approved` /
    /// `status-changes-requested` display shortcut.
    // Provenance: W2.15a
    Verdict {
        /// comment | approve | request-changes. Required unless `--clear`.
        #[arg(required_unless_present = "clear")]
        state: Option<String>,
        /// kb name. Optional when only one kb is configured.
        #[arg(long)]
        kb: Option<String>,
        /// 12-hex artifact id. Conflicts with `--path`.
        #[arg(long)]
        artifact_id: Option<String>,
        #[arg(long, conflicts_with = "artifact_id")]
        path: Option<String>,
        /// Attach a short note explaining the verdict.
        #[arg(long)]
        note: Option<String>,
        /// Clear any existing verdict instead of setting a new one.
        #[arg(long, conflicts_with = "state")]
        clear: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Delete a comment (or a reply, with `--reply <reply_id>`). Requires
    /// `--yes` — the deletion is permanent.
    Delete {
        /// The comment id to delete.
        comment_id: String,
        /// kb name. Optional when only one kb is configured.
        #[arg(long)]
        kb: Option<String>,
        /// 12-hex artifact id. Conflicts with `--path`.
        #[arg(long)]
        artifact_id: Option<String>,
        #[arg(long, conflicts_with = "artifact_id")]
        path: Option<String>,
        /// Delete this reply (nested in the comment) instead of the comment.
        #[arg(long)]
        reply: Option<String>,
        /// Confirm the permanent deletion.
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Re-point a comment's anchor after the anchored element moved
    /// or was renamed during an edit. An explicit, ground-truth override
    /// of the frozen original anchor (the indexer's fuzzy resolver is left
    /// untouched). Use after editing the HTML when an open comment's target
    /// moved — distinct from `resolve`, which marks a comment addressed.
    // Provenance: R9
    Reanchor {
        /// The comment id to re-point (from `kb comments list`/`watch`).
        comment_id: String,
        /// kb name. Optional when only one kb is configured.
        #[arg(long)]
        kb: Option<String>,
        /// 12-hex artifact id. Conflicts with `--path`.
        #[arg(long)]
        artifact_id: Option<String>,
        #[arg(long, conflicts_with = "artifact_id")]
        path: Option<String>,
        /// The new anchor: file | chapter:PATH | section:ID |
        /// selection:CSS:OFFSET:SNIPPET (same grammar as `add --anchor`).
        #[arg(long)]
        anchor: String,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Label a comment (or a private note) — `PATCH …/comments/{cid}/meta`
    /// with the FULL new tag set, so existing tags are kept. Tags are
    /// slug-normalised, deduped and sorted by the daemon, and the printed
    /// list is what it stored. A private note's id resolves without
    /// `--kb`/`--path` (the public review list can't see one); with several
    /// kbs, pass `--kb` to pick one.
    Tag {
        /// The comment id to label.
        comment_id: String,
        /// Tag(s) to add (repeatable, at least one).
        #[arg(long = "tag", required = true)]
        tag: Vec<String>,
        /// kb name. Optional when only one kb is configured.
        #[arg(long)]
        kb: Option<String>,
        /// 12-hex artifact id. Conflicts with `--path`.
        #[arg(long)]
        artifact_id: Option<String>,
        /// Source-relative path / unique filename, resolved via /lookup.
        #[arg(long, conflicts_with = "artifact_id")]
        path: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Drop label(s) from a comment, leaving its other tags alone — the
    /// `/meta` endpoint replaces the whole set, so the current tags are
    /// read first and only the named ones dropped. Names are matched in
    /// slug form (`"Fleet Doc"` hits the stored `fleet-doc`).
    Untag {
        /// The comment id to un-label.
        comment_id: String,
        /// Tag(s) to remove (repeatable, at least one).
        #[arg(long = "tag", required = true)]
        tag: Vec<String>,
        /// kb name. Optional when only one kb is configured.
        #[arg(long)]
        kb: Option<String>,
        /// 12-hex artifact id. Conflicts with `--path`.
        #[arg(long)]
        artifact_id: Option<String>,
        /// Source-relative path / unique filename, resolved via /lookup.
        #[arg(long, conflicts_with = "artifact_id")]
        path: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Queue a `kb-proposal/1` from one comment
    /// (`POST .../comments/{cid}/keep`). Does not approve and does not
    /// delete the comment.
    ///
    /// `comment_id` is the sole positional; the artifact is named via
    /// `--path` or `--artifact-id` + optional `--kb`.
    Keep {
        /// The comment id to queue a proposal from.
        comment_id: String,
        /// kb name. Optional when only one kb is configured.
        #[arg(long)]
        kb: Option<String>,
        /// 12-hex artifact id. Conflicts with `--path`.
        #[arg(long)]
        artifact_id: Option<String>,
        /// Source-relative path / unique filename, resolved via /lookup.
        #[arg(long, conflicts_with = "artifact_id")]
        path: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Y-track — stage attachment(s) WITHOUT adopting them, printing the
    /// inline `attachment:<aid>` token for each (splice into a `--body`).
    /// Target the artifact via `--path` or `--artifact-id` (+ optional `--kb`).
    Upload {
        /// Local file path(s) to upload.
        #[arg(required = true)]
        files: Vec<String>,
        /// kb name. Optional when only one kb is configured.
        #[arg(long)]
        kb: Option<String>,
        /// 12-hex artifact id. Conflicts with `--path`.
        #[arg(long)]
        artifact_id: Option<String>,
        /// Source-relative path / unique filename, resolved via /lookup.
        #[arg(long, conflicts_with = "artifact_id")]
        path: Option<String>,
        /// Emit the staged Attachment JSON instead of the human summary.
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Y-track — upload + adopt attachment(s) onto an existing comment
    /// (or a reply, with `--reply <rid>`). Prints each inline ref token.
    Attach {
        /// The comment id to attach to.
        comment_id: String,
        /// Local file path(s) to attach.
        #[arg(required = true)]
        files: Vec<String>,
        /// kb name. Optional when only one kb is configured.
        #[arg(long)]
        kb: Option<String>,
        /// 12-hex artifact id. Conflicts with `--path`.
        #[arg(long)]
        artifact_id: Option<String>,
        #[arg(long, conflicts_with = "artifact_id")]
        path: Option<String>,
        /// Attach to this reply (nested in the comment) instead of the comment.
        #[arg(long)]
        reply: Option<String>,
        /// Emit the adopted Attachment JSON instead of the human summary.
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum MemoryAction {
    /// Walk one supersede chain, both directions, with
    /// timestamps and forgotten-state. The endorsed salvage from the
    /// 2026-07 temporal-query design in place of a rejected `recall
    /// --as-of` (kb forget's earlier hard delete made that answer
    /// undetectably incomplete — see the EPOCH HONESTY caveat this prints
    /// when the chain predates the tombstone era).
    // Provenance: MI-W2.4a
    Log {
        /// Artifact id (the 12-hex canonical id `kb search` prints).
        id: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Every session that recalled this memory: the memory-side
    /// reverse of the `memory_recalls` ledger. Fans out across the whole
    /// daemon (the ledger lives with the RECALLING session's kb, not
    /// necessarily this memory's own). Read-only.
    // Provenance: CT-B2
    RecalledBy {
        /// Memory (artifact) id.
        id: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// On-demand cross-corpus duplicate report: likely-redundant
    /// memory PAIRS (high embedding similarity, not already linked by
    /// `kb-supersedes`, neither forgotten), fanned out across every memory
    /// corpus on the daemon. NOT a contradiction detector (see the route's
    /// doc comment for why) and never mutates anything — resolve a real
    /// duplicate with `kb remember --supersedes` or `kb forget`.
    ///
    /// `--exact` is a different report: memories whose title and body are
    /// the same, and which of each set to forget. It changes nothing
    /// unless `--apply` is given, and then only soft-forgets.
    // Provenance: MI-W3.1
    Dupes {
        /// Cosine similarity floor. Default 0.90 — see the route doc
        /// comment (`kb_core::memory::find_duplicate_pairs`) for why.
        #[arg(long)]
        threshold: Option<f32>,
        #[arg(long)]
        limit: Option<usize>,
        /// List exact copies (same title and body) and what would be
        /// forgotten.
        #[arg(long, conflicts_with_all = ["threshold", "limit"])]
        exact: bool,
        /// With `--exact`: soft-forget the extra copies.
        #[arg(long, requires = "exact")]
        apply: bool,
        /// Restrict the scan to ONE memory corpus (disables cross-corpus
        /// comparison — there's only one corpus in scope). With `--exact`,
        /// every memory corpus is still read: only this one is touched, and
        /// the cross-corpus sets that involve it are listed.
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// The bounded, DERIVED hygiene queue: the memories most
    /// worth 90 seconds right now, each with a one-line justification.
    /// Read-only; never mutates anything. Act on an item with `kb remember
    /// --supersedes` or `kb forget`, or pin, scope or change its salience on
    /// /memory. It also lists memories recalled often in captured sessions
    /// and never referenced.
    // Provenance: MI-W4.4
    Triage {
        /// Restrict the scan to ONE memory corpus.
        #[arg(long)]
        kb: Option<String>,
        /// Queue size. Default `kb_core::triage::DEFAULT_QUEUE_SIZE` (~10).
        #[arg(long)]
        limit: Option<usize>,
        /// Only these reasons, comma-separated: `flagged`, `duplicate`,
        /// `superseded_not_forgotten` are what the Memory page asks a person.
        #[arg(long)]
        reasons: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// From a highlight-born memory's one-liner back to the origin
    /// passage it was lifted from. Reuses kb-comments/1's EXISTING anchor
    /// resolution ladder (never a second heuristic) against the origin
    /// artifact's CURRENT source; a memory with no recorded origin, a gone
    /// origin artifact, or a stale anchor each render an honest line —
    /// never a guessed passage.
    // Provenance: CT-B4
    Expand {
        /// The memory's artifact id (the 12-hex id `kb recall`/`kb memory
        /// census` print).
        id: String,
        /// The memory corpus the id lives in. Without it, every
        /// memory-scoped kb on the daemon is searched.
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// For the owner: mark a memory useful, or set it aside (`wrong`: no agent
    /// gets it; `not-here`: the agents of one project do not). `--undo` takes
    /// one of them back. In the session of an agent it writes nothing: an agent
    /// reports with `kb memory flag`.
    // Provenance: KNOW2-C
    Verdict {
        /// Memory (artifact) id.
        id: String,
        /// useful, wrong (or old), not-here (not needed in one project).
        #[arg(value_enum)]
        verdict: commands::memory::VerdictWord,
        /// The project of `not-here`. Default: the one of this folder.
        #[arg(long)]
        project: Option<String>,
        /// Your words, at most 280 characters. Agents may read them.
        #[arg(long, conflicts_with = "undo")]
        note: Option<String>,
        /// Take this verdict back.
        #[arg(long)]
        undo: bool,
        /// The memory corpus the id lives in. Without it, every
        /// memory-scoped kb on the daemon is searched.
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// The missing in-session correction verb: an agent that
    /// discovers a recalled memory is WRONG posts an ordinary `[kb-flag]`
    /// comment (kb-comments/1, invariant #6) rather than silently ignoring
    /// it or reaching for a full `remember --supersedes`/`forget`. Refuses
    /// when an OPEN flag already exists on this memory (resolve it first).
    // Provenance: CT-C1
    Flag {
        /// Memory (artifact) id.
        id: String,
        /// Why this memory is wrong.
        #[arg(long)]
        reason: String,
        /// The memory corpus the id lives in. Without it, every
        /// memory-scoped kb on the daemon is searched.
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum FleetAction {
    /// Status — health sweep across every daemons.toml entry:
    /// identity (version/build/uptime) + per-kb docs and open errors.
    /// Unreachable daemons are report rows, not failures.
    Status {
        /// Emit the raw per-daemon JSON array instead of the table.
        #[arg(long)]
        json: bool,
    },
    /// Replicate — diff artifact ids across every configured daemon
    /// for the given kb. Prints per-daemon `have / missing` counts +
    /// the missing-id lists. Optional `--copy-to <DIR>` downloads each
    /// missing-anywhere artifact into a local directory keyed by id
    /// (the operator's transport — rsync/scp/manual — moves it into
    /// the replica's source path).
    Replicate {
        #[arg(long)]
        kb: String,
        /// Daemon name (from daemons.toml) to use as the canonical
        /// source when `--copy-to` is set. Defaults to "first
        /// reachable daemon that holds the doc".
        #[arg(long)]
        src: Option<String>,
        /// Local directory to write `<id>.html` files into for every
        /// artifact missing on at least one daemon. Created if absent.
        #[arg(long)]
        copy_to: Option<PathBuf>,
    },
    /// Write `~/.config/kb/daemons.toml` (or `$KB_DAEMONS_FILE`) with the
    /// daemons named by repeated `--daemon name=url` flags. Refuses to
    /// overwrite an existing file unless `--force`.
    Init {
        /// Daemon to record, as `name=url`. Repeatable.
        #[arg(long = "daemon", value_name = "NAME=URL")]
        daemon: Vec<String>,
        /// Overwrite an existing address book. Without this, an existing
        /// file is left untouched.
        #[arg(long)]
        force: bool,
    },
    /// Probe each named daemon's `/healthz`. Prints `ok` or `fail` per
    /// name. A missing address book is a warning, not an error.
    Doctor,
}

/// The three SLO verbs. `--kb` is optional everywhere: it resolves
/// through `http::resolve_default_kb`, so a single-kb daemon needs no flag.
// Provenance: CT-F5
#[derive(Subcommand, Debug, Clone)]
enum SloAction {
    /// Current indicators for one corpus (`GET /api/kb/{kb}/slo`). Reads
    /// only; nothing is written and nothing is judged beyond printing the
    /// status each target implies.
    Status {
        #[arg(long)]
        kb: Option<String>,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Append one reading to the append-only snapshot log. Every run lands
    /// — there is no skip-if-unchanged, because a flat line is itself the
    /// signal. The daemon never snapshots on its own; this verb (or an
    /// operator's cron) is the only writer.
    Snapshot {
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Read the append-only snapshot log, newest first.
    Log {
        #[arg(long)]
        kb: Option<String>,
        /// Rows to return (server clamps to 1..=1000).
        #[arg(long, default_value_t = 100)]
        limit: u32,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum AtlasAction {
    /// Trigger an atlas recompute on the daemon and tail SSE for the
    /// `atlas.recompute.complete` frame.
    Recompute {
        #[arg(long)]
        kb: String,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Recluster only — re-runs k-means on existing atlas coords
    /// without touching the UMAP/PCA layout. Cheap (no O(n²) KNN);
    /// rebalances cluster colors when `--k` differs from the default.
    Recluster {
        #[arg(long)]
        kb: String,
        /// Cluster count. Defaults to the kb's resolved √n (capped
        /// at `MAX_CLUSTERS = 12`).
        #[arg(long)]
        k: Option<usize>,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Labels — deterministic c-TF-IDF top terms per atlas cluster,
    /// last refreshed at the most recent recompute/recluster.
    Labels {
        #[arg(long)]
        kb: String,
        #[arg(long)]
        json: bool,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Points — the FULL-corpus atlas point set (M-a), fixing the paged
    /// gallery `?projection=atlas` route's silent truncation past its
    /// 200-doc default `limit` on large corpora. One `GET
    /// /api/kb/{kb}/atlas/points` round-trip; memoised server-side per
    /// index generation, so repeat calls are cheap.
    Points {
        #[arg(long)]
        kb: String,
        #[arg(long)]
        json: bool,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
    },
    /// History — the corpus time-lapse frame list, newest
    /// first. Frames start EMPTY: nothing in kb retains a past layout or a
    /// past embedding, so there is nothing to show until recomputes
    /// accumulate going forward.
    History {
        #[arg(long)]
        kb: String,
        #[arg(long)]
        json: bool,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Show — one time-lapse frame's points, Procrustes-aligned
    /// SERVER-SIDE against `--align-to` (default: the newest frame), plus
    /// the fit's residual. Every frame is labelled 'recorded' or
    /// 'reconstructed'.
    Show {
        /// Frame id (from `kb atlas history`).
        id: i64,
        #[arg(long)]
        kb: String,
        /// Align this frame onto another frame's coordinate space.
        /// Defaults to the newest frame.
        #[arg(long = "align-to")]
        align_to: Option<i64>,
        #[arg(long)]
        json: bool,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Backfill — seed the time-lapse with RECONSTRUCTED frames:
    /// for each of `--frames` evenly-spaced mtime cut points, today's
    /// embeddings laid out over the docs that existed then. Prints the plan
    /// (each cut point + its doc count) BEFORE any work runs, then the
    /// result. A reconstruction is NOT history — nothing in kb retains a
    /// past layout or a past embedding — and every frame it writes is
    /// stamped `reconstructed` on every surface that shows it.
    Backfill {
        #[arg(long)]
        kb: String,
        /// Cut points to reconstruct (1–12; server default 8). Each frame is
        /// a full layout pass over its subset, so this is a direct
        /// multiplier on the most expensive per-kb job.
        #[arg(long)]
        frames: Option<u32>,
        #[arg(long)]
        json: bool,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Prune — explicit operator retention: drop all but the newest
    /// `--keep` frames. The insert path already self-prunes to
    /// `DEFAULT_ATLAS_FRAMES_KEEP` (24) on every recompute/recluster; this
    /// is for an operator who wants a tighter bound right now.
    Prune {
        #[arg(long)]
        kb: String,
        /// Frames to retain (newest-first). Required — there is no
        /// sensible implicit default for an explicit prune.
        #[arg(long)]
        keep: u32,
        #[arg(long)]
        json: bool,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Field — the dual-field atlas's operator half: a JSON
    /// Canvas overlay the operator hand-positions, sitting alongside the
    /// machine layout above. `kb atlas field` prints the raw canvas;
    /// `kb atlas field set --file <path|->` replaces it; `kb atlas field
    /// diff` scores where the two layouts disagree. Geometry lives in the
    /// corpus as `atlas/operator.canvas` — ONE sidecar per kb, not part of
    /// any reading list or board. Unlike `Board`/`BoardAction`, the bare
    /// (show) form takes no positional at all, so `action` is a plain
    /// `Option<_>` with its own `--kb`/`--json`/`--daemon` living directly
    /// on this variant — no `external_subcommand` catch-all needed (that
    /// trick exists only to disambiguate a bare positional from an unknown
    /// subcommand name, which doesn't arise here).
    Field {
        #[command(subcommand)]
        action: Option<AtlasFieldAction>,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        /// Force HTTP against this daemon URL.
        #[arg(long)]
        daemon: Option<String>,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum BenchAction {
    /// Memory-recall policy bench. Calls a throwaway daemon's recall route
    /// for every row of a labelled fixture: the shipped request (hook
    /// limit, floor on) and a top-50 no-floor pool, each with and without
    /// context composition; scores the shipped arm from its own request
    /// and the content / ce arms from the pool with a pinned clock, and
    /// prints an aggregates-only report. Internal policy validation, not a
    /// leaderboard.
    Recall(commands::recall_bench::RecallArgs),
    /// Scaffold a `queries.jsonl` template by sampling N artifacts at
    /// random from a corpus dir. Writes lines with an empty `query`
    /// field and a `relevant` array pre-seeded with the sampled
    /// artifact id — the operator edits the file by hand, replacing
    /// the empty query with the search phrase they want to evaluate
    /// and (optionally) extending the relevant array.
    Init {
        /// Corpus directory (the kb's `path` in kb.toml).
        #[arg(long)]
        corpus: PathBuf,
        /// Output file path. Must not exist (the bench refuses to
        /// overwrite labelled query sets accidentally; delete the
        /// file by hand if you want to re-scaffold).
        #[arg(long)]
        output: PathBuf,
        /// How many queries to scaffold. The operator may add more
        /// by hand later; the bench doesn't care how many lines the
        /// final file has.
        #[arg(long, default_value_t = 40)]
        n: usize,
        /// RNG seed for the random sample. Identical seeds produce
        /// identical scaffolds (useful when several labellers want
        /// to start from the same set).
        #[arg(long, default_value_t = 0xb33f)]
        seed: u64,
    },
    /// Drive `kb search` against a live daemon and print the top hits
    /// (id + title + path) so the operator can pick which artifact
    /// ids belong in a query's `relevant` array. Read-only.
    Discover {
        /// The kb to query (must exist on the daemon).
        #[arg(long)]
        kb: String,
        /// The search query.
        #[arg(long, short = 'q')]
        query: String,
        /// Number of hits to print.
        #[arg(long, default_value_t = 20)]
        limit: u32,
        /// Search mode (hybrid / semantic / keyword).
        #[arg(long, default_value = "hybrid")]
        mode: String,
        /// Override daemon URL. Defaults to the daemon resolved from
        /// `~/.config/kb/daemons.toml` or `http://127.0.0.1:4000`.
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Drive the bake-off: load a queries.jsonl, run each query
    /// against every (kb × mode), compute Recall@{1,5,10}, MRR, and
    /// nDCG@10, write a markdown + json report side-by-side. Refuses
    /// to run if any query row has an empty `query` field.
    Run {
        /// Path to the labelled queries.jsonl file. One row = one
        /// query + relevant-ids array (see `kb bench init`).
        #[arg(long)]
        queries: PathBuf,
        /// Comma-separated kb names to drive. Each kb must already be
        /// up on the daemon. Example:
        /// `--kbs research-small,research-base,research-large`.
        #[arg(long, value_delimiter = ',')]
        kbs: Vec<String>,
        /// Comma-separated search modes. Defaults to hybrid+semantic
        /// so the operator can compare embedding-only vs full-fusion
        /// performance per model.
        #[arg(long, value_delimiter = ',', default_value = "hybrid,semantic")]
        modes: Vec<String>,
        /// k for Recall@k (multi-value: `--k 1 --k 5 --k 10`).
        /// nDCG is always computed at the largest k.
        #[arg(long, default_values_t = [1u32, 5, 10])]
        k: Vec<u32>,
        /// Override daemon URL.
        #[arg(long)]
        daemon: Option<String>,
        /// Markdown report path. Empty = print to stdout.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Machine-readable JSON report path. Empty = skip.
        #[arg(long)]
        json: Option<PathBuf>,
        /// Prior `--json` report to diff against. When set, every metric
        /// cell in the markdown report gains a signed Δ-from-baseline
        /// annotation (e.g. `0.812 (+0.031)`) — the gate for shipping a
        /// relevance change.
        #[arg(long)]
        baseline: Option<PathBuf>,
        /// Also score one federated cell per mode (kb label `*`): the
        /// query goes out with `scope=all` and no `kb=`. Label relevance
        /// as `kb:id` for exact (kb,id) scoring; bare ids match on id
        /// alone.
        #[arg(long)]
        federated: bool,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum ModelAction {
    /// Print the model registry: name, dim, license, status (downloaded /
    /// remote), used-by which kbs.
    List,
    /// Download a model into the XDG cache. Triggers fastembed's hf-hub
    /// pull on first call (~130 MB for bge-small).
    Download {
        name: String,
        /// Air-gapped install from a pre-downloaded tarball.
        #[arg(long)]
        from: Option<PathBuf>,
    },
    /// Set the embedding model for a kb (writes to kb.toml).
    Set {
        name: String,
        #[arg(long)]
        kb: Option<String>,
        /// When the new model has the SAME embedding
        /// dimension as the old one, take out all old vectors (per-row
        /// UPDATE, no table drop), wherever the old model was set. The
        /// daemon must be stopped; its next start embeds every document
        /// again. Without it, `kb reindex` does that once the daemon runs
        /// with the new model. Different-dim swaps
        /// still require a full reindex; the daemon's `Storage::open`
        /// enforces dim agreement between disk and the configured
        /// model, so a different-dim swap would refuse to open the
        /// kb until either the dataset is dropped or the config is
        /// reverted. The CLI surfaces a clear error.
        // Provenance: v0.3 G4
        #[arg(long)]
        in_place: bool,
    },
    /// Remove a model from the cache. Refuses if any kb references it
    /// (override with --force; those kbs lose hybrid+semantic search).
    Rm {
        name: String,
        #[arg(long)]
        force: bool,
    },
}

/// `kb proposals` subcommands. Bare `kb proposals` (no
/// subcommand) defaults to `list`, mirroring `kb daemon`/`kb config`.
// Provenance: W2.15b
#[derive(Subcommand, Debug)]
enum ProposalsAction {
    /// List queued proposals (`GET /api/proposals`), fleet-wide unless
    /// `--kb` narrows it. This is the default when no subcommand is given.
    List {
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        daemon: Option<String>,
    },
    /// Approve a proposal — writes the memory (the exact `kb remember`
    /// path) and removes it from the queue.
    Approve {
        id: String,
        /// The kb the proposal lives in (else the sole configured kb).
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Reject (discard) a proposal — removes it from the queue, no memory
    /// is written.
    Reject {
        id: String,
        #[arg(long)]
        kb: Option<String>,
        #[arg(long)]
        daemon: Option<String>,
    },
}

/// The flags every `kb slate` verb shares (design §9 "CLI (the
/// protocol)"). `global = true` so they may be written before OR after the
/// verb: the hooks call `kb slate open --hybrid --budget 2000
/// --session-id … --cwd … --json`, and an agent typing
/// `kb slate found "…" --ref path:x` must work the same way.
// Provenance: SL3
#[derive(Args, Debug)]
pub(crate) struct SlateCommon {
    /// The slate's slug. Default: the git MAIN checkout's basename for
    /// `--cwd` (never `--show-toplevel` — a linked worktree must not
    /// fragment into its own slate).
    #[arg(long, global = true)]
    slate: Option<String>,
    /// Derive the slug (and stamp `prov.cwd`) from this directory instead
    /// of the process cwd. Hooks pass the session's real cwd.
    #[arg(long, global = true)]
    cwd: Option<PathBuf>,
    /// Topic for this post. On `open` it also DECLARES the session topic
    /// (written to `~/.cache/kb/slate-topic-<sid>`), which later posting
    /// verbs then default to. On a read it is a `?topic=` filter.
    #[arg(long, global = true)]
    topic: Option<String>,
    /// Transcript session id. Ladder: this flag > `$KB_SESSION_ID` >
    /// `$CLAUDE_CODE_SESSION_ID` > `$GROK_SESSION_ID` > the fresh repo-keyed
    /// marker > the legacy global `current-session` file (flagged, stderr
    /// note) > none (the daemon stamps `unattributed`). NEVER a job id
    /// (invariant #11).
    #[arg(long = "session-id", global = true)]
    session_id: Option<String>,
    /// claude | codex | opencode | grok | omp. Default `$KB_HARNESS`,
    /// else the harness of the session env var that supplied the id, else a
    /// flagged `claude` guess; an unknown value is a 400.
    #[arg(long, global = true)]
    harness: Option<String>,
    /// Model id to record on the post's provenance.
    #[arg(long, global = true)]
    model: Option<String>,
    /// agent (default) | human | import. Client-declared, never verified.
    #[arg(long, global = true)]
    origin: Option<String>,
    /// `--as you` — post as the operator (`origin: human`). Required for
    /// `pin`/`unpin`.
    #[arg(long = "as", global = true)]
    as_who: Option<String>,
    /// Dispatcher job id: rides `prov.job_id` plus a `job:<ulid>` ref, and
    /// implies `--origin import`.
    #[arg(long, global = true)]
    job: Option<String>,
    /// Typed ref, repeatable (≤8): path:… | kb:<kb>/<id> | mem:<id> |
    /// session:<id> | job:<ulid> | commit:<sha> | post:#n | plan:<f>#<a>.
    #[arg(long = "ref", global = true)]
    r#ref: Vec<String>,
    /// The post this one is about (`answer`/`done`/`drop`/`mark` set it
    /// from their positional; this is the escape hatch).
    #[arg(long, global = true)]
    re: Option<u64>,
    /// Supersede this post (a change, same kind — `edit` is the sugar).
    #[arg(long, global = true)]
    supersedes: Option<u64>,
    /// Markdown body (`-` reads stdin). Everything after a line's first
    /// newline becomes the body when this is absent.
    #[arg(long, global = true)]
    body: Option<String>,
    #[arg(long, global = true)]
    daemon: Option<String>,
    #[arg(long, global = true)]
    json: bool,
}

// Provenance: DISP12
#[derive(Subcommand, Debug)]
enum DispatchAction {
    /// Acts, newest first (approve/deny/outcome rows feed an act's state and
    /// its `show` thread; they are not list items).
    Ls {
        /// Acts sent or received by this CLAIMED session id, plus acts
        /// whose parent chain passes through one.
        #[arg(long)]
        session: Option<String>,
        /// csv of derived states; `refused` matches every `refused:<reason>`.
        #[arg(long)]
        state: Option<String>,
        /// Only the acts waiting for the operator's tap (`--state
        /// pending-operator`). Read-only: no verb approves.
        #[arg(long, conflicts_with = "state")]
        pending: bool,
        /// Only the thread under this root act (`d-<n>`).
        #[arg(long)]
        root: Option<String>,
        /// csv of act kinds: start,send,answer,ask,stop,resume,reply,interrupt,rule,policy.
        #[arg(long)]
        kind: Option<String>,
        /// Page size (default 50, max 200).
        #[arg(long)]
        limit: Option<usize>,
        /// Seq to page from (exclusive), as printed by the previous page.
        #[arg(long)]
        cursor: Option<u64>,
    },
    /// One act: its derived state, parent/root, children and the outcome rows
    /// that acted on it.
    Show { id: String },
    /// LIST the operator's standing permission rules (DISP43): scope, tool,
    /// pattern, effect, time left and how often each decided. Read-only: no
    /// verb creates or revokes a rule, that is the operator's gesture on the
    /// Dispatch board. Exit 0 listed · 1 error.
    Rules,
    /// Block until the act is replied to or can never be. Exit 0 replied · 1
    /// error · 2 unknown id · 4 still open at the timeout · 5 gone (refused,
    /// expired, cancelled, ended). With `--until`: 0 the state was reached ·
    /// 3 `refused:*` · 5 expired, cancelled or ended.
    Wait {
        id: String,
        /// Seconds (default 3600; 0 = forever).
        #[arg(long, default_value_t = 3600)]
        timeout: u64,
        /// Stop at this state instead of waiting for the reply.
        #[arg(long, value_parser = ["delivered", "seen", "replied", "terminal"])]
        until: Option<String>,
    },
    /// Follow `dispatch.updated`: print new acts and state changes (the
    /// current ledger is seeded silently first).
    Watch {
        /// Only acts of this claimed session (and its threads).
        #[arg(long)]
        session: Option<String>,
        /// Stop after this many seconds (default: run until interrupted).
        #[arg(long)]
        timeout: Option<u64>,
    },
    /// Start a new session in a directory and hand it a first prompt. The
    /// daemon records the act (the sender is the claimed `KB_SESSION_ID`,
    /// never verified), enforces the caps, creates the terminal and pastes
    /// the prompt once the child is ready. Prints the act id and how to wait:
    /// `kb dispatch wait d-N`. Exit 0 accepted (queued, or pending the
    /// operator's tap) · 1 error · 3 refused (a cap, a pause, a blocked
    /// target). Needs `[dispatch]` and `[terminal]` enabled. A first prompt
    /// starting with `/` is a slash command: a built-in that opens a panel is
    /// refused (`slash-panel`), and one kb does not know always waits for the
    /// operator.
    New {
        /// Working directory of the new session (made absolute).
        #[arg(long)]
        cwd: String,
        /// The harness to run.
        #[arg(long, value_parser = ["claude", "omp"])]
        harness: String,
        /// Claim this session as the parent (default: you; naming another
        /// session needs the operator's tap).
        #[arg(long)]
        parent_session: Option<String>,
        /// The first prompt, or `-` to read it from stdin.
        #[arg(required = true, num_args = 1..)]
        prompt: Vec<String>,
    },
    /// Send a message to a session of your OWN chain (a child you started,
    /// by session id or by its start act `d-N`). The sender is the claimed
    /// `KB_SESSION_ID`, never verified. Any other target is recorded
    /// `pending-operator` and nothing is delivered. A busy target is held and
    /// delivered at its next turn end. Exit 0 accepted (delivered, queued or
    /// pending the operator) · 1 error · 3 refused (a pause, a cap, a blocked
    /// or hands-off target, a duplicate, a cycle, an unknown target). A text
    /// starting with `/` is a slash command: a built-in that opens a panel is
    /// refused (`slash-panel`), and one kb does not know always waits for the
    /// operator, even on your own chain.
    Send {
        /// The target session id, or the start act (`d-N`) that made it.
        to: String,
        /// The message, or `-` to read it from stdin.
        #[arg(required = true, num_args = 1..)]
        text: Vec<String>,
    },
    /// Launch a FINISHED session again and send it a message: the daemon
    /// starts the harness with that session's own resume id in its working
    /// directory, then pastes the message once it is ready. Any chain member
    /// id of a long (segmented) session resolves to the same session. A
    /// session of your own chain is resumed at once; any other is recorded
    /// `pending-operator` with a cost hint. Refused: still running (use
    /// `send`), never captured, no known directory or harness, too large.
    /// Same exits as `send`: 0 accepted · 1 error · 3 refused. A message
    /// starting with `/` follows `send`'s slash-command rules.
    Resume {
        /// The finished session id (any member of its chain).
        session: String,
        /// The message, or `-` to read it from stdin.
        #[arg(required = true, num_args = 1..)]
        text: Vec<String>,
    },
    /// Stop an act. A queued act of yours is cancelled and its text dropped;
    /// a running child you started is not interrupted and no terminal is
    /// killed, but nothing more is delivered to it or its descendants. Any
    /// other act is recorded `pending-operator`. An act that already ended
    /// (a start that went `refused:not-ready` after 60 s, say) is final:
    /// refused, and the answer names its final state. Exit 0 accepted · 1
    /// error · 2 unknown act · 3 refused (e.g. already final).
    Stop {
        /// The act to stop (`d-N`).
        id: String,
    },
    /// PROPOSE a decision on a Claude permission request (DISP42). It never
    /// decides: the proposal is a second card that names you (the claimed
    /// `KB_SESSION_ID`) and waits for the operator's tap; the request itself
    /// stays pending. Exit 0 accepted (pending the operator) · 1 error · 2
    /// unknown act · 3 refused.
    Permit {
        /// The permission request (`d-N`).
        id: String,
        /// Propose to allow this one call.
        #[arg(long, conflicts_with = "deny", required_unless_present = "deny")]
        allow: bool,
        /// Propose to deny it.
        #[arg(long)]
        deny: bool,
    },
    /// Answer an act that was addressed to you: the text goes to the act's
    /// sender. Exit 0 accepted · 1 error · 2 unknown act · 3 refused.
    Reply {
        /// The act you are answering (`d-N`).
        id: String,
        /// The answer, or `-` to read it from stdin.
        #[arg(required = true, num_args = 1..)]
        text: Vec<String>,
    },
    /// Answer a question a Claude session asked (`AskUserQuestion`) and the
    /// ask hook recorded (DISP41). One `--option` per question, each EXACTLY
    /// one of the offered labels (free text is not supported). The sender is
    /// the claimed `KB_SESSION_ID`: an agent's answer is always recorded
    /// `pending-operator` and only the operator's tap releases it; the
    /// question closes soon after it was asked. Exit 0 accepted · 1 error · 2
    /// unknown question · 3 refused (stale question, a label that was not
    /// offered, a pause, answering is off).
    Answer {
        /// The question act (`d-N`).
        id: String,
        /// The label to choose; repeat once per question, in order.
        #[arg(long = "option", required = true)]
        option: Vec<String>,
    },
    /// Ask a SIDE QUESTION of a live session without touching it (DISP36).
    /// The act is recorded like a `send` (a child of your own chain is free,
    /// any other target waits for the operator's tap and this verb waits
    /// with it). Once released, THIS command runs the harness's own fork of
    /// the target locally (the daemon spawns nothing), records the fork's
    /// session and answer as a linked reply, and prints the answer. The
    /// target's terminal and transcript are never written. A fork loads the
    /// target's working context, so it costs real tokens on your account
    /// (roughly 190k input tokens for a large session). Needs `[dispatch]`
    /// enabled and a local daemon (or the daemon token). Exit 0 answered · 1 error · 2 unknown act
    /// or target · 3 refused (denied, expired, a pause, a cap, an
    /// unsupported harness, dispatch off) · 4 the fork timed out · 5 the fork
    /// failed.
    Ask {
        /// The target session id, or the start act (`d-N`) that made it.
        to: String,
        /// Most turns the fork may take (default 3, 1 to 10).
        #[arg(long, default_value_t = commands::dispatch_ask::DEFAULT_MAX_TURNS)]
        max_turns: u32,
        /// Seconds before the fork is killed (default 300, 10 to 1800).
        #[arg(long, default_value_t = commands::dispatch_ask::DEFAULT_TIMEOUT_SECS)]
        timeout: u64,
        /// The question, or `-` to read it from stdin.
        #[arg(required = true, num_args = 1..)]
        question: Vec<String>,
    },
    /// The omp extension's seam (not a human verb): take the text of an act
    /// held for this session, ONCE. Prints only the daemon-composed text
    /// (`--json`: `{id, text}`, plus `interrupt: true` for an approved
    /// interrupt). Exit 0 claimed · 1 error · 2 unknown act ·
    /// 3 refused (not the target, already claimed, not queued, a pause,
    /// hands-off, expired, bound to kb-term, not loopback or token). The daemon
    /// answers it on loopback or with the daemon token.
    Claim {
        /// The act (`d-N`).
        id: String,
        /// The target session claiming it (its own id).
        #[arg(long)]
        session: String,
    },
    /// The omp extension's seam: say what happened to a claimed act. Only the
    /// session that claimed it may report, once. Exit 0 reported · 1 error ·
    /// 2 unknown act · 3 refused (not the claimer, already reported, a
    /// pause, the rate cap). Like `claim`, the daemon answers `report` to a
    /// loopback caller OR the daemon token.
    Report {
        /// The act (`d-N`).
        id: String,
        /// The session that claimed it.
        #[arg(long)]
        session: String,
        /// What happened.
        #[arg(long, value_parser = ["delivered", "failed"])]
        outcome: String,
        /// For `failed`: extension-failed (default), not-idle, send-error,
        /// unsupported or interrupt-unsupported.
        #[arg(long)]
        reason: Option<String>,
    },
    /// Ask to STOP a session's current turn and then deliver a message
    /// (Esc, then the text). It ALWAYS waits for the operator's tap, even
    /// for a child you started: nothing is sent until they approve, and no
    /// verb approves. A target that is not working when they approve just
    /// gets the message. Exit 0 accepted (pending the operator) · 1 error ·
    /// 3 refused (a pause, a cap, a finished or blocked target, an
    /// unsupported harness, a duplicate, a cycle, an unknown target). A
    /// message starting with `/` follows `send`'s slash-command rules.
    Interrupt {
        /// The target session id, or the start act (`d-N`) that made it.
        to: String,
        /// The message, or `-` to read it from stdin.
        #[arg(required = true, num_args = 1..)]
        text: Vec<String>,
    },
}

#[derive(Subcommand, Debug)]
enum GroupAction {
    /// The open groups, and where this terminal stands (what `kb group` prints).
    List {
        /// The session-start hook's text, or nothing.
        #[arg(long, hide = true)]
        hint: bool,
    },
    /// Put this terminal in an open group. Once, and only while it has no place;
    /// the operator can undo it.
    Join {
        #[arg(required = true, num_args = 1..)]
        name: Vec<String>,
        /// Default: the session the environment names, if any.
        #[arg(long)]
        session_id: Option<String>,
    },
    /// Make a group and put this terminal in it, for work that will clearly take
    /// several sessions. One for each session, only while the terminal has no
    /// place; the operator can undo it.
    New {
        /// Short: letters, digits, spaces and simple signs, at most 40.
        #[arg(required = true, num_args = 1..)]
        name: Vec<String>,
        /// Also when an open group has almost this name.
        #[arg(long)]
        anyway: bool,
        /// Default: the session the environment names, if any.
        #[arg(long)]
        session_id: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
enum IdeaAction {
    /// Write one down. The same title twice is one idea.
    Add {
        /// One line that says what it is (at most 160 characters).
        #[arg(required = true, num_args = 1..)]
        title: Vec<String>,
        /// Why, how, how much work: whoever starts it reads this.
        #[arg(long)]
        body: Option<String>,
        /// The name of the project's folder. Default: the one you are in.
        #[arg(long)]
        project: Option<String>,
    },
    /// The ones that are not done, of the project you are in.
    List {
        #[arg(long, conflicts_with = "all")]
        project: Option<String>,
        /// Of every project.
        #[arg(long)]
        all: bool,
        /// Also the newest done ones.
        #[arg(long)]
        done: bool,
    },
    /// One idea, whole.
    Show { id: String },
    /// It is built, or not needed any more.
    Done { id: String },
    /// It is to be started again.
    Reopen { id: String },
    /// Take it off the list.
    Drop { id: String },
}

#[derive(Subcommand, Debug)]
enum SlateAction {
    /// The digest — read this first, and again after /compact.
    Open {
        /// Character budget (never tokens). Default 6000, or 2000 with
        /// `--hybrid`.
        #[arg(long)]
        budget: Option<usize>,
        /// No budget truncation at all.
        #[arg(long)]
        all: bool,
        /// The session-start block: NOW/WARN/unacknowledged HAND in full,
        /// up to six live takes on one line each, counts for the rest.
        #[arg(long)]
        hybrid: bool,
    },
    /// Unfold one post: its body, resolved refs and the thread beneath it.
    Show { post: String },
    /// Posts and hides since your cursor (the per-prompt hook lane).
    Delta {
        #[arg(long)]
        since: Option<u64>,
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long)]
        budget: Option<usize>,
        /// Narrow to these kinds, csv (e.g.
        /// `now,warn,hand,ask,answer`, the push adapters' hybrid subset).
        /// An unknown word is the server's 400 `bad-kind`.
        // Provenance: D26 (v0.42)
        #[arg(long)]
        kinds: Option<String>,
    },
    /// What was dropped or edited away, by whom, why.
    History {
        #[arg(long)]
        since: Option<u64>,
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Explicitly report a cursor for adapters that don't
    /// route through `open`/`delta`. Defaults `--seq` to the local cursor
    /// marker's value.
    // Provenance: D27 (v0.42)
    Cursor {
        #[arg(long)]
        seq: Option<u64>,
    },
    /// The pinned status line for a topic (only the session driving the
    /// milestone rewrites it).
    Now {
        #[arg(required = true, num_args = 1..)]
        line: Vec<String>,
    },
    /// A standing rule for everyone on this project. Never ages off.
    Warn {
        #[arg(required = true, num_args = 1..)]
        line: Vec<String>,
    },
    /// Claim a path or a task. `<subject>` may be `#n` to accept a hand.
    Take {
        subject: String,
        #[arg(required = true, num_args = 1..)]
        line: Vec<String>,
        /// Post it CONTESTED anyway (the holder is told in their delta).
        #[arg(long)]
        anyway: bool,
        /// Reclaim a stale take. A live one still 409s.
        #[arg(long)]
        over: Option<u64>,
    },
    /// Close a post with its outcome.
    Done {
        post: String,
        #[arg(required = true, num_args = 1..)]
        line: Vec<String>,
        /// Leave the target OPEN with your state attached instead.
        #[arg(long, num_args = 0..=1, default_missing_value = "")]
        abandoned: Option<String>,
    },
    /// Offer work to whoever picks it up (the what/where/next/what-is-red
    /// packet; everything after the first newline becomes the body).
    Hand {
        subject: String,
        #[arg(required = true, num_args = 1..)]
        line: Vec<String>,
        /// Suggest a harness.
        #[arg(long)]
        to: Option<String>,
    },
    /// An open question. Must end in `?`.
    Ask {
        #[arg(required = true, num_args = 1..)]
        line: Vec<String>,
        /// Who the question is for: `you` (the operator; `operator` and
        /// `human` are aliases), a harness, or `any` (the default).
        #[arg(long)]
        to: Option<String>,
    },
    /// Block until an ask is answered or closed (read-only). Exit 0
    /// resolved, 4 timed out still open, 5 gone (not found, dropped,
    /// rotated, closed), 1 error or stopped.
    Wait {
        post: String,
        /// Give up after this many seconds (exit 4); 0 waits forever.
        #[arg(long, default_value_t = 3600)]
        timeout: u64,
        /// Exit when this pid is no longer alive. Not required.
        #[arg(long = "parent-pid")]
        parent_pid: Option<u32>,
    },
    /// Answer an ask.
    Answer {
        post: String,
        #[arg(required = true, num_args = 1..)]
        line: Vec<String>,
    },
    /// A verified fact. Needs at least one `--ref` (post a guess as `idea`).
    Found {
        #[arg(required = true, num_args = 1..)]
        line: Vec<String>,
    },
    /// A hypothesis — no ref required, and never asserted as fact.
    Idea {
        #[arg(required = true, num_args = 1..)]
        line: Vec<String>,
    },
    /// A dead end, so nobody repeats it.
    Tried {
        #[arg(required = true, num_args = 1..)]
        line: Vec<String>,
        /// What went wrong.
        #[arg(long)]
        failed: Option<String>,
        /// This retires idea/found #n — appends `(was #n)` to the line and
        /// drops nothing.
        #[arg(long)]
        was: Option<u64>,
    },
    /// Remove a post (an attributed tombstone; `history` keeps the record).
    Drop {
        post: String,
        #[arg(required = true, num_args = 1..)]
        line: Vec<String>,
        /// Required to drop a LIVE other session's now/warn/take/unack hand.
        #[arg(long)]
        anyway: bool,
    },
    /// Change a post: a superseding post of the same kind.
    Edit {
        post: String,
        #[arg(required = true, num_args = 1..)]
        line: Vec<String>,
        #[arg(long)]
        anyway: bool,
    },
    /// Circle someone else's post (+1, once per session per post).
    Mark {
        post: String,
        #[arg(num_args = 0..)]
        line: Vec<String>,
        /// Operator only (`--as you`).
        #[arg(long, conflicts_with = "unpin")]
        pin: bool,
        /// Operator only (`--as you`).
        #[arg(long)]
        unpin: bool,
    },
    /// Pin a post so it is never truncated or displaced (operator only).
    Pin { post: String },
    /// Remove a pin (operator only).
    Unpin { post: String },
    /// Move a lesson somewhere durable, then `done` the post.
    Promote {
        post: String,
        /// memory | note | plan.
        #[arg(long)]
        to: String,
        /// Plan file for `--to plan`. Default `$KB_PLAN_FILE`.
        #[arg(long)]
        plan: Option<PathBuf>,
        /// Memory corpus for `--to memory` (else the usual resolution).
        #[arg(long)]
        kb: Option<String>,
        /// Which note `--to note` appends to (id / path / unique filename).
        #[arg(long)]
        note: Option<String>,
    },
    /// Freeze the slate with a final NOW line.
    Close { line: Vec<String> },
    /// Unfreeze a closed slate (appends nothing).
    Reopen,
    /// Archive this generation's ledger and start a fresh one.
    Rotate,
    /// Follow `slate.updated` and print other sessions' new posts.
    Watch {
        /// Exit after the first surfaced post.
        #[arg(long)]
        once: bool,
        /// Idle timeout in seconds.
        #[arg(long)]
        timeout: Option<u64>,
        /// Exit when this pid is no longer alive. Not required.
        #[arg(long = "parent-pid")]
        parent_pid: Option<u32>,
    },
    /// Counts, never a verdict: hands, takes, asks, tried, provenance.
    Stats {
        /// Also print the measurable design-doc dry-run conditions (posts
        /// from other sessions and non-Claude harnesses, old takes still
        /// blocking) as counts beside their thresholds. No verdict.
        #[arg(long)]
        design_checks: bool,
    },
    /// Every slate on this daemon.
    Ls,
    /// Structural lint: contested takes, stale hands, answered-but-open
    /// asks, caps near their limit, token-shaped lines.
    Doctor,
}

#[tokio::main]
async fn main() -> Result<()> {
    #[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
    allocator::install_reader();

    // Lance memory tuning, applied before any lance call. Two knobs:
    //
    // - LANCE_BYPASS_SPILLING (any value) — disable the FairSpillPool +
    //   DiskManager and let DataFusion run unbounded (default pool).
    //   Right for a workstation: no spill-to-disk cost, no per-op cap.
    //   Without this, multi-kb parallel merge_inserts saturate the
    //   shared 100MB default pool and fail with "Resources exhausted:
    //   Failed to allocate additional N MB for ExternalSorter[0]".
    //
    // - LANCE_MEM_POOL_SIZE (bytes) — pool size when spilling IS used.
    //   Bumped 100MB → 512MB as a belt for any operator who explicitly
    //   sets LANCE_BYPASS_SPILLING="" to re-enable spilling.
    //
    // Operator overrides win for both (only set when unset).
    //
    // Safe: we run before any spawned tokio worker touches env, and
    // before any lance call. set_var on a single-threaded process is
    // sound; the `unsafe` is for the Rust 1.86+ API.
    if std::env::var_os("LANCE_BYPASS_SPILLING").is_none() {
        unsafe {
            std::env::set_var("LANCE_BYPASS_SPILLING", "1");
        }
    }
    if std::env::var_os("LANCE_MEM_POOL_SIZE").is_none() {
        unsafe {
            std::env::set_var("LANCE_MEM_POOL_SIZE", "536870912");
        }
    }

    let cli = Cli::parse();
    // L1 — the daemon-start path defers init to `commands::daemon::run`,
    // which layers the ndjson file appender (it needs the config-derived
    // state paths, unknown here) on top of the same stderr layer. Every
    // other verb initializes the stderr writer here so `RUST_LOG` works.
    if !matches!(cli.cmd, Cmd::Daemon { action: None }) {
        init_tracing();
    }

    if follows_a_stream(&cli.cmd) {
        // No end of its own: without a reader it would run forever.
        return tokio::select! {
            biased;
            r = run(cli) => r,
            _ = kb_core::stdio::stdout_hangup() => Ok(()),
        };
    }
    run(cli).await
}

/// The verbs that print until interrupted and write no state, so a closed
/// stdout may cancel them anywhere. `slate watch` is absent: it polls stdout
/// itself.
fn follows_a_stream(cmd: &Cmd) -> bool {
    matches!(
        cmd,
        Cmd::Push { .. }
            | Cmd::Events { .. }
            | Cmd::Status { watch: Some(_), .. }
            | Cmd::Daemon {
                action: Some(DaemonAction::Doctor { watch: Some(_), .. })
            }
            | Cmd::Comments {
                action: CommentsAction::Watch { .. }
            }
            | Cmd::Desk {
                action: DeskAction::Wait { .. }
            }
            | Cmd::Dispatch {
                action: DispatchAction::Watch { .. },
                ..
            }
            | Cmd::Sessions {
                action: SessionsAction::Read { follow: true, .. }
                    | SessionsAction::Needs { follow: true, .. }
            }
    )
}

async fn run(cli: Cli) -> Result<()> {
    match cli.cmd {
        Cmd::Add {
            path,
            kb,
            embedding_model,
        } => commands::add::run(cli.config.as_ref(), &path, &kb, embedding_model.as_deref()),
        Cmd::Search {
            q,
            kind,
            runs,
            also,
            project,
            since,
            tool,
            kb,
            scope,
            mode,
            limit,
            category,
            offline,
            daemon,
            json,
            read_from,
            read_to,
        } => {
            let bearer = read_bearer();
            commands::search::run(
                cli.config.as_ref(),
                &q,
                kb.as_deref(),
                scope.as_deref(),
                mode.as_deref(),
                limit,
                category.as_deref(),
                offline,
                daemon.as_deref(),
                bearer.as_deref(),
                json,
                read_from.as_deref(),
                read_to.as_deref(),
                commands::search::Choices {
                    also,
                    kind,
                    runs,
                    project,
                    since,
                    tool,
                },
            )
            .await
        }
        Cmd::Show {
            reference,
            helper,
            full,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::show::run(
                &reference,
                helper.as_deref(),
                full,
                daemon.as_deref(),
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Remember {
            text,
            title,
            summary,
            kb,
            scope,
            category,
            tags,
            salience,
            decay,
            supersedes,
            r#type,
            source,
            failed,
            session_id,
            no_session,
            global,
            link,
            daemon,
            wait,
            json,
        } => {
            let bearer = read_bearer();
            commands::memory::remember(
                &text,
                title.as_deref(),
                summary.as_deref(),
                kb.as_deref(),
                scope.as_deref(),
                &category,
                tags.as_deref(),
                salience,
                decay.as_deref(),
                supersedes.as_deref(),
                r#type.as_deref(),
                source.as_deref(),
                failed,
                session_id.as_deref(),
                no_session,
                global,
                link.as_deref(),
                daemon.as_deref(),
                bearer.as_deref(),
                wait,
                json,
            )
            .await
        }
        Cmd::Recall {
            query,
            scope,
            project,
            cwd,
            limit,
            for_kb,
            no_floor,
            explain,
            transcript,
            turns,
            dedup_session,
            served_after,
            daemon,
            json,
            timeout,
        } => {
            let bearer = read_bearer();
            let query = commands::recall_ctx::query_with_context(
                &query,
                transcript.as_deref(),
                turns,
                daemon.as_deref(),
            );
            commands::memory::recall_with_timeout(
                &query,
                &scope,
                project.as_deref(),
                cwd.as_deref(),
                limit,
                for_kb.as_deref(),
                no_floor,
                explain,
                daemon.as_deref(),
                bearer.as_deref(),
                json,
                timeout,
                dedup_session,
                served_after,
            )
            .await
        }
        Cmd::Context {
            query,
            cwd,
            budget,
            session,
            no_floor,
            daemon,
            json,
            timeout,
        } => {
            let bearer = read_bearer();
            commands::context::context(
                &query,
                cwd.as_deref(),
                budget,
                session.as_deref(),
                no_floor,
                daemon.as_deref(),
                bearer.as_deref(),
                json,
                timeout,
            )
            .await
        }
        Cmd::Turn {
            prompt,
            cwd,
            session,
            deadline_ms,
            lanes,
            slate,
            slate_since,
            transcript,
            turns,
            dedup_session,
            served_after,
            daemon,
            json,
        } => {
            let bearer = read_bearer();
            let prompt = commands::recall_ctx::query_with_context(
                &prompt,
                transcript.as_deref(),
                turns,
                daemon.as_deref(),
            );
            commands::turn::turn(
                &prompt,
                cwd.as_deref(),
                session.as_deref(),
                deadline_ms,
                lanes.as_deref(),
                slate.as_deref(),
                slate_since,
                dedup_session,
                served_after,
                daemon.as_deref(),
                bearer.as_deref(),
                json,
            )
            .await
        }
        Cmd::Outbox { action } => match action {
            OutboxAction::Flush { daemon, json } => {
                let bearer = read_bearer();
                commands::memory::outbox_flush(daemon.as_deref(), bearer.as_deref(), json).await
            }
            OutboxAction::List { json } => commands::memory::outbox_list(json),
        },
        Cmd::Why { path, daemon, json } => {
            let bearer = read_bearer();
            commands::sessions::why(&path, daemon.as_deref(), bearer.as_deref(), json).await
        }
        Cmd::WhyMemory {
            id,
            kb,
            daemon,
            json,
        } => {
            let bearer = read_bearer();
            commands::why_memory::why_memory(
                &id,
                kb.as_deref(),
                daemon.as_deref(),
                bearer.as_deref(),
                json,
            )
            .await
        }
        Cmd::Recollect {
            query,
            similar_to,
            folder,
            project,
            since,
            limit,
            daemon,
            json,
            raw,
            tree,
        } => {
            let bearer = read_bearer();
            commands::sessions::recollect(
                query.as_deref(),
                similar_to.as_deref(),
                folder.as_deref(),
                project.as_deref(),
                since.as_deref(),
                limit,
                daemon.as_deref(),
                bearer.as_deref(),
                json,
                raw,
                tree.as_deref(),
            )
            .await
        }
        Cmd::Forget {
            id,
            kb,
            purge,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::memory::forget(
                &id,
                kb.as_deref(),
                purge,
                daemon.as_deref(),
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Propose {
            title,
            body,
            kb,
            tags,
            global,
            link,
            salience,
            session_id,
            note,
            daemon,
            json,
        } => {
            let bearer = read_bearer();
            commands::proposals::propose(
                &title,
                &body,
                kb.as_deref(),
                tags.as_deref(),
                global,
                link.as_deref(),
                salience,
                session_id.as_deref(),
                note.as_deref(),
                daemon.as_deref(),
                bearer.as_deref(),
                json,
            )
            .await
        }
        Cmd::Proposals { action } => {
            let bearer = read_bearer();
            let b = bearer.as_deref();
            match action.unwrap_or(ProposalsAction::List {
                kb: None,
                json: false,
                daemon: None,
            }) {
                ProposalsAction::List { kb, json, daemon } => {
                    commands::proposals::list(kb.as_deref(), json, daemon.as_deref(), b).await
                }
                ProposalsAction::Approve {
                    id,
                    kb,
                    daemon,
                    json,
                } => {
                    commands::proposals::approve(&id, kb.as_deref(), daemon.as_deref(), b, json)
                        .await
                }
                ProposalsAction::Reject { id, kb, daemon } => {
                    commands::proposals::reject(&id, kb.as_deref(), daemon.as_deref(), b).await
                }
            }
        }
        Cmd::Memory { action } => {
            let bearer = read_bearer();
            match action {
                MemoryAction::Log {
                    id,
                    kb,
                    daemon,
                    json,
                } => {
                    commands::memory::log(
                        &id,
                        kb.as_deref(),
                        daemon.as_deref(),
                        bearer.as_deref(),
                        json,
                    )
                    .await
                }
                MemoryAction::RecalledBy {
                    id,
                    kb,
                    daemon,
                    json,
                } => {
                    commands::memory::recalled_by(
                        &id,
                        kb.as_deref(),
                        daemon.as_deref(),
                        bearer.as_deref(),
                        json,
                    )
                    .await
                }
                MemoryAction::Dupes {
                    exact: true,
                    apply,
                    kb,
                    daemon,
                    json,
                    ..
                } => {
                    commands::memory_exact::run(
                        kb.as_deref(),
                        apply,
                        daemon.as_deref(),
                        bearer.as_deref(),
                        json,
                    )
                    .await
                }
                MemoryAction::Dupes {
                    threshold,
                    limit,
                    kb,
                    daemon,
                    json,
                    ..
                } => {
                    commands::memory::dupes(
                        threshold,
                        limit,
                        kb.as_deref(),
                        daemon.as_deref(),
                        bearer.as_deref(),
                        json,
                    )
                    .await
                }
                MemoryAction::Triage {
                    kb,
                    limit,
                    reasons,
                    daemon,
                    json,
                } => {
                    commands::memory::triage(
                        kb.as_deref(),
                        limit,
                        reasons.as_deref(),
                        daemon.as_deref(),
                        bearer.as_deref(),
                        json,
                    )
                    .await
                }
                MemoryAction::Expand {
                    id,
                    kb,
                    daemon,
                    json,
                } => {
                    commands::memory::expand(
                        &id,
                        kb.as_deref(),
                        daemon.as_deref(),
                        bearer.as_deref(),
                        json,
                    )
                    .await
                }
                MemoryAction::Verdict {
                    id,
                    verdict,
                    project,
                    note,
                    undo,
                    kb,
                    daemon,
                    json,
                } => {
                    commands::memory::verdict(
                        &id,
                        verdict,
                        project.as_deref(),
                        note.as_deref(),
                        undo,
                        kb.as_deref(),
                        daemon.as_deref(),
                        bearer.as_deref(),
                        json,
                    )
                    .await
                }
                MemoryAction::Flag {
                    id,
                    reason,
                    kb,
                    daemon,
                    json,
                } => {
                    commands::memory::flag(
                        &id,
                        kb.as_deref(),
                        &reason,
                        daemon.as_deref(),
                        bearer.as_deref(),
                        json,
                    )
                    .await
                }
            }
        }
        Cmd::Read {
            id,
            kb,
            offline,
            daemon,
            no_record,
            record,
        } => {
            let bearer = read_bearer();
            commands::read::run(
                cli.config.as_ref(),
                &id,
                kb.as_deref(),
                offline,
                daemon.as_deref(),
                bearer.as_deref(),
                no_record,
                record,
            )
            .await
        }
        Cmd::Cat {
            id,
            kb,
            offline,
            daemon,
            no_record,
            record,
        } => {
            let bearer = read_bearer();
            commands::cat::run(
                cli.config.as_ref(),
                &id,
                kb.as_deref(),
                offline,
                daemon.as_deref(),
                bearer.as_deref(),
                no_record,
                record,
            )
            .await
        }
        Cmd::Capture {
            files,
            kb,
            title,
            tags,
            sanitize,
            url,
            text,
            name,
            daemon,
            output,
        } => {
            let bearer = read_bearer();
            commands::capture::run(
                &files,
                kb.as_deref(),
                title.as_deref(),
                tags.as_deref(),
                sanitize,
                url.as_deref(),
                text.as_deref(),
                name.as_deref(),
                daemon.as_deref(),
                output.as_deref(),
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Desk { action } => {
            let bearer = read_bearer();
            match action {
                DeskAction::Offer {
                    file,
                    as_slug,
                    kb,
                    title,
                    tags,
                    ttl,
                    sanitize,
                    open,
                    json,
                    daemon,
                } => {
                    commands::desk::offer(
                        &file,
                        &as_slug,
                        kb.as_deref(),
                        title.as_deref(),
                        tags.as_deref(),
                        ttl.as_deref(),
                        sanitize,
                        open,
                        json,
                        daemon.as_deref(),
                        bearer.as_deref(),
                    )
                    .await
                }
                DeskAction::Update {
                    target,
                    file,
                    kb,
                    ttl,
                    json,
                    daemon,
                } => {
                    commands::desk::update(
                        &target,
                        &file,
                        kb.as_deref(),
                        ttl.as_deref(),
                        json,
                        daemon.as_deref(),
                        bearer.as_deref(),
                    )
                    .await
                }
                DeskAction::Where { json, daemon } => {
                    commands::desk::home(json, daemon.as_deref(), bearer.as_deref()).await
                }
                DeskAction::Ls {
                    kb,
                    all,
                    json,
                    daemon,
                } => {
                    commands::desk::ls(
                        kb.as_deref(),
                        all,
                        json,
                        daemon.as_deref(),
                        bearer.as_deref(),
                    )
                    .await
                }
                DeskAction::Wait {
                    path,
                    once,
                    timeout,
                    json,
                    kb,
                    daemon,
                } => {
                    commands::desk::wait(
                        path.as_deref(),
                        once,
                        timeout,
                        json,
                        kb.as_deref(),
                        daemon.as_deref(),
                        bearer.as_deref(),
                    )
                    .await
                }
                DeskAction::Expire {
                    target,
                    kb,
                    force,
                    yes,
                    json,
                    daemon,
                } => {
                    commands::desk::expire(
                        &target,
                        kb.as_deref(),
                        force,
                        yes,
                        json,
                        daemon.as_deref(),
                        bearer.as_deref(),
                    )
                    .await
                }
                DeskAction::Promote {
                    target,
                    to,
                    category,
                    keep_draft_tag,
                    kb,
                    json,
                    daemon,
                } => {
                    commands::desk::promote(
                        &target,
                        &to,
                        category.as_deref(),
                        keep_draft_tag,
                        kb.as_deref(),
                        json,
                        daemon.as_deref(),
                        bearer.as_deref(),
                    )
                    .await
                }
            }
        }
        Cmd::Config { action } => match action.unwrap_or(ConfigAction::Show) {
            ConfigAction::Show => commands::config::show(cli.config.as_ref()),
            ConfigAction::Validate => commands::config::validate(cli.config.as_ref()),
            ConfigAction::Edit => commands::config::edit(cli.config.as_ref()),
        },
        Cmd::Daemon { action } => match action {
            None => commands::daemon::run(cli.config.as_ref()).await,
            Some(DaemonAction::Stop) => commands::daemon::stop(cli.config.as_ref()).await,
            Some(DaemonAction::Doctor {
                endpoint,
                json,
                watch,
            }) => {
                let bearer = read_bearer();
                commands::daemon::doctor(endpoint.as_deref(), json, watch, bearer.as_deref()).await
            }
            Some(DaemonAction::LogLevel {
                filter,
                endpoint,
                json,
            }) => {
                let bearer = read_bearer();
                commands::daemon::log_level(
                    endpoint.as_deref(),
                    filter.as_deref(),
                    json,
                    bearer.as_deref(),
                )
                .await
            }
        },
        Cmd::Backup {
            kb,
            out,
            all,
            daemon,
        } => {
            if all {
                let bearer = read_bearer();
                commands::backup::run_all(cli.config.as_ref(), daemon.as_deref(), bearer.as_deref())
                    .await
            } else {
                let kb = kb.ok_or_else(|| anyhow::anyhow!("kb backup requires <kb> or --all"))?;
                commands::backup::run(cli.config.as_ref(), &kb, out.as_deref()).await
            }
        }
        Cmd::Restore { tarball, kb, force } => {
            commands::restore::run(cli.config.as_ref(), &kb, &tarball, force)
        }
        Cmd::Metrics {
            daemon,
            days: Some(days),
            json,
            ..
        } => {
            let bearer = read_bearer();
            commands::metrics::usage(daemon.as_deref(), bearer.as_deref(), days, json).await
        }
        Cmd::Metrics {
            daemon,
            memory,
            days: None,
            json,
        } => {
            let bearer = read_bearer();
            commands::metrics::run(daemon.as_deref(), bearer.as_deref(), memory, json).await
        }
        Cmd::Version { contract, json } => commands::version::run(contract, json),
        Cmd::Whoami { daemon, output } => {
            let bearer = read_bearer();
            commands::whoami::run(daemon.as_deref(), bearer.as_deref(), output.as_deref()).await
        }
        Cmd::Users { daemon, output } => {
            let bearer = read_bearer();
            commands::users::run(daemon.as_deref(), bearer.as_deref(), output.as_deref()).await
        }
        Cmd::History {
            kb,
            kind,
            user,
            limit,
            daemon,
            json,
        } => {
            let bearer = read_bearer();
            commands::history::run(
                kb.as_deref(),
                kind.as_deref(),
                user.as_deref(),
                limit,
                daemon.as_deref(),
                bearer.as_deref(),
                json,
            )
            .await
        }
        Cmd::Status {
            json,
            watch,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::status::run(
                cli.config.as_ref(),
                json,
                watch,
                daemon.as_deref(),
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Doctor {
            hooks,
            public_mirror,
            repo,
            daemon,
            json,
            fix,
            gc_only,
            strict,
        } => {
            if gc_only {
                commands::doctor::gc_hook_state();
                return Ok(());
            }
            if public_mirror {
                let code = commands::doctor::public_mirror(cli.config.as_ref(), json)?;
                if code != 0 {
                    std::process::exit(code);
                }
                return Ok(());
            }
            if !hooks {
                anyhow::bail!("kb doctor needs a mode — pass --hooks or --public-mirror");
            }
            let bearer = read_bearer();
            let code = commands::doctor::hooks(
                repo,
                daemon.as_deref(),
                json,
                bearer.as_deref(),
                fix,
                strict,
                cli.config.as_ref(),
            )
            .await?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        Cmd::Share(args) => {
            let bearer = read_bearer();
            match args.action {
                Some(ShareAction::List { kb, json, daemon }) => {
                    commands::share::list(kb.as_deref(), json, daemon.as_deref(), bearer.as_deref())
                        .await
                }
                Some(ShareAction::Revoke {
                    name,
                    kb,
                    json,
                    daemon,
                }) => {
                    commands::share::revoke(
                        &name,
                        kb.as_deref(),
                        json,
                        daemon.as_deref(),
                        bearer.as_deref(),
                    )
                    .await
                }
                None => {
                    // Path target and --list are mutually exclusive; one of
                    // them (or a subcommand) is required.
                    match (
                        args.target.as_deref(),
                        args.list.as_deref(),
                        args.local.as_deref(),
                        args.page.as_deref(),
                    ) {
                        (Some(_), Some(_), _, _) => Err(anyhow::anyhow!(
                            "provide either a path target or --list <id-or-title>, not both"
                        )),
                        (None, None, _, _) => Err(anyhow::anyhow!(
                            "provide a target (source-relative file or folder), \
                             `--list <id-or-title>` with `--local`, or a subcommand: \
                             `kb share list` / `kb share revoke <name>`"
                        )),
                        (None, Some(_list), None, _) => Err(anyhow::anyhow!(
                            "--list requires --local <path> (zip file or extract directory)"
                        )),
                        (None, Some(list), Some(local), _) => {
                            commands::share::export_list(
                                list,
                                local,
                                args.kb.as_deref(),
                                &args.links,
                                args.no_scrub,
                                args.with_comments,
                                args.daemon.as_deref(),
                                bearer.as_deref(),
                            )
                            .await
                        }
                        // --page conflicts_with local at clap parse time, so
                        // the (Some, None, Some, Some) arm is unreachable.
                        (Some(target), None, _, Some(page)) => {
                            commands::share::export_page(
                                target,
                                page,
                                args.kb.as_deref(),
                                args.no_scrub,
                                args.daemon.as_deref(),
                                bearer.as_deref(),
                            )
                            .await
                        }
                        (Some(target), None, Some(local), None) => {
                            commands::share::export_local(
                                target,
                                local,
                                args.kb.as_deref(),
                                &args.links,
                                args.no_scrub,
                                args.with_comments,
                                args.daemon.as_deref(),
                                bearer.as_deref(),
                            )
                            .await
                        }
                        (Some(target), None, None, None) => {
                            commands::share::create(
                                target,
                                args.kb.as_deref(),
                                &args.host,
                                &args.gate,
                                args.public,
                                &args.links,
                                args.update,
                                args.no_scrub,
                                args.with_comments,
                                args.open,
                                args.json,
                                args.daemon.as_deref(),
                                bearer.as_deref(),
                            )
                            .await
                        }
                    }
                }
            }
        }
        Cmd::List { action } => {
            let bearer = read_bearer();
            let b = bearer.as_deref();
            match action {
                ListAction::Create {
                    title,
                    description,
                    pin,
                    kb,
                    json,
                    daemon,
                } => {
                    commands::list::create(
                        &title,
                        description.as_deref(),
                        pin,
                        kb.as_deref(),
                        json,
                        daemon.as_deref(),
                        b,
                    )
                    .await
                }
                ListAction::Ls {
                    kb,
                    archived,
                    json,
                    daemon,
                } => commands::list::ls(kb.as_deref(), archived, json, daemon.as_deref(), b).await,
                ListAction::Show {
                    list,
                    kb,
                    json,
                    daemon,
                } => commands::list::show(&list, kb.as_deref(), json, daemon.as_deref(), b).await,
                ListAction::Add {
                    list,
                    target,
                    section,
                    note,
                    before,
                    after,
                    kb,
                    json,
                    daemon,
                } => {
                    commands::list::add(
                        &list,
                        &target,
                        section.as_deref(),
                        note.as_deref(),
                        before.as_deref(),
                        after.as_deref(),
                        kb.as_deref(),
                        json,
                        daemon.as_deref(),
                        b,
                    )
                    .await
                }
                ListAction::Rm {
                    list,
                    entry,
                    kb,
                    daemon,
                } => commands::list::rm(&list, &entry, kb.as_deref(), daemon.as_deref(), b).await,
                ListAction::Update {
                    list,
                    entry,
                    note,
                    clear_note,
                    section,
                    clear_section,
                    read,
                    unread,
                    clear_read,
                    kb,
                    json,
                    daemon,
                } => {
                    commands::list::update(
                        &list,
                        &entry,
                        note.as_deref(),
                        clear_note,
                        section.as_deref(),
                        clear_section,
                        read,
                        unread,
                        clear_read,
                        kb.as_deref(),
                        json,
                        daemon.as_deref(),
                        b,
                    )
                    .await
                }
                ListAction::Move {
                    list,
                    entry,
                    before,
                    after,
                    to,
                    kb,
                    daemon,
                } => {
                    commands::list::mv(
                        &list,
                        &entry,
                        before.as_deref(),
                        after.as_deref(),
                        to,
                        kb.as_deref(),
                        daemon.as_deref(),
                        b,
                    )
                    .await
                }
                ListAction::Rename {
                    list,
                    new_title,
                    kb,
                    daemon,
                } => {
                    commands::list::rename(&list, &new_title, kb.as_deref(), daemon.as_deref(), b)
                        .await
                }
                ListAction::Edit {
                    list,
                    description,
                    clear_description,
                    pin,
                    unpin,
                    archive,
                    unarchive,
                    kb,
                    daemon,
                } => {
                    commands::list::edit(
                        &list,
                        description.as_deref(),
                        clear_description,
                        pin,
                        unpin,
                        archive,
                        unarchive,
                        kb.as_deref(),
                        daemon.as_deref(),
                        b,
                    )
                    .await
                }
                ListAction::Delete {
                    list,
                    yes,
                    kb,
                    daemon,
                } => commands::list::delete(&list, yes, kb.as_deref(), daemon.as_deref(), b).await,
                ListAction::Prune {
                    list,
                    yes,
                    kb,
                    daemon,
                } => commands::list::prune(&list, yes, kb.as_deref(), daemon.as_deref(), b).await,
                ListAction::Reanchor {
                    list,
                    entry,
                    section,
                    kb,
                    daemon,
                } => {
                    commands::list::reanchor(
                        &list,
                        &entry,
                        &section,
                        kb.as_deref(),
                        daemon.as_deref(),
                        b,
                    )
                    .await
                }
                ListAction::Import {
                    file,
                    into,
                    mode,
                    format,
                    dry_run,
                    kb,
                    json,
                    daemon,
                } => {
                    commands::list::import(
                        &file,
                        kb.as_deref(),
                        into.as_deref(),
                        &mode,
                        format.as_deref(),
                        dry_run,
                        json,
                        daemon.as_deref(),
                        b,
                    )
                    .await
                }
                ListAction::Export {
                    list,
                    format,
                    out,
                    kb,
                    daemon,
                } => {
                    commands::list::export(
                        &list,
                        format.as_deref(),
                        out.as_deref(),
                        kb.as_deref(),
                        daemon.as_deref(),
                        b,
                    )
                    .await
                }
            }
        }
        Cmd::Board { action } => {
            let bearer = read_bearer();
            let b = bearer.as_deref();
            match action {
                BoardAction::Set {
                    list,
                    file,
                    kb,
                    daemon,
                } => commands::board::set(&list, &file, kb.as_deref(), daemon.as_deref(), b).await,
                BoardAction::Show(raw) => {
                    let (list, kb, json, daemon) = commands::board::parse_show_args(&raw)?;
                    commands::board::show(&list, kb.as_deref(), json, daemon.as_deref(), b).await
                }
            }
        }
        Cmd::Notes { action } => match action {
            NotesAction::List {
                kb,
                folder,
                status,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::notes::list(
                    kb.as_deref(),
                    folder.as_deref(),
                    status.as_deref(),
                    json,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            NotesAction::Show {
                target,
                kb,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::notes::show(
                    kb.as_deref(),
                    &target,
                    json,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            NotesAction::New {
                kb,
                folder,
                title,
                body,
                stdin,
                tags,
                status,
                notepad,
                no_session,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::notes::new(
                    kb.as_deref(),
                    folder.as_deref(),
                    title.as_deref(),
                    body.as_deref(),
                    stdin,
                    &tags,
                    status.as_deref(),
                    notepad,
                    no_session,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            NotesAction::Edit {
                target,
                title,
                body,
                stdin,
                status,
                tags,
                kb,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::notes::edit(
                    kb.as_deref(),
                    &target,
                    title.as_deref(),
                    body.as_deref(),
                    stdin,
                    status.as_deref(),
                    &tags,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            NotesAction::Check {
                target,
                item,
                kb,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::notes::check(
                    kb.as_deref(),
                    &target,
                    item,
                    false,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            NotesAction::Uncheck {
                target,
                item,
                kb,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::notes::check(
                    kb.as_deref(),
                    &target,
                    item,
                    true,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            NotesAction::Append {
                target,
                item,
                kb,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::notes::append(
                    kb.as_deref(),
                    &target,
                    &item,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            NotesAction::Done { target, kb, daemon } => {
                let bearer = read_bearer();
                commands::notes::set_status(
                    kb.as_deref(),
                    &target,
                    "done",
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            NotesAction::Archive { target, kb, daemon } => {
                let bearer = read_bearer();
                commands::notes::set_status(
                    kb.as_deref(),
                    &target,
                    "archived",
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            NotesAction::Rm {
                target,
                yes,
                kb,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::notes::rm(
                    kb.as_deref(),
                    &target,
                    yes,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            NotesAction::Links {
                target,
                kb,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::notes::links(
                    kb.as_deref(),
                    &target,
                    json,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
        },
        Cmd::Links { action } => match action {
            LinksAction::Suggest {
                kb,
                limit,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::links::suggest(
                    kb.as_deref(),
                    limit,
                    daemon.as_deref(),
                    bearer.as_deref(),
                    json,
                )
                .await
            }
            LinksAction::Apply {
                src,
                dst,
                kb,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::links::apply(
                    kb.as_deref(),
                    &src,
                    &dst,
                    daemon.as_deref(),
                    bearer.as_deref(),
                    json,
                )
                .await
            }
        },
        Cmd::Backlinks {
            target,
            kb,
            json,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::notes::backlinks(
                kb.as_deref(),
                &target,
                json,
                daemon.as_deref(),
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Refs {
            target,
            by_target,
            kb,
            json,
            lint,
            limit,
            gallery,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::refs::run(
                kb.as_deref(),
                target.as_deref(),
                by_target.as_deref(),
                json,
                lint,
                limit,
                gallery,
                daemon.as_deref(),
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Versions {
            target,
            at,
            kb,
            json,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::versions::versions(
                &target,
                at.as_deref(),
                kb.as_deref(),
                json,
                daemon.as_deref(),
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Diff {
            target,
            from,
            to,
            between,
            since_visit,
            raw,
            kb,
            json,
            daemon,
        } => {
            let bearer = read_bearer();
            if since_visit {
                return commands::versions::since_visit(
                    &target,
                    kb.as_deref(),
                    json,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await;
            }
            match between {
                Some(dates) => {
                    // clap's `num_args = 2` guarantees exactly two.
                    let (d1, d2) = (&dates[0], &dates[1]);
                    commands::versions::diff_between(
                        &target,
                        d1,
                        d2,
                        raw,
                        kb.as_deref(),
                        json,
                        daemon.as_deref(),
                        bearer.as_deref(),
                    )
                    .await
                }
                None => {
                    commands::versions::diff(
                        &target,
                        from.as_deref(),
                        to.as_deref(),
                        raw,
                        kb.as_deref(),
                        json,
                        daemon.as_deref(),
                        bearer.as_deref(),
                    )
                    .await
                }
            }
        }
        Cmd::Prompt {
            id,
            kb,
            raw,
            json,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::prompt::run(
                &id,
                kb.as_deref(),
                raw,
                json,
                daemon.as_deref(),
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Sessions { action } => match action {
            SessionsAction::Capture {
                transcript,
                replay_spool,
                session_id,
                cwd,
                out,
                json,
                allow_oversized,
                stamp,
            } => {
                if replay_spool {
                    return commands::sessions_capture::run_replay_spool(out, json).await;
                }
                let transcript =
                    transcript.ok_or_else(|| anyhow::anyhow!("--transcript is required"))?;
                commands::sessions_capture::run(
                    transcript,
                    session_id,
                    cwd,
                    out,
                    json,
                    allow_oversized,
                    stamp,
                )
                .await
            }
            SessionsAction::Scrub => commands::sessions_scrub::run_filter(),
            SessionsAction::SegmentPlan {
                source,
                state,
                target_bytes,
                adapter_ver,
                emit,
                print_chain,
                no_write,
                keep_left,
                harness,
            } => commands::sessions_segment_plan::run(
                source,
                state,
                target_bytes,
                adapter_ver,
                emit,
                print_chain,
                no_write,
                keep_left,
                &harness,
            ),
            SessionsAction::DropPart {
                session_id,
                segment_of,
                out,
                json,
            } => commands::sessions_capture::run_drop_part(out, &session_id, &segment_of, json),
            SessionsAction::Rescrub {
                dir,
                apply,
                dry_run: _,
                json,
            } => commands::sessions_scrub::run_rescrub(dir, apply, json),
            SessionsAction::List {
                daemon,
                json,
                limit,
                folder,
                project,
                substance,
                harness,
                undistilled,
                since,
                collapse,
            } => {
                let bearer = read_bearer();
                commands::sessions::list(
                    daemon.as_deref(),
                    bearer.as_deref(),
                    json,
                    limit,
                    folder.as_deref(),
                    None,
                    project.as_deref(),
                    substance.as_deref(),
                    harness.as_deref(),
                    undistilled,
                    since.as_deref(),
                    collapse.as_deref(),
                )
                .await
            }
            SessionsAction::Recover {
                session_id,
                chain,
                out,
                saved_copy,
                daemon,
            } => {
                if saved_copy {
                    return commands::sessions_unsaved::recover(&session_id, out.as_deref());
                }
                let bearer = read_bearer();
                commands::sessions::recover(
                    &session_id,
                    chain,
                    out.as_deref(),
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            SessionsAction::Coverage { days, daemon, json } => {
                let bearer = read_bearer();
                commands::sessions::coverage(days, daemon.as_deref(), bearer.as_deref(), json).await
            }
            SessionsAction::Distilled {
                session_id,
                note,
                slate,
                daemon,
                json,
            } => {
                let bearer = read_bearer();
                commands::sessions::distilled(
                    &session_id,
                    &note,
                    slate.as_deref(),
                    daemon.as_deref(),
                    bearer.as_deref(),
                    json,
                )
                .await
            }
            SessionsAction::Folders { daemon, json } => {
                let bearer = read_bearer();
                commands::sessions::folders(daemon.as_deref(), bearer.as_deref(), json).await
            }
            SessionsAction::Rollup {
                folder,
                project,
                substance,
                limit,
                daemon,
                json,
            } => {
                let bearer = read_bearer();
                commands::sessions::rollup(
                    folder.as_deref(),
                    project.as_deref(),
                    substance.as_deref(),
                    limit,
                    daemon.as_deref(),
                    bearer.as_deref(),
                    json,
                )
                .await
            }
            SessionsAction::Funnel {
                folder,
                project,
                substance,
                daemon,
                json,
            } => {
                let bearer = read_bearer();
                commands::sessions::funnel(
                    folder.as_deref(),
                    project.as_deref(),
                    substance.as_deref(),
                    daemon.as_deref(),
                    bearer.as_deref(),
                    json,
                )
                .await
            }
            SessionsAction::Ledger {
                project,
                days,
                daemon,
                json,
            } => {
                let bearer = read_bearer();
                commands::sessions::ledger(
                    project.as_deref(),
                    days,
                    daemon.as_deref(),
                    bearer.as_deref(),
                    json,
                )
                .await
            }
            SessionsAction::Threads { daemon, json } => {
                let bearer = read_bearer();
                commands::sessions::threads(daemon.as_deref(), bearer.as_deref(), json).await
            }
            SessionsAction::SaveThread {
                folder,
                title,
                narrative,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::sessions::save_thread(
                    &folder,
                    title.as_deref(),
                    narrative,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            SessionsAction::Search {
                query,
                folder,
                project,
                substance,
                harness,
                limit,
                daemon,
                json,
            } => {
                let bearer = read_bearer();
                commands::sessions::list(
                    daemon.as_deref(),
                    bearer.as_deref(),
                    json,
                    limit,
                    folder.as_deref(),
                    Some(&query),
                    project.as_deref(),
                    substance.as_deref(),
                    harness.as_deref(),
                    false,
                    None,
                    None,
                )
                .await
            }
            SessionsAction::Of {
                target,
                kb,
                daemon,
                json,
            } => {
                let bearer = read_bearer();
                commands::sessions::of(
                    &target,
                    kb.as_deref(),
                    daemon.as_deref(),
                    bearer.as_deref(),
                    json,
                )
                .await
            }
            SessionsAction::CommitMap {
                since,
                limit,
                offset,
                daemon,
                json,
            } => {
                let bearer = read_bearer();
                commands::sessions::commit_map(
                    since,
                    limit,
                    offset,
                    daemon.as_deref(),
                    bearer.as_deref(),
                    json,
                )
                .await
            }
            SessionsAction::ByJob { ulid, daemon, json } => {
                let bearer = read_bearer();
                commands::sessions::by_job(&ulid, daemon.as_deref(), bearer.as_deref(), json).await
            }
            SessionsAction::Read {
                session_id,
                full,
                tail,
                turn,
                grep,
                context,
                raw,
                live,
                follow,
                daemon,
                json,
                no_color,
                width,
            } => {
                let bearer = read_bearer();
                commands::session_read::run(
                    cli.config.as_ref(),
                    &session_id,
                    full,
                    tail,
                    turn.as_deref(),
                    grep.as_deref(),
                    context,
                    raw,
                    live || follow,
                    follow,
                    json,
                    no_color,
                    width,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            SessionsAction::Status {
                local,
                root,
                state,
                project,
                harness,
                limit,
                json,
                no_color,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::sessions_status::run(
                    cli.config.as_ref(),
                    local,
                    root.as_ref(),
                    json,
                    state.as_deref(),
                    project.as_deref(),
                    harness.as_deref(),
                    limit,
                    no_color,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            SessionsAction::Needs {
                projects,
                groups,
                follow,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::sessions_needs::run(
                    projects,
                    groups,
                    follow,
                    json,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            SessionsAction::ByCommit { sha, daemon, json } => {
                let bearer = read_bearer();
                commands::sessions::by_commit(&sha, daemon.as_deref(), bearer.as_deref(), json)
                    .await
            }
            SessionsAction::ProvenanceReport { repo, daemon, json } => {
                let bearer = read_bearer();
                commands::sessions::provenance_report(
                    &repo,
                    daemon.as_deref(),
                    bearer.as_deref(),
                    json,
                )
                .await
            }
            SessionsAction::WhyLine {
                file_line,
                repo,
                daemon,
                json,
            } => {
                let bearer = read_bearer();
                commands::sessions::why_line(
                    &file_line,
                    &repo,
                    daemon.as_deref(),
                    bearer.as_deref(),
                    json,
                )
                .await
            }
            SessionsAction::Show {
                session_id,
                daemon,
                json,
                section,
            } => {
                let bearer = read_bearer();
                commands::sessions::show(
                    &session_id,
                    daemon.as_deref(),
                    bearer.as_deref(),
                    json,
                    &section,
                )
                .await
            }
            SessionsAction::Replay {
                session_id,
                artifact,
                from_seq,
                limit,
                daemon,
                json,
            } => {
                let bearer = read_bearer();
                commands::sessions::replay(
                    &session_id,
                    artifact.as_deref(),
                    from_seq,
                    limit,
                    daemon.as_deref(),
                    bearer.as_deref(),
                    json,
                )
                .await
            }
            SessionsAction::Resume {
                session_id,
                daemon,
                json,
            } => {
                let bearer = read_bearer();
                commands::sessions::resume(&session_id, daemon.as_deref(), bearer.as_deref(), json)
                    .await
            }
            SessionsAction::Export {
                session_id,
                from,
                out,
                scrub,
                scrub_paths,
                scrub_entropy,
                yes,
                json,
            } => {
                // Any scrub flag turns on the safe secrets floor; the extra
                // layers are additive.
                let opts = kb_core::session_scrub::ScrubOptions {
                    secrets: scrub || scrub_paths || scrub_entropy,
                    paths: scrub_paths,
                    entropy: scrub_entropy,
                };
                commands::session_bundle::export(&session_id, from, out, opts, yes, json).await
            }
            SessionsAction::Rehydrate {
                bundle,
                cwd,
                dry_run,
                force,
                json,
            } => commands::session_bundle::rehydrate(&bundle, cwd, dry_run, force, json).await,
            SessionsAction::Handoff {
                session_id,
                to,
                transplant,
                budget,
                tail,
                cwd,
                from_capture,
                from,
                daemon,
                claude_config_dir,
                out,
                print,
                launch,
                dry_run,
                exact,
                before,
                new_session_id,
                json,
            } => {
                if let Some(new_session_id) = new_session_id.filter(|_| exact) {
                    return commands::sessions_exact::run(commands::sessions_exact::ExactArgs {
                        session_id,
                        before,
                        new_session_id,
                        claude_config_dir,
                        json,
                    });
                }
                let bearer = read_bearer();
                let args = commands::sessions_handoff::HandoffArgs {
                    session_id,
                    to,
                    transplant,
                    budget,
                    tail,
                    cwd,
                    from_capture,
                    from,
                    daemon,
                    claude_config_dir,
                    out,
                    print,
                    launch,
                    dry_run,
                    json,
                };
                commands::sessions_handoff::run(args, bearer.as_deref()).await
            }
            SessionsAction::Pull {
                session_id,
                from,
                out,
                rehydrate,
                cwd,
                force,
                json,
            } => {
                let bearer = read_bearer();
                commands::session_bundle::pull(
                    &session_id,
                    &from,
                    out,
                    rehydrate,
                    cwd,
                    force,
                    bearer.as_deref(),
                    json,
                )
                .await
            }
            SessionsAction::BackfillProjectKey { apply, daemon } => {
                let bearer = read_bearer();
                commands::sessions::backfill_project_key(
                    cli.config.as_ref(),
                    apply,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            SessionsAction::BackfillTree {
                apply,
                links,
                sessions_dir,
                batch,
                daemon,
            } => {
                let bearer = read_bearer();
                if links {
                    return commands::sessions_lineage::backfill_links(
                        apply,
                        sessions_dir.as_ref(),
                        daemon.as_deref(),
                        bearer.as_deref(),
                    )
                    .await;
                }
                commands::sessions_lineage::backfill_tree(
                    apply,
                    sessions_dir.as_ref(),
                    batch,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            SessionsAction::RelinkFiles { apply, daemon } => {
                let bearer = read_bearer();
                commands::sessions::relink_files(apply, daemon.as_deref(), bearer.as_deref()).await
            }
            SessionsAction::Card {
                session_id,
                daemon,
                json,
            } => {
                let bearer = read_bearer();
                commands::sessions::session_card(
                    &session_id,
                    daemon.as_deref(),
                    bearer.as_deref(),
                    json,
                )
                .await
            }
            SessionsAction::Brief {
                session_id,
                budget,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::sessions::session_brief(
                    &session_id,
                    budget,
                    daemon.as_deref(),
                    bearer.as_deref(),
                    json,
                )
                .await
            }
        },
        Cmd::Reading {
            target,
            kb,
            json,
            lite,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::reading::run(
                &target,
                kb.as_deref(),
                json,
                lite,
                daemon.as_deref(),
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Inbox {
            limit,
            json,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::inbox::run(limit, json, daemon.as_deref(), bearer.as_deref()).await
        }
        Cmd::Chores { json, line, daemon } => {
            let bearer = read_bearer();
            commands::chores::run(json, line, daemon.as_deref(), bearer.as_deref()).await
        }
        Cmd::Resurface {
            kb,
            limit,
            explain,
            json,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::resurface::run(
                kb.as_deref(),
                limit,
                explain,
                json,
                daemon.as_deref(),
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Timeline {
            kb,
            from,
            to,
            tracks,
            ids,
            json,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::timeline::run(
                kb.as_deref(),
                from.as_deref(),
                to.as_deref(),
                tracks.as_deref(),
                ids,
                json,
                daemon.as_deref(),
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Changes {
            since,
            day,
            project,
            session,
            json,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::changes::run(
                since.as_deref(),
                day.as_deref(),
                project.as_deref(),
                session.as_deref(),
                json,
                daemon.as_deref(),
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Daycard {
            kb,
            day,
            since,
            html,
            json,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::daycard::run(
                kb.as_deref(),
                day.as_deref(),
                since.as_deref(),
                html,
                json,
                daemon.as_deref(),
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Comments { action } => match action {
            CommentsAction::List {
                kb,
                all,
                json,
                path,
                author,
                user,
                stale,
                folder,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::comments::list(
                    kb.as_deref(),
                    all,
                    json,
                    path.as_deref(),
                    author.as_deref(),
                    user.as_deref(),
                    stale,
                    folder.as_deref(),
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Inbox {
                kb,
                limit,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::comments::inbox(
                    kb.as_deref(),
                    limit,
                    json,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Notes {
                kb,
                tag,
                q,
                status,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::comments::notes(
                    kb.as_deref(),
                    &tag,
                    q.as_deref(),
                    &status,
                    json,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Tags { json, daemon } => {
                let bearer = read_bearer();
                commands::comments::tags(json, daemon.as_deref(), bearer.as_deref()).await
            }
            CommentsAction::Show {
                kb,
                artifact_id,
                kb_flag,
                artifact_id_flag,
                path,
                daemon,
            } => {
                let bearer = read_bearer();
                let (kb, artifact_id, _) = reconcile_comment_target(
                    kb_flag,
                    artifact_id_flag,
                    vec![kb, artifact_id],
                    false,
                );
                commands::comments::show(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    path.as_deref(),
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Export {
                kb,
                artifact_id,
                kb_flag,
                artifact_id_flag,
                path,
                format,
                out_dir,
                embed,
                out,
                daemon,
            } => {
                let bearer = read_bearer();
                let (kb, artifact_id, _) = reconcile_comment_target(
                    kb_flag,
                    artifact_id_flag,
                    vec![kb, artifact_id],
                    false,
                );
                commands::comments::export(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    path.as_deref(),
                    &format,
                    out_dir.as_deref(),
                    embed,
                    out.as_deref(),
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Apply {
                kb,
                artifact_id,
                kb_flag,
                artifact_id_flag,
                path,
                ops_file,
                ops_json,
                daemon,
            } => {
                let bearer = read_bearer();
                let (kb, artifact_id, _) = reconcile_comment_target(
                    kb_flag,
                    artifact_id_flag,
                    vec![kb, artifact_id],
                    false,
                );
                commands::comments::apply(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    path.as_deref(),
                    ops_file.as_deref(),
                    ops_json.as_deref(),
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Import {
                file,
                kb,
                artifact_id,
                kb_flag,
                artifact_id_flag,
                path,
                force,
                daemon,
            } => {
                let bearer = read_bearer();
                let (kb, artifact_id, _) = reconcile_comment_target(
                    kb_flag,
                    artifact_id_flag,
                    vec![kb, artifact_id],
                    false,
                );
                commands::comments::import(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    path.as_deref(),
                    &file,
                    force,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Resolve {
                kb,
                artifact_id,
                comment_id,
                kb_flag,
                artifact_id_flag,
                path,
                all,
                daemon,
            } => {
                let bearer = read_bearer();
                let (kb, artifact_id, comment_id) = reconcile_comment_target(
                    kb_flag,
                    artifact_id_flag,
                    vec![kb, artifact_id, comment_id],
                    true,
                );
                commands::comments::resolve(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    comment_id.as_deref(),
                    path.as_deref(),
                    all,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Unresolve {
                kb,
                artifact_id,
                comment_id,
                kb_flag,
                artifact_id_flag,
                path,
                all,
                daemon,
            } => {
                let bearer = read_bearer();
                let (kb, artifact_id, comment_id) = reconcile_comment_target(
                    kb_flag,
                    artifact_id_flag,
                    vec![kb, artifact_id, comment_id],
                    true,
                );
                commands::comments::unresolve(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    comment_id.as_deref(),
                    path.as_deref(),
                    all,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Reply {
                comment_id,
                kb,
                artifact_id,
                path,
                body,
                choice_json,
                attach,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::comments::reply(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    &comment_id,
                    path.as_deref(),
                    &body,
                    &choice_json,
                    &attach,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Add {
                kb,
                artifact_id,
                kb_flag,
                artifact_id_flag,
                path,
                body,
                anchor,
                author,
                page,
                choice_json,
                attach,
                tag,
                note,
                daemon,
            } => {
                let bearer = read_bearer();
                let (kb, artifact_id, _) = reconcile_comment_target(
                    kb_flag,
                    artifact_id_flag,
                    vec![kb, artifact_id],
                    false,
                );
                commands::comments::add(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    path.as_deref(),
                    &body,
                    &anchor,
                    &author,
                    &choice_json,
                    page.as_deref(),
                    &attach,
                    &tag,
                    note,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Edit {
                comment_id,
                kb,
                artifact_id,
                path,
                reply,
                body,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::comments::edit(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    &comment_id,
                    reply.as_deref(),
                    path.as_deref(),
                    &body,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Verdict {
                state,
                kb,
                artifact_id,
                path,
                note,
                clear,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::comments::verdict(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    path.as_deref(),
                    state.as_deref(),
                    note.as_deref(),
                    clear,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Reanchor {
                comment_id,
                kb,
                artifact_id,
                path,
                anchor,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::comments::reanchor(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    &comment_id,
                    path.as_deref(),
                    &anchor,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Tag {
                comment_id,
                tag,
                kb,
                artifact_id,
                path,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::comments::tag(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    &comment_id,
                    path.as_deref(),
                    &tag,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Untag {
                comment_id,
                tag,
                kb,
                artifact_id,
                path,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::comments::untag(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    &comment_id,
                    path.as_deref(),
                    &tag,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Keep {
                comment_id,
                kb,
                artifact_id,
                path,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::comments::keep(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    &comment_id,
                    path.as_deref(),
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Delete {
                comment_id,
                kb,
                artifact_id,
                path,
                reply,
                yes,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::comments::delete(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    &comment_id,
                    reply.as_deref(),
                    path.as_deref(),
                    yes,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Upload {
                files,
                kb,
                artifact_id,
                path,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::comments::upload(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    path.as_deref(),
                    &files,
                    json,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Attach {
                comment_id,
                files,
                kb,
                artifact_id,
                path,
                reply,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::comments::attach(
                    kb.as_deref(),
                    artifact_id.as_deref(),
                    &comment_id,
                    reply.as_deref(),
                    path.as_deref(),
                    &files,
                    json,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            CommentsAction::Watch {
                path,
                kb,
                json,
                once,
                timeout,
                backlog,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::comments_watch::run(
                    kb.as_deref(),
                    &path,
                    json,
                    once,
                    timeout,
                    backlog,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
        },
        Cmd::Atlas { action } => match action {
            AtlasAction::Recompute { kb, daemon } => {
                let bearer = read_bearer();
                commands::atlas::recompute(&kb, daemon.as_deref(), bearer.as_deref()).await
            }
            AtlasAction::Recluster { kb, k, daemon } => {
                let bearer = read_bearer();
                commands::atlas::recluster(&kb, k, daemon.as_deref(), bearer.as_deref()).await
            }
            AtlasAction::Labels { kb, json, daemon } => {
                let bearer = read_bearer();
                commands::atlas::labels(&kb, json, daemon.as_deref(), bearer.as_deref()).await
            }
            AtlasAction::Points { kb, json, daemon } => {
                let bearer = read_bearer();
                commands::atlas::points(&kb, json, daemon.as_deref(), bearer.as_deref()).await
            }
            AtlasAction::History { kb, json, daemon } => {
                let bearer = read_bearer();
                commands::atlas::history(&kb, json, daemon.as_deref(), bearer.as_deref()).await
            }
            AtlasAction::Show {
                id,
                kb,
                align_to,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::atlas::show(
                    &kb,
                    id,
                    align_to,
                    json,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            AtlasAction::Backfill {
                kb,
                frames,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::atlas::backfill(&kb, frames, json, daemon.as_deref(), bearer.as_deref())
                    .await
            }
            AtlasAction::Prune {
                kb,
                keep,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::atlas::prune(&kb, keep, json, daemon.as_deref(), bearer.as_deref()).await
            }
            AtlasAction::Field {
                action,
                kb,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                let b = bearer.as_deref();
                match action {
                    Some(AtlasFieldAction::Set {
                        file,
                        kb: sub_kb,
                        daemon: sub_daemon,
                    }) => {
                        commands::atlas_field::set(
                            &file,
                            sub_kb.as_deref(),
                            sub_daemon.as_deref(),
                            b,
                        )
                        .await
                    }
                    Some(AtlasFieldAction::Diff {
                        kb: sub_kb,
                        limit,
                        json: sub_json,
                        daemon: sub_daemon,
                    }) => {
                        commands::atlas_field::diff(
                            sub_kb.as_deref(),
                            limit,
                            sub_json,
                            sub_daemon.as_deref(),
                            b,
                        )
                        .await
                    }
                    None => {
                        commands::atlas_field::show(kb.as_deref(), json, daemon.as_deref(), b).await
                    }
                }
            }
        },
        Cmd::Token { action } => match action {
            TokenAction::Generate => commands::token::generate(),
            TokenAction::Rotate => commands::token::rotate(),
            TokenAction::Show { print } => commands::token::show(print),
            TokenAction::Path => commands::token::path(),
            TokenAction::Issue { user, force } => commands::token::issue(&user, force),
            TokenAction::Revoke { user } => commands::token::revoke(&user),
        },
        Cmd::Push { filter, daemon } => {
            // Read the bearer token from disk if present (the daemon
            // may be behind a proxy that wants Authorization).
            let bearer = read_bearer();
            commands::push::run(&filter, daemon.as_deref(), bearer.as_deref()).await
        }
        Cmd::Events {
            follow: _,
            types,
            kb,
            artifact,
            json,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::events::follow(commands::events::EventsArgs {
                types: &types,
                kb: kb.as_deref(),
                artifact: artifact.as_deref(),
                daemon: daemon.as_deref(),
                bearer: bearer.as_deref(),
                json,
            })
            .await
        }
        Cmd::Fleet { action } => match action {
            FleetAction::Status { json } => {
                let bearer = read_bearer();
                commands::fleet::status(json, bearer.as_deref()).await
            }
            FleetAction::Replicate { kb, src, copy_to } => {
                let bearer = read_bearer();
                commands::fleet::replicate(
                    &kb,
                    src.as_deref(),
                    copy_to.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            FleetAction::Init { daemon, force } => commands::fleet::init(&daemon, force).await,
            FleetAction::Doctor => {
                let bearer = read_bearer();
                commands::fleet::doctor(bearer.as_deref()).await
            }
        },
        Cmd::Pull {
            from,
            kb,
            into,
            update,
            oidc_token_url,
            oidc_client_id,
            scope,
        } => {
            let bearer = read_bearer();
            commands::pull::run(
                &from,
                &kb,
                &into,
                update,
                oidc_token_url.as_deref(),
                oidc_client_id.as_deref(),
                &scope,
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Get {
            id,
            kb,
            format,
            daemon,
            no_record,
        } => {
            let bearer = read_bearer();
            commands::get::run(
                &id,
                kb.as_deref(),
                &format,
                daemon.as_deref(),
                bearer.as_deref(),
                no_record,
            )
            .await
        }
        Cmd::Download {
            target,
            folder,
            all,
            kb,
            out,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::download::run(
                target.as_deref(),
                folder.as_deref(),
                all,
                kb.as_deref(),
                out.as_deref(),
                daemon.as_deref(),
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Ebook(args) => {
            let bearer = read_bearer();
            commands::ebook::run(args, bearer.as_deref()).await
        }
        Cmd::Graph {
            kb,
            top,
            daemon,
            json,
        } => {
            let bearer = read_bearer();
            commands::graph::run(&kb, top, daemon.as_deref(), bearer.as_deref(), json).await
        }
        Cmd::Slo { action } => {
            let bearer = read_bearer();
            match action {
                SloAction::Status { kb, daemon, json } => {
                    commands::slo::status(kb.as_deref(), daemon.as_deref(), bearer.as_deref(), json)
                        .await
                }
                SloAction::Snapshot { kb, daemon, json } => {
                    commands::slo::snapshot(
                        kb.as_deref(),
                        daemon.as_deref(),
                        bearer.as_deref(),
                        json,
                    )
                    .await
                }
                SloAction::Log {
                    kb,
                    limit,
                    daemon,
                    json,
                } => {
                    commands::slo::log(
                        kb.as_deref(),
                        limit,
                        daemon.as_deref(),
                        bearer.as_deref(),
                        json,
                    )
                    .await
                }
            }
        }
        Cmd::Queries {
            action,
            kb,
            scope,
            zero_hit,
            min_count,
            daemon,
            json,
        } => {
            let bearer = read_bearer();
            let b = bearer.as_deref();
            match action {
                Some(QueriesAction::List {
                    daemon: sub_daemon,
                    json: sub_json,
                }) => commands::queries::list_saved(sub_daemon.as_deref(), b, sub_json).await,
                Some(QueriesAction::Save {
                    name,
                    search,
                    path,
                    daemon: sub_daemon,
                    json: sub_json,
                }) => {
                    commands::queries::save(
                        &name,
                        &path,
                        &search,
                        sub_daemon.as_deref(),
                        b,
                        sub_json,
                    )
                    .await
                }
                Some(QueriesAction::Rm {
                    name,
                    daemon: sub_daemon,
                    json: sub_json,
                }) => commands::queries::rm(&name, sub_daemon.as_deref(), b, sub_json).await,
                None => {
                    commands::queries::run(
                        kb.as_deref(),
                        &scope,
                        zero_hit,
                        min_count,
                        daemon.as_deref(),
                        b,
                        json,
                    )
                    .await
                }
            }
        }
        Cmd::Related {
            id,
            kb,
            depth,
            daemon,
            json,
        } => {
            let bearer = read_bearer();
            commands::related::run(
                &id,
                kb.as_deref(),
                depth,
                daemon.as_deref(),
                bearer.as_deref(),
                json,
            )
            .await
        }
        Cmd::Similar {
            id,
            kb,
            limit,
            daemon,
            json,
        } => {
            let bearer = read_bearer();
            commands::similar::run(
                &id,
                kb.as_deref(),
                limit,
                daemon.as_deref(),
                bearer.as_deref(),
                json,
            )
            .await
        }
        Cmd::Tools { core } => commands::tools::run(core),
        Cmd::Lint {
            kb,
            path,
            classes,
            json,
            limit,
            max_findings,
            advisory,
            include_skipped,
        } => commands::lint::run(commands::lint::Args {
            config: cli.config.as_ref(),
            kb: kb.as_deref(),
            path: path.as_deref(),
            classes: &classes,
            json,
            limit,
            max_findings,
            advisory,
            include_skipped,
        }),
        Cmd::Reader { action } => match action {
            ReaderCmd::Issue {
                label,
                kbs,
                expires,
                tokens_dir,
                json,
                comments,
                reads_as,
            } => commands::reader::issue(commands::reader::IssueArgs {
                config: cli.config.as_ref(),
                label: &label,
                kbs: &kbs,
                expires: expires.as_deref(),
                tokens_dir: tokens_dir.as_ref(),
                json,
                comments,
                reads_as: reads_as.as_deref(),
            }),
            ReaderCmd::Set {
                id,
                comments,
                reads_as,
                tokens_dir,
            } => commands::reader::set(commands::reader::SetArgs {
                config: cli.config.as_ref(),
                id: &id,
                comments: comments.map(|c| c == "on"),
                reads_as: reads_as.as_deref(),
                tokens_dir: tokens_dir.as_ref(),
            }),
            ReaderCmd::List { tokens_dir, json } => {
                commands::reader::list(commands::reader::ListArgs {
                    config: cli.config.as_ref(),
                    tokens_dir: tokens_dir.as_ref(),
                    json,
                })
            }
            ReaderCmd::Revoke { id, tokens_dir } => {
                commands::reader::revoke(commands::reader::RevokeArgs {
                    config: cli.config.as_ref(),
                    id: &id,
                    tokens_dir: tokens_dir.as_ref(),
                })
            }
        },
        Cmd::Guest { action } => match action {
            GuestCmd::Issue {
                label,
                kbs,
                drop,
                sessions,
                expires,
                tokens_dir,
                json,
            } => commands::guest::issue(commands::guest::IssueArgs {
                config: cli.config.as_ref(),
                label: &label,
                kbs: &kbs,
                drop,
                sessions,
                expires: expires.as_deref(),
                tokens_dir: tokens_dir.as_ref(),
                json,
            }),
            GuestCmd::List { tokens_dir, json } => {
                commands::guest::list(commands::guest::ListArgs {
                    config: cli.config.as_ref(),
                    tokens_dir: tokens_dir.as_ref(),
                    json,
                })
            }
            GuestCmd::Revoke { id, tokens_dir } => {
                commands::guest::revoke(commands::guest::RevokeArgs {
                    config: cli.config.as_ref(),
                    id: &id,
                    tokens_dir: tokens_dir.as_ref(),
                })
            }
            GuestCmd::Connector { url } => {
                commands::guest::connector(commands::guest::ConnectorArgs {
                    config: cli.config.as_ref(),
                    url: url.as_deref(),
                })
            }
            GuestCmd::Status { json, daemon } => {
                let bearer = read_bearer();
                commands::guest_live::status(json, daemon.as_deref(), bearer.as_deref()).await
            }
            GuestCmd::Log {
                acts,
                grant,
                verb,
                status,
                limit,
                before,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::guest_live::log(
                    commands::guest_live::LogArgs {
                        acts,
                        grant,
                        verb,
                        status,
                        limit,
                        before,
                    },
                    json,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            GuestCmd::Pause {
                id,
                all,
                reason,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::guest_live::pause(
                    commands::guest_live::PauseArgs { id, all, reason },
                    json,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            GuestCmd::Drops {
                state,
                grant,
                limit,
                before,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::guest_drops::drops(
                    commands::guest_drops::DropsArgs {
                        state,
                        grant,
                        limit,
                        before,
                    },
                    json,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            GuestCmd::Reject {
                id,
                reason,
                json,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::guest_drops::reject(
                    commands::guest_drops::RejectArgs { id, reason },
                    json,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
        },
        Cmd::Validate {
            file,
            schema,
            list,
            json,
        } => commands::validate::run(file.as_deref(), schema.as_deref(), json, list),
        Cmd::Find {
            input,
            kb,
            json,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::find::run(
                &input,
                kb.as_deref(),
                json,
                daemon.as_deref(),
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Mv {
            target,
            new_path,
            kb,
            json,
            daemon,
        } => {
            let bearer = read_bearer();
            commands::mv::run(
                &target,
                &new_path,
                kb.as_deref(),
                json,
                daemon.as_deref(),
                bearer.as_deref(),
            )
            .await
        }
        Cmd::Reindex {
            kb,
            daemon,
            json,
            re_embed,
            accept_deletes,
        } => {
            let bearer = read_bearer();
            commands::reindex::run(
                kb.as_deref(),
                daemon.as_deref(),
                bearer.as_deref(),
                json,
                re_embed,
                accept_deletes,
            )
            .await
        }
        Cmd::Compact { kb, daemon, json } => {
            let bearer = read_bearer();
            commands::compact::run(kb.as_deref(), daemon.as_deref(), bearer.as_deref(), json).await
        }
        Cmd::Exclude {
            target,
            kb,
            rm,
            list,
            note,
            daemon,
            json,
        } => {
            let bearer = read_bearer();
            commands::exclude::run(
                target.as_deref(),
                kb.as_deref(),
                rm,
                list,
                note,
                daemon.as_deref(),
                bearer.as_deref(),
                json,
            )
            .await
        }
        Cmd::Pause { kb, daemon, json } => {
            let bearer = read_bearer();
            commands::sources::set_paused(
                kb.as_deref(),
                daemon.as_deref(),
                bearer.as_deref(),
                true,
                json,
            )
            .await
        }
        Cmd::Resume { kb, daemon, json } => {
            let bearer = read_bearer();
            commands::sources::set_paused(
                kb.as_deref(),
                daemon.as_deref(),
                bearer.as_deref(),
                false,
                json,
            )
            .await
        }
        Cmd::IndexPage {
            kb,
            filters,
            group_by,
            out,
            template,
            daemon,
            limit,
            title,
        } => {
            let parsed_filters: Result<Vec<(String, String)>> = filters
                .iter()
                .map(|s| commands::index_page::parse_filter(s))
                .collect();
            let parsed_filters = parsed_filters?;
            let bearer = read_bearer();
            commands::index_page::run(
                &kb,
                &parsed_filters,
                &group_by,
                out.as_deref(),
                template.as_deref(),
                daemon.as_deref(),
                bearer.as_deref(),
                limit,
                title.as_deref(),
            )
            .await
        }
        Cmd::New {
            template,
            title,
            out,
            vars,
            kb,
        } => {
            // Parse --var specs early so we error before reading the
            // template if any is malformed.
            let parsed: Result<Vec<(String, String)>> =
                vars.iter().map(|s| commands::new::parse_var(s)).collect();
            let parsed = parsed?;
            commands::new::run(
                cli.config.as_ref(),
                &template,
                &title,
                out.as_deref(),
                &parsed,
                kb.as_deref(),
            )
        }
        Cmd::Reset {
            kb,
            yes,
            all,
            force,
        } => commands::reset::run(cli.config.as_ref(), &kb, yes, all, force),
        Cmd::Synth { docs, out, seed } => commands::synth::run(docs, out, seed),
        Cmd::Import { action } => match action {
            ImportAction::ClaudeMemory {
                dir,
                limit,
                apply,
                link,
                kb,
                daemon,
                json,
            } => {
                commands::import_memory::run(
                    dir,
                    limit,
                    apply,
                    link,
                    kb,
                    daemon,
                    read_bearer(),
                    json,
                )
                .await
            }
            ImportAction::ClaudeHistory {
                dir,
                into,
                dry_run,
                limit,
                json,
                quiet,
                refresh_subagents,
                transcripts_root,
                allow_oversized,
            } => commands::import::run(
                dir,
                into,
                dry_run,
                limit,
                json,
                quiet,
                refresh_subagents,
                transcripts_root,
                allow_oversized,
            ),
        },
        Cmd::Model { action } => {
            let args = match action {
                ModelAction::List => commands::model::ModelArgs::List,
                ModelAction::Download { name, from } => {
                    commands::model::ModelArgs::Download { name, from }
                }
                ModelAction::Set { name, kb, in_place } => {
                    commands::model::ModelArgs::Set { name, kb, in_place }
                }
                ModelAction::Rm { name, force } => commands::model::ModelArgs::Rm { name, force },
            };
            commands::model::run(args, cli.config.as_ref()).await
        }
        Cmd::Dispatch {
            action,
            json,
            daemon,
        } => {
            use commands::dispatch as dp;
            let lane = term_lane::resolve(daemon, read_bearer())?;
            let (d, b) = (lane.daemon.as_deref(), lane.bearer.as_deref());
            match action {
                DispatchAction::Ls {
                    session,
                    state,
                    pending,
                    root,
                    kind,
                    limit,
                    cursor,
                } => {
                    let args = dp::LsArgs {
                        session,
                        state: if pending {
                            Some("pending-operator".to_string())
                        } else {
                            state
                        },
                        root,
                        kind,
                        limit,
                        cursor,
                    };
                    dp::ls(args, json, d, b).await
                }
                DispatchAction::Show { id } => dp::show(&id, json, d, b).await,
                DispatchAction::Rules => dp::rules(json, d, b).await,
                DispatchAction::Wait { id, timeout, until } => {
                    let until = until.as_deref().and_then(dp::Until::parse);
                    dp::wait(&id, timeout, until, json, d, b).await
                }
                DispatchAction::Watch { session, timeout } => {
                    dp::watch(session.as_deref(), timeout, json, d, b).await
                }
                DispatchAction::New {
                    cwd,
                    harness,
                    parent_session,
                    prompt,
                } => {
                    let args = dp::NewArgs {
                        cwd,
                        harness,
                        parent_session,
                        prompt: prompt.join(" "),
                    };
                    dp::new(args, json, d, b).await
                }
                DispatchAction::Send { to, text } => {
                    dp::send(&to, &text.join(" "), json, d, b).await
                }
                DispatchAction::Resume { session, text } => {
                    dp::resume(&session, &text.join(" "), json, d, b).await
                }
                DispatchAction::Stop { id } => dp::stop(&id, json, d, b).await,
                DispatchAction::Permit { id, allow, .. } => {
                    dp::permit(&id, allow, json, d, b).await
                }
                DispatchAction::Reply { id, text } => {
                    dp::reply(&id, &text.join(" "), json, d, b).await
                }
                DispatchAction::Ask {
                    to,
                    max_turns,
                    timeout,
                    question,
                } => {
                    let args = commands::dispatch_ask::AskArgs {
                        to,
                        question: question.join(" "),
                        max_turns,
                        timeout_secs: timeout,
                    };
                    commands::dispatch_ask::ask(args, json, d, b).await
                }
                DispatchAction::Answer { id, option } => dp::answer(&id, &option, json, d, b).await,
                DispatchAction::Claim { id, session } => dp::claim(&id, &session, json, d, b).await,
                DispatchAction::Report {
                    id,
                    session,
                    outcome,
                    reason,
                } => dp::report(&id, &session, &outcome, reason.as_deref(), json, d, b).await,
                DispatchAction::Interrupt { to, text } => {
                    dp::interrupt(&to, &text.join(" "), json, d, b).await
                }
            }
        }
        Cmd::Idea {
            daemon,
            json,
            action,
        } => {
            let lane = term_lane::resolve(daemon, read_bearer())?;
            use commands::idea as ideas;
            let ctx = ideas::Ctx {
                daemon: lane.daemon.as_deref(),
                bearer: lane.bearer.as_deref(),
                json,
            };
            match action {
                IdeaAction::Add {
                    title,
                    body,
                    project,
                } => ideas::add(&ctx, &title.join(" "), body.as_deref(), project.as_deref()).await,
                IdeaAction::List { project, all, done } => {
                    ideas::list(&ctx, project.as_deref(), all, done).await
                }
                IdeaAction::Show { id } => ideas::show(&ctx, &id).await,
                IdeaAction::Done { id } => ideas::set_state(&ctx, &id, "done").await,
                IdeaAction::Reopen { id } => ideas::set_state(&ctx, &id, "open").await,
                IdeaAction::Drop { id } => ideas::drop(&ctx, &id).await,
            }
        }
        Cmd::Group {
            daemon,
            json,
            action,
        } => {
            let lane = term_lane::resolve(daemon, read_bearer())?;
            use commands::group as groups;
            let ctx = groups::Ctx {
                daemon: lane.daemon.as_deref(),
                bearer: lane.bearer.as_deref(),
                json,
            };
            match action {
                None | Some(GroupAction::List { hint: false }) => groups::list(&ctx).await,
                Some(GroupAction::List { hint: true }) => groups::start_text(&ctx).await,
                Some(GroupAction::Join { name, session_id }) => {
                    groups::join(&ctx, &name.join(" "), session_id.as_deref()).await
                }
                Some(GroupAction::New {
                    name,
                    anyway,
                    session_id,
                }) => groups::new(&ctx, &name.join(" "), session_id.as_deref(), anyway).await,
            }
        }
        Cmd::Tell {
            text,
            memories,
            term,
            daemon,
            json,
        } => {
            let lane = term_lane::resolve(daemon, read_bearer())?;
            commands::tell::run(&commands::tell::TellArgs {
                text: &text.join(" "),
                memories,
                term: term.as_deref(),
                daemon: lane.daemon.as_deref(),
                bearer: lane.bearer.as_deref(),
                json,
            })
            .await
        }
        Cmd::Secret { action } => commands::secret::run(action),
        Cmd::Slate { common, action } => {
            let bearer = read_bearer();
            let args = commands::slate::CommonArgs {
                slate: common.slate.as_deref(),
                cwd: common.cwd.as_deref(),
                topic: common.topic.as_deref(),
                session_id: common.session_id.as_deref(),
                harness: common.harness.as_deref(),
                model: common.model.as_deref(),
                origin: common.origin.as_deref(),
                as_who: common.as_who.as_deref(),
                job: common.job.as_deref(),
                refs: &common.r#ref,
                re: common.re,
                supersedes: common.supersedes,
                body: common.body.as_deref(),
                daemon: common.daemon.as_deref(),
                bearer: bearer.as_deref(),
                json: common.json,
            };
            let ctx = commands::slate::Ctx::resolve(&args)?;
            // The line positionals are joined with a single space, so a
            // properly quoted line is byte-unchanged and an unquoted one
            // still works (agents forget the quotes).
            let join = |v: Vec<String>| v.join(" ");
            use commands::slate as sl;
            match action {
                SlateAction::Open {
                    budget,
                    all,
                    hybrid,
                } => sl::open(&ctx, budget, all, hybrid, common.topic.is_some()).await,
                SlateAction::Show { post } => sl::show(&ctx, &post).await,
                SlateAction::Delta {
                    since,
                    limit,
                    budget,
                    kinds,
                } => sl::delta(&ctx, since, limit, budget, kinds.as_deref()).await,
                SlateAction::History { since, limit } => sl::history(&ctx, since, limit).await,
                SlateAction::Cursor { seq } => sl::cursor(&ctx, seq).await,
                SlateAction::Now { line } => sl::plain(&ctx, "now", &join(line)).await,
                SlateAction::Warn { line } => sl::plain(&ctx, "warn", &join(line)).await,
                SlateAction::Idea { line } => sl::plain(&ctx, "idea", &join(line)).await,
                SlateAction::Ask { line, to } => sl::ask(&ctx, &join(line), to.as_deref()).await,
                SlateAction::Wait {
                    post,
                    timeout,
                    parent_pid,
                } => sl::wait(&ctx, sl::parse_seq(&post)?, timeout, parent_pid).await,
                SlateAction::Found { line } => sl::found(&ctx, &join(line)).await,
                SlateAction::Answer { post, line } => {
                    sl::answer(&ctx, sl::parse_seq(&post)?, &join(line)).await
                }
                SlateAction::Tried { line, failed, was } => {
                    sl::tried(&ctx, &join(line), failed.as_deref(), was).await
                }
                SlateAction::Take {
                    subject,
                    line,
                    anyway,
                    over,
                } => sl::take(&ctx, &subject, &join(line), anyway, over).await,
                SlateAction::Hand { subject, line, to } => {
                    sl::hand(&ctx, &subject, &join(line), to.as_deref()).await
                }
                SlateAction::Done {
                    post,
                    line,
                    abandoned,
                } => {
                    sl::done(
                        &ctx,
                        sl::parse_seq(&post)?,
                        &join(line),
                        abandoned.as_deref(),
                    )
                    .await
                }
                SlateAction::Drop { post, line, anyway } => {
                    sl::drop_post(&ctx, sl::parse_seq(&post)?, &join(line), anyway).await
                }
                SlateAction::Edit { post, line, anyway } => {
                    sl::edit(&ctx, sl::parse_seq(&post)?, &join(line), anyway).await
                }
                SlateAction::Mark {
                    post,
                    line,
                    pin,
                    unpin,
                } => {
                    let text = join(line);
                    let pin = if pin {
                        Some(true)
                    } else if unpin {
                        Some(false)
                    } else {
                        None
                    };
                    sl::mark(
                        &ctx,
                        sl::parse_seq(&post)?,
                        Some(text.as_str()).filter(|s| !s.is_empty()),
                        pin,
                    )
                    .await
                }
                SlateAction::Pin { post } => {
                    sl::mark(&ctx, sl::parse_seq(&post)?, None, Some(true)).await
                }
                SlateAction::Unpin { post } => {
                    sl::mark(&ctx, sl::parse_seq(&post)?, None, Some(false)).await
                }
                SlateAction::Promote {
                    post,
                    to,
                    plan,
                    kb,
                    note,
                } => {
                    sl::promote(
                        &ctx,
                        sl::parse_seq(&post)?,
                        &to,
                        plan.as_deref(),
                        kb.as_deref(),
                        note.as_deref(),
                    )
                    .await
                }
                SlateAction::Close { line } => {
                    let text = join(line);
                    sl::lifecycle(&ctx, "close", Some(text.as_str()).filter(|s| !s.is_empty()))
                        .await
                }
                SlateAction::Reopen => sl::lifecycle(&ctx, "reopen", None).await,
                SlateAction::Rotate => sl::lifecycle(&ctx, "rotate", None).await,
                SlateAction::Watch {
                    once,
                    timeout,
                    parent_pid,
                } => sl::watch(&ctx, once, timeout, parent_pid).await,
                SlateAction::Stats { design_checks } => sl::stats(&ctx, design_checks).await,
                SlateAction::Ls => sl::ls(&ctx).await,
                SlateAction::Doctor => sl::doctor(&ctx).await,
            }
        }
        Cmd::Bench { action } => match action {
            BenchAction::Recall(args) => {
                let bearer = read_bearer();
                commands::recall_bench::run(args, bearer.as_deref()).await
            }
            BenchAction::Init {
                corpus,
                output,
                n,
                seed,
            } => commands::bench::init(&corpus, &output, n, seed),
            BenchAction::Discover {
                kb,
                query,
                limit,
                mode,
                daemon,
            } => {
                let bearer = read_bearer();
                commands::bench::discover(
                    &kb,
                    &query,
                    limit,
                    &mode,
                    daemon.as_deref(),
                    bearer.as_deref(),
                )
                .await
            }
            BenchAction::Run {
                queries,
                kbs,
                modes,
                k,
                daemon,
                output,
                json,
                baseline,
                federated,
            } => {
                let bearer = read_bearer();
                commands::bench::run(
                    &queries,
                    &kbs,
                    &modes,
                    &k,
                    daemon.as_deref(),
                    bearer.as_deref(),
                    output.as_deref(),
                    json.as_deref(),
                    baseline.as_deref(),
                    federated,
                )
                .await
            }
        },
    }
}

/// v0.4 helper — read `~/.config/kb/token` if present. Returns None
/// when the file is absent or empty (the v0.3 personal-mode default).
/// Used by every CLI verb that POSTs/GETs the daemon: when the
/// daemon's behind an auth-on proxy, the CLI sends Authorization;
/// when it's loopback-only, the daemon bypasses anyway.
fn read_bearer() -> Option<String> {
    commands::token::token_path()
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The 12-hex `ArtifactId::from_path` shape that `kb comments list` prints.
fn looks_like_artifact_id(s: &str) -> bool {
    s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Reconcile the comments verbs' `--kb`/`--artifact-id` flag forms with the
/// legacy positional forms into `(kb, artifact_id, comment_id)`.
///
/// Flags pre-fill their role; the supplied positionals then fill the
/// remaining roles (kb → artifact_id → comment_id) in order. So
/// `--kb X <id>` routes <id> to artifact_id even though clap parked it in
/// the kb positional slot, while the legacy `<kb> <id>` two-positional form
/// is unchanged. With no kb/artifact flags, a leading positional that has
/// the 12-hex artifact-id shape is taken as the artifact id (so `show <id>`
/// auto-resolves the kb); a non-hex leading positional stays the kb,
/// preserving the `<kb> …` contract. `positionals` are the verb's positional
/// fields in declaration order; clap fills them contiguously from the front.
fn reconcile_comment_target(
    kb_flag: Option<String>,
    artifact_id_flag: Option<String>,
    positionals: Vec<Option<String>>,
    want_comment_id: bool,
) -> (Option<String>, Option<String>, Option<String>) {
    let mut kb = kb_flag;
    let mut artifact_id = artifact_id_flag;
    let positionals: Vec<String> = positionals.into_iter().flatten().collect();
    // No flags + leading positional that looks like an artifact id → the
    // user gave a bare id and wants the kb auto-resolved; don't consume it
    // as the kb.
    let auto_kb = kb.is_none()
        && artifact_id.is_none()
        && positionals
            .first()
            .is_some_and(|s| looks_like_artifact_id(s));
    let mut it = positionals.into_iter();
    if !auto_kb && kb.is_none() {
        kb = it.next();
    }
    if artifact_id.is_none() {
        artifact_id = it.next();
    }
    let comment_id = if want_comment_id { it.next() } else { None };
    (kb, artifact_id, comment_id)
}

// Shared with `commands::daemon::run`, whose L1 layered init (stderr +
// ndjson file) must keep stderr behavior identical to every other verb.
pub(crate) const STDERR_DEFAULT_FILTER: &str = "warn,kb=info";

fn init_tracing() {
    use tracing_subscriber::{prelude::*, EnvFilter};
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(STDERR_DEFAULT_FILTER));
    let stderr = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_filter(filter);
    tracing_subscriber::registry().with(stderr).init();
}

#[cfg(test)]
mod tests {
    use super::{
        looks_like_artifact_id, reconcile_comment_target, Cli, Cmd, DeskAction, ProposalsAction,
        SessionsAction,
    };
    use clap::Parser;

    fn s(x: &str) -> Option<String> {
        Some(x.to_string())
    }

    /// `kb memory` has no `pin` or `salience` verb, so the triage help must
    /// not name one.
    #[test]
    fn memory_triage_help_names_only_real_actions() {
        let mut cmd = <Cli as clap::CommandFactory>::command();
        let triage = cmd
            .find_subcommand_mut("memory")
            .and_then(|m| m.find_subcommand_mut("triage"))
            .expect("kb memory triage");
        let help = triage.render_long_help().to_string();
        assert!(
            !help.contains("`pin`") && !help.contains("`salience`"),
            "{help}"
        );
        assert!(help.contains("/memory"), "{help}");
    }

    /// OL IDEA5 — `kb changes` clap wiring.
    #[test]
    fn changes_flags_parse() {
        match Cli::try_parse_from([
            "kb",
            "changes",
            "--since",
            "2h",
            "--project",
            "kb",
            "--json",
        ])
        .unwrap()
        .cmd
        {
            Cmd::Changes {
                since,
                project,
                session,
                json,
                ..
            } => {
                assert_eq!(since.as_deref(), Some("2h"));
                assert_eq!(project.as_deref(), Some("kb"));
                assert_eq!(session, None);
                assert!(json);
            }
            other => panic!("expected changes, got {other:?}"),
        }
    }

    #[test]
    fn ebook_does_one_thing_at_a_time() {
        match Cli::try_parse_from(["kb", "ebook", "faro", "--kb", "libri", "-o", "-"])
            .unwrap()
            .cmd
        {
            Cmd::Ebook(args) => {
                assert_eq!(args.target.as_deref(), Some("faro"));
                assert_eq!(args.kb, s("libri"));
                assert_eq!(args.out.as_deref(), Some(std::path::Path::new("-")));
                assert!(!args.folio && !args.kindle && !args.manifest && !args.json);
            }
            other => panic!("expected ebook, got {other:?}"),
        }
        for fine in [
            &["--json"][..],
            &["--folio"],
            &["--kindle"],
            &["--folio", "--kindle", "--json"],
            &["--manifest"],
            &["--kindle", "--keep"],
            &["--no-keep"],
        ] {
            let args = ["kb", "ebook", "faro"].iter().chain(fine);
            assert!(Cli::try_parse_from(args).is_ok(), "{fine:?}");
        }
        for clash in [
            &["-o", "a.epub", "--folio"][..],
            &["-o", "a.epub", "--kindle"],
            &["-o", "a.epub", "--manifest"],
            &["-o", "a.epub", "--json"],
            &["--folio", "--manifest"],
            &["--kindle", "--manifest"],
            &["--manifest", "--json"],
            &["--keep", "--no-keep"],
            &["-o", "a.epub", "--keep"],
            &["--list", "Da leggere"],
            &["--new", "7d"],
            &["--sent"],
        ] {
            let args = ["kb", "ebook", "faro"].iter().chain(clash);
            let err = Cli::try_parse_from(args).unwrap_err().to_string();
            assert!(err.contains("cannot be used with"), "{clash:?}: {err}");
        }
        // Something must say what the book is.
        assert!(Cli::try_parse_from(["kb", "ebook", "--folio"]).is_err());
        for enough in [
            &["--list", "Da leggere", "--folio"][..],
            &["--new", "7d", "--kb", "a,b", "--kindle"],
            &["--new", "7d", "--all", "--kindle", "--kindle-days", "14"],
            &["faro", "--kindle", "--kindle-days", "365"],
            &["--sent", "--json"],
        ] {
            let args = ["kb", "ebook"].iter().chain(enough);
            assert!(Cli::try_parse_from(args).is_ok(), "{enough:?}");
        }
        for wrong in [
            &["faro", "--all"][..],
            &["--list", "Da leggere", "--all"],
            &["--sent", "--all"],
            &["faro", "--folio", "--kindle-days", "14"],
            &["faro", "-o", "a.epub", "--kindle-days", "14"],
            &["faro", "--manifest", "--kindle-days", "14"],
            &["--sent", "--kindle-days", "14"],
            &["faro", "--kindle", "--kindle-days", "0"],
            &["faro", "--kindle", "--kindle-days", "366"],
        ] {
            let args = ["kb", "ebook"].iter().chain(wrong);
            assert!(Cli::try_parse_from(args).is_err(), "{wrong:?}");
        }
    }

    /// `--exact` is for kb's own buttons: it wants the id of the copy, goes with no
    /// other product of the verb, and the help does not name it.
    #[test]
    fn the_exact_copy_is_an_internal_option() {
        use clap::CommandFactory as _;
        let verb = ["kb", "sessions", "handoff", "a1", "--exact"];
        let with = |more: &[&str]| Cli::try_parse_from(verb.iter().chain(more).copied());
        assert!(with(&["--session-id", "b2", "--before", "t-1", "--json"]).is_ok());
        assert!(with(&[]).is_err());
        assert!(with(&["--session-id", "b2", "--launch"]).is_err());
        assert!(
            Cli::try_parse_from(["kb", "sessions", "handoff", "a1", "--before", "t-1"]).is_err()
        );
        let mut cli = Cli::command();
        let sessions = cli.find_subcommand_mut("sessions").unwrap();
        let handoff = sessions.find_subcommand_mut("handoff").unwrap();
        let help = handoff.render_long_help().to_string();
        assert!(help.contains("--transplant") && !help.contains("--exact"));
    }

    /// v0.44 X4 — `sessions rescrub --dry-run` is a no-op spelling of the
    /// default and conflicts with `--apply`.
    #[test]
    fn rescrub_dry_run_flag_parses_and_conflicts_with_apply() {
        match Cli::try_parse_from(["kb", "sessions", "rescrub", "--dry-run"])
            .unwrap()
            .cmd
        {
            Cmd::Sessions {
                action: SessionsAction::Rescrub { apply, dry_run, .. },
            } => assert!(dry_run && !apply),
            other => panic!("expected sessions rescrub, got {other:?}"),
        }
        let err = Cli::try_parse_from(["kb", "sessions", "rescrub", "--dry-run", "--apply"])
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot be used with"), "{err}");
    }

    /// OL IDEA2 — `kb diff --since-visit` conflicts with the explicit-side flags.
    #[test]
    fn diff_since_visit_conflicts_with_from_to_between_raw() {
        match Cli::try_parse_from(["kb", "diff", "plan.html", "--since-visit"])
            .unwrap()
            .cmd
        {
            Cmd::Diff { since_visit, .. } => assert!(since_visit),
            other => panic!("expected diff, got {other:?}"),
        }
        for extra in [
            vec!["--from", "WORKING"],
            vec!["--to", "WORKING"],
            vec!["--between", "2026-01-01", "2026-02-01"],
            vec!["--raw"],
        ] {
            let mut args = vec!["kb", "diff", "plan.html", "--since-visit"];
            args.extend(extra.iter().copied());
            let err = Cli::try_parse_from(args).unwrap_err().to_string();
            assert!(err.contains("cannot be used with"), "{extra:?}: {err}");
        }
    }

    /// `Cli::try_parse_from` cases pinning `kb capture`'s clap wiring
    /// (U3) — the FILES positional (incl. `-`), `--name`, and the flag
    /// surface the plan's Architecture section specifies.
    fn parse_capture(args: &[&str]) -> Cmd {
        let mut full = vec!["kb", "capture"];
        full.extend_from_slice(args);
        Cli::try_parse_from(full).unwrap().cmd
    }

    #[test]
    fn capture_parses_bare_files() {
        match parse_capture(&["a.md", "b.html"]) {
            Cmd::Capture { files, .. } => {
                assert_eq!(files, vec!["a.md".to_string(), "b.html".to_string()]);
            }
            other => panic!("expected Cmd::Capture, got {other:?}"),
        }
    }

    #[test]
    fn capture_parses_dash_sentinel_with_name() {
        match parse_capture(&["-", "--name", "meeting-notes"]) {
            Cmd::Capture { files, name, .. } => {
                assert_eq!(files, vec!["-".to_string()]);
                assert_eq!(name.as_deref(), Some("meeting-notes"));
            }
            other => panic!("expected Cmd::Capture, got {other:?}"),
        }
    }

    #[test]
    fn capture_parses_no_files_with_url_and_text() {
        match parse_capture(&[
            "--url",
            "https://example.com/a",
            "--text",
            "shared snippet",
            "--kb",
            "notes",
        ]) {
            Cmd::Capture {
                files,
                kb,
                url,
                text,
                ..
            } => {
                assert!(files.is_empty());
                assert_eq!(kb.as_deref(), Some("notes"));
                assert_eq!(url.as_deref(), Some("https://example.com/a"));
                assert_eq!(text.as_deref(), Some("shared snippet"));
            }
            other => panic!("expected Cmd::Capture, got {other:?}"),
        }
    }

    #[test]
    fn capture_parses_full_flag_surface() {
        match parse_capture(&[
            "a.md",
            "--kb",
            "notes",
            "--title",
            "My Title",
            "--tags",
            "a,b",
            "--sanitize",
            "--daemon",
            "http://127.0.0.1:9999",
            "--output",
            "json",
        ]) {
            Cmd::Capture {
                files,
                kb,
                title,
                tags,
                sanitize,
                daemon,
                output,
                ..
            } => {
                assert_eq!(files, vec!["a.md".to_string()]);
                assert_eq!(kb.as_deref(), Some("notes"));
                assert_eq!(title.as_deref(), Some("My Title"));
                assert_eq!(tags.as_deref(), Some("a,b"));
                assert!(sanitize);
                assert_eq!(daemon.as_deref(), Some("http://127.0.0.1:9999"));
                assert_eq!(output.as_deref(), Some("json"));
            }
            other => panic!("expected Cmd::Capture, got {other:?}"),
        }
    }

    #[test]
    fn capture_sanitize_defaults_false() {
        match parse_capture(&["a.md"]) {
            Cmd::Capture { sanitize, .. } => assert!(!sanitize),
            other => panic!("expected Cmd::Capture, got {other:?}"),
        }
    }

    #[test]
    fn reconcile_legacy_two_positionals() {
        // `export <kb> <id>` — the legacy form is unchanged.
        let (kb, aid, cid) =
            reconcile_comment_target(None, None, vec![s("platform"), s("235395fb9978")], false);
        assert_eq!(kb.as_deref(), Some("platform"));
        assert_eq!(aid.as_deref(), Some("235395fb9978"));
        assert_eq!(cid, None);
    }

    #[test]
    fn reconcile_flag_kb_shifts_bare_id_to_artifact() {
        // `export --kb platform <id>` — clap parks <id> in the kb slot; the
        // reconciler must shift it to artifact_id (the headline complaint).
        let (kb, aid, _) =
            reconcile_comment_target(s("platform"), None, vec![s("235395fb9978"), None], false);
        assert_eq!(kb.as_deref(), Some("platform"));
        assert_eq!(aid.as_deref(), Some("235395fb9978"));
    }

    #[test]
    fn reconcile_all_flags() {
        let (kb, aid, _) =
            reconcile_comment_target(s("platform"), s("235395fb9978"), vec![None, None], false);
        assert_eq!(kb.as_deref(), Some("platform"));
        assert_eq!(aid.as_deref(), Some("235395fb9978"));
    }

    #[test]
    fn reconcile_bare_hex_id_auto_resolves_kb() {
        // `show <id>` with no flags → artifact id, kb left None (auto-resolve).
        let (kb, aid, _) =
            reconcile_comment_target(None, None, vec![s("235395fb9978"), None], false);
        assert_eq!(kb, None);
        assert_eq!(aid.as_deref(), Some("235395fb9978"));
    }

    #[test]
    fn reconcile_bare_non_hex_stays_kb() {
        // `show platform` — a non-hex lone positional is the kb (legacy).
        let (kb, aid, _) = reconcile_comment_target(None, None, vec![s("platform"), None], false);
        assert_eq!(kb.as_deref(), Some("platform"));
        assert_eq!(aid, None);
    }

    #[test]
    fn reconcile_resolve_legacy_three_positionals() {
        let (kb, aid, cid) = reconcile_comment_target(
            None,
            None,
            vec![s("platform"), s("235395fb9978"), s("c_abc")],
            true,
        );
        assert_eq!(kb.as_deref(), Some("platform"));
        assert_eq!(aid.as_deref(), Some("235395fb9978"));
        assert_eq!(cid.as_deref(), Some("c_abc"));
    }

    #[test]
    fn reconcile_resolve_flag_kb_shifts_positionals() {
        // `resolve --kb platform <id> <cid>` — positionals shift past kb.
        let (kb, aid, cid) = reconcile_comment_target(
            s("platform"),
            None,
            vec![s("235395fb9978"), s("c_abc"), None],
            true,
        );
        assert_eq!(kb.as_deref(), Some("platform"));
        assert_eq!(aid.as_deref(), Some("235395fb9978"));
        assert_eq!(cid.as_deref(), Some("c_abc"));
    }

    #[test]
    fn artifact_id_shape() {
        assert!(looks_like_artifact_id("235395fb9978"));
        assert!(!looks_like_artifact_id("platform"));
        assert!(!looks_like_artifact_id("rt1234567890")); // 'r','t' not hex
        assert!(!looks_like_artifact_id("235395fb997")); // 11 chars
    }

    // --- W2.15b — `kb propose` / `kb proposals` clap wiring -------------

    #[test]
    fn propose_parses_required_flags() {
        match Cli::try_parse_from(["kb", "propose", "--title", "T", "--body", "B"])
            .unwrap()
            .cmd
        {
            Cmd::Propose {
                title, body, kb, ..
            } => {
                assert_eq!(title, "T");
                assert_eq!(body, "B");
                assert_eq!(kb, None);
            }
            other => panic!("expected Cmd::Propose, got {other:?}"),
        }
    }

    #[test]
    fn propose_dash_body_is_the_stdin_sentinel() {
        match Cli::try_parse_from(["kb", "propose", "--title", "T", "--body", "-"])
            .unwrap()
            .cmd
        {
            Cmd::Propose { body, .. } => assert_eq!(body, "-"),
            other => panic!("expected Cmd::Propose, got {other:?}"),
        }
    }

    #[test]
    fn propose_parses_full_flag_surface() {
        match Cli::try_parse_from([
            "kb",
            "propose",
            "--title",
            "T",
            "--body",
            "B",
            "--kb",
            "canon",
            "--tags",
            "a,b",
            "--salience",
            "0.8",
            "--session-id",
            "sess-1",
            "--link",
            "other-kb",
            "--json",
        ])
        .unwrap()
        .cmd
        {
            Cmd::Propose {
                kb,
                tags,
                salience,
                session_id,
                link,
                json,
                global,
                ..
            } => {
                assert_eq!(kb.as_deref(), Some("canon"));
                assert_eq!(tags.as_deref(), Some("a,b"));
                assert_eq!(salience, Some(0.8));
                assert_eq!(session_id.as_deref(), Some("sess-1"));
                assert_eq!(link.as_deref(), Some("other-kb"));
                assert!(json);
                assert!(!global);
            }
            other => panic!("expected Cmd::Propose, got {other:?}"),
        }
    }

    #[test]
    fn propose_global_and_link_conflict() {
        assert!(Cli::try_parse_from([
            "kb", "propose", "--title", "T", "--body", "B", "--global", "--link", "x",
        ])
        .is_err());
    }

    #[test]
    fn proposals_bare_defaults_action_to_none() {
        match Cli::try_parse_from(["kb", "proposals"]).unwrap().cmd {
            Cmd::Proposals { action } => assert!(action.is_none()),
            other => panic!("expected Cmd::Proposals, got {other:?}"),
        }
    }

    #[test]
    fn proposals_list_parses_kb_and_json() {
        match Cli::try_parse_from(["kb", "proposals", "list", "--kb", "canon", "--json"])
            .unwrap()
            .cmd
        {
            Cmd::Proposals {
                action: Some(ProposalsAction::List { kb, json, .. }),
            } => {
                assert_eq!(kb.as_deref(), Some("canon"));
                assert!(json);
            }
            other => panic!("expected Cmd::Proposals(List), got {other:?}"),
        }
    }

    #[test]
    fn proposals_approve_parses_id_and_kb() {
        match Cli::try_parse_from([
            "kb",
            "proposals",
            "approve",
            "p_deadbeef0001",
            "--kb",
            "canon",
        ])
        .unwrap()
        .cmd
        {
            Cmd::Proposals {
                action: Some(ProposalsAction::Approve { id, kb, .. }),
            } => {
                assert_eq!(id, "p_deadbeef0001");
                assert_eq!(kb.as_deref(), Some("canon"));
            }
            other => panic!("expected Cmd::Proposals(Approve), got {other:?}"),
        }
    }

    #[test]
    fn proposals_reject_parses_id() {
        match Cli::try_parse_from(["kb", "proposals", "reject", "p_deadbeef0001"])
            .unwrap()
            .cmd
        {
            Cmd::Proposals {
                action: Some(ProposalsAction::Reject { id, .. }),
            } => assert_eq!(id, "p_deadbeef0001"),
            other => panic!("expected Cmd::Proposals(Reject), got {other:?}"),
        }
    }

    fn parse_desk(args: &[&str]) -> Cmd {
        let mut full = vec!["kb", "desk"];
        full.extend_from_slice(args);
        Cli::try_parse_from(full).unwrap().cmd
    }

    #[test]
    fn desk_offer_parses_as_slug_and_ttl() {
        match parse_desk(&["offer", "a.md", "--as", "ticket", "--ttl", "24h"]) {
            Cmd::Desk {
                action:
                    DeskAction::Offer {
                        file, as_slug, ttl, ..
                    },
            } => {
                assert_eq!(file, "a.md");
                assert_eq!(as_slug, "ticket");
                assert_eq!(ttl.as_deref(), Some("24h"));
            }
            other => panic!("expected Desk::Offer, got {other:?}"),
        }
    }

    #[test]
    fn desk_expire_parses_force_and_yes() {
        match parse_desk(&["expire", "abc123def456", "--force", "--yes"]) {
            Cmd::Desk {
                action: DeskAction::Expire { force, yes, .. },
            } => {
                assert!(force);
                assert!(yes);
            }
            other => panic!("expected Desk::Expire, got {other:?}"),
        }
    }

    #[test]
    fn desk_promote_parses_to_category_and_keep_draft() {
        match parse_desk(&[
            "promote",
            "handoff/ticket.md",
            "--to",
            "notes/ticket.md",
            "--category",
            "note",
            "--keep-draft-tag",
        ]) {
            Cmd::Desk {
                action:
                    DeskAction::Promote {
                        target,
                        to,
                        category,
                        keep_draft_tag,
                        ..
                    },
            } => {
                assert_eq!(target, "handoff/ticket.md");
                assert_eq!(to, "notes/ticket.md");
                assert_eq!(category.as_deref(), Some("note"));
                assert!(keep_draft_tag);
            }
            other => panic!("expected Desk::Promote, got {other:?}"),
        }
    }

    #[test]
    fn desk_ls_parses_all() {
        match parse_desk(&["ls", "--all"]) {
            Cmd::Desk {
                action: DeskAction::Ls { all, kb, .. },
            } => {
                assert!(all);
                assert!(kb.is_none());
            }
            other => panic!("expected Desk::Ls, got {other:?}"),
        }
    }
}
