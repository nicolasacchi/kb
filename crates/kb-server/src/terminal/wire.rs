//! A serde **mirror** of the runner RPC types (`kb-term`'s `wire` module,
//! crate `kb-term`).
//!
//! kb-server talks to `kb-termd` over the unix runner socket; it must NOT
//! depend on the `kb-term` crate (the lance graph stays out of kb-term,
//! and kb-server must not grow a kb-term edge for below-the-API types), so
//! the JSON shapes are spelled out here and pinned against the upstream
//! goldens by [`terms_runner_wire_matches_golden`].
//!
//! The merged upstream contract (`crates/kb-term/src/wire.rs`, pinned by
//! `crates/kb-term/tests/golden/*.json`) wins over any proposed
//! spelling: requests are `{"op": <snake_case>, ...}` with unknown
//! fields rejected (`deny_unknown_fields`), replies are
//! `{"status":"ok","data":...}` / `{"status":"err","code","message"}` with
//! unknown fields tolerated (additive-reader rule), and every field
//! serializes `None` as an explicit `null` (no `skip_serializing_if`).
//!
//! Post-merge reconciliation (FXT8): this mirror deliberately crosses the
//! kb-server boundary that T8's brief kept closed — the relay needs the
//! shared wire shapes to type its JSON, so the mirror is justified, kept
//! in lock-step by the golden round-trip below (not a second contract).

use serde::{Deserialize, Serialize};

use super::browser::{Hidden, TermBrowserEvent};

/// A harness known to the terminal substrate (closed set). Mirrors
/// `kb_core::sessions::HARNESSES` (`sessions/constants.rs`, `["claude",
/// "codex", "opencode", "grok", "omp"]`) without a dependency
/// edge; the runner validates the name against the same constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Harness {
    /// Claude Code.
    Claude,
    /// Codex.
    Codex,
    /// OpenCode.
    Opencode,
    /// Grok.
    Grok,
    /// Omp.
    Omp,
}

impl Harness {
    /// Every harness in wire order.
    pub const ALL: [Harness; 5] = [
        Harness::Claude,
        Harness::Codex,
        Harness::Opencode,
        Harness::Grok,
        Harness::Omp,
    ];

    /// The lowercase wire name of this harness.
    pub fn as_str(self) -> &'static str {
        match self {
            Harness::Claude => "claude",
            Harness::Codex => "codex",
            Harness::Opencode => "opencode",
            Harness::Grok => "grok",
            Harness::Omp => "omp",
        }
    }
}

/// How the harness renders (closed set, mirrors kb-term's
/// `wire::Renderer`). `classic` is the default and is never forwarded; the
/// launch route sends `fullscreen` only. Anything else fails to parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Renderer {
    /// The main-screen renderer (native scroll-back; the default).
    Classic,
    /// The harness's own full-screen renderer on the alternate screen
    /// (Claude and omp have one, see [`Renderer::has_fullscreen`]).
    Fullscreen,
}

impl Renderer {
    /// Whether `harness` can be launched full screen (mirrors kb-term's
    /// `Renderer::FULLSCREEN_HARNESSES`).
    pub fn has_fullscreen(harness: Harness) -> bool {
        matches!(harness, Harness::Claude | Harness::Omp)
    }

    /// The lowercase wire name of this renderer.
    pub fn as_str(self) -> &'static str {
        match self {
            Renderer::Classic => "classic",
            Renderer::Fullscreen => "fullscreen",
        }
    }

    /// The renderer named by `s` (its lowercase wire name), or `None`.
    pub fn parse(s: &str) -> Option<Self> {
        [Renderer::Classic, Renderer::Fullscreen]
            .into_iter()
            .find(|r| r.as_str() == s)
    }
}

/// Light or dark (closed set, mirrors kb-term's `wire::Look`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    /// Dark text on a light background.
    Light,
    /// Light text on a dark background.
    Dark,
}

/// Whether a fresh session of `harness` can start on the model `name` (mirrors
/// kb-term's `profiles::takes_model` and `wire::is_model_name`): one plain name,
/// never an option.
pub fn takes_model(harness: Harness, name: &str) -> bool {
    harness != Harness::Opencode
        && (1..=120).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/@[]-".contains(&b))
}

/// The profile a `stream` asks for. The runner also knows `desktop`, which is
/// what it assumes when the field is absent and is never forwarded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamProfile {
    /// A phone: it keeps 20,000 history lines, so no full join sends more.
    Phone,
}

/// The shell an `exec` runs its command line with (closed set, mirrors
/// kb-term's `wire::ExecShell`). The runner looks the name up on its own
/// PATH; anything else fails to parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExecShell {
    /// POSIX `sh`.
    Sh,
    /// `bash`.
    Bash,
    /// `zsh`.
    Zsh,
}

impl ExecShell {
    /// Every shell in wire order.
    pub const ALL: [ExecShell; 3] = [ExecShell::Sh, ExecShell::Bash, ExecShell::Zsh];

    /// The lowercase wire name of this shell.
    pub fn as_str(self) -> &'static str {
        match self {
            ExecShell::Sh => "sh",
            ExecShell::Bash => "bash",
            ExecShell::Zsh => "zsh",
        }
    }

    /// The shell named by `s` (its lowercase wire name), or `None`.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|sh| sh.as_str() == s)
    }
}

/// The runner's `exec` wall-clock limit when the request names none, in
/// seconds (mirrors kb-term).
pub(crate) const EXEC_DEFAULT_TIMEOUT_SECS: u64 = 30;
/// The smallest `exec` limit the runner applies, in seconds.
pub(crate) const EXEC_MIN_TIMEOUT_SECS: u64 = 1;
/// The largest `exec` limit the runner applies, in seconds.
pub(crate) const EXEC_MAX_TIMEOUT_SECS: u64 = 120;

/// The guards of a runner `pause` (mirrors kb-term's `PauseGuards`; all eight
/// keys are always sent). Plain data: the daemon decides, the runner re-checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PauseGuards {
    /// Refuse when a viewer is attached.
    pub check_viewers: bool,
    /// Refuse when the terminal saw input recently.
    pub check_input: bool,
    /// How long counts as recently, in seconds.
    pub input_quiet_secs: u64,
    /// Refuse when the process tree is using the CPU.
    pub check_cpu: bool,
    /// The CPU use above which the tree counts as busy, in permille of a core.
    pub cpu_max_permille: u32,
    /// The gap between the two CPU samples, in seconds.
    pub sample_gap_secs: u64,
    /// Refuse when a foreground command runs in the pane.
    pub check_foreground: bool,
    /// Refuse when the composer holds unsent text.
    pub check_composer: bool,
}

impl PauseGuards {
    /// Every check on (the policy's pause), with the configured input quiet.
    pub fn all_on(input_quiet_secs: u64) -> Self {
        Self {
            check_viewers: true,
            check_input: true,
            input_quiet_secs,
            check_cpu: true,
            cpu_max_permille: 20,
            sample_gap_secs: 5,
            check_foreground: true,
            check_composer: true,
        }
    }

    /// The operator's own pause: the operator is the viewer and the one who
    /// last typed, so those two checks are off; the rest stay on.
    pub fn manual(input_quiet_secs: u64) -> Self {
        Self {
            check_viewers: false,
            check_input: false,
            ..Self::all_on(input_quiet_secs)
        }
    }
}

/// Runner RPC request over the runner socket (tag `op`, snake_case).
/// Unknown fields are rejected so a misspelled field never silently
/// drops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum RunnerRequest {
    /// List sessions.
    List {},
    /// Launch a new terminal session.
    Launch {
        /// Harness to run.
        harness: Harness,
        /// Extra argv, if any.
        argv: Option<Vec<String>>,
        /// Resume session id, if any.
        resume_sid: Option<String>,
        /// Working directory.
        cwd: String,
        /// Grid columns (`None` means the runner's default).
        #[serde(default)]
        cols: Option<u16>,
        /// Grid rows (`None` means the runner's default).
        #[serde(default)]
        rows: Option<u16>,
        /// Extra environment for the harness pane.
        #[serde(default)]
        env: Option<std::collections::BTreeMap<String, String>>,
        /// Exit keys used by the kill RPC.
        #[serde(default)]
        exit_keys: Option<Vec<String>>,
        /// Source session id of a cross-harness handoff: the pane runs
        /// `kb sessions handoff <id> --to <harness> --transplant --launch --cwd <cwd>`
        /// instead of the harness binary. Mutually exclusive with `resume_sid`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handoff_from: Option<String>,
        /// The harness's renderer. Absent means `classic`; only `fullscreen`
        /// is ever sent (an older runner rejects the unknown field, or takes
        /// it for Claude alone; the launch route maps both to a typed
        /// `renderer-unsupported` refusal).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        renderer: Option<Renderer>,
        /// The look the terminal starts with ([`super::look`]). It and
        /// `own_theme` are sent only to a runner that lists `launch_look`.
        /// A resume that keeps its id sends none: the runner knows it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        look: Option<Look>,
        /// Leave the program on its own theme.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        own_theme: bool,
        /// Reuse this terminal id (BPH-S2: resuming a paused or ended terminal
        /// keeps its id). The runner accepts it only when no holder with that
        /// id exists; absent means a freshly minted id. An older runner
        /// rejects the unknown field, which the resume route maps to a typed
        /// `runner-too-old` refusal.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        /// The operator's rules for the session ([`super::rules`]), added to
        /// the system prompt. Sent only to a runner that lists `launch_rules`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rules: Option<String>,
        /// The model a fresh session starts on ([`takes_model`]). An older
        /// runner refuses the unknown field, which the launch route maps to a
        /// typed `model-unsupported` refusal.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// Kill a session.
    Kill {
        /// Session id.
        id: String,
        /// Grace in seconds before the forced path runs.
        #[serde(default)]
        grace_secs: Option<u64>,
    },
    /// Remove a stale entry's leftovers and nothing else (BPH-A4): the
    /// runner reaps only when no holder answers, and refuses `not-stale`
    /// when one does. A runner that predates the op answers `bad-request`
    /// (unknown variant `reap`); the kill route turns that into a typed
    /// refusal and never falls back to `kill`.
    Reap {
        /// Session id.
        id: String,
    },
    /// Paste text into a session.
    Paste {
        /// Session id.
        id: String,
        /// Viewer the paste is attributed to.
        viewer: String,
        /// Text to paste.
        text: String,
    },
    /// Enter on a viewer's hidden client (caller supplies beat state).
    Enter {
        /// Session id.
        id: String,
        /// Viewer.
        viewer: String,
        /// Currently blocked.
        blocked: bool,
        /// The Enter comes from the composer.
        from_composer: bool,
    },
    /// Send input to a viewer's hidden client.
    Keys {
        /// Session id.
        id: String,
        /// Viewer.
        viewer: String,
        /// Input payload.
        input: KeyInput,
    },
    /// Resize the session grid.
    Resize {
        /// Session id.
        id: String,
        /// Grid columns.
        cols: u16,
        /// Grid rows.
        rows: u16,
    },
    /// Liveness probe.
    Ping {},
    /// Read session history.
    History {
        /// Session id.
        id: String,
    },
    /// Read a session.
    Read {
        /// Session id.
        id: String,
    },
    /// Take the grid size for a session.
    TakeSize {
        /// Session id.
        id: String,
        /// Grid columns.
        cols: u16,
        /// Grid rows.
        rows: u16,
        /// Who is taking the grid.
        owner: String,
        /// Override a foreign owner.
        #[serde(default)]
        force: bool,
    },
    /// Release the grid size for a session.
    ReleaseSize {
        /// Session id.
        id: String,
        /// The owner releasing the grid.
        owner: String,
    },
    /// Report the grid size and owner for a session.
    Grid {
        /// Session id.
        id: String,
    },
    /// Whether the runner has a session; it answers [`ExistsData`] from the
    /// session's holder socket, without starting a process. An older runner
    /// answers `bad-request` (unknown variant `exists`).
    Exists {
        /// Session id.
        id: String,
    },
    /// Write what the operator puts on a session, a label and a pin, as
    /// options of its holder. An absent field is left as it is and an empty
    /// label clears it; the runner cleans and cuts the label and answers
    /// `{"label", "pinned"}`, both as they are afterwards. An older runner
    /// answers `bad-request` (unknown variant `set_meta`).
    SetMeta {
        /// Session id.
        id: String,
        /// The new label.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// The new pin.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pinned: Option<bool>,
    },
    /// Give a running session another look; the runner tells its program and
    /// answers `{"look", "changed"}`. An older runner answers `bad-request`
    /// (unknown variant `set_look`).
    SetLook {
        /// Session id.
        id: String,
        /// The new look.
        look: Look,
    },
    /// Copy the session file of a conversation on the host, up to just before
    /// one of its messages, as the session `to_sid`: the start of another way of
    /// it (WAYS-ACT). The runner answers [`WayCopyData`]. Offered with `ways`.
    Copy {
        /// The whole id of the source session.
        sid: String,
        /// The id of the copy, a lowercase UUID.
        to_sid: String,
        /// The turn id of the message the copy ends before; absent for all of it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<String>,
    },
    /// Open the session `to_sid` in the running terminal `id`, by typing
    /// `/resume` on its empty prompt. The answer says that it was typed.
    Swap {
        /// Session id.
        id: String,
        /// The session of the same tool to open.
        to_sid: String,
    },
    /// The session `to_sid` came up in terminal `id`: what the runner resumes.
    Swapped {
        /// Session id.
        id: String,
        /// The session that is open now.
        to_sid: String,
    },
    /// Make one new folder for a new project; the runner answers
    /// [`TermFolder`], for a folder that was there already too. An older
    /// runner answers `bad-request` (unknown variant `make_folder`).
    MakeFolder {
        /// The folder it goes in: absolute, or `~` or `~/...`.
        parent: String,
        /// The name of the new folder.
        name: String,
        /// Also make an empty git repository in it.
        #[serde(default)]
        git: bool,
    },
    /// Where a folder stands in git; the runner answers [`TermPlace`], which the
    /// rows of its `list` carry too. An older runner answers `bad-request`
    /// (unknown variant `place`).
    Place {
        /// The folder, absolute.
        cwd: String,
    },
    /// How many files under a folder have what no commit has; the runner answers
    /// `{files?}`. An older runner answers `bad-request` (unknown variant
    /// `changed`).
    Changed {
        /// The folder, absolute.
        cwd: String,
    },
    /// What a separate copy of a project would be; the runner answers
    /// [`TermCopyPlan`]. An older runner answers `bad-request` (unknown variant
    /// `copy_plan`).
    CopyPlan {
        /// The folder a session was to start in, absolute.
        cwd: String,
        /// What the copy is called after.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Make a separate copy of a project, or say how far it is; the runner
    /// answers [`TermOwnCopy`]. An older runner answers `bad-request` (unknown
    /// variant `make_copy`).
    MakeCopy {
        /// The folder a session was to start in, absolute.
        cwd: String,
        /// What the copy is called after.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// The caller's own word for this one copy.
        key: String,
    },
    /// What a clone of the address of a repository would be; the runner answers
    /// [`TermCloneLook`]. An older runner answers `bad-request` (unknown variant
    /// `clone_look`), and to the four below likewise.
    CloneLook {
        /// The address as it was typed or copied.
        address: String,
        /// The folder it goes in.
        parent: String,
        /// The name of the new folder; absent for the repository's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Clone a repository into a new folder; the runner answers [`TermClone`].
    MakeClone {
        /// The caller's own word for this one clone.
        key: String,
        /// The address as it was typed or copied.
        address: String,
        /// The folder it goes in.
        parent: String,
        /// The name of the new folder.
        name: String,
        /// Only the latest version.
        #[serde(default)]
        latest: bool,
        /// Also the repositories inside it.
        #[serde(default)]
        modules: bool,
        /// The tool of the session that starts in it.
        harness: String,
        /// How this daemon starts that session; the runner only keeps it.
        launch: String,
        /// The first message for that session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// The clones that run and the last ones; the runner answers [`TermClones`].
    Clones {},
    /// Do something with one; the runner answers [`CloneActData`].
    CloneAct {
        /// The key it was made with.
        key: String,
        /// What to do.
        act: CloneAct,
    },
    /// The repositories of the person `gh` is signed in as; the runner answers
    /// [`TermRepos`].
    MyRepos {},
    /// Search one text in the screen and the scroll-back of every session
    /// (SEARCH); the runner answers [`TermSearchReply`]. An older
    /// runner answers `bad-request` (unknown variant `search`).
    Search {
        /// The text: 2 to 200 characters, no control character.
        text: String,
    },
    /// Open a hidden input client for a viewer.
    ViewerOpen {
        /// Session id.
        id: String,
        /// Viewer id.
        viewer: String,
    },
    /// Close a viewer's hidden client.
    ViewerClose {
        /// Session id.
        id: String,
        /// Viewer id.
        viewer: String,
    },
    /// Fetch media by sha256.
    Media {
        /// sha256 of the media bytes.
        sha256: String,
    },
    /// Store one picture (T18). The request line is followed on the
    /// same connection by exactly `len` raw bytes; the runner answers
    /// one reply line carrying [`UploadData`].
    Upload {
        /// Session id.
        id: String,
        /// The mime type the client declared (the runner sniffs the
        /// bytes and the two must agree).
        mime: String,
        /// Number of raw bytes that follow the request line.
        len: u64,
    },
    /// Open a chunked upload of any file type (FXUP). Reads no body; the
    /// runner answers [`UploadBeginData`] and reserves `size` against the
    /// session's `up/` quota until commit or abort.
    UploadBegin {
        /// Session id.
        id: String,
        /// The sender's file name (the runner slugs it).
        name: String,
        /// The mime type the client declared (informational).
        mime: String,
        /// Total bytes the upload will carry.
        size: u64,
    },
    /// Append one chunk to an open upload. The request line is followed on
    /// the same connection by exactly `len` raw bytes; the runner answers
    /// [`UploadAppendData`].
    UploadAppend {
        /// Session id.
        id: String,
        /// The runner-minted upload token.
        upload: String,
        /// Bytes received so far (the chunk's start offset).
        offset: u64,
        /// Number of raw bytes that follow the request line.
        len: u64,
    },
    /// Finish an upload; the runner answers [`FileData`].
    UploadCommit {
        /// Session id.
        id: String,
        /// The runner-minted upload token.
        upload: String,
    },
    /// Drop an open upload (idempotent).
    UploadAbort {
        /// Session id.
        id: String,
        /// The runner-minted upload token.
        upload: String,
    },
    /// Remove one stored file of a running session's upload area; the runner
    /// answers [`UploadRemoveData`].
    UploadRemove {
        /// Session id.
        id: String,
        /// The stored file name.
        name: String,
    },
    /// List one directory of a session's working area (FXLS); the runner
    /// answers [`TermLsAnswer`].
    FsLs {
        /// Session id.
        id: String,
        /// `cwd`, `up` or `browse:<n>`.
        root: String,
        /// Directory, relative to the root or absolute under it.
        path: String,
        /// BROWSEROOT: the extra browse roots a `browse:<n>` root indexes
        /// into; omitted when empty (a request without extra roots is
        /// byte-identical to the pre-BROWSEROOT one).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        browse_roots: Vec<String>,
    },
    /// Read one chunk of a file of a session's working area (FXLS). The
    /// runner answers a header carrying [`FsGetData`] followed on the same
    /// connection by exactly `len` raw bytes.
    FsGet {
        /// Session id.
        id: String,
        /// `cwd` or `up`.
        root: String,
        /// File, relative to the root or absolute under it.
        path: String,
        /// Start offset of the chunk.
        offset: u64,
        /// Bytes wanted (at most 8 MiB; clipped at end of file).
        len: u64,
        /// BROWSEROOT: as on `FsLs`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        browse_roots: Vec<String>,
    },
    /// Unified diff of one file of the launch working directory against
    /// HEAD (CHGDIFF); the runner answers [`TermDiffAnswer`]. An older
    /// runner answers `bad-request` (unknown variant `fs_diff`).
    FsDiff {
        /// Session id.
        id: String,
        /// File, relative to the launch cwd or absolute under it.
        path: String,
        /// What the file is compared with; omitted when the caller named
        /// none, so that request is byte-identical to the older one. An older
        /// runner answers `bad-request` (unknown field `base`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<ChangesBase>,
        /// The id of a copy of the repository; omitted for the launch cwd. An
        /// older runner answers `bad-request` (unknown field `copy`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        copy: Option<String>,
    },
    /// Every changed file of the launch working directory, without its text;
    /// the runner answers [`TermChangesAnswer`]. An older runner answers
    /// `bad-request` (unknown variant `fs_changes`).
    FsChanges {
        /// Session id.
        id: String,
        /// What the folder is compared with.
        base: ChangesBase,
        /// As on `FsDiff`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        copy: Option<String>,
    },
    /// The copies of the repository the launch working directory is in; the
    /// runner answers [`TermCopies`]. An older runner answers `bad-request`
    /// (unknown variant `fs_copies`).
    FsCopies {
        /// Session id.
        id: String,
    },
    /// Regular files written in the launch working directory since the
    /// session started (FILERECENT); the runner answers
    /// [`TermRecentAnswer`]. An older runner answers `bad-request`
    /// (unknown variant `fs_recent`).
    FsRecent {
        /// Session id.
        id: String,
    },
    /// Read one Markdown or HTML file below the folder a session worked in,
    /// whether or not it still has a terminal (KEEPPLANS). The runner answers
    /// a header carrying [`FsGetData`] followed on the same connection by
    /// exactly `len` raw bytes, the whole file. An older runner answers
    /// `bad-request` (unknown variant `fs_doc`).
    FsDoc {
        /// The folder, absolute: what the session's capture recorded.
        cwd: String,
        /// The document, relative to that folder.
        path: String,
    },
    /// Which harness session each terminal hosts, as the runner attests it
    /// from the harness's own per-process record (DISPREBIND); the runner
    /// answers a [`TermSessionEntry`] array. An older runner answers
    /// `bad-request` (unknown variant `term_sessions`).
    TermSessions {},
    /// Which running program holds which session of Claude and omp, on the
    /// whole host; the runner answers [`SessionHolders`]. It stops nothing. An
    /// older runner answers `bad-request` (unknown variant `session_holders`).
    SessionHolders {},
    /// Whether the one program that holds a session outside kb can be ended now,
    /// as the runner sees it; it answers [`OutsideCheckData`] or refuses with an
    /// `outside:` code. It stops nothing. An older runner answers `bad-request`
    /// (unknown variant `outside_check`).
    OutsideCheck {
        /// Claude or omp; another harness is refused.
        harness: Harness,
        /// The harness session id.
        session_id: String,
    },
    /// Prove it all again and ask that program once to end; the runner answers
    /// [`OutsideEndData`]. It refuses when the program is not the `seen` one.
    OutsideEnd {
        /// As in the check.
        harness: Harness,
        /// As in the check.
        session_id: String,
        /// What the check answered.
        seen: String,
    },
    /// How much of each plan signed in on the host is used; the runner
    /// answers what `terminal::usage_limits` reads as `HostReading`. It asks
    /// omp at most once in five minutes. An older runner answers
    /// `bad-request` (unknown variant `usage_limits`).
    UsageLimits {},
    /// The queue of heavy jobs on the host; the runner answers [`TermTurns`]. An
    /// older runner answers `bad-request` (unknown variant `turns`).
    Turns {},
    /// Let one waiting job go first, or end a job; the runner answers
    /// [`TermTurns`] as it is then.
    TurnAct {
        /// The job's id (never a terminal's).
        id: String,
        /// What to do.
        act: TermTurnAct,
    },
    /// Read the in-progress transcript of a harness session on the host
    /// (TAILCORE); the runner answers [`FsTailData`]. Claude and omp
    /// (OMPTAIL): the lines are the harness's own, so an omp session's are
    /// omp JSONL the daemon translates. An older runner answers
    /// `bad-request` (unknown variant `fs_tail`, or a refused `omp`).
    FsTail {
        /// Harness (the runner serves `claude` and `omp`).
        harness: Harness,
        /// The harness session id.
        session_id: String,
        /// The session's working directory (may be empty).
        cwd: String,
        /// Resume offset of the previous read.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<u64>,
        /// The inode the previous read saw.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        inode: Option<u64>,
        /// Byte budget of a backward window.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_bytes: Option<u64>,
        /// One file beside the transcript instead of the transcript (AGENTS).
        /// An older runner refuses the unknown field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        side: Option<FsSide>,
    },
    /// List the files that a session's agents write beside its transcript
    /// (AGENTS); the runner answers [`FsAgentsData`]. No agents is an empty
    /// list. An older runner answers `bad-request` (unknown variant
    /// `fs_agents`).
    FsAgents {
        /// Harness (the runner serves `claude` and `omp`).
        harness: Harness,
        /// The harness session id.
        session_id: String,
        /// The session's working directory (may be empty).
        cwd: String,
    },
    /// Run ONE command line on the host, in a session's launch working
    /// directory, outside the harness (EXEC); the runner answers
    /// [`TermExecReply`]. An expected outcome (a non-zero exit, a timeout,
    /// a missing shell, both slots taken) is an `ok` reply carrying a
    /// state; only an invalid `command` (`bad-request`) or an unknown
    /// session is refused. An older runner answers `bad-request` (unknown
    /// variant `exec`).
    Exec {
        /// Session id.
        id: String,
        /// The command line: not empty after trimming, at most 2000 bytes,
        /// one line (no control character other than tab, no invisible or
        /// text-direction character).
        command: String,
        /// The shell that runs it.
        shell: ExecShell,
        /// Wall-clock limit in seconds; absent means the runner's default
        /// (30). The runner clamps it to 1..=120.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_secs: Option<u64>,
    },
    /// Host memory and per-terminal memory facts (BPH-S2); the runner answers
    /// the nested shape the daemon reads as `pause::MemoryReply`. Every figure
    /// the host cannot read is `null` or absent, never zero. `detail_ids` only
    /// adds the `tmux` block for those ids (one process per id); the daemon
    /// sends it only when a route asks about the input box of those ids. An
    /// older runner answers `bad-request` (unknown variant `memory`).
    Memory {
        /// Terminals to add the `tmux` detail block for (at most 64).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail_ids: Option<Vec<String>>,
    },
    /// Pause one terminal gracefully: re-verify the guards in the runner,
    /// record the exit reason first, stop it through the harness's own exit
    /// steps and finalise the record (BPH-S2). The runner rejects unknown
    /// keys, so every field here is exactly the runner's. An older runner
    /// answers `bad-request` (unknown variant `pause`).
    Pause {
        /// Session id.
        id: String,
        /// `paused_memory` or `paused_manual`.
        reason: String,
        /// `policy` or `operator`.
        by: String,
        /// Grace in seconds before the forced stop; absent = the runner's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grace_secs: Option<u64>,
        /// The guards the runner re-checks just before it stops the harness;
        /// absent = the runner's defaults.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        guards: Option<PauseGuards>,
        /// How long the session had been idle, for the exit record.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        idle_secs: Option<u64>,
        /// The harness session id the exit record keeps as the resume identity.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resume_sid: Option<String>,
    },
    /// The exit records of terminals that are no longer running (BPH-S2):
    /// paused, killed by the host, exited. The runner answers an array the
    /// daemon reads as `pause::EndedRow`. An older runner answers
    /// `bad-request` (unknown variant `ended`).
    Ended {},
    /// Tell the tap that `viewer` just typed (T18), so an OSC 52
    /// clipboard write reaches only the device that typed.
    Typed {
        /// Session id.
        id: String,
        /// The viewer id the WebSocket `hello` frame gave that panel.
        viewer: String,
    },
    /// Open a byte-stream relay to a session's tap (the WS upstream).
    /// The server answers the request line with `RunnerReply::Ok` and
    /// then splices tap.sock envelopes on the same connection.
    Stream {
        /// Session id.
        id: String,
        /// Resume offset, if any.
        #[serde(default)]
        from: Option<u64>,
        /// Tap stream epoch `from` belongs to (the client's last
        /// `hello.epoch`); absent = the runner full-joins.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        epoch: Option<String>,
        /// Newest marker sequence the client applied; absent = 0.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mseq: Option<u64>,
        /// Most history lines a full join sends; absent = all of them. An
        /// older runner answers `bad-request` (unknown field `history`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        history: Option<u32>,
        /// The viewer's profile; absent = desktop. An older runner answers
        /// `bad-request` (unknown field `profile`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<StreamProfile>,
    },
    /// How the browser of a terminal is (BROWSER). This op and the six below
    /// answer the types of `terminal::browser`; an older runner answers
    /// `bad-request` (unknown variant).
    BrowserStatus {
        /// Session id.
        id: String,
    },
    /// The person drives from now on.
    BrowserTake {
        /// Session id.
        id: String,
        /// The view that asked.
        view: String,
    },
    /// The agent may drive again.
    BrowserGive {
        /// Session id.
        id: String,
        /// The hold of the take.
        hold: Hidden,
    },
    /// What the person did.
    BrowserInput {
        /// Session id.
        id: String,
        /// The hold of the take.
        hold: Hidden,
        /// Number of the batch.
        seq: u64,
        /// The page the person saw.
        page: u32,
        /// What was done, in order.
        events: Vec<TermBrowserEvent>,
    },
    /// Keep its logins for the project, or not.
    BrowserKeep {
        /// Session id.
        id: String,
        /// Whether they stay.
        keep: bool,
    },
    /// Close it and delete its logins.
    BrowserForget {
        /// Session id.
        id: String,
    },
    /// Watch: a splice like `stream`, whose bodies carry no viewer id.
    BrowserView {
        /// Session id.
        id: String,
        /// Room for the picture, in device pixels.
        w: u16,
        /// Its height.
        h: u16,
    },
    /// Whether programs of these names are on the PATH of a run (RUNS). This op
    /// and the eight below answer the types of `terminal::runs`; an older runner
    /// answers `bad-request` (unknown variant).
    RunPrograms {
        /// The names.
        names: Vec<String>,
    },
    /// Run commands in a small terminal of their own.
    RunStart {
        /// Session id.
        id: String,
        /// The key of the block.
        block: String,
        /// The shell.
        shell: ExecShell,
        /// The one step is a script.
        script: bool,
        /// The exact texts.
        steps: Vec<Hidden>,
        /// Grid columns.
        cols: u16,
        /// Grid rows.
        rows: u16,
        /// Light or dark.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        look: Option<Look>,
    },
    /// The runs of a session.
    RunList {
        /// Session id.
        id: String,
    },
    /// Go on in the shell of a run whose command failed.
    RunGo {
        /// Session id.
        id: String,
        /// The run.
        run: String,
        /// The number of the first command to run.
        from: u32,
        /// The texts of that one and of all after it.
        steps: Vec<Hidden>,
    },
    /// Stop a run.
    RunStop {
        /// Session id.
        id: String,
        /// The run.
        run: String,
    },
    /// Stop a run if it is at work, and forget it.
    RunClose {
        /// Session id.
        id: String,
        /// The run.
        run: String,
    },
    /// Give the terminal of a run another size.
    RunSize {
        /// Session id.
        id: String,
        /// The run.
        run: String,
        /// Grid columns.
        cols: u16,
        /// Grid rows.
        rows: u16,
    },
    /// The end of the output of a run.
    RunText {
        /// Session id.
        id: String,
        /// The run.
        run: String,
    },
    /// `stream` for the terminal of a run.
    RunStream {
        /// Session id.
        id: String,
        /// The run.
        run: String,
        /// As in `stream`.
        #[serde(default)]
        from: Option<u64>,
        /// As in `stream`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        epoch: Option<String>,
        /// As in `stream`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mseq: Option<u64>,
        /// As in `stream`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        history: Option<u32>,
        /// As in `stream`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<StreamProfile>,
    },
}

/// The `data` of a successful `exists` reply. Mirrors `kb-term`'s type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExistsData {
    /// Whether the session's holder socket is there.
    pub exists: bool,
}

// The folder of a new project, as `POST /api/term-folders` answers it. Mirrors
// `kb-term`'s `FolderData`. `created` false: it was there already and nothing
// was changed. `git`: the empty repository in it; "failed": the folder is there,
// the repository is not. (Plain comments: ts-rs would copy doc comments into the
// generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermFolder {
    pub path: String,
    pub created: bool,
    pub git: TermFolderGit,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TermFolderGit {
    Off,
    Made,
    Failed,
}

// Where the folder of a terminal stands in git, as the runner says it. Mirrors
// `kb-term`'s `PlaceData`. `main`: the main folder of its repository, null when it
// is in none. `root`: the top folder of the copy or the main folder it is in.
// `copy`: the name of the copy, absent in the main folder. `branch`: absent when
// it is on none. (Plain comments: ts-rs would copy doc comments into the generated
// TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermPlace {
    pub main: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub copy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub branch: Option<String>,
}

// What a separate copy of a project would be: `GET /api/term-copies`. Mirrors
// `kb-term`'s `CopyPlanData`; "runner-too-old" is the daemon's own word. Only "ready"
// has the other facts. `name`: the copy's and its branch's. `from`: the branch the
// main folder is on, absent when it is on none. `changed`: files there that no commit
// has, absent when they were not counted. (Plain comments: ts-rs would copy doc
// comments into the generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermCopyPlan {
    #[cfg_attr(
        feature = "ts-export",
        ts(
            type = "\"ready\" | \"no-git\" | \"not-a-repo\" | \"no-commit\" | \"submodules\" | \"no-main\" | \"runner-too-old\""
        )
    )]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub main: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub changed: Option<u32>,
}

// How far a separate copy is: `POST /api/term-copies`. Mirrors `kb-term`'s
// `OwnCopyData`. `folder`: the copy; with "failed" what was made of it and left.
// `cwd`: where a session starts in it. `local_notes`: `CLAUDE.local.md` went along.
// `why`: only with "failed".
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermOwnCopy {
    #[cfg_attr(feature = "ts-export", ts(type = "\"making\" | \"made\" | \"failed\""))]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub from: Option<String>,
    #[serde(default)]
    pub local_notes: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub why: Option<String>,
}

// What a clone of the address of a repository would be: `POST
// /api/term-clones/look`. Mirrors `kb-term`'s `CloneLookData`. Only "ready" has the
// other facts. `name`, `folder`: the one it would get now. `taken`: the name asked
// for, when something is there. `there`: a folder that is a clone of it already.
// (Plain comments: ts-rs would copy doc comments into the generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermCloneLook {
    #[cfg_attr(
        feature = "ts-export",
        ts(type = "\"ready\" | \"password\" | \"protocol\" | \"bad-address\" | \"no-git\"")
    )]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub taken: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub there: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub pull: Option<u32>,
}

// One repository that is being fetched, or was. Mirrors `kb-term`'s `CloneData`.
// `step`, `percent`, `bytes`: while it runs. `large`: only the latest version is worth
// offering. `why`: with "failed". `left`: what is still on the disk of one that failed.
// `waits`: its session is still to start; `term`: the one that did; `not_started`: why
// none. `message`: a first message waits for a page.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermClone {
    pub key: String,
    #[cfg_attr(feature = "ts-export", ts(type = "\"making\" | \"made\" | \"failed\""))]
    pub state: String,
    pub label: String,
    pub address: String,
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub branch: Option<String>,
    #[serde(default)]
    pub latest: bool,
    #[serde(default)]
    pub modules: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "ts-export",
        ts(
            optional,
            type = "\"asking\" | \"getting\" | \"unpacking\" | \"writing\""
        )
    )]
    pub step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub bytes: Option<u64>,
    #[serde(default)]
    pub large: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub left: Option<String>,
    #[serde(default)]
    pub waits: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub term: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub not_started: Option<String>,
    #[serde(default)]
    pub message: bool,
}

// `GET /api/term-clones`: the oldest first. Mirrors `kb-term`'s `ClonesData`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermClones {
    pub clones: Vec<TermClone>,
}

/// What the runner is to do with a clone. Mirrors `kb-term`'s `CloneAct`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum CloneAct {
    /// End it and clear away what it made.
    Stop {},
    /// It was read: it is listed no more.
    Seen {},
    /// Once more, as another clone.
    Again {
        /// The key of the new one.
        new_key: String,
        /// Only the latest version this time.
        #[serde(default)]
        latest: bool,
    },
    /// Its session is to start (once more).
    Start {},
    /// This daemon starts the session now.
    Take {},
    /// What came of that start.
    Started {
        /// The new terminal.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        term: Option<String>,
        /// Why there is none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
    },
    /// The first message, to show it or to write it.
    Message {
        /// The page's own word for itself.
        page: String,
        /// This page writes it now.
        take: bool,
    },
}

/// The answer of `clone_act` (mirrors the runner's `CloneActData`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneActData {
    /// The clone as it is then.
    pub row: TermClone,
    /// Only for `take`: how the session starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<String>,
    /// Only for `message`: the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

// The repositories of whoever the host's `gh` is signed in as: `GET
// /api/term-clones/mine`. Mirrors `kb-term`'s `MyReposData`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermRepos {
    #[cfg_attr(
        feature = "ts-export",
        ts(type = "\"ready\" | \"no-gh\" | \"signed-out\" | \"failed\"")
    )]
    pub state: String,
    pub repos: Vec<TermRepo>,
}

// One of them. `name`: `owner/name`. `kib`: its size on the server.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermRepo {
    pub name: String,
    pub private: bool,
    pub kib: u32,
}

/// The `data` of a successful `upload` reply, and the body kb-server
/// answers the SPA with. Mirrors `kb-term`'s `UploadData`. Deliberately
/// NOT `ts-export`: the SPA's copy is hand-written in `driveApi.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadData {
    /// Absolute path of the stored file.
    pub path: String,
    /// Number of bytes stored.
    pub bytes: u64,
    /// The sniffed mime type.
    pub mime: String,
    /// Lowercase hex sha256 of the bytes.
    pub sha256: String,
}

/// Success payload for `upload_begin`. Mirrors `kb-term`'s type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadBeginData {
    /// The runner-minted token naming the open upload.
    pub upload: String,
    /// Largest chunk one `upload_append` may carry.
    pub chunk_max: u64,
}

/// Success payload for `upload_append`. Mirrors `kb-term`'s type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadAppendData {
    /// Bytes received so far.
    pub received: u64,
}

/// Success payload for `upload_remove`. Mirrors `kb-term`'s type; the size is
/// not read here.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UploadRemoveData {
    /// The stored name that was removed.
    pub name: String,
    /// The stored files still there that hold the same bytes.
    pub same: Vec<String>,
}

/// Success payload for `upload_commit`. Mirrors `kb-term`'s `FileData`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileData {
    /// Absolute path of the stored file (no spaces).
    pub path: String,
    /// Number of bytes stored.
    pub bytes: u64,
    /// The sniffed mime for a picture, else the declared one.
    pub mime: String,
    /// The sniffed kind: `image`, `pdf`, `text` or `opaque`.
    pub kind: String,
    /// Lowercase hex sha256 of the bytes.
    pub sha256: String,
    /// The stored file name.
    pub name: String,
}

// One listed entry of a terminal directory listing (FXLS). Mirrors
// `kb-term`'s `FsEntry`. (Plain comments: ts-rs would copy doc comments
// into the generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsEntry {
    pub name: String,
    #[cfg_attr(feature = "ts-export", ts(type = "\"file\" | \"dir\""))]
    pub kind: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub bytes: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub mtime_unix: i64,
    pub hidden: bool,
}

// The answer of `GET /api/terms/{id}/ls`, exactly the runner's `fs_ls`
// data (`kb-term`'s `FsLsData`).
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermLsAnswer {
    pub root: String,
    pub dir: String,
    pub entries: Vec<FsEntry>,
    pub truncated: bool,
    pub skipped: u32,
    // BROWSEROOT: the labels of the operator-configured extra browse roots
    // (basename + index, never an absolute path). The runner does not send
    // this; the relay fills it from config on every answer. Omitted when
    // there are none, so the answer is byte-identical to the pre-BROWSEROOT one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub browse_roots: Option<Vec<BrowseRootLabel>>,
}

/// One terminal of a `term_sessions` reply (DISPREBIND): mirrors `kb-term`'s
/// `TermSessionEntry`. `session_id` is the runner's attestation (`None` when
/// it cannot attest one); unknown fields are tolerated so a newer runner
/// stays readable. Internal to the daemon, never serialised to the SPA.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermSessionEntry {
    pub id: String,
    #[serde(default)]
    pub pane_pid: Option<i64>,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
}

/// The answer of `outside_check`: an opaque mark of the program that was seen.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct OutsideCheckData {
    pub(crate) seen: String,
}

/// The answer of `outside_end`: the program was asked to end. `cwd` is the folder
/// the session goes on in; it goes to no page.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct OutsideEndData {
    pub(crate) gone: bool,
    pub(crate) cwd: String,
}

/// The answer of `session_holders`: mirrors `kb-term`'s `SessionHoldersData`.
/// Internal to the daemon: a pid or a list of sessions never goes to a page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub(crate) struct SessionHolders {
    /// One row per program: two on one session are two rows.
    pub(crate) holders: Vec<SessionHolder>,
    /// Programs that run and whose session is not certain.
    #[serde(default)]
    pub(crate) unclear: Vec<UnclearHolder>,
    /// Harnesses of which nothing could be looked at.
    #[serde(default)]
    pub(crate) unread: Vec<String>,
}

/// One program that holds a session.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct SessionHolder {
    pub(crate) harness: String,
    pub(crate) session_id: String,
    #[serde(default)]
    pub(crate) pid: Option<i64>,
    #[serde(default)]
    pub(crate) started_unix: Option<i64>,
    #[serde(default)]
    pub(crate) place: HolderPlace,
    /// What the program says of itself now. `None`: omp, a Claude that writes
    /// no status, an older runner.
    #[serde(default)]
    pub(crate) stand: Option<HolderStand>,
}

/// Mirrors `kb-term`'s type of this name: closed words, no text of the session.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct HolderStand {
    pub(crate) status: HolderStatus,
    #[serde(default)]
    pub(crate) waits_for: Option<HolderWait>,
    pub(crate) since_ms: i64,
}

/// What a program does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum HolderStatus {
    Busy,
    Idle,
    Shell,
    Waiting,
    #[serde(other)]
    Other,
}

/// What its open dialog is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum HolderWait {
    Permission,
    Question,
    /// One the person opened.
    Dialog,
    #[serde(other)]
    Other,
}

/// A program that may hold one of `may_hold`; an empty list is any session of
/// its harness.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct UnclearHolder {
    pub(crate) harness: String,
    #[serde(default)]
    pub(crate) place: HolderPlace,
    #[serde(default)]
    pub(crate) may_hold: Vec<String>,
}

/// Where a program runs, seen from the runner's own terminals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum HolderPlace {
    Inside,
    Outside,
    #[default]
    #[serde(other)]
    Unknown,
}

// One extra browse root as the browser sees it (BROWSEROOT): its index and
// the basename of the configured path. Never the absolute path.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowseRootLabel {
    pub index: u32,
    pub label: String,
}

// One file of `GET /api/terms/{id}/ls?recent=1` (FILERECENT). Mirrors
// `kb-term`'s `FsRecentEntry`. (Plain comments: ts-rs would copy doc
// comments into the generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsRecentEntry {
    pub path: String,
    pub name: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub bytes: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub mtime_unix: i64,
}

// The answer of `GET /api/terms/{id}/ls?recent=1`, exactly the runner's
// `fs_recent` data (`kb-term`'s `FsRecentData`).
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermRecentAnswer {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub since_unix: i64,
    pub entries: Vec<FsRecentEntry>,
    pub truncated: bool,
    pub skipped: u32,
}

/// The answer of `GET /api/terms/{id}/diff`: the runner's `fs_diff` data
/// (`kb-term`'s `FsDiffData`), whose `state` is kept as the runner's own
/// kebab-case word so a newer runner's extra state stays readable. The relay
/// itself adds one state, `runner-too-old`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermDiffAnswer {
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub truncated: bool,
}

/// What a terminal's folder is compared with: mirrors `kb-term`'s `FsBase`,
/// and is the `?base=` of the two routes that take one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChangesBase {
    /// The last commit.
    Head,
    /// Where the branch left the default branch.
    Branch,
}

// One entry of `GET /api/terms/{id}/changes`: a changed file, or (with
// `count`) a new folder with more files than are listed one by one. Mirrors
// `kb-term`'s `FsChangedFile`; `status` is kept as the runner's own word.
// (Plain comments: ts-rs would copy doc comments into the generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermChangedFile {
    pub path: String,
    #[cfg_attr(
        feature = "ts-export",
        ts(type = "\"added\" | \"modified\" | \"deleted\" | \"untracked\"")
    )]
    pub status: String,
    pub added: Option<u32>,
    pub removed: Option<u32>,
    pub binary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub count: Option<u32>,
    pub stamp: String,
}

// One terminal in the answer of `GET /api/terms/typed`: whether the input box of
// its agent holds text. The text itself never leaves the runner.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermTyped {
    pub id: String,
    // `null`: the runner does not know this screen. That is not "empty".
    pub typed: Option<bool>,
}

// The answer of `GET /api/terms/typed`. `available: false`: the runner is too old
// to look at a screen.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermTypedAnswer {
    pub available: bool,
    pub terms: Vec<TermTyped>,
}

// The answer of `GET /api/terms/{id}/changes`: the runner's `fs_changes` data
// (`kb-term`'s `FsChangesData`). The relay itself adds one state,
// `runner-too-old`. `unnamed` counts the changed files that are never named.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermChangesAnswer {
    #[cfg_attr(
        feature = "ts-export",
        ts(
            type = "\"listed\" | \"not-a-repo\" | \"no-git\" | \"no-base\" | \"on-base\" | \"runner-too-old\""
        )
    )]
    pub state: String,
    pub base_label: Option<String>,
    pub files: Vec<TermChangedFile>,
    pub more: u32,
    pub unnamed: u32,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub place: Option<TermChangesPlace>,
}

// The folder a list of changes is about: `kb-term`'s `FsChangesPlace`. `commits`:
// those of its branch that no default branch has, for the default branch itself those
// the remote's does not have; null when that is not known and for a default branch
// without a remote. `branch`: null when it is on none. `compare_with`: the default
// branch as git names it, only for another branch and when `commits` is above 0.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermChangesPlace {
    pub folder: String,
    pub name: String,
    pub main: bool,
    pub branch: Option<String>,
    pub commits: Option<u32>,
    pub default_branch: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub compare_with: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub own_copy: Option<TermWaysOut>,
}

// Where the work of a copy that kb made can go: `kb-term`'s `FsOwnCopy`, only for the
// terminal's own folder. `main_branch`: the branch the main folder is on now, absent
// when it is on none. `remote`: the project has one.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermWaysOut {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub main_branch: Option<String>,
    pub remote: bool,
}

// One copy (git worktree) of a terminal's repository, or its main folder:
// `kb-term`'s `FsCopy`. `own`: the terminal started in it. `committed_at`: unix
// seconds of its last commit, null when not known.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermCopy {
    pub id: String,
    pub name: String,
    pub folder: String,
    pub main: bool,
    pub own: bool,
    pub branch: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub committed_at: Option<i64>,
}

// The answer of `GET /api/terms/{id}/copies`: the runner's `fs_copies` data
// (`kb-term`'s `FsCopiesData`), its own first. The relay itself adds one state,
// `runner-too-old`. `sub`: where in its copy the terminal started.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermCopies {
    #[cfg_attr(
        feature = "ts-export",
        ts(type = "\"listed\" | \"not-a-repo\" | \"no-git\" | \"runner-too-old\"")
    )]
    pub state: String,
    pub copies: Vec<TermCopy>,
    pub more: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub sub: Option<String>,
}

// The answer of `POST /api/terms/{id}/exec`: the runner's `exec` data
// (`kb-term`'s `ExecData`), every field always present. `state` is kept as
// the runner's own kebab-case word; the relay itself adds one state,
// `runner-too-old`. `exit_code` is set only for `exited`, `signal` only for
// `signaled` and `timed-out`. `output` is the command's own text: it is
// never logged, never put on an event and never stored. (Plain comments:
// ts-rs would copy doc comments into the generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermExecReply {
    #[cfg_attr(
        feature = "ts-export",
        ts(
            type = "\"exited\" | \"signaled\" | \"timed-out\" | \"shell-not-found\" | \"busy\" | \"runner-too-old\""
        )
    )]
    pub state: String,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub output: String,
    pub truncated: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub duration_ms: u64,
}

// A hand-written Debug: the derived one would print the command's output
// into any log line or panic message that formats this value.
impl std::fmt::Debug for TermExecReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TermExecReply")
            .field("state", &self.state)
            .field("exit_code", &self.exit_code)
            .field("signal", &self.signal)
            .field("output_bytes", &self.output.len())
            .field("truncated", &self.truncated)
            .field("duration_ms", &self.duration_ms)
            .finish()
    }
}

// The answer of `GET /api/terms/turns` and `POST /api/terms/turns/{id}`, exactly
// the runner's `turns` data (`kb-term`'s `TurnsData`): the heavy jobs that run,
// then those that wait, the next one first. (Plain comments: ts-rs would copy
// doc comments into the generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermTurns {
    pub turns: Vec<TermTurn>,
}

// One heavy job. `id` is the job's; `term_id` is the terminal it was started in.
// `state` is kept as the runner's own word. `since_unix` is when it got into
// that state.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermTurn {
    pub id: String,
    pub name: String,
    pub folder: String,
    pub term_id: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "\"waiting\" | \"running\""))]
    pub state: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub since_unix: i64,
    pub stopping: bool,
}

// The `act` of `POST /api/terms/turns/{id}`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TermTurnAct {
    First,
    Stop,
}

// How a session that runs outside kb stands for "Move here". `ready`: it can be
// moved, and `seen` goes back with the press. `busy`: it works, asks, or something
// it started still runs. `no`: it cannot, and `why`. `moving`: a move runs, and
// `no` is its number. `last`: how the last move of a moment ago went; it is the
// caller's own when the number is.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TermMove {
    pub state: TermMoveState,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub no: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub why: Option<TermMoveWhy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub seen: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub last: Option<TermMoveLast>,
}

impl TermMove {
    pub(crate) fn of(state: TermMoveState) -> Self {
        TermMove {
            state,
            no: None,
            why: None,
            seen: None,
            last: None,
        }
    }

    pub(crate) fn no(why: TermMoveWhy) -> Self {
        TermMove {
            why: Some(why),
            ..TermMove::of(TermMoveState::No)
        }
    }
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TermMoveState {
    Ready,
    Busy,
    No,
    Moving,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TermMoveWhy {
    InUse,
    NotFound,
    NotSure,
    NoRoom,
    NoFolder,
    NotSaved,
}

// How one move went. `moved`: it runs in the terminal `term`. `nothing`: nothing
// was stopped, and `why`. `stopped`: it ended there and did not start here.
// `still_there`: it was asked to end and has not. `unsure`: kb does not know
// whether it ended.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TermMoveLast {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub no: u64,
    pub end: TermMoveEnd,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub why: Option<TermMoveWhy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub term: Option<String>,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TermMoveEnd {
    Moved,
    Nothing,
    Stopped,
    StillThere,
    Unsure,
}

// The answer of `POST /api/terms/search`, exactly the runner's `search` data
// (`kb-term`'s `SearchData`): the terminals with a hit, and how many
// terminals were searched and how many were not. (Plain comments: ts-rs
// would copy doc comments into the generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermSearchReply {
    pub terms: Vec<TermSearchTerm>,
    pub searched: u32,
    pub skipped: u32,
}

// One terminal of a `TermSearchReply`: at most five lines, newest first;
// `more` when older lines hold the text too.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermSearchTerm {
    pub id: String,
    pub hits: Vec<TermSearchHit>,
    pub more: bool,
}

// One line that holds the text, cut around it, and how many lines above the
// last line with text it is.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermSearchHit {
    pub text: String,
    pub from_end: u32,
}

// A hand-written Debug: the derived one would print a terminal's text into
// any log line or panic message that formats this value.
impl std::fmt::Debug for TermSearchHit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TermSearchHit")
            .field("text_bytes", &self.text.len())
            .field("from_end", &self.from_end)
            .finish()
    }
}

/// Success payload of `fs_tail` (TAILCORE). Mirrors `kb-term`'s
/// `FsTailData`; unknown fields are tolerated so a newer runner stays
/// readable. `lines` is the transcript's own text, unscrubbed: it must go
/// through the secrets scrub before it is stored, interpreted or sent.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsTailData {
    pub inode: u64,
    pub size: u64,
    pub start_offset: u64,
    pub next_offset: u64,
    pub truncated_restart: bool,
    #[serde(default)]
    pub fragment_dropped: bool,
    pub lines: String,
}

/// The answer of `copy` (mirrors the runner's `WayCopyData`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WayCopyData {
    pub harness: Harness,
    /// The id of the copy.
    pub session_id: String,
    /// The last message both have, if any row has a name.
    #[serde(default)]
    pub message_key: Option<String>,
    /// The copy ends before a turn that was going on at the message.
    #[serde(default)]
    pub from_last_step: bool,
    /// The copy was there already.
    #[serde(default)]
    pub reused: bool,
}

// A hand-written Debug: the derived one would print the transcript text
// into any log line or panic message that formats this value.
impl std::fmt::Debug for FsTailData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FsTailData")
            .field("inode", &self.inode)
            .field("size", &self.size)
            .field("start_offset", &self.start_offset)
            .field("next_offset", &self.next_offset)
            .field("truncated_restart", &self.truncated_restart)
            .field("fragment_dropped", &self.fragment_dropped)
            .field("lines_bytes", &self.lines.len())
            .finish()
    }
}

/// One file beside a transcript, for `fs_tail` (AGENTS). Mirrors `kb-term`'s
/// `FsSide`, which says what each one reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum FsSide {
    /// The transcript of one agent.
    Agent {
        /// Its workflow run (Claude only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<String>,
        /// The agent whose folder holds the file (omp only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
        /// The agent's id, as `fs_agents` lists it.
        id: String,
    },
    /// The journal of one workflow run.
    Journal {
        /// The run.
        run: String,
    },
    /// The file written when a workflow run ends: `lines` is the whole JSON
    /// document, at most 1 MiB.
    Run {
        /// The run.
        run: String,
    },
}

/// What a file of [`FsAgentsData`] is. Mirrors `kb-term`'s `FsAgentFileKind`,
/// which names the path of each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FsAgentFileKind {
    /// An agent's transcript.
    Agent,
    /// The journal of a workflow run.
    Journal,
    /// The file written when a workflow run ends.
    Run,
    /// A workflow's script, listed for its name only.
    Script,
    /// A kind this build does not know: passed over.
    #[serde(other)]
    Unknown,
}

/// One file of [`FsAgentsData`]. Mirrors `kb-term`'s `FsAgentFile`; unknown
/// fields are tolerated. `meta` is the harness's own text, unscrubbed: it must
/// go through the secrets scrub before anything of it is kept or sent.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsAgentFile {
    pub kind: FsAgentFileKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub size: u64,
    pub mtime_ms: i64,
    pub inode: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_output: bool,
}

// A hand-written Debug: the derived one would print the meta text, and the
// names an agent or a workflow was given, into any log line or panic message
// that formats this value.
impl std::fmt::Debug for FsAgentFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FsAgentFile")
            .field("kind", &self.kind)
            .field("size", &self.size)
            .field("mtime_ms", &self.mtime_ms)
            .field("inode", &self.inode)
            .field("meta_bytes", &self.meta.as_ref().map(String::len))
            .field("has_output", &self.has_output)
            .finish_non_exhaustive()
    }
}

/// Success payload of `fs_agents` (AGENTS). Mirrors `kb-term`'s
/// `FsAgentsData`: the newest files first, and how many the runner's caps left
/// out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsAgentsData {
    pub files: Vec<FsAgentFile>,
    pub more: u32,
}

/// Header payload of a successful `fs_get` reply. Mirrors `kb-term`'s
/// `FsGetData`; unknown fields are tolerated so a newer runner stays
/// readable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsGetData {
    /// The file's total size at open time.
    pub size: u64,
    /// Number of raw bytes that follow the header line.
    pub len: u64,
    /// Modification time, unix seconds.
    pub mtime_unix: i64,
    /// The file's own name (final path component).
    pub name: String,
}

/// Key input for the `keys` RPC (kind-tagged; unknown fields rejected).
/// Mirrors `kb-term`'s `KeyInput`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum KeyInput {
    /// Raw bytes, base64-encoded (written verbatim).
    Bytes {
        /// Base64 of the bytes.
        bytes_b64: String,
    },
    /// Named keys from the closed table.
    Named {
        /// Key names.
        named: Vec<String>,
    },
}

/// Runner RPC response over the runner socket (tag `status`, lowercase).
/// Unknown fields are tolerated on read so a newer runner stays
/// readable by an older kb-server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum RunnerReply {
    /// Success with a payload. `List` puts a `SessionInfo` array in
    /// `data`.
    Ok {
        /// Response payload.
        data: serde_json::Value,
    },
    /// Failure.
    Err {
        /// Machine-readable code.
        code: String,
        /// Human-readable message.
        message: String,
    },
}

/// Session facts returned by `list` inside `RunnerReply::Ok` `data`.
///
/// Every fact is `Option` and serializes `None` as an explicit `null`,
/// exactly like kb-term's `wire::SessionInfo`: a stale socket appears
/// with all facts null and `stale: true`. One type covers both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    /// Session id.
    pub id: String,
    /// Harness running in the session.
    #[serde(default)]
    pub harness: Option<Harness>,
    /// Working directory.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Start time as unix seconds.
    #[serde(default)]
    pub started_unix: Option<i64>,
    /// Resume session id, if any.
    pub resume_sid: Option<String>,
    /// Pane pid.
    #[serde(default)]
    pub pane_pid: Option<u32>,
    /// Grid columns.
    #[serde(default)]
    pub cols: Option<u16>,
    /// Grid rows.
    #[serde(default)]
    pub rows: Option<u16>,
    /// Whether bracketed paste is enabled in the pane.
    pub bracket_paste_flag: bool,
    /// Whether the pane is dead.
    pub pane_dead: bool,
    /// Exit code, if any.
    pub exit_code: Option<i32>,
    /// Grid owner, if any.
    pub grid_owner: Option<String>,
    /// `kb-term.conf` version the holder loaded.
    #[serde(default)]
    pub conf_version: u32,
    /// The anchor client pid, if any.
    #[serde(default)]
    pub anchor_pid: Option<u32>,
    /// Whether the holder socket did not answer (stale).
    #[serde(default)]
    pub stale: bool,
    /// The terminal's renderer; present only for a `fullscreen` terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer: Option<Renderer>,
    /// The terminal's look; absent for one that never got one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<Look>,
    /// Its program was started on a theme that follows the look.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub look_follows: bool,
    /// Label, pin and title: three more fields of the row, all there or all
    /// absent.
    #[serde(flatten)]
    pub meta: Option<TermMeta>,
}

/// What a session is called and whether it is pinned. Mirrors `kb-term`'s
/// type: the three fields are absent from a row when they are not known (a
/// stale socket, an older runner), `null` and `false` when known and unset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermMeta {
    /// The operator's label (at most 40 characters).
    pub label: Option<String>,
    /// Whether the operator pinned it.
    pub pinned: bool,
    /// The title the program set on its own terminal (at most 120
    /// characters).
    pub title: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_reply_matches_the_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/folder_data.json");
        let data: TermFolder = serde_json::from_str(golden).unwrap();
        assert_eq!((data.created, data.git), (true, TermFolderGit::Made));
        assert_eq!(serde_json::to_string(&data).unwrap(), golden);
    }

    #[test]
    fn a_place_matches_the_goldens() {
        for golden in [
            include_str!("../../../kb-term/tests/golden/place_data.json"),
            include_str!("../../../kb-term/tests/golden/place_data_no_git.json"),
        ] {
            let data: TermPlace = serde_json::from_str(golden).unwrap();
            assert_eq!(data.main.is_none(), data == TermPlace::default());
            assert_eq!(serde_json::to_string(&data).unwrap(), golden);
        }
    }

    #[test]
    fn a_separate_copy_matches_the_goldens() {
        for golden in [
            include_str!("../../../kb-term/tests/golden/copy_plan_data.json"),
            include_str!("../../../kb-term/tests/golden/copy_plan_data_not_a_repo.json"),
        ] {
            let data: TermCopyPlan = serde_json::from_str(golden).unwrap();
            assert_eq!(data.state == "ready", data.name.is_some());
            assert_eq!(serde_json::to_string(&data).unwrap(), golden);
        }
        for golden in [
            include_str!("../../../kb-term/tests/golden/own_copy_data.json"),
            include_str!("../../../kb-term/tests/golden/own_copy_data_failed.json"),
        ] {
            let data: TermOwnCopy = serde_json::from_str(golden).unwrap();
            assert_eq!(data.state == "failed", data.why.is_some());
            assert_eq!(serde_json::to_string(&data).unwrap(), golden);
        }
        let golden = include_str!("../../../kb-term/tests/golden/fs_changes_data_own_copy.json");
        let data: TermChangesAnswer = serde_json::from_str(golden).unwrap();
        assert_eq!(serde_json::to_string(&data).unwrap(), golden);
        assert!(data.place.unwrap().own_copy.unwrap().remote);
    }

    #[test]
    fn a_clone_matches_the_goldens() {
        fn same<T: Serialize + serde::de::DeserializeOwned>(golden: &str) {
            let data: T = serde_json::from_str(golden).unwrap();
            assert_eq!(serde_json::to_string(&data).unwrap(), golden);
        }
        same::<TermCloneLook>(include_str!(
            "../../../kb-term/tests/golden/clone_look_data.json"
        ));
        same::<TermCloneLook>(include_str!(
            "../../../kb-term/tests/golden/clone_look_data_password.json"
        ));
        same::<TermClones>(include_str!(
            "../../../kb-term/tests/golden/clones_data.json"
        ));
        same::<CloneActData>(include_str!(
            "../../../kb-term/tests/golden/clone_act_data.json"
        ));
        same::<TermRepos>(include_str!(
            "../../../kb-term/tests/golden/my_repos_data.json"
        ));
    }

    /// The upstream T1 goldens, read from `crates/kb-term/tests/golden/`
    /// with `include_str!` so a drift in the merged contract
    /// (`crates/kb-term/src/wire.rs` / the golden files) fails this
    /// mirror test. `include_str!` resolves relative to this file, so
    /// `../../../kb-term/...` reaches it.
    fn golden_samples() -> Vec<(&'static str, &'static str)> {
        vec![
            (
                "req_list",
                include_str!("../../../kb-term/tests/golden/req_list.json"),
            ),
            (
                "req_launch",
                include_str!("../../../kb-term/tests/golden/req_launch.json"),
            ),
            (
                "req_kill",
                include_str!("../../../kb-term/tests/golden/req_kill.json"),
            ),
            (
                "req_paste",
                include_str!("../../../kb-term/tests/golden/req_paste.json"),
            ),
            (
                "req_enter",
                include_str!("../../../kb-term/tests/golden/req_enter.json"),
            ),
            (
                "req_keys",
                include_str!("../../../kb-term/tests/golden/req_keys.json"),
            ),
            (
                "req_read",
                include_str!("../../../kb-term/tests/golden/req_read.json"),
            ),
            (
                "req_history",
                include_str!("../../../kb-term/tests/golden/req_history.json"),
            ),
            (
                "req_stream",
                include_str!("../../../kb-term/tests/golden/req_stream.json"),
            ),
            (
                "req_stream_resume",
                include_str!("../../../kb-term/tests/golden/req_stream_resume.json"),
            ),
            (
                "req_stream_history",
                include_str!("../../../kb-term/tests/golden/req_stream_history.json"),
            ),
            (
                "req_stream_profile",
                include_str!("../../../kb-term/tests/golden/req_stream_profile.json"),
            ),
            (
                "req_take_size",
                include_str!("../../../kb-term/tests/golden/req_take_size.json"),
            ),
            (
                "req_viewer_open",
                include_str!("../../../kb-term/tests/golden/req_viewer_open.json"),
            ),
            (
                "req_viewer_close",
                include_str!("../../../kb-term/tests/golden/req_viewer_close.json"),
            ),
            (
                "req_release_size",
                include_str!("../../../kb-term/tests/golden/req_release_size.json"),
            ),
            (
                "req_resize",
                include_str!("../../../kb-term/tests/golden/req_resize.json"),
            ),
            (
                "req_grid",
                include_str!("../../../kb-term/tests/golden/req_grid.json"),
            ),
            (
                "req_exists",
                include_str!("../../../kb-term/tests/golden/req_exists.json"),
            ),
            (
                "req_set_meta",
                include_str!("../../../kb-term/tests/golden/req_set_meta.json"),
            ),
            (
                "req_set_meta_pin",
                include_str!("../../../kb-term/tests/golden/req_set_meta_pin.json"),
            ),
            (
                "req_set_look",
                include_str!("../../../kb-term/tests/golden/req_set_look.json"),
            ),
            (
                "req_copy",
                include_str!("../../../kb-term/tests/golden/req_copy.json"),
            ),
            (
                "req_copy_whole",
                include_str!("../../../kb-term/tests/golden/req_copy_whole.json"),
            ),
            (
                "req_swap",
                include_str!("../../../kb-term/tests/golden/req_swap.json"),
            ),
            (
                "req_swapped",
                include_str!("../../../kb-term/tests/golden/req_swapped.json"),
            ),
            (
                "req_make_folder",
                include_str!("../../../kb-term/tests/golden/req_make_folder.json"),
            ),
            (
                "req_place",
                include_str!("../../../kb-term/tests/golden/req_place.json"),
            ),
            (
                "req_changed",
                include_str!("../../../kb-term/tests/golden/req_changed.json"),
            ),
            (
                "req_copy_plan",
                include_str!("../../../kb-term/tests/golden/req_copy_plan.json"),
            ),
            (
                "req_make_copy",
                include_str!("../../../kb-term/tests/golden/req_make_copy.json"),
            ),
            (
                "req_clone_look",
                include_str!("../../../kb-term/tests/golden/req_clone_look.json"),
            ),
            (
                "req_make_clone",
                include_str!("../../../kb-term/tests/golden/req_make_clone.json"),
            ),
            (
                "req_clones",
                include_str!("../../../kb-term/tests/golden/req_clones.json"),
            ),
            (
                "req_clone_act",
                include_str!("../../../kb-term/tests/golden/req_clone_act.json"),
            ),
            (
                "req_clone_act_message",
                include_str!("../../../kb-term/tests/golden/req_clone_act_message.json"),
            ),
            (
                "req_my_repos",
                include_str!("../../../kb-term/tests/golden/req_my_repos.json"),
            ),
            (
                "req_launch_look",
                include_str!("../../../kb-term/tests/golden/req_launch_look.json"),
            ),
            (
                "req_search",
                include_str!("../../../kb-term/tests/golden/req_search.json"),
            ),
            (
                "req_upload",
                include_str!("../../../kb-term/tests/golden/req_upload.json"),
            ),
            (
                "req_upload_begin",
                include_str!("../../../kb-term/tests/golden/req_upload_begin.json"),
            ),
            (
                "req_upload_append",
                include_str!("../../../kb-term/tests/golden/req_upload_append.json"),
            ),
            (
                "req_upload_commit",
                include_str!("../../../kb-term/tests/golden/req_upload_commit.json"),
            ),
            (
                "req_upload_abort",
                include_str!("../../../kb-term/tests/golden/req_upload_abort.json"),
            ),
            (
                "req_upload_remove",
                include_str!("../../../kb-term/tests/golden/req_upload_remove.json"),
            ),
            (
                "req_fs_ls",
                include_str!("../../../kb-term/tests/golden/req_fs_ls.json"),
            ),
            (
                "req_fs_get",
                include_str!("../../../kb-term/tests/golden/req_fs_get.json"),
            ),
            (
                "req_fs_diff",
                include_str!("../../../kb-term/tests/golden/req_fs_diff.json"),
            ),
            (
                "req_fs_diff_base",
                include_str!("../../../kb-term/tests/golden/req_fs_diff_base.json"),
            ),
            (
                "req_fs_changes",
                include_str!("../../../kb-term/tests/golden/req_fs_changes.json"),
            ),
            (
                "req_fs_changes_copy",
                include_str!("../../../kb-term/tests/golden/req_fs_changes_copy.json"),
            ),
            (
                "req_fs_diff_copy",
                include_str!("../../../kb-term/tests/golden/req_fs_diff_copy.json"),
            ),
            (
                "req_fs_copies",
                include_str!("../../../kb-term/tests/golden/req_fs_copies.json"),
            ),
            (
                "req_fs_recent",
                include_str!("../../../kb-term/tests/golden/req_fs_recent.json"),
            ),
            (
                "req_fs_doc",
                include_str!("../../../kb-term/tests/golden/req_fs_doc.json"),
            ),
            (
                "req_usage_limits",
                include_str!("../../../kb-term/tests/golden/req_usage_limits.json"),
            ),
            (
                "req_turns",
                include_str!("../../../kb-term/tests/golden/req_turns.json"),
            ),
            (
                "req_turn_act",
                include_str!("../../../kb-term/tests/golden/req_turn_act.json"),
            ),
            (
                "req_fs_tail",
                include_str!("../../../kb-term/tests/golden/req_fs_tail.json"),
            ),
            (
                "req_fs_tail_window",
                include_str!("../../../kb-term/tests/golden/req_fs_tail_window.json"),
            ),
            (
                "req_fs_tail_agent",
                include_str!("../../../kb-term/tests/golden/req_fs_tail_agent.json"),
            ),
            (
                "req_fs_tail_nested",
                include_str!("../../../kb-term/tests/golden/req_fs_tail_nested.json"),
            ),
            (
                "req_fs_tail_journal",
                include_str!("../../../kb-term/tests/golden/req_fs_tail_journal.json"),
            ),
            (
                "req_fs_tail_run",
                include_str!("../../../kb-term/tests/golden/req_fs_tail_run.json"),
            ),
            (
                "req_fs_agents",
                include_str!("../../../kb-term/tests/golden/req_fs_agents.json"),
            ),
            (
                "req_fs_ls_browse",
                include_str!("../../../kb-term/tests/golden/req_fs_ls_browse.json"),
            ),
            (
                "req_fs_get_browse",
                include_str!("../../../kb-term/tests/golden/req_fs_get_browse.json"),
            ),
            (
                "req_exec",
                include_str!("../../../kb-term/tests/golden/req_exec.json"),
            ),
            (
                "req_exec_timeout",
                include_str!("../../../kb-term/tests/golden/req_exec_timeout.json"),
            ),
            (
                "req_typed",
                include_str!("../../../kb-term/tests/golden/req_typed.json"),
            ),
            (
                "req_session_holders",
                include_str!("../../../kb-term/tests/golden/req_session_holders.json"),
            ),
            (
                "req_outside_check",
                include_str!("../../../kb-term/tests/golden/req_outside_check.json"),
            ),
            (
                "req_outside_end",
                include_str!("../../../kb-term/tests/golden/req_outside_end.json"),
            ),
            (
                "resp_ok",
                include_str!("../../../kb-term/tests/golden/resp_ok.json"),
            ),
            (
                "resp_err",
                include_str!("../../../kb-term/tests/golden/resp_err.json"),
            ),
            (
                "session_info",
                include_str!("../../../kb-term/tests/golden/session_info.json"),
            ),
            (
                "session_info_meta",
                include_str!("../../../kb-term/tests/golden/session_info_meta.json"),
            ),
        ]
    }

    #[test]
    fn terms_runner_wire_matches_golden() {
        for (name, golden) in golden_samples() {
            // Drop a final newline the file may carry; the comparison
            // is against the JSON body itself (the upstream files
            // today carry none).
            let golden = golden.trim_end();
            // Byte-identical round-trip: deserialize, re-serialize, and
            // compare with the golden bytes (the upstream contract
            // serializes `None` as an explicit `null` and keeps field
            // order).
            if name.starts_with("req_") {
                let req: RunnerRequest =
                    serde_json::from_str(golden).unwrap_or_else(|e| panic!("{name}: {e}"));
                assert_eq!(&serde_json::to_string(&req).unwrap(), golden, "{name}");
            } else if name.starts_with("resp_") {
                let resp: RunnerReply =
                    serde_json::from_str(golden).unwrap_or_else(|e| panic!("{name}: {e}"));
                assert_eq!(&serde_json::to_string(&resp).unwrap(), golden, "{name}");
            } else {
                let info: SessionInfo =
                    serde_json::from_str(golden).unwrap_or_else(|e| panic!("{name}: {e}"));
                assert_eq!(&serde_json::to_string(&info).unwrap(), golden, "{name}");
            }
        }
        // The guard against a silent schema drift: this mirror must
        // accept exactly the upstream golden shapes above.
        assert_eq!(
            Harness::ALL.len(),
            kb_core::sessions::HARNESSES.len(),
            "this mirror's closed harness set must track kb_core's constant"
        );
        for (i, h) in Harness::ALL.iter().enumerate() {
            assert_eq!(
                h.as_str(),
                kb_core::sessions::HARNESSES[i],
                "harness {i} must line up with kb_core::sessions::HARNESSES"
            );
        }
    }

    #[test]
    fn upload_remove_reads_the_runner_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/upload_remove_data.json");
        let data: UploadRemoveData = serde_json::from_str(golden).expect("golden");
        assert_eq!(data.name, "0123456789ab-notes.md");
        assert_eq!(data.same, ["0123456789ab-other.md"]);
        // Without the list nothing says whose the copy in kb still is.
        assert!(serde_json::from_str::<UploadRemoveData>("{\"name\":\"a\"}").is_err());
    }

    #[test]
    fn the_answers_about_a_program_outside_read_the_runner_goldens() {
        let check = include_str!("../../../kb-term/tests/golden/outside_check_data.json");
        let check: OutsideCheckData = serde_json::from_str(check).expect("check golden");
        assert_eq!(check.seen, "0f1e2d3c4b5a69788796a5b4c3d2e1f0");
        let end = include_str!("../../../kb-term/tests/golden/outside_end_data.json");
        let end: OutsideEndData = serde_json::from_str(end).expect("end golden");
        assert!(!end.gone);
        assert_eq!(end.cwd, "/work/proj");
        // A word that is missing is never read as "gone".
        assert!(serde_json::from_str::<OutsideEndData>("{\"cwd\":\"/work\"}").is_err());
    }

    #[test]
    fn session_holders_reads_the_runner_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/session_holders_data.json");
        let data: SessionHolders = serde_json::from_str(golden).expect("session_holders golden");
        let places: Vec<_> = data.holders.iter().map(|h| h.place).collect();
        assert_eq!(places, [HolderPlace::Outside, HolderPlace::Inside]);
        assert_eq!(data.holders[0].harness, "claude");
        assert_eq!(data.holders[0].pid, Some(4242));
        let stand = data.holders[0].stand.clone().expect("a stand");
        assert_eq!(
            (stand.status, stand.waits_for, stand.since_ms),
            (
                HolderStatus::Waiting,
                Some(HolderWait::Question),
                1_700_000_100_123
            )
        );
        assert_eq!(data.holders[1].stand, None);
        assert_eq!(data.unclear[0].place, HolderPlace::Unknown);
        assert_eq!(
            data.unclear[0].may_hold,
            ["11112222333344445555666677778888"]
        );
        assert!(data.unclear[1].may_hold.is_empty());
        assert_eq!(data.unread, ["omp"]);
        // A place a newer runner may say is "not known", not a bad answer.
        let newer = r#"{"harness":"omp","session_id":"s","pid":1,"place":"elsewhere"}"#;
        let newer: SessionHolder = serde_json::from_str(newer).unwrap();
        assert_eq!(newer.place, HolderPlace::Unknown);
        let newer = r#"{"status":"dreaming","waits_for":"rain","since_ms":1,"more":2}"#;
        let newer: HolderStand = serde_json::from_str(newer).unwrap();
        assert_eq!(newer.status, HolderStatus::Other);
        assert_eq!(newer.waits_for, Some(HolderWait::Other));
    }

    #[test]
    fn exists_data_matches_the_runner_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/exists_data.json").trim_end();
        let data: ExistsData = serde_json::from_str(golden).expect("exists_data golden");
        assert_eq!(data, ExistsData { exists: true });
        assert_eq!(serde_json::to_string(&data).unwrap(), golden);
    }

    #[test]
    fn search_data_matches_the_runner_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/search_data.json").trim_end();
        let data: TermSearchReply = serde_json::from_str(golden).expect("search_data golden");
        assert_eq!(serde_json::to_string(&data).unwrap(), golden);
        assert_eq!(data.terms[0].hits[0].from_end, 12);
        // A hit is a terminal's text: no formatted value may carry it.
        assert!(!format!("{data:?}").contains("refused"));
    }

    #[test]
    fn upload_data_matches_the_runner_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/upload_data.json").trim_end();
        let data: UploadData = serde_json::from_str(golden).expect("upload_data golden");
        assert_eq!(serde_json::to_string(&data).unwrap(), golden);
    }

    #[test]
    fn file_data_matches_the_runner_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/file_data.json").trim_end();
        let data: FileData = serde_json::from_str(golden).expect("file_data golden");
        assert_eq!(serde_json::to_string(&data).unwrap(), golden);
    }

    #[test]
    fn fs_ls_data_matches_the_runner_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/fs_ls_data.json").trim_end();
        let data: TermLsAnswer = serde_json::from_str(golden).expect("fs_ls_data golden");
        assert_eq!(serde_json::to_string(&data).unwrap(), golden);
    }

    #[test]
    fn fs_recent_data_matches_the_runner_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/fs_recent_data.json").trim_end();
        let data: TermRecentAnswer = serde_json::from_str(golden).expect("fs_recent_data golden");
        assert_eq!(serde_json::to_string(&data).unwrap(), golden);
        assert_eq!(data.entries.len(), 2);
    }

    #[test]
    fn fs_diff_data_matches_the_runner_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/fs_diff_data.json").trim_end();
        let data: TermDiffAnswer = serde_json::from_str(golden).expect("fs_diff_data golden");
        assert_eq!(serde_json::to_string(&data).unwrap(), golden);
        assert_eq!(data.state, "diff");
        // Additive-reader rule: a newer runner may add a field.
        let more = golden.replacen('{', "{\"future\":1,", 1);
        assert!(serde_json::from_str::<TermDiffAnswer>(&more).is_ok());
    }

    #[test]
    fn fs_changes_data_matches_the_runner_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/fs_changes_data.json").trim_end();
        let data: TermChangesAnswer = serde_json::from_str(golden).expect("changes golden");
        assert_eq!(serde_json::to_string(&data).unwrap(), golden);
        assert_eq!(data.files.len(), 3);
        // Additive-reader rule: a newer runner may add a field or a state.
        let more = golden
            .replacen('{', "{\"future\":1,", 1)
            .replacen("\"listed\"", "\"later\"", 1);
        let data: TermChangesAnswer = serde_json::from_str(&more).unwrap();
        assert_eq!(data.state, "later");
    }

    #[test]
    fn fs_copies_data_matches_the_runner_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/fs_copies_data.json").trim_end();
        let data: TermCopies = serde_json::from_str(golden).expect("copies golden");
        assert_eq!(serde_json::to_string(&data).unwrap(), golden);
        assert_eq!(data.copies.iter().filter(|c| c.own).count(), 1);
        let place = include_str!("../../../kb-term/tests/golden/fs_changes_data_place.json");
        let data: TermChangesAnswer = serde_json::from_str(place.trim_end()).unwrap();
        assert_eq!(serde_json::to_string(&data).unwrap(), place.trim_end());
        assert_eq!(data.place.unwrap().commits, Some(3));
    }

    #[test]
    fn turns_data_matches_the_runner_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/turns_data.json").trim_end();
        let data: TermTurns = serde_json::from_str(golden).expect("turns_data golden");
        assert_eq!(serde_json::to_string(&data).unwrap(), golden);
        assert_eq!(data.turns.len(), 2);
        // Additive-reader rule: a newer runner may add a field or a state.
        let more =
            golden
                .replacen('{', "{\"future\":1,", 2)
                .replacen("\"waiting\"", "\"later\"", 1);
        let data: TermTurns = serde_json::from_str(&more).unwrap();
        assert_eq!(data.turns[1].state, "later");
    }

    #[test]
    fn exec_data_matches_the_runner_goldens() {
        let exited = include_str!("../../../kb-term/tests/golden/exec_data.json").trim_end();
        let data: TermExecReply = serde_json::from_str(exited).expect("exec_data golden");
        assert_eq!(serde_json::to_string(&data).unwrap(), exited);
        assert_eq!(data.state, "exited");
        assert_eq!(data.exit_code, Some(0));
        assert_eq!(data.signal, None);
        let timed_out =
            include_str!("../../../kb-term/tests/golden/exec_data_timed_out.json").trim_end();
        let data: TermExecReply =
            serde_json::from_str(timed_out).expect("exec_data_timed_out golden");
        assert_eq!(serde_json::to_string(&data).unwrap(), timed_out);
        assert_eq!(data.state, "timed-out");
        assert_eq!(data.exit_code, None);
        // Additive-reader rule: a newer runner may add a field or a state.
        let more = exited.replacen('{', "{\"future\":1,", 1);
        assert!(serde_json::from_str::<TermExecReply>(&more).is_ok());
        let newer = exited.replacen("\"exited\"", "\"paused\"", 1);
        assert_eq!(
            serde_json::from_str::<TermExecReply>(&newer).unwrap().state,
            "paused"
        );
    }

    /// The Debug form never carries the command's output.
    #[test]
    fn exec_reply_debug_hides_the_output() {
        let reply = TermExecReply {
            state: "exited".to_string(),
            exit_code: Some(0),
            signal: None,
            output: "synthetic-output-sentinel".to_string(),
            truncated: false,
            duration_ms: 3,
        };
        let dbg = format!("{reply:?}");
        assert!(
            !dbg.contains("synthetic-output-sentinel") && dbg.contains("output_bytes: 25"),
            "{dbg}"
        );
    }

    /// EXEC: `timeout_secs` is optional on the wire (absent parses as
    /// `None`, `None` serializes with no key), the shell set is closed and
    /// lowercase, and unknown fields are refused.
    #[test]
    fn exec_request_shape_is_the_contract() {
        let bare = RunnerRequest::Exec {
            id: "abcd1234".to_string(),
            command: "ls -la".to_string(),
            shell: ExecShell::Sh,
            timeout_secs: None,
        };
        assert_eq!(
            serde_json::to_string(&bare).unwrap(),
            r#"{"op":"exec","id":"abcd1234","command":"ls -la","shell":"sh"}"#
        );
        let timed = RunnerRequest::Exec {
            id: "abcd1234".to_string(),
            command: "make test".to_string(),
            shell: ExecShell::Zsh,
            timeout_secs: Some(30),
        };
        let out = serde_json::to_string(&timed).unwrap();
        assert_eq!(
            out,
            r#"{"op":"exec","id":"abcd1234","command":"make test","shell":"zsh","timeout_secs":30}"#
        );
        assert_eq!(serde_json::from_str::<RunnerRequest>(&out).unwrap(), timed);
        for shell in ExecShell::ALL {
            assert_eq!(
                serde_json::to_string(&shell).unwrap(),
                format!("\"{}\"", shell.as_str())
            );
            assert_eq!(ExecShell::parse(shell.as_str()), Some(shell));
        }
        for bad in ["fish", "SH", "Bash", "", "sh "] {
            assert_eq!(ExecShell::parse(bad), None, "{bad:?}");
        }
        assert!(serde_json::from_str::<RunnerRequest>(
            r#"{"op":"exec","id":"abcd1234","command":"ls","shell":"fish"}"#
        )
        .is_err());
        assert!(serde_json::from_str::<RunnerRequest>(
            r#"{"op":"exec","id":"abcd1234","command":"ls","shell":"sh","cwd":"/"}"#
        )
        .is_err());
    }

    #[test]
    fn way_copy_data_matches_the_runner_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/way_copy_data.json").trim_end();
        let data: WayCopyData = serde_json::from_str(golden).unwrap();
        assert_eq!(serde_json::to_string(&data).unwrap(), golden);
    }

    #[test]
    fn fs_tail_data_matches_the_runner_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/fs_tail_data.json").trim_end();
        let data: FsTailData = serde_json::from_str(golden).expect("fs_tail_data golden");
        assert_eq!(serde_json::to_string(&data).unwrap(), golden);
        assert_eq!(data.lines, "{\"n\":1}\n");
        // Additive-reader rule: a newer runner may add a field.
        let more = golden.replacen('{', "{\"future\":1,", 1);
        assert!(serde_json::from_str::<FsTailData>(&more).is_ok());
        // The Debug form never carries the transcript text.
        let dbg = format!("{data:?}");
        assert!(
            !dbg.contains("\"n\"") && dbg.contains("lines_bytes"),
            "{dbg}"
        );
    }

    #[test]
    fn fs_agents_data_matches_the_runner_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/fs_agents_data.json").trim_end();
        let data: FsAgentsData = serde_json::from_str(golden).expect("fs_agents_data golden");
        assert_eq!(serde_json::to_string(&data).unwrap(), golden);
        // Additive-reader rule: a newer runner may add a field or a kind.
        let more = golden.replacen("{\"kind\":\"run\"", "{\"future\":1,\"kind\":\"other\"", 1);
        let newer: FsAgentsData = serde_json::from_str(&more).expect("a newer runner");
        assert!(newer
            .files
            .iter()
            .any(|f| f.kind == FsAgentFileKind::Unknown));
        // The Debug form carries neither the meta text nor a given name.
        let dbg = format!("{data:?}");
        assert!(
            !dbg.contains("judge-wire") && !dbg.contains("Explorer") && dbg.contains("meta_bytes"),
            "{dbg}"
        );
    }

    #[test]
    fn fs_get_data_matches_the_runner_golden() {
        let golden = include_str!("../../../kb-term/tests/golden/fs_get_data.json").trim_end();
        let data: FsGetData = serde_json::from_str(golden).expect("fs_get_data golden");
        assert_eq!(serde_json::to_string(&data).unwrap(), golden);
        // Additive-reader rule: a newer runner may add a field.
        let more = golden.replacen('{', "{\"future\":1,", 1);
        assert!(serde_json::from_str::<FsGetData>(&more).is_ok());
    }

    #[test]
    fn upload_begin_and_append_data_parse_the_runner_shapes() {
        let b: UploadBeginData = serde_json::from_str(
            r#"{"upload":"0123456789abcdef0123456789abcdef","chunk_max":8388608}"#,
        )
        .unwrap();
        assert_eq!(b.chunk_max, 8 * 1024 * 1024);
        let a: UploadAppendData = serde_json::from_str(r#"{"received":4}"#).unwrap();
        assert_eq!(a.received, 4);
    }

    #[test]
    fn unknown_reply_fields_are_tolerated() {
        // The additive-reader rule: a newer runner may add fields to a
        // reply and this mirror must still parse it.
        let reply: RunnerReply =
            serde_json::from_str("{\"status\":\"ok\",\"data\":{\"n\":1},\"future_field\":true}")
                .unwrap();
        match reply {
            RunnerReply::Ok { data } => assert_eq!(data["n"], 1),
            RunnerReply::Err { .. } => panic!("must not err"),
        }
        // Unknown request fields are NOT tolerated (deny_unknown_fields),
        // so a typo never silently drops.
        assert!(serde_json::from_str::<RunnerRequest>(
            "{\"op\":\"kill\",\"id\":\"abcd1234\",\"future_field\":true}"
        )
        .is_err());
    }
    /// A launch request that omits `cols`/`rows` parses as `None`
    /// (the runner's 120x40 default), and serializes both back as
    /// explicit `null` — the mirror shape of the upstream
    /// `Option<u16>` + `#[serde(default)]`. The golden
    /// (`req_launch.json`, 120/40) still round-trips as `Some`.
    #[test]
    fn launch_size_may_be_omitted() {
        let req: RunnerRequest =
            serde_json::from_str("{\"op\":\"launch\",\"harness\":\"omp\",\"cwd\":\"/work/proj\"}")
                .unwrap();
        match req {
            RunnerRequest::Launch {
                cols,
                rows,
                argv,
                resume_sid,
                env,
                exit_keys,
                ..
            } => {
                assert_eq!(cols, None);
                assert_eq!(rows, None);
                assert_eq!(argv, None);
                assert_eq!(resume_sid, None);
                assert_eq!(env, None);
                assert_eq!(exit_keys, None);
            }
            other => panic!("must be launch, got {other:?}"),
        }
        let out = serde_json::to_string(&RunnerRequest::Launch {
            harness: Harness::Omp,
            argv: None,
            resume_sid: None,
            handoff_from: None,
            renderer: None,
            id: None,
            cwd: "/work/proj".to_string(),
            cols: None,
            rows: None,
            env: None,
            exit_keys: None,
            rules: None,
            model: None,
            look: None,
            own_theme: false,
        })
        .unwrap();
        assert!(out.contains(r#""cols":null"#), "{out}");
        assert!(out.contains(r#""rows":null"#), "{out}");
        let expected = RunnerRequest::Launch {
            harness: Harness::Omp,
            argv: None,
            resume_sid: None,
            handoff_from: None,
            renderer: None,
            id: None,
            cwd: "/work/proj".to_string(),
            cols: None,
            rows: None,
            env: None,
            exit_keys: None,
            rules: None,
            model: None,
            look: None,
            own_theme: false,
        };
        let back: RunnerRequest = serde_json::from_str(&out).unwrap();
        assert_eq!(back, expected);
    }

    /// `handoff_from` is optional on the wire: absent parses as `None`,
    /// `None` serializes with no key at all (old runners never see it),
    /// and a set value round-trips under the name `handoff_from`.
    #[test]
    fn launch_handoff_from_is_optional_and_skipped_when_none() {
        let req: RunnerRequest = serde_json::from_str(
            "{\"op\":\"launch\",\"harness\":\"claude\",\"argv\":null,\"resume_sid\":null,\"cwd\":\"/work/proj\"}",
        )
        .unwrap();
        match req {
            RunnerRequest::Launch { handoff_from, .. } => assert_eq!(handoff_from, None),
            other => panic!("must be launch, got {other:?}"),
        }
        let mut launch = RunnerRequest::Launch {
            harness: Harness::Claude,
            argv: None,
            resume_sid: None,
            handoff_from: None,
            renderer: None,
            id: None,
            cwd: "/work/proj".to_string(),
            cols: None,
            rows: None,
            env: None,
            exit_keys: None,
            rules: None,
            model: None,
            look: None,
            own_theme: false,
        };
        let out = serde_json::to_string(&launch).unwrap();
        assert!(!out.contains("handoff_from"), "{out}");
        assert!(!out.contains("rules"), "{out}");
        if let RunnerRequest::Launch {
            handoff_from,
            rules,
            ..
        } = &mut launch
        {
            *handoff_from = Some("sid-1".to_string());
            *rules = Some("Answer in Italian".to_string());
        }
        let out = serde_json::to_string(&launch).unwrap();
        assert!(out.contains(r#""handoff_from":"sid-1""#), "{out}");
        assert!(out.contains(r#""rules":"Answer in Italian""#), "{out}");
        // The runner reads the same request.
        assert!(matches!(
            serde_json::from_str(&out).unwrap(),
            kb_term::wire::Request::Launch { rules: Some(_), .. }
        ));
        let back: RunnerRequest = serde_json::from_str(&out).unwrap();
        assert_eq!(back, launch);
    }

    /// The route and the runner answer alike which harness starts on a model,
    /// and what a model's name is.
    #[test]
    fn models_match_the_runners() {
        for harness in Harness::ALL {
            for name in ["opus", "a/b:high", "x[1m]", "", "-c", "a b", "è"] {
                let runners = kb_term::profiles::takes_model(harness.as_str())
                    && kb_term::wire::is_model_name(name);
                assert_eq!(takes_model(harness, name), runners, "{harness:?} {name}");
            }
        }
    }

    /// The route and the runner answer alike which harness may be launched
    /// full screen.
    #[test]
    fn fullscreen_harnesses_match_the_runners() {
        let runners = kb_term::wire::Renderer::FULLSCREEN_HARNESSES.map(|h| h.as_str());
        for harness in Harness::ALL {
            assert_eq!(
                Renderer::has_fullscreen(harness),
                runners.contains(&harness.as_str()),
                "{harness:?}"
            );
        }
    }

    /// FSR2: `renderer` is optional on the wire (absent parses as `None`,
    /// `None` serializes with no key), `fullscreen` round-trips, and the
    /// set is closed.
    #[test]
    fn launch_renderer_is_optional_skipped_when_none_and_closed() {
        let base = "{\"op\":\"launch\",\"harness\":\"claude\",\"argv\":null,\"resume_sid\":null,\"cwd\":\"/work/proj\"";
        let req: RunnerRequest = serde_json::from_str(&format!("{base}}}")).unwrap();
        match &req {
            RunnerRequest::Launch { renderer, .. } => assert_eq!(*renderer, None),
            other => panic!("must be launch, got {other:?}"),
        }
        assert!(!serde_json::to_string(&req).unwrap().contains("renderer"));
        let full: RunnerRequest =
            serde_json::from_str(&format!("{base},\"renderer\":\"fullscreen\"}}")).unwrap();
        match &full {
            RunnerRequest::Launch { renderer, .. } => {
                assert_eq!(*renderer, Some(Renderer::Fullscreen));
            }
            other => panic!("must be launch, got {other:?}"),
        }
        let out = serde_json::to_string(&full).unwrap();
        assert!(out.contains(r#""renderer":"fullscreen""#), "{out}");
        assert_eq!(serde_json::from_str::<RunnerRequest>(&out).unwrap(), full);
        assert!(
            serde_json::from_str::<RunnerRequest>(&format!("{base},\"renderer\":\"wide\"}}"))
                .is_err()
        );
    }

    /// The runner's `list` reply `data` is an array of `SessionInfo`s
    /// (stale sockets included with null facts and `stale: true`), and
    /// this mirror must deserialize that array.
    #[test]
    fn list_data_array_parses_as_session_infos() {
        let golden = include_str!("../../../kb-term/tests/golden/session_info.json").trim_end();
        let reply: RunnerReply =
            serde_json::from_str(&format!("{{\"status\":\"ok\",\"data\":[{}]}}", golden)).unwrap();
        match &reply {
            RunnerReply::Ok { data } => {
                let infos: Vec<SessionInfo> = serde_json::from_value(data.clone()).unwrap();
                assert_eq!(infos.len(), 1);
                assert_eq!(infos[0].id, "abcd1234");
                assert_eq!(infos[0].harness, Some(Harness::Omp));
                assert_eq!(infos[0].meta, None, "an older runner does not know them");
            }
            RunnerReply::Err { .. } => panic!("must not err"),
        }
        // The list goldens are shared with the SPA (`terms-list-v1.json`, read by
        // `web/src/api/terms.test.ts` too). The runner's facts are the row minus
        // the daemon's enrichment; each must round-trip with explicit nulls.
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/terms-list-v1.json"
        ))
        .unwrap();
        let mut checked = 0;
        for entry in fixture["rows"].as_array().unwrap() {
            let name = entry["name"].as_str().unwrap();
            let mut runner_side = entry["row"].as_object().unwrap().clone();
            for k in ["session_id", "state", "blocked", "session_hint"] {
                runner_side.remove(k);
            }
            let runner_side = serde_json::Value::Object(runner_side);
            if name == "unknown_harness" {
                // The closed `Harness` enum refuses a harness this build does
                // not know: why the list path keeps harness a plain string.
                assert!(serde_json::from_value::<SessionInfo>(runner_side).is_err());
                continue;
            }
            let info: SessionInfo = serde_json::from_value(runner_side.clone()).unwrap();
            assert_eq!(
                serde_json::to_value(&info).unwrap(),
                runner_side,
                "{name}: SessionInfo must round-trip byte-identically (explicit nulls)"
            );
            if name == "stale" {
                assert!(info.stale);
                assert!(info.harness.is_none() && info.pane_pid.is_none());
            }
            checked += 1;
        }
        assert_eq!(checked, 3);
    }

    /// BPH reconcile seam 1: every request case of the shared runner fixture
    /// (also read by kb-term's own test) parses into this mirror and
    /// serializes back to the same JSON, so a daemon guess can never fail as a
    /// runner `bad-request`.
    #[test]
    fn runner_pause_fixture_requests_round_trip() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/runner-pause-v1.json"
        ))
        .unwrap();
        let mut seen = 0;
        for case in fixture["cases"].as_array().unwrap() {
            if case["kind"].as_str() != Some("request") {
                continue;
            }
            let name = case["name"].as_str().unwrap();
            let req: RunnerRequest = serde_json::from_value(case["json"].clone())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(serde_json::to_value(&req).unwrap(), case["json"], "{name}");
            if name == "pause_request_policy" {
                match req {
                    RunnerRequest::Pause { guards, .. } => {
                        assert_eq!(guards, Some(PauseGuards::all_on(300)));
                    }
                    other => panic!("{other:?}"),
                }
            } else if name == "pause_request_manual" {
                match req {
                    RunnerRequest::Pause { guards, .. } => {
                        assert_eq!(guards, Some(PauseGuards::manual(300)));
                    }
                    other => panic!("{other:?}"),
                }
            }
            seen += 1;
        }
        assert_eq!(seen, 8, "memory x2, pause x3, launch x2, ended");
    }
}
