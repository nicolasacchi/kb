//! Config file parsing — `kb.toml` (per-daemon) and `daemons.toml` (cluster-4
//! multi-daemon list). Topic 02 §Decisions consolidates the schema.

use crate::types::KbName;
use crate::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Top-level `kb.toml`. Parsed via `KbConfig::load`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KbConfig {
    #[serde(default)]
    pub daemon: DaemonSection,

    #[serde(default)]
    pub server: ServerSection,

    #[serde(default)]
    pub ui: UiSection,

    /// v0.7.x — indexer/watcher knobs (debounce, reconcile interval).
    /// Env vars `KB_DEBOUNCE_MS` / `KB_RECONCILE_SECS` override these
    /// when set; the defaults match the pre-config behaviour.
    #[serde(default)]
    pub indexer: IndexerSection,

    /// Daemon-wide lance storage tuning — per-connection cache caps +
    /// search-index rebuild throttle. Absent (the default) resolves to the
    /// capped shipped defaults; each knob opts back out to pre-knob lance
    /// behavior with an explicit `0`. See `StorageSection`.
    #[serde(default)]
    pub storage: StorageSection,

    /// `kb share` publishing config (Cloudflare Pages + Access, GitHub
    /// Pages). Empty by default — only set when sharing is configured.
    #[serde(default)]
    pub share: ShareSection,

    /// X1 — reactive event→webhook bridge. `None` (the default) spawns no
    /// task. When set, one daemon-wide subscriber POSTs every event whose
    /// `type` is in `types` to `url`. Read-only + post-emit: it only reads
    /// the bus and makes an outbound request, so it adds no inbound surface
    /// and can't write storage — it respects every security invariant. See
    /// `docs/extending.md`.
    #[serde(default)]
    pub webhooks: Option<WebhooksSection>,

    /// D1 — daemon-wide defaults. Currently holds only `embedding_model`,
    /// which fills in for any `[kb.*]` section that omits it. The full
    /// precedence chain is per-kb → `[defaults]` → registry default
    /// (`kb_core::embed::default_model`); see
    /// `KbConfig::resolved_embedding_model`.
    #[serde(default)]
    pub defaults: DefaultsSection,

    /// R3 (v0.24) — opt-in retention windows. Daemon-wide, off by default:
    /// an absent `[retention]` section (or one with every window unset)
    /// changes NOTHING — history + reading rows are kept forever, exactly
    /// as before. When a window IS set, the daemon spawns one background
    /// task that periodically deletes rows older than the window. History
    /// pruning is invariant #8's documented retention exception (a delete
    /// of OLD rows, never an edit). See `RetentionSection`.
    #[serde(default)]
    pub retention: RetentionSection,

    /// v0.34 X1 — multi-user attribution (kb-users/1). Daemon-wide like
    /// `[retention]`/`[defaults]`: the operator name + trusted header are
    /// host-level choices, not per-corpus. Users are ATTRIBUTION strings
    /// only (not authorization). Absent (the default) yields
    /// `operator = "operator"` + `header = "Remote-User"` + empty
    /// `users` — every pre-multi-user deployment attributes as the
    /// operator until configured. See `IdentitySection`.
    #[serde(default)]
    pub identity: IdentitySection,

    /// GC-B4 — optional off-host copy step run after a successful
    /// `kb backup`. Daemon-wide (not per-kb): the remote target is an
    /// operator/host-level choice, matching the `[retention]`/`[defaults]`
    /// precedent. Absent (the default) is a no-op — `kb backup` behaves
    /// exactly as before, writing only the local tarball. See
    /// `BackupSection`.
    #[serde(default)]
    pub backup: BackupSection,

    /// MI-W2.1 — daemon-wide agent-memory scoring knobs. Same shape/
    /// rationale as `[retention]`/`[backup]`: one operator-level choice,
    /// not per-corpus. See `MemorySection`.
    #[serde(default)]
    pub memory: MemorySection,

    /// Per-kb config keyed by kb name.
    #[serde(default)]
    pub kb: BTreeMap<KbName, KbSection>,

    /// W3.A (sessions-rethink designs/projects.md P3) — the declarative
    /// `[projects.<id>]` registry: a READ-TIME relabel/merge layer over the
    /// pure `derive_project` ladder, mirroring `[kb.*]`'s CorpusMount
    /// precedent. Keyed by a stable operator-chosen id (`[projects.kb]` →
    /// `"kb"`). Installed daemon-wide via `kb_core::sessions::
    /// set_project_registry` (kb-server's `install_project_registry`,
    /// beside `install_corpus_mounts`) and re-installed on a config-reload
    /// restart (#13) — a config change takes effect on the NEXT request,
    /// never a reindex. Empty by default: zero config still gives a useful
    /// projects home via auto-projects (basenames of the derived key).
    #[serde(default)]
    pub projects: BTreeMap<String, ProjectSection>,

    /// `[host_paths]`: host folder = the folder as this daemon sees it. A
    /// transcript records the paths of the machine the agent ran on; a daemon
    /// in a container knows its corpora by mount path. The table is only used
    /// to resolve the files of a session to documents
    /// ([`crate::sessions::locate`]), never to compute an artifact id (#27).
    /// Empty by default: nothing is rewritten.
    #[serde(default)]
    pub host_paths: BTreeMap<String, String>,

    /// W7 (sessions-rethink R15/LF-1) — `[sessions]` daemon-wide live-follow
    /// config. Daemon-global like `[defaults]`/`[retention]` (NOT per-kb —
    /// live transcripts aren't corpus-bound). Absent (the default) leaves
    /// Tier-1 liveness entirely off: the presence probe answers the stable
    /// `{"enabled":false,"live":[]}` and `/live` 404s, so every existing
    /// deployment (prod, phone) is byte-unchanged until an operator opts in.
    #[serde(default)]
    pub sessions: SessionsSection,

    /// kb-term (T11) — the SPA-only terminal API. Absent = disabled.
    /// The `kb-termd` runner owns every terminal on the host; kb-server
    /// is only a relay over a unix socket, and kb-server keeps no
    /// terminal state except the in-memory single-use ticket table
    /// (`kb_server::terminal`). See `kb_server::terminal::gate`.
    #[serde(default)]
    pub terminal: TerminalSection,

    /// kbt2 DISP11 — the agent-control dispatch tier (`kb-dispatch/1`
    /// ledger). Absent = disabled. This release ships only the ledger; no
    /// route reads this flag yet.
    #[serde(default)]
    pub dispatch: DispatchSection,

    /// Reader links: a second trust boundary for an e-ink reader (or any
    /// other low-capability browser): read-only, plus opt-in comments and
    /// reading state. Absent = off. See
    /// [`ReaderSection`] and docs/configuration.md `[reader]`.
    #[serde(default)]
    pub reader: ReaderSection,

    /// Guest links: a THIRD trust boundary, for agents that are not yours
    /// (a cloud agent that reads documents and files drops for review).
    /// Absent = off. See [`GuestSection`] and docs/configuration.md `[guest]`.
    #[serde(default)]
    pub guest: GuestSection,

    /// Books made from documents, and the Folio they are sent to. Absent = no
    /// Folio; a book can still be made. See [`EbookSection`].
    #[serde(default)]
    pub ebook: Option<EbookSection>,
}

/// `[ebook]`: what a book falls back to when its documents do not say, and
/// the Folio that receives it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EbookSection {
    /// Author of a book whose documents and manifest name none.
    #[serde(default)]
    pub author: Option<String>,

    /// Language (BCP 47) of a text whose language cannot be told.
    #[serde(default)]
    pub language: Option<String>,

    /// Address of the Folio that books are sent to, for example
    /// `https://folio.example.com`. Needs `folio_token_file`.
    #[serde(default)]
    pub folio_url: Option<String>,

    /// File whose first line is Folio's import token. It is read at each send,
    /// so a new token needs no restart, and only its path is ever shown.
    #[serde(default)]
    pub folio_token_file: Option<PathBuf>,

    /// Whose token that is: a user of `[identity]`. What this person
    /// underlines and writes in a book comes back as their comments on the
    /// documents. Absent = no notes come back.
    #[serde(default)]
    pub notes_for: Option<String>,

    /// What stays out of a book of what is new. Each entry is read by
    /// [`NewRule::parse`]; what one of these matches is out, also when
    /// `new_only` matches it.
    #[serde(default)]
    pub new_skip: Vec<String>,

    /// When it is not empty, only what one of these matches is in a book of
    /// what is new.
    #[serde(default)]
    pub new_only: Vec<String>,

    /// Days after which a book of what is new leaves the Kindle again
    /// ([`KINDLE_DAYS`]). Absent = it stays.
    #[serde(default)]
    pub new_kindle_days: Option<u32>,
}

/// How many days a book can be asked to stay on the Kindle: what Folio takes.
pub const KINDLE_DAYS: std::ops::RangeInclusive<u32> = 1..=365;

/// One entry of `[ebook] new_skip` or `new_only`: which documents it is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewRule<'a> {
    /// A pattern for `<kb>/<path>`, or that path itself.
    Path(&'a str),
    Tag(&'a str),
    Category(&'a str),
}

impl<'a> NewRule<'a> {
    /// The reason when no document could ever match `entry`.
    pub fn parse(entry: &'a str) -> std::result::Result<Self, String> {
        let entry = entry.trim();
        if let Some(tag) = entry.strip_prefix("tag:") {
            let slug = crate::parser::slugify_tag(tag);
            return match slug.as_str() {
                "" => Err(format!("`{entry}` names no tag")),
                slug if slug != tag => Err(format!("`{entry}` is written `tag:{slug}`")),
                _ => Ok(Self::Tag(tag)),
            };
        }
        if let Some(category) = entry.strip_prefix("category:") {
            return match category.trim() {
                "" => Err(format!("`{entry}` names no category")),
                category => Ok(Self::Category(category)),
            };
        }
        match entry.split_once('/') {
            Some(("", _)) => Err(format!(
                "`{entry}` starts with a `/`; a path starts with the name of the kb"
            )),
            Some(_) if entry.ends_with('/') => Err(format!(
                "`{entry}` ends with a `/`; all of a folder is `{entry}**`"
            )),
            None if !entry.contains("**") => Err(format!(
                "`{entry}` is not `<kb>/<path>`, `tag:<tag>` or `category:<category>`"
            )),
            _ => Ok(Self::Path(entry)),
        }
    }

    /// The kb a path is in. `None` for a pattern of kbs, a tag or a category.
    fn kb(self) -> Option<&'a str> {
        let Self::Path(path) = self else {
            return None;
        };
        let (kb, _) = path.split_once('/')?;
        (!kb.contains(['*', '?', '['])).then_some(kb)
    }
}

impl EbookSection {
    /// Folio's address without a slash at the end, and the file with its
    /// token. `None` unless both keys are set.
    pub fn folio(&self) -> Option<(&str, PathBuf)> {
        let url = self.folio_url.as_deref()?.trim().trim_end_matches('/');
        let token_file = self.folio_token_file.as_deref()?;
        if url.is_empty() || token_file.as_os_str().is_empty() {
            return None;
        }
        Some((url, expand_tilde(token_file)))
    }

    /// Whose notes come back. `None` when nobody's do.
    pub fn notes_user(&self) -> Option<&str> {
        let name = self.notes_for.as_deref()?.trim();
        (!name.is_empty()).then_some(name)
    }
}

/// Why `raw` cannot be `[ebook] folio_url`, or `None`. Each request adds the
/// path of Folio's API to it, so a query or a fragment has no place in it.
fn folio_url_problem(raw: &str) -> Option<&'static str> {
    let Ok(url) = reqwest::Url::parse(raw.trim()) else {
        return Some("is not an address such as https://folio.example.com");
    };
    if !matches!(url.scheme(), "http" | "https") {
        return Some("must start with http:// or https://");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Some("must not hold a name or a password; the token goes in `folio_token_file`");
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Some("must not hold a `?` or a `#`");
    }
    None
}

/// `[reader]` - the reader surface: a dedicated Host serving a hand-rendered,
/// sanitised view of an explicit allowlist of corpora, reached by an
/// unguessable link token in the URL path. Read-only, except for two opt-in
/// grants: a token granted comments may comment and reply in
/// `comment_corpora`; a token that reads as one of `reading_users` changes
/// that user's reading state. OFF by default.
///
/// This is a SECOND trust boundary beside the operator tier (invariant #4):
/// a link token is a bearer capability that names corpora, not an identity
/// (`reads_as` lends it one user's reading state and nothing else), and it
/// never reaches `/api`. `corpora` is the CEILING (an explicit
/// allowlist, never a deny list); each issued token narrows it further.
///
/// Manual `Default` + container-level `#[serde(default)]` (not a derived
/// `Default`) so an absent section and a partial section resolve the same
/// non-zero defaults.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ReaderSection {
    /// Master switch. `false` (the default) mounts nothing: the reader Host
    /// then behaves exactly like any unknown Host.
    pub enabled: bool,
    /// The Host the reader answers on (bare label, e.g.
    /// `reader.example.com`). Required when `enabled`; must not be one of
    /// `[server] hostnames` or the parent origin's host, so the operator
    /// surface and the reader surface never share a Host.
    pub hostname: String,
    /// Ceiling allowlist of kb names a token may name. Empty = nothing.
    pub corpora: Vec<String>,
    /// Directory holding one small JSON record per issued token (written by
    /// `kb reader issue|revoke`, re-read by the daemon). Empty = the daemon
    /// state dir's `reader-tokens/`. Mount a DIRECTORY, not a single file, when
    /// the CLI and the daemon live in different containers.
    pub tokens_dir: String,
    /// Titles per page on the corpus list.
    pub page_size: usize,
    /// Documents larger than this many bytes get a "not suitable" stub
    /// instead of being sanitised.
    pub max_doc_bytes: u64,
    /// Requests per minute per token.
    pub rate_per_minute: u32,
    /// Failed requests per minute per client address before that address is
    /// answered 429.
    pub fail_per_minute: u32,
    /// Expiry applied by `kb reader issue` when `--expires` is not given.
    pub default_expiry_days: u32,
    /// Longest expiry `kb reader issue` accepts (hard maximum 365).
    pub max_expiry_days: u32,
    /// Allow a corpus that would otherwise be refused (memory, sessions,
    /// the terminal files corpus). Leave off.
    pub unsafe_allow_personal_corpora: bool,
    /// Corpora that are the `/capture` destination (`[server.capture]
    /// default_kb`, or the first kb when unset) AND that the operator
    /// knowingly exposes anyway. A capture target receives whatever a phone
    /// shares, so it is refused unless named here.
    pub acknowledge_capture_corpora: Vec<String>,
    /// Corpora in which a token carrying the comments grant may read and add
    /// comments. An explicit allowlist; every entry must also be in
    /// `corpora`. Empty (the default) = no reader link can see or write a
    /// comment, whatever its record says.
    pub comment_corpora: Vec<String>,
    /// Comments and replies one token may add per hour.
    pub comments_per_hour: u32,
    /// Usernames a link may read as (`kb reader issue --reads-as`). Such a link
    /// shows and changes what that user has read, in every corpus the token
    /// names that records reading. Empty (the default) = no link does. See
    /// [`crate::reader_tokens::reading_granted`].
    pub reading_users: Vec<String>,
    /// Origins (`http(s)://host[:port]`, at most
    /// [`READER_MAX_FRAME_ANCESTORS`]) whose pages may show the reader in an
    /// `<iframe>`, such as an e-reader's own page. Empty (the default) = no
    /// page may. Any entry also makes the view cookie `Secure;
    /// SameSite=None`: a browser neither keeps nor sends a `Lax` one inside a
    /// frame on another site.
    pub frame_ancestors: Vec<String>,
}

impl Default for ReaderSection {
    fn default() -> Self {
        Self {
            enabled: false,
            hostname: String::new(),
            corpora: Vec::new(),
            tokens_dir: String::new(),
            page_size: 30,
            max_doc_bytes: 400_000,
            rate_per_minute: 60,
            fail_per_minute: 10,
            default_expiry_days: 90,
            max_expiry_days: 365,
            unsafe_allow_personal_corpora: false,
            acknowledge_capture_corpora: Vec::new(),
            comment_corpora: Vec::new(),
            comments_per_hour: 20,
            reading_users: Vec::new(),
            frame_ancestors: Vec::new(),
        }
    }
}

/// Hard ceiling for [`ReaderSection::max_expiry_days`], whatever is configured.
pub const READER_MAX_EXPIRY_DAYS: u32 = 365;

/// Most entries [`ReaderSection::frame_ancestors`] accepts.
pub const READER_MAX_FRAME_ANCESTORS: usize = 4;

/// Why `entry` cannot stand in `[reader] frame_ancestors`, or `None` when it
/// is an exact origin. The accepted grammar holds no space, `;` or `,`, so an
/// entry can be written into the reader's Content-Security-Policy as it is.
fn frame_ancestor_refusal(entry: &str) -> Option<&'static str> {
    if entry.contains('*') {
        return Some("a wildcard is not accepted, write out each origin");
    }
    if entry.bytes().any(|b| b.is_ascii_uppercase()) {
        return Some("an origin is written in lower case");
    }
    let Some(rest) = entry
        .strip_prefix("http://")
        .or_else(|| entry.strip_prefix("https://"))
    else {
        return Some("an origin starts with http:// or https://");
    };
    if rest.contains(['/', '?', '#']) {
        return Some("an origin has no path and no trailing slash");
    }
    let (host, port) = match rest.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (rest, None),
    };
    let host_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'.' || b == b'-';
    if host.is_empty() || !host.bytes().all(host_byte) {
        return Some("the host must be made of letters, digits, dots and hyphens");
    }
    if let Some(port) = port {
        // Compared with its own number, so `+80` and `080` are refused too.
        let number = port.parse::<u16>().unwrap_or(0);
        if number == 0 || number.to_string() != port {
            return Some("the port must be a number between 1 and 65535");
        }
    }
    None
}

impl ReaderSection {
    /// The expiry ceiling in days, clamped to [`READER_MAX_EXPIRY_DAYS`].
    pub fn max_expiry_days(&self) -> u32 {
        self.max_expiry_days.clamp(1, READER_MAX_EXPIRY_DAYS)
    }

    /// The default expiry in days, never above [`Self::max_expiry_days`].
    pub fn default_expiry_days(&self) -> u32 {
        self.default_expiry_days.clamp(1, self.max_expiry_days())
    }
}

/// `[guest]` - the guest surface: a dedicated Host (`/g/v1`) serving plain
/// text views of an explicit allowlist of corpora to an agent that presents a
/// `kbg_` bearer token, plus one opt-in write: a staged "drop" that stays
/// inert until the operator promotes it. OFF by default.
///
/// A THIRD trust boundary beside the operator tier and `[reader]` (invariant
/// #4): a guest token is a bearer capability that names corpora, never an
/// identity, and never reaches `/api`. What a guest reads has left the
/// machine. There is no waiver of the memory floor: a memory-scope corpus, a
/// `memory*` or `sessions*` name and a memory category are always refused.
///
/// Manual `Default` + container-level `#[serde(default)]`, like
/// [`ReaderSection`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GuestSection {
    /// Master switch. `false` mounts nothing and creates nothing on disk.
    pub enabled: bool,
    /// The Host the guest surface answers on (bare label, e.g.
    /// `guest.example.com`). Required when `enabled`.
    pub hostname: String,
    /// The read ceiling: kb names a guest token may name. Empty = nothing.
    pub corpora: Vec<String>,
    /// Directory holding one JSON record per issued guest token. Empty = the
    /// daemon state dir's `guest-tokens/`. Must differ from `[reader]
    /// tokens_dir`.
    pub tokens_dir: String,
    /// Refuse `Token` (registry token) and `Legacy` (shared token) callers on
    /// the guest gate; a trusted-hop identity (forward-auth proxy) and a
    /// loopback operator are admitted. `false` admits bearer-token agents,
    /// it does not "turn the key off" for proxy users. Default `true`.
    pub refuse_token_callers: bool,
    /// Requests per minute per token.
    pub rate_per_minute: u32,
    /// Failed requests per minute per client network before it is throttled.
    pub fail_per_minute: u32,
    /// Expiry applied by `kb guest issue` when `--expires` is not given.
    pub default_expiry_days: u32,
    /// Longest expiry `kb guest issue` accepts (hard maximum 90).
    pub max_expiry_days: u32,
    /// Documents larger than this many bytes are answered `too-large`.
    pub max_doc_bytes: u64,
    /// Largest window one read returns, in bytes.
    pub max_read_bytes: u64,
    /// Bytes one grant may read per rolling day; crossing it pauses the grant.
    pub bytes_per_day: u64,
    /// Distinct documents one grant may read per rolling day.
    pub docs_per_day: u32,
    /// Allow a token to file drops. Off by default.
    pub drops: bool,
    /// Largest drop body, in bytes.
    pub max_drop_bytes: u64,
    /// Pending drops one grant may have at once.
    pub max_pending_drops: u32,
    /// Drops one grant may submit per rolling day.
    pub drops_per_day: u32,
    /// Shortest poll interval, in seconds, the self-description advises.
    pub poll_min_seconds: u32,
    /// Corpora that are the `/capture` destination AND that the operator
    /// knowingly exposes anyway.
    pub acknowledge_capture_corpora: Vec<String>,
    /// Absolute directories whose sessions in progress a key issued with
    /// `--sessions` may follow (read only). Empty = the feature does not
    /// exist. The last component of each entry is the project name the guest
    /// sees.
    pub session_roots: Vec<String>,
}

impl Default for GuestSection {
    fn default() -> Self {
        Self {
            enabled: false,
            hostname: String::new(),
            corpora: Vec::new(),
            tokens_dir: String::new(),
            refuse_token_callers: true,
            rate_per_minute: 60,
            fail_per_minute: 10,
            default_expiry_days: 30,
            max_expiry_days: 90,
            max_doc_bytes: 400_000,
            max_read_bytes: 65_536,
            bytes_per_day: 16_777_216,
            docs_per_day: 200,
            drops: false,
            max_drop_bytes: 262_144,
            max_pending_drops: 20,
            drops_per_day: 50,
            poll_min_seconds: 300,
            acknowledge_capture_corpora: Vec::new(),
            session_roots: Vec::new(),
        }
    }
}

/// Hard ceiling for [`GuestSection::max_expiry_days`], whatever is configured.
pub const GUEST_MAX_EXPIRY_DAYS: u32 = 90;

impl GuestSection {
    /// The expiry ceiling in days, clamped to [`GUEST_MAX_EXPIRY_DAYS`].
    pub fn max_expiry_days(&self) -> u32 {
        self.max_expiry_days.clamp(1, GUEST_MAX_EXPIRY_DAYS)
    }

    /// The default expiry in days, never above [`Self::max_expiry_days`].
    pub fn default_expiry_days(&self) -> u32 {
        self.default_expiry_days.clamp(1, self.max_expiry_days())
    }

    /// `session_roots` as used: a trailing `/` dropped, and an entry that is
    /// not a valid root (see [`session_root_problem`]) left out, so a value
    /// the validator would refuse can never widen what a guest sees.
    pub fn session_roots_clean(&self) -> Vec<String> {
        self.session_roots
            .iter()
            .map(|r| r.trim_end_matches('/').to_string())
            .filter(|r| session_root_problem(r).is_none())
            .collect()
    }

    /// The project names a session-following key sees: the last component of
    /// each valid root, in configured order.
    pub fn session_projects(&self) -> Vec<String> {
        self.session_roots_clean()
            .iter()
            .filter_map(|r| session_root_name(r))
            .collect()
    }

    /// The project name whose root contains `cwd`, or `None`. `cwd` must be an
    /// absolute path with no `..` component; the comparison is by path
    /// COMPONENTS (`/a/kb2` is not under `/a/kb`). The longest matching root
    /// wins, so the answer does not depend on configured order.
    pub fn session_project_of(&self, cwd: &str) -> Option<String> {
        use std::path::{Component, Path};
        let p = Path::new(cwd);
        if !p.is_absolute() || p.components().any(|c| matches!(c, Component::ParentDir)) {
            return None;
        }
        self.session_roots_clean()
            .into_iter()
            .filter(|r| p.starts_with(r))
            .max_by_key(|r| r.len())
            .and_then(|r| session_root_name(&r))
    }
}

/// The last component of a (clean) session root.
fn session_root_name(root: &str) -> Option<String> {
    root.rsplit('/')
        .next()
        .filter(|n| !n.is_empty())
        .map(str::to_string)
}

/// Why `root` (trailing `/` already dropped) is not a usable session root, or
/// `None`: it must be absolute, not `/`, with no empty, `.` or `..` component.
pub fn session_root_problem(root: &str) -> Option<&'static str> {
    if !root.starts_with('/') {
        return Some("must be an absolute path");
    }
    if root.chars().any(char::is_control) {
        return Some("must not contain a control character");
    }
    if root[1..]
        .split('/')
        .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return Some("must not contain an empty, `.` or `..` component");
    }
    None
}

/// What a corpus holds, for DISPLAY: the web UI lists `Documents` as corpora
/// and gives memories and sessions their own pages. Decided by
/// [`KbConfig::corpus_kind`].
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CorpusKind {
    Documents,
    Memory,
    Sessions,
    Files,
}

impl KbConfig {
    /// What the corpus `name` holds. First match wins:
    ///
    /// 1. `Files`: it is the `[terminal.files] kb`.
    /// 2. `Sessions`: [`crate::sessions::is_sessions_corpus`]. Before memory,
    ///    because a sessions corpus often has a `memory_scope` too.
    /// 3. `Memory`: `memory_scope` is set.
    /// 4. `Documents`: everything else, an unknown name included.
    ///
    /// DISPLAY ONLY, never an access decision: what the reader and guest
    /// surfaces may serve is decided by [`Self::reader_refusal`] and
    /// [`Self::guest_refusal`], which are stricter (they also refuse by name
    /// prefix, so `memory-notes` without a scope is `Documents` here and
    /// refused there). Nothing about recall, ranking or grants reads this; a
    /// `scope=all` search leaves corpora out by it when the caller asks
    /// (`holds=`).
    pub fn corpus_kind(&self, name: &str) -> CorpusKind {
        if self.terminal.files_kb() == Some(name) {
            return CorpusKind::Files;
        }
        let section = self
            .kb
            .iter()
            .find(|(k, _)| k.as_str() == name)
            .map(|(_, v)| v);
        let category = section.and_then(|s| s.default_search_category.as_deref());
        if crate::sessions::is_sessions_corpus(name, category) {
            return CorpusKind::Sessions;
        }
        if section.is_some_and(|s| s.memory_scope.is_some()) {
            return CorpusKind::Memory;
        }
        CorpusKind::Documents
    }

    /// The kb that `POST /capture` (the Web Share Target) writes to:
    /// `[server.capture] default_kb` WHEN IT NAMES A CONFIGURED kb, else the
    /// first configured kb. This mirrors the runtime rule in
    /// `kb_server::routes::capture::share_target_kb` exactly: a typo in
    /// `default_kb` does not move the target away from the implicit one.
    pub fn capture_target_kb(&self) -> Option<String> {
        if let Some(k) = self
            .server
            .capture
            .as_ref()
            .and_then(|c| c.default_kb.as_deref())
            .filter(|k| self.kb.keys().any(|n| n.as_str() == *k))
        {
            return Some(k.to_string());
        }
        self.kb.keys().next().map(|k| k.as_str().to_string())
    }

    /// `[server.capture] desk_kb`, trimmed; blank counts as not set. The name
    /// is NOT checked against `[kb.*]`: whoever reports it says so.
    pub fn desk_kb(&self) -> Option<&str> {
        let name = self.server.capture.as_ref()?.desk_kb.as_deref()?.trim();
        (!name.is_empty()).then_some(name)
    }

    /// The boundaries (`"reader"`, `"guest"`) that may serve the desk corpus:
    /// the surface is on, lists the corpus and is not refused it. Whoever
    /// holds a link or key for it there can read the drafts too.
    pub fn desk_served_by(&self) -> Vec<&'static str> {
        let Some(kb) = self.desk_kb() else {
            return Vec::new();
        };
        let lists = |corpora: &[String]| corpora.iter().any(|c| c == kb);
        let mut by = Vec::new();
        if self.reader.enabled && lists(&self.reader.corpora) && self.reader_refusal(kb).is_none() {
            by.push("reader");
        }
        if self.guest.enabled && lists(&self.guest.corpora) && self.guest_refusal(kb).is_none() {
            by.push("guest");
        }
        by
    }

    /// What is wrong with `[server.capture] desk_kb`, in plain words. Config
    /// validation reports these and the daemon logs them at start.
    pub fn desk_warnings(&self) -> Vec<String> {
        let Some(kb) = self.desk_kb() else {
            return Vec::new();
        };
        if !self.kb.keys().any(|k| k.as_str() == kb) {
            return vec![format!(
                "`{kb}` is not a configured kb; `kb desk` without --kb is refused until this is \
                 fixed"
            )];
        }
        let mut found: Vec<String> = self
            .desk_served_by()
            .into_iter()
            .map(|by| {
                format!(
                    "drafts go to `{kb}`, and `[{by}] corpora` lists it: whoever has a {by} link \
                     to `{kb}` can read them. Name a corpus here that is not listed there"
                )
            })
            .collect();
        if self.terminal.files_kb() == Some(kb) {
            found.push(format!(
                "`{kb}` is also the upload corpus (`[terminal.files] kb`), and the Files tab of a \
                 terminal lists no draft from it. Name another corpus here"
            ));
        }
        found
    }

    /// Why `kb` may NOT be served by the reader surface, or `None` when it
    /// may. One function, used by config validation AND by the daemon at
    /// boot, so the two cannot disagree. Names alone are never the only
    /// signal: a memory scope, a memory default category, the terminal files
    /// corpus and the `/capture` destination all count.
    ///
    /// `[reader] unsafe_allow_personal_corpora = true` waives every reason.
    pub fn reader_refusal(&self, kb: &str) -> Option<String> {
        if self.reader.unsafe_allow_personal_corpora {
            return None;
        }
        self.exposure_refusal(kb, "reader", &self.reader.acknowledge_capture_corpora)
    }

    /// Why `kb` may NOT be served by the guest surface, or `None`. The same
    /// floor as [`Self::reader_refusal`] with NO waiver: there is no
    /// `[guest] unsafe_allow_personal_corpora`, and a key of that name under
    /// `[guest]` is ignored.
    pub fn guest_refusal(&self, kb: &str) -> Option<String> {
        self.exposure_refusal(kb, "guest", &self.guest.acknowledge_capture_corpora)
    }

    /// The one exposure rule both surfaces call. `section` names the table in
    /// the capture-target message; `ack` is that table's
    /// `acknowledge_capture_corpora`.
    fn exposure_refusal(&self, kb: &str, section: &str, ack: &[String]) -> Option<String> {
        let Some(kb_section) = self
            .kb
            .iter()
            .find(|(k, _)| k.as_str() == kb)
            .map(|(_, v)| v)
        else {
            return Some("not a configured [kb.*] corpus".to_string());
        };
        if kb_section.memory_scope.is_some() {
            return Some("it is an agent-memory corpus (`memory_scope` is set)".to_string());
        }
        if kb.starts_with("memory") || kb.starts_with("sessions") {
            return Some("its name marks it as a memory or sessions corpus".to_string());
        }
        if kb_section
            .default_search_category
            .as_deref()
            .is_some_and(|c| c.starts_with("memory"))
        {
            return Some("its default search category is a memory category".to_string());
        }
        if self.terminal.files_kb() == Some(kb) {
            return Some("it is the `[terminal.files]` upload corpus".to_string());
        }
        if self.capture_target_kb().as_deref() == Some(kb) && !ack.iter().any(|k| k == kb) {
            return Some(format!(
                "it is the `/capture` destination (list it in \
                 `[{section}] acknowledge_capture_corpora` to expose it anyway)"
            ));
        }
        None
    }
}

/// kbt2 DISP11 — `[dispatch]`. `Option` + accessor, like
/// [`TerminalSection`]: a derived `Default` bypasses serde field defaults,
/// so a bare `bool` is avoided.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DispatchSection {
    /// Whether the dispatch tier is enabled. `None` (the default) = off.
    #[serde(default)]
    pub enabled: Option<bool>,
    /// DISP41: answer a Claude `AskUserQuestion` from outside the terminal
    /// (the `kb-ask.sh` PreToolUse hook and its question routes). `None`
    /// (the default) = off; needs `enabled` too.
    #[serde(default)]
    pub ask_hook: Option<bool>,
    /// DISP41: the longest the ask hook waits for an answer before the
    /// native dialog decides, in seconds. `None` = 20; clamped to 1..=120.
    #[serde(default)]
    pub ask_wait_secs: Option<u64>,
    /// kbt2 DISP42 — whether the Claude permission hook (`kb-perm.sh`) may
    /// queue permission requests for the operator. Needs `enabled` too.
    /// `None` (the default) = off: the routes answer a bodiless 404 and the
    /// hook prints nothing, so the native dialog is the only path.
    #[serde(default)]
    pub permission_hook: Option<bool>,
    /// kbt2 DISP45 — the keys fallback: when a bound session is blocked on a
    /// permission dialog and NO hook request exists for it, the operator may
    /// answer from the Dispatch board and the daemon writes one single-use
    /// key into the terminal. Needs `enabled` too. `None` (the default) =
    /// off: the keys routes answer a bodiless 404 and the board shows no
    /// key buttons.
    #[serde(default)]
    pub keys_fallback: Option<bool>,
    /// DRAFTQ — what delivery does about an operator's unsent draft in the
    /// target terminal: `"clear"` (the default) is the DISPDRAFT behaviour,
    /// one Ctrl-U before every paste; `"hold"` sends nothing while the
    /// daemon's own relay saw operator input on that terminal in the last
    /// 20 seconds, so the act stays queued (`held:operator-typing`). An
    /// unknown value means `clear` (one warning per process).
    #[serde(default)]
    pub draft_guard: Option<String>,
    /// Whether an agent that reaches the daemon with a token from another
    /// address follows the ordinary consent rules. `None` (the default) = off:
    /// every start, send, reply and resume such a caller directs waits for the
    /// operator. A daemon in a container sees its own host's agents this way.
    #[serde(default)]
    pub token_agents_free: Option<bool>,
}

/// DRAFTQ — the closed `[dispatch] draft_guard` vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DraftGuard {
    /// One Ctrl-U before every paste (DISPDRAFT). The default.
    #[default]
    Clear,
    /// Do not touch a terminal the operator is typing in.
    Hold,
}

impl DispatchSection {
    /// `enabled`, with `None` meaning off.
    pub fn enabled(&self) -> bool {
        self.enabled.unwrap_or(false)
    }

    /// `ask_hook`, with `None` meaning off.
    pub fn ask_hook(&self) -> bool {
        self.ask_hook.unwrap_or(false)
    }

    /// `ask_wait_secs`: default 20, clamped to 1..=120.
    pub fn ask_wait_secs(&self) -> u64 {
        self.ask_wait_secs.unwrap_or(20).clamp(1, 120)
    }

    /// `permission_hook`, with `None` meaning off.
    pub fn permission_hook(&self) -> bool {
        self.permission_hook.unwrap_or(false)
    }

    /// `keys_fallback`, with `None` meaning off.
    pub fn keys_fallback(&self) -> bool {
        self.keys_fallback.unwrap_or(false)
    }

    /// `token_agents_free`, with `None` meaning off.
    pub fn token_agents_free(&self) -> bool {
        self.token_agents_free.unwrap_or(false)
    }

    /// `draft_guard`: `None` and any unknown value mean [`DraftGuard::Clear`]
    /// (an unknown value logs one warning per process).
    pub fn draft_guard(&self) -> DraftGuard {
        static WARNED: std::sync::Once = std::sync::Once::new();
        match self.draft_guard.as_deref() {
            None | Some("clear") => DraftGuard::Clear,
            Some("hold") => DraftGuard::Hold,
            Some(other) => {
                WARNED.call_once(|| {
                    tracing::warn!(
                        value = %other.chars().take(16).collect::<String>(),
                        "[dispatch] draft_guard is not `clear` or `hold`; using `clear`"
                    );
                });
                DraftGuard::Clear
            }
        }
    }
}

/// W7/LF-1 — Tier-1 "the transcript IS the presence signal" config. See
/// `KbConfig::sessions`. Both fields use the `Option` + accessor-method
/// pattern (`CaptureSection`/`AttachmentsSection` precedent) rather than a
/// `#[serde(default = "fn")]` field default, because THIS struct also
/// `#[derive(Default)]`s (for `#[serde(default)] pub sessions: SessionsSection`
/// on `KbConfig` above) — a derived `Default` bypasses per-field serde
/// defaults, so a bare `u64` field would silently resolve to 0 (every
/// transcript instantly reading "not live") whenever `[sessions]` is absent
/// from kb.toml entirely, not just when `live_window_secs` is.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionsSection {
    /// Directory holding `<claude-project-slug>/<session_id>.jsonl` live
    /// transcripts — the operator points this at `~/.claude/projects`
    /// (Claude Code's own transcript dir). `~` / `~/rest` is tilde-expanded
    /// at read time via `resolved_live_dir` (see there for exactly what's
    /// NOT handled); anything else is used verbatim. `None` (the default,
    /// and the shape of every deployment before W7) disables Tier-1
    /// entirely — D-LF1 recommends leaving this unset in prod (the host/dev
    /// daemon is where the operator actually sits during a live session).
    #[serde(default)]
    pub live_transcripts_dir: Option<PathBuf>,

    /// Seconds since a live transcript's last write before the presence
    /// probe drops it from the `live` set. Default 120s (see
    /// `live_window_secs()`) — long enough to survive an in-flight `Bash`
    /// call, short enough that a genuinely stalled session reads "active —
    /// no output" (Tier-0 style) rather than a false `live`.
    #[serde(default)]
    pub live_window_secs: Option<u64>,

    /// Whether the daemon keeps a word index of all that was said in the captured
    /// conversations ([`crate::storage::said`]), so that a sentence is found in the
    /// middle of a long one too. Off by default; switched off, the next start
    /// deletes the index.
    #[serde(default)]
    pub everything_said: Option<bool>,
}

impl SessionsSection {
    /// Mirrors the W0-ratified `sessions::LIVE_WINDOW_SECS` (120s) — ONE
    /// literal, not two: that constant is the spec-of-record value, this is
    /// just its `u64` accessor-default twin (the config field is `u64`
    /// because a byte-offset/seconds knob should never be negative; the
    /// engine constant stays `i64` for its own arithmetic).
    pub const DEFAULT_LIVE_WINDOW_SECS: u64 = crate::sessions::LIVE_WINDOW_SECS as u64;

    pub fn live_window_secs(&self) -> u64 {
        self.live_window_secs
            .filter(|&s| s > 0)
            .unwrap_or(Self::DEFAULT_LIVE_WINDOW_SECS)
    }

    pub fn everything_said(&self) -> bool {
        self.everything_said.unwrap_or(false)
    }

    /// `live_transcripts_dir`, tilde-expanded. `~` alone or a `~/...` prefix
    /// expands against `$HOME`; anything else (a bare relative path, an
    /// already-absolute path, or `~otheruser/...`) passes through unchanged
    /// — kb has no portable way to resolve another user's home, and a
    /// relative path is resolved against the daemon's cwd like every other
    /// kb.toml path (the same posture as every other `PathBuf` config
    /// field in this file — none of them tilde-expand either; this one
    /// does because the natural value, `~/.claude/projects`, is always
    /// typed with the tilde).
    pub fn resolved_live_dir(&self) -> Option<PathBuf> {
        self.live_transcripts_dir.as_deref().map(expand_tilde)
    }
}

/// kb-term (T11) — the SPA-only terminal API (`KbConfig::terminal`). Every
/// field uses the `Option` + accessor-method pattern (`SessionsSection`
/// precedent) rather than a `#[serde(default = "fn")]` field default,
/// because this struct also `#[derive(Default)]`s (for
/// `#[serde(default)] pub terminal: TerminalSection` on `KbConfig`
/// above) — a derived `Default` bypasses per-field serde defaults, so a
/// bare `bool`/`u64` would silently resolve to `false`/`0` whenever
/// `[terminal]` is absent from kb.toml entirely.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSection {
    /// Whether the SPA-only terminal API is enabled. `None` (the default)
    /// = disabled — every `/api/terms` route then answers a bodiless
    /// 404, so the feature is invisible to anything probing the daemon.
    #[serde(default)]
    pub enabled: Option<bool>,

    /// The unix socket of the `kb-termd` runner. `None` = the default
    /// `/run/kb-term/runner/runner.sock`. `~`/`~/rest` is tilde-expanded
    /// at read time; anything else is used verbatim.
    #[serde(default)]
    pub runner_socket: Option<PathBuf>,

    /// Single-use WebSocket ticket TTL in seconds. Default 30s; values
    /// outside `1..=120` are clamped into that range.
    #[serde(default)]
    pub ticket_ttl_secs: Option<u64>,

    /// Refuse `Token`/`Legacy` identity callers on terminal routes
    /// (default: refuse). The SPA is authenticated by loopback or the
    /// trusted-hop identity header; scripts and agents carry bearer or
    /// registry tokens and must never reach the gate anyway — this is a
    /// belt-and-braces refusal. See the `[terminal]` docs block in
    /// docs/configuration.md for the reverse-proxy caveat.
    #[serde(default)]
    pub refuse_token_callers: Option<bool>,

    /// Runner RPC deadline floor (connect+write+read) in seconds. Default
    /// 5s; values outside `1..=60` are clamped into that range. Per-op
    /// budgets (floors over this base, pinned by `op_budget` in the
    /// runner client) give long ops more: launch/kill/read/history
    /// 60s, enter 15s, list 30s.
    #[serde(default)]
    pub runner_timeout_secs: Option<u64>,

    /// `[terminal.files]` — where the terminal Files feature stores
    /// uploads. Absent = the feature has no corpus (off).
    #[serde(default)]
    pub files: Option<TerminalFilesSection>,

    /// kbt2 HUBGUARD — the most live (not-ended) terminals a launch may
    /// leave behind. `None` = 8; `Some(0)` refuses every launch (never
    /// "unlimited"). Read live per request.
    #[serde(default)]
    pub max_terms: Option<u64>,

    /// EXEC, RUNS — whether the operator may run the commands of an answer
    /// on the terminal's host, in the terminal's launch directory, outside
    /// the agent (the routes below `/api/terms/{id}/runs`, and the older
    /// `POST /api/terms/{id}/exec`). `None` (the default) = off:
    /// they answer a typed 404 and the runner is never asked. With
    /// it on, anyone the terminal gate admits can run any command on the
    /// host, so it needs `enabled` too and stays off unless the operator
    /// opts in. Read live per request.
    #[serde(default)]
    pub exec: Option<bool>,

    /// Whether the session page may bring an idle Claude Code or omp session
    /// here that runs in none of kb's terminals (`POST /api/terms/move/{sid}`):
    /// kb then ends that program, after a yes in the page, and goes on with the
    /// session in a terminal. `None` (the default) = off: the routes answer a
    /// typed 404 and the runner is never asked. Read live per request.
    #[serde(default)]
    pub move_in: Option<bool>,

    /// BROWSER — whether the page shows the hidden browser of an agent and lets
    /// the operator take it over. `None` (the default) = off. The runner has a
    /// switch of its own (`KB_TERM_BROWSER`); both must be on. Read live per
    /// request.
    #[serde(default)]
    pub browser: Option<bool>,

    /// BPH-S2 — `[terminal.pause]`: pausing idle terminals to free memory.
    /// Absent = every key at its default, and the default `mode` is `off`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause: Option<TerminalPauseSection>,
}

/// BPH-S2 — `[terminal.pause]`: pause an idle terminal to free memory when
/// the host is short of it (docs/configuration.md `[terminal.pause]`,
/// docs/architecture-invariants.md #4 PAUSE amendment). Every key uses the
/// `Option` + accessor pattern ([`TerminalSection`] explains why) and every
/// accessor clamps, so a typo cannot make the policy act sooner than the
/// design allows. Read per tick, so `mode = "off"` is a kill switch that
/// needs no restart (#13). No key limits the number of terminals.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalPauseSection {
    /// `"off"` (the default), `"dry_run"` (decide, record and announce, never
    /// pause) or `"on"`. Anything else means `off`.
    #[serde(default)]
    pub mode: Option<String>,
    /// How long a human-held session must have been quiet before the policy
    /// may pause it, in seconds. Default 1800; clamped to 300..=86400.
    #[serde(default)]
    pub idle_secs: Option<u64>,
    /// The lowest idle floor the escalation may reach, in seconds. Default
    /// 600; clamped to 300..=`idle_secs`.
    #[serde(default)]
    pub idle_floor_secs: Option<u64>,
    /// How long pressure may stay unrelieved before the idle floor applies,
    /// in seconds. Default 300; clamped to 30..=3600.
    #[serde(default)]
    pub escalate_secs: Option<u64>,
    /// The user.slice memory pressure (PSI `full avg10`, percent) that arms
    /// the policy. Default 30; clamped to 10..=75 (systemd-oomd acts at 80).
    #[serde(default)]
    pub arm_psi: Option<u64>,
    /// How long an arm condition must hold continuously, in seconds. Default
    /// 15; clamped to 5..=300.
    #[serde(default)]
    pub arm_hold_secs: Option<u64>,
    /// Swap use (percent) that arms the policy together with low available
    /// memory. Default 70; clamped to 40..=75.
    #[serde(default)]
    pub arm_swap_pct: Option<u64>,
    /// Available memory (MiB) below which the swap arm applies. Default a
    /// quarter of the host's memory, 6144 at least; clamped to 512..=65536.
    #[serde(default)]
    pub arm_avail_mib: Option<u64>,
    /// Pressure (PSI `full avg10`, percent) below which the host counts as
    /// calm again. Default 10; clamped to 1..=`arm_psi`.
    #[serde(default)]
    pub release_psi: Option<u64>,
    /// Swap use (percent) below which the host counts as calm again.
    /// Default 60; clamped to 20..=`arm_swap_pct`.
    #[serde(default)]
    pub release_swap_pct: Option<u64>,
    /// How long the calm conditions must hold, in seconds. Default 60;
    /// clamped to 10..=1800.
    #[serde(default)]
    pub release_hold_secs: Option<u64>,
    /// The least time between two automatic pauses, in seconds. Default 45;
    /// clamped to 10..=3600.
    #[serde(default)]
    pub settle_secs: Option<u64>,
    /// Automatic pauses allowed per hour. Default 6; clamped to 1..=60.
    #[serde(default)]
    pub max_per_hour: Option<u64>,
    /// No automatic act this long after the daemon started, in seconds.
    /// Default 600; clamped to 60..=3600.
    #[serde(default)]
    pub boot_grace_secs: Option<u64>,
    /// The warning before an automatic pause, in seconds, during which Keep
    /// cancels it. Default 20; clamped to 0..=120 (0 = no warning).
    #[serde(default)]
    pub warn_secs: Option<u64>,
    /// How long the runner waits for a graceful exit before it forces the
    /// stop, in seconds. Default 20; clamped to 5..=60.
    #[serde(default)]
    pub stop_grace_secs: Option<u64>,
    /// The least memory (MiB, anonymous) a pause must free to be worth it.
    /// Default 512; clamped to 64..=65536.
    #[serde(default)]
    pub min_gain_mib: Option<u64>,
    /// No viewer attached for this long before a pause, in seconds. Default
    /// 300; clamped to 30..=3600.
    #[serde(default)]
    pub viewer_quiet_secs: Option<u64>,
    /// No operator input for this long before a pause, in seconds. Default
    /// 300; clamped to 30..=3600.
    #[serde(default)]
    pub input_quiet_secs: Option<u64>,
    /// A terminal that was resumed is not paused again by the policy for this
    /// long, in seconds. Default 3600; clamped to 300..=86400.
    #[serde(default)]
    pub resume_immunity_secs: Option<u64>,
    /// How long an ended or paused row is kept, in days. Default 14; clamped
    /// to 1..=365.
    #[serde(default)]
    pub retention_days: Option<u64>,
    /// Whether a pause or an out-of-memory stop raises a notification.
    /// Default true.
    #[serde(default)]
    pub notify: Option<bool>,
    /// Reserved: reclaim page cache of idle terminals. Default false; no
    /// code path reads it in this release.
    #[serde(default)]
    pub reclaim_cache: Option<bool>,
    /// Reserved: the systemd-oomd pre-kill hook listener in the runner.
    /// Default false; the daemon does not read it.
    #[serde(default)]
    pub prekill_hook: Option<bool>,
}

/// The `[terminal.pause] mode` vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PauseMode {
    /// Nothing is decided and nothing is announced. The default.
    #[default]
    Off,
    /// Decisions are made, recorded and announced; no terminal is stopped.
    DryRun,
    /// The policy pauses idle terminals under memory pressure.
    On,
}

impl PauseMode {
    /// The wire / config spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            PauseMode::Off => "off",
            PauseMode::DryRun => "dry_run",
            PauseMode::On => "on",
        }
    }
}

impl TerminalPauseSection {
    /// `mode`; anything but `on` / `dry_run` means [`PauseMode::Off`].
    pub fn mode(&self) -> PauseMode {
        match self.mode.as_deref().map(str::trim) {
            Some("on") => PauseMode::On,
            Some("dry_run") => PauseMode::DryRun,
            _ => PauseMode::Off,
        }
    }

    pub fn idle_secs(&self) -> u64 {
        self.idle_secs.unwrap_or(1800).clamp(300, 86_400)
    }

    pub fn idle_floor_secs(&self) -> u64 {
        let hi = self.idle_secs().max(300);
        self.idle_floor_secs.unwrap_or(600).clamp(300, hi)
    }

    pub fn escalate_secs(&self) -> u64 {
        self.escalate_secs.unwrap_or(300).clamp(30, 3600)
    }

    pub fn arm_psi(&self) -> u64 {
        self.arm_psi.unwrap_or(30).clamp(10, 75)
    }

    pub fn arm_hold_secs(&self) -> u64 {
        self.arm_hold_secs.unwrap_or(15).clamp(5, 300)
    }

    pub fn arm_swap_pct(&self) -> u64 {
        self.arm_swap_pct.unwrap_or(70).clamp(40, 75)
    }

    pub fn arm_avail_mib(&self) -> Option<u64> {
        self.arm_avail_mib.map(|m| m.clamp(512, 65_536))
    }

    pub fn release_psi(&self) -> u64 {
        self.release_psi.unwrap_or(10).clamp(1, self.arm_psi())
    }

    pub fn release_swap_pct(&self) -> u64 {
        self.release_swap_pct
            .unwrap_or(60)
            .clamp(20, self.arm_swap_pct())
    }

    pub fn release_hold_secs(&self) -> u64 {
        self.release_hold_secs.unwrap_or(60).clamp(10, 1800)
    }

    pub fn settle_secs(&self) -> u64 {
        self.settle_secs.unwrap_or(45).clamp(10, 3600)
    }

    pub fn max_per_hour(&self) -> u64 {
        self.max_per_hour.unwrap_or(6).clamp(1, 60)
    }

    pub fn boot_grace_secs(&self) -> u64 {
        self.boot_grace_secs.unwrap_or(600).clamp(60, 3600)
    }

    pub fn warn_secs(&self) -> u64 {
        self.warn_secs.unwrap_or(20).min(120)
    }

    pub fn stop_grace_secs(&self) -> u64 {
        self.stop_grace_secs.unwrap_or(20).clamp(5, 60)
    }

    pub fn min_gain_mib(&self) -> u64 {
        self.min_gain_mib.unwrap_or(512).clamp(64, 65_536)
    }

    pub fn viewer_quiet_secs(&self) -> u64 {
        self.viewer_quiet_secs.unwrap_or(300).clamp(30, 3600)
    }

    pub fn input_quiet_secs(&self) -> u64 {
        self.input_quiet_secs.unwrap_or(300).clamp(30, 3600)
    }

    pub fn resume_immunity_secs(&self) -> u64 {
        self.resume_immunity_secs.unwrap_or(3600).clamp(300, 86_400)
    }

    pub fn retention_days(&self) -> u64 {
        self.retention_days.unwrap_or(14).clamp(1, 365)
    }

    pub fn notify(&self) -> bool {
        self.notify.unwrap_or(true)
    }

    pub fn reclaim_cache(&self) -> bool {
        self.reclaim_cache.unwrap_or(false)
    }

    pub fn prekill_hook(&self) -> bool {
        self.prekill_hook.unwrap_or(false)
    }
}

/// `[terminal.files]` — the Files feature's corpus binding.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalFilesSection {
    /// Name of the `[kb.<name>]` corpus that receives uploaded files
    /// (a writable mount). `None`/blank = off.
    #[serde(default)]
    pub kb: Option<String>,

    /// BROWSEROOT — extra absolute directories the terminal Files tab may
    /// browse and download from, beside the terminal's launch directory.
    /// Empty (the default) = the Files tab sees only the launch directory
    /// and the upload area, exactly as before. Validated at load (see
    /// [`validate_browse_roots`]); the runner resolves each entry with
    /// `realpath` when it opens it, since this daemon may not see the
    /// host's file system.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub browse_roots: Vec<PathBuf>,

    /// FILESIDX — when true the files corpus joins `scope=all` search and
    /// the context pack like any other corpus. Default false: it is left
    /// out (R0-style) unless a request asks for it, by the kb's name or, in
    /// a search, by its kind (`holds=files`). `scope=one` on the kb is
    /// unaffected either way.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub federated: bool,
}

/// Most `[terminal.files] browse_roots` entries.
pub const BROWSE_ROOTS_MAX: usize = 8;

/// Lexically validate and normalise one `browse_roots` entry: non-blank,
/// no NUL, absolute, not `/`, no `.` or `..` segment. Returns the
/// normalised form (repeated and trailing slashes collapsed).
pub fn normalize_browse_root(raw: &Path) -> std::result::Result<PathBuf, String> {
    let s = raw
        .to_str()
        .ok_or_else(|| "must be valid UTF-8".to_string())?;
    if s.trim().is_empty() {
        return Err("must not be empty".to_string());
    }
    if s.contains('\0') {
        return Err("must not contain a NUL byte".to_string());
    }
    if !s.starts_with('/') {
        return Err("must be an absolute path".to_string());
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in s.split('/') {
        match seg {
            "" => {}
            "." | ".." => return Err("must not contain a `.` or `..` component".to_string()),
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return Err("must not be `/`".to_string());
    }
    Ok(PathBuf::from(format!("/{}", parts.join("/"))))
}

/// Validate a whole `browse_roots` list: each entry through
/// [`normalize_browse_root`], no duplicates after normalising, at most
/// [`BROWSE_ROOTS_MAX`] entries. Returns `(index, message)` per problem.
pub fn validate_browse_roots(roots: &[PathBuf]) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    if roots.len() > BROWSE_ROOTS_MAX {
        out.push((
            BROWSE_ROOTS_MAX,
            format!("at most {BROWSE_ROOTS_MAX} browse_roots are allowed"),
        ));
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    for (i, r) in roots.iter().enumerate() {
        match normalize_browse_root(r) {
            Err(m) => out.push((i, m)),
            Ok(n) => {
                if seen.contains(&n) {
                    out.push((
                        i,
                        format!("duplicate of an earlier entry (`{}`)", n.display()),
                    ));
                } else {
                    seen.push(n);
                }
            }
        }
    }
    out
}

impl TerminalSection {
    /// `[terminal.files] browse_roots` as configured (empty by default).
    pub fn browse_roots(&self) -> &[PathBuf] {
        self.files
            .as_ref()
            .map(|f| f.browse_roots.as_slice())
            .unwrap_or(&[])
    }

    /// The normalised browse roots as the strings sent to the runner, one
    /// per configured entry and in order (so an index means the same thing
    /// everywhere). An entry that fails validation is passed through
    /// verbatim: load-time validation refuses the config first, and the
    /// runner re-validates every entry and refuses a bad one.
    pub fn browse_root_strings(&self) -> Vec<String> {
        self.browse_roots()
            .iter()
            .map(|r| {
                normalize_browse_root(r)
                    .unwrap_or_else(|_| r.clone())
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }

    /// The kb that receives terminal file uploads: `[terminal.files] kb`,
    /// trimmed; blank or absent = `None` (off).
    pub fn files_kb(&self) -> Option<&str> {
        self.files
            .as_ref()
            .and_then(|f| f.kb.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// FILESIDX: whether the files corpus is federated into `scope=all`
    /// reads (`[terminal.files] federated`, default false).
    pub fn files_kb_federated(&self) -> bool {
        self.files.as_ref().is_some_and(|f| f.federated)
    }

    /// Default socket of the `kb-termd` runner (the inner unix socket
    /// lives under the `/run/kb-term` bind mount the runner owns).
    pub const DEFAULT_RUNNER_SOCKET: &str = "/run/kb-term/runner/runner.sock";

    /// Default liveness of one WebSocket ticket, in seconds (T12 consumes
    /// it at the upgrade).
    pub const DEFAULT_TICKET_TTL_SECS: u64 = 30;

    /// Hard ceiling on the ticket TTL: an operator cannot mint a ticket
    /// that outlives two minutes.
    pub const MAX_TICKET_TTL_SECS: u64 = 120;

    /// Default runner RPC deadline, in seconds.
    pub const DEFAULT_RUNNER_TIMEOUT_SECS: u64 = 5;

    /// Default `max_terms`: live terminals a launch may not exceed.
    pub const DEFAULT_MAX_TERMS: u64 = 8;

    /// The launch cap: configured value, 8 when unset. `Some(0)` stays 0
    /// (every launch refused), never "unlimited".
    pub fn max_terms(&self) -> u64 {
        self.max_terms.unwrap_or(Self::DEFAULT_MAX_TERMS)
    }

    /// Whether the terminal API answers at all. `unwrap_or(false)` — the
    /// terminal tier exists only when the operator opts in.
    pub fn enabled(&self) -> bool {
        self.enabled.unwrap_or(false)
    }

    /// `[terminal.pause]` with every absent key at its default. The default
    /// `mode` is `off`.
    pub fn pause(&self) -> TerminalPauseSection {
        self.pause.clone().unwrap_or_default()
    }

    /// `exec`, with `None` meaning off. On its own it opens nothing: the
    /// exec route sits behind the terminal gate, which needs `enabled`.
    pub fn exec(&self) -> bool {
        self.exec.unwrap_or(false)
    }

    /// `move_in`, with `None` meaning off. It needs `enabled` too: its routes
    /// sit behind the terminal gate.
    pub fn move_in(&self) -> bool {
        self.move_in.unwrap_or(false)
    }

    /// `browser`, with `None` meaning off. Like `exec` it opens nothing by
    /// itself: its routes sit behind the terminal gate.
    pub fn browser(&self) -> bool {
        self.browser.unwrap_or(false)
    }

    /// `runner_socket`, tilde-expanded; the default socket when unset.
    /// The socket lives under the `/run/kb-term` bind mount, so it is
    /// almost never set — this key exists for tests and split
    /// deployments.
    pub fn resolved_runner_socket(&self) -> PathBuf {
        self.runner_socket
            .as_deref()
            .map(expand_tilde)
            .unwrap_or_else(|| PathBuf::from(Self::DEFAULT_RUNNER_SOCKET))
    }

    /// Ticket TTL in seconds: the configured value filtered for `> 0`,
    /// defaulted to 30s, then clamped into `1..=120`.
    pub fn ticket_ttl_secs(&self) -> u64 {
        self.ticket_ttl_secs
            .filter(|&s| s > 0)
            .unwrap_or(Self::DEFAULT_TICKET_TTL_SECS)
            .clamp(1, Self::MAX_TICKET_TTL_SECS)
    }

    /// Whether `Token`/`Legacy` callers are refused on terminal routes.
    /// Default `true`; `false` is the operator escape hatch when the
    /// deployed reverse proxy injects the shared token into every
    /// request (see the `[terminal]` docs block).
    pub fn refuse_token_callers(&self) -> bool {
        self.refuse_token_callers.unwrap_or(true)
    }

    /// Base runner RPC deadline in seconds: the configured value filtered
    /// for `> 0`, defaulted to 5s, then clamped into `1..=60`. Per-op
    /// budgets floor over this base in the runner client.
    pub fn runner_timeout_secs(&self) -> u64 {
        self.runner_timeout_secs
            .filter(|&s| s > 0)
            .unwrap_or(Self::DEFAULT_RUNNER_TIMEOUT_SECS)
            .clamp(1, 60)
    }
}

/// Expand a leading `~` (bare or `~/...`) against `$HOME`. See
/// `SessionsSection::resolved_live_dir` for the exact contract.
fn expand_tilde(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    } else if s == "~" {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home);
        }
    }
    path.to_path_buf()
}

/// W3.A — one `[projects.<id>]` entry. `roots` declares every path prefix
/// that belongs to this project (worktrees, renamed subdirs — a trailing
/// `/*` segment is accepted as documentation ("this covers a subtree") but
/// is semantically identical to a bare prefix, since a directory prefix
/// already covers everything beneath it — see `kb_core::sessions::projects`
/// for the matching rule). `kb`/`code_url`/`code_repo` are optional
/// integration hooks (P7/P8): when set, the project card can deep-link into
/// its corpus and its kb-code SPA.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectSection {
    /// Display label. Falls back to the registry id when absent.
    pub label: Option<String>,
    /// Absolute path prefixes this project owns. Empty is legal but useless
    /// (the entry never matches anything) — `validate()` warns.
    #[serde(default)]
    pub roots: Vec<String>,
    /// Primary corpus (`[kb.<name>]`) this project maps to, if any.
    pub kb: Option<String>,
    /// kb-code SPA base URL (e.g. `https://kbc.example.com`), if any.
    pub code_url: Option<String>,
    /// The `:repo` segment kb-code routes use for this project, if any.
    pub code_repo: Option<String>,
    /// More corpora of this project (`[kb.<name>]`), for those that lie outside
    /// `roots`. A corpus inside a root needs no line
    /// ([`crate::sessions::project_corpora`]).
    #[serde(default)]
    pub corpora: Vec<String>,
    /// The repository in `roots` is public. kb cannot find that out by itself;
    /// said here, a corpus inside is marked where something is saved to it.
    #[serde(default)]
    pub public: bool,
}

/// D1 — daemon-wide defaults. Currently two fields; structured as a
/// section so future daemon-wide knobs (e.g. default outbound policy,
/// default decay policy) can land here without another schema break.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DefaultsSection {
    /// Daemon-wide embedding-model fallback. Used when a `[kb.*]` section
    /// omits `embedding_model`. Must match a `kb_core::embed::SUPPORTED_MODELS`
    /// entry; an unknown name here is treated the same as `None` by the
    /// daemon (the registry-default fallback kicks in unless
    /// `disable_embedder_fallback` is set). The bake-off at
    /// `docs/research/foundation/14-embedding-bakeoff-2026-05-19.html`
    /// recommends `"bge-large-en-v1.5"` for technical-English corpora;
    /// the safe default stays `"bge-small-en-v1.5"`.
    pub embedding_model: Option<String>,

    /// D2 — suppress the registry-default fallback in
    /// `resolved_embedding_model`. When `true`, a kb that omits
    /// `embedding_model` AND has no daemon-wide `embedding_model` set
    /// here will resolve to `None` (lexical-only search, no embedder
    /// spawned). Per-kb `embedding_model` and `[defaults] embedding_model`
    /// still apply when set — this knob only governs whether the
    /// daemon auto-selects the registry default when nothing else fires.
    /// Useful in two cases: tests that bring up a daemon without
    /// downloading model weights, and production operators who
    /// deliberately run a no-embedder daemon.
    #[serde(default)]
    pub disable_embedder_fallback: bool,
}

/// Indexer + watcher tuning. Daemon-wide (not per-kb) for every field
/// EXCEPT `reconcile_secs`, which since PF-I1 has a per-kb override at
/// `KbSection::reconcile_secs` (see `resolved_reconcile_secs_for`) — a kb
/// with an unusually large/quiet/noisy source tree can run its
/// reconciliation walk on its own cadence. The watcher's debounce window,
/// watch backend, and indexer nice value stay symmetric across kbs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IndexerSection {
    /// notify debouncer window. `None` → `kb_core::watcher::DEFAULT_DEBOUNCE_MS`
    /// (400 ms). Env `KB_DEBOUNCE_MS` takes precedence when set.
    pub debounce_ms: Option<u64>,

    /// Periodic reconciliation interval. `None` → 60 s. Setting `Some(0)`
    /// disables the background walk entirely (the explicit
    /// `POST /api/kb/{kb}/reindex` endpoint still works). Env
    /// `KB_RECONCILE_SECS` takes precedence when set.
    ///
    /// The reconciler walks the watched source folder and emits
    /// `watch.modify` envelopes for every `*.html`/`*.htm` file; the
    /// indexer's content-hash dedup gate makes byte-identical files
    /// cheap, so the pass is near-free when nothing changed. Its job
    /// is to catch anything notify missed — inotify queue overflow,
    /// NFS/FUSE mounts that don't deliver events, the small race
    /// between the watcher's initial walk and its arm-debouncer step,
    /// dropped broadcast lag, or a dead drain thread.
    ///
    /// PF-I1 — a kb can override this daemon-wide default via
    /// `[kb.<name>] reconcile_secs` (`KbSection::reconcile_secs`); see
    /// [`IndexerSection::resolved_reconcile_secs_for`].
    pub reconcile_secs: Option<u64>,

    /// I1 — nice value for the `kb-embedder` subprocess the daemon
    /// spawns per kb. Default 20 (lowest priority — the embedder uses
    /// all cores when active but yields to anything else). `None` or
    /// `Some(20)` are equivalent; `Some(0)` disables de-prioritisation.
    /// Negative values are clamped to 0 (only root can raise priority,
    /// which the daemon doesn't expect). Env `KB_INDEXER_NICE` takes
    /// precedence when set.
    ///
    /// The nice value is applied inside the forked child between fork
    /// and the binary takeover (via Unix `pre_exec`), so ONNX worker
    /// threads inherit the priority from birth — no TOCTOU window
    /// where threads start at the parent's priority.
    pub indexer_nice: Option<i32>,

    /// Filesystem-watch backend: `auto` (default — native inotify
    /// with a WSL `/mnt/*` heads-up), `native`, or `poll`. Use `poll` for
    /// filesystems where native events don't fire: WSL2 `/mnt/*` (DrvFs/9p),
    /// SMB/NFS. The reconcile pass is the correctness backstop regardless.
    /// Env `KB_WATCH_MODE` takes precedence.
    pub watch_mode: Option<String>,

    /// X1 (v0.24) — daemon-wide default indexable-extension map: a TOML table
    /// of bare extension → parse-pipeline name (`"html"` or `"markdown"`),
    /// e.g. `[indexer.indexable_extensions]` with `txt = "markdown"`. `None`
    /// (the default) inherits the built-in set (`html`/`htm` → HTML,
    /// `md`/`markdown` → Markdown — identical to pre-X1 behaviour). Any
    /// `[kb.*] indexable_extensions` overrides this for that kb. Resolved via
    /// [`KbConfig::resolved_extension_map`] into a
    /// [`crate::extmap::ExtensionMap`]; `validate` HARD-rejects an unknown
    /// pipeline name or an empty/dotted extension key. D1: the two pipelines
    /// are the entire set — this configures WHICH extensions parse, never adds
    /// a new parser.
    #[serde(default)]
    pub indexable_extensions: Option<BTreeMap<String, String>>,
}

impl IndexerSection {
    pub const DEFAULT_RECONCILE_SECS: u64 = 60;
    /// I1 — default nice for the embedder subprocess. 20 = lowest
    /// priority. Matches the user's choice in the I1 plan.
    pub const DEFAULT_INDEXER_NICE: i32 = 20;

    /// Resolved debounce window — env wins, then config, then default.
    pub fn resolved_debounce_ms(&self) -> u64 {
        std::env::var("KB_DEBOUNCE_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .or(self.debounce_ms)
            .unwrap_or(crate::watcher::DEFAULT_DEBOUNCE_MS)
    }

    /// Resolved reconcile interval. `0` means disabled.
    pub fn resolved_reconcile_secs(&self) -> u64 {
        std::env::var("KB_RECONCILE_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .or(self.reconcile_secs)
            .unwrap_or(Self::DEFAULT_RECONCILE_SECS)
    }

    /// PF-I1 — per-kb-aware variant of [`Self::resolved_reconcile_secs`]:
    /// same ladder, with `kb`'s own `reconcile_secs` override inserted
    /// between the env var and the daemon-wide `[indexer] reconcile_secs`.
    /// Precedence (highest wins): `KB_RECONCILE_SECS` env → per-kb
    /// `[kb.<name>] reconcile_secs` → daemon-wide `[indexer] reconcile_secs`
    /// → `DEFAULT_RECONCILE_SECS` (60). The env var is checked FIRST and
    /// unconditionally — it's the existing daemon-wide test/container escape
    /// hatch, and a per-kb override must never let one kb re-enable a pass
    /// an operator globally disabled via env. `0` (from any layer) disables
    /// the pass for this kb.
    pub fn resolved_reconcile_secs_for(&self, kb: &KbSection) -> u64 {
        std::env::var("KB_RECONCILE_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .or(kb.reconcile_secs)
            .or(self.reconcile_secs)
            .unwrap_or(Self::DEFAULT_RECONCILE_SECS)
    }

    /// I1 — resolved nice value for the embedder subprocess. Env wins,
    /// then config, then default (20). Negative values clamp to 0.
    pub fn resolved_indexer_nice(&self) -> i32 {
        let raw = std::env::var("KB_INDEXER_NICE")
            .ok()
            .and_then(|s| s.parse::<i32>().ok())
            .or(self.indexer_nice)
            .unwrap_or(Self::DEFAULT_INDEXER_NICE);
        raw.clamp(0, 19)
    }

    /// Resolved watch backend — env (`KB_WATCH_MODE`) wins, then config,
    /// then `auto`. An empty/whitespace env var is ignored (falls through to
    /// config) rather than masking a configured `watch_mode` with `auto`.
    pub fn resolved_watch_mode(&self) -> crate::watcher::WatchMode {
        std::env::var("KB_WATCH_MODE")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.watch_mode.clone())
            .map(|s| crate::watcher::WatchMode::parse(&s))
            .unwrap_or_default()
    }

    /// Resolved poll interval (ms) for `watch_mode = "poll"` — env
    /// `KB_POLL_INTERVAL_MS` wins, else the watcher default. Coarse by design
    /// (polling re-stats the whole tree); a large SMB/NFS mount may want it
    /// coarser still, while reconcile remains the correctness backstop.
    pub fn resolved_poll_interval_ms(&self) -> u64 {
        std::env::var("KB_POLL_INTERVAL_MS")
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .filter(|&ms| ms > 0)
            .unwrap_or(crate::watcher::DEFAULT_POLL_INTERVAL_MS)
    }
}

/// Daemon-wide lance storage tuning (cache caps + search-index rebuild
/// throttle). Daemon-wide like `[retention]`/`[backup]` — these are
/// host-level resource guards, not per-corpus policy. Every field is
/// `Option<u64>`; an absent `[storage]` section resolves to the capped
/// `DEFAULT_*` values below. Each knob shares one opt-out convention: an
/// explicit `0` restores the pre-knob lance behavior (uncapped caches /
/// rebuild-on-every-dirty).
///
/// Why these exist: lance 4.0.0 defaults its byte-weighted per-connection
/// caches to 6 GiB (index) + 1 GiB (metadata), and every dirty FTS/vector
/// flag used to trigger a full `replace=true` retrain on the next search —
/// on a high-churn corpus that grew the daemon heap to ~10 GB and produced a
/// ~217 MB FTS rebuild every few minutes (plus orphaned `_indices` dirs that
/// lance never reaps; those are swept by kb's own GC, not a knob).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StorageSection {
    /// Cap for lance's per-connection index cache, in MiB. `None` → 256
    /// (lance's own default is 6 GiB PER kb connection). `Some(0)` → lance's
    /// default.
    pub lance_index_cache_mb: Option<u64>,

    /// Cap for lance's per-connection metadata cache, in MiB. `None` → 64
    /// (lance's own default is 1 GiB per connection). `Some(0)` → lance's
    /// default.
    pub lance_metadata_cache_mb: Option<u64>,

    /// Minimum seconds between two background updates of the FTS indexes,
    /// and independently between two updates of a vector (IVF-PQ) index.
    /// Writes stay the trigger; this only spaces the updates. The first one
    /// after open is not held back, and freshness is preserved meanwhile
    /// (lance scans the rows the index lacks — see
    /// `storage::lance::Storage::ensure_fts_index`).
    /// `None` → 300. `Some(0)` → no spacing.
    pub index_rebuild_min_secs: Option<u64>,
}

impl StorageSection {
    pub const DEFAULT_LANCE_INDEX_CACHE_MB: u64 = 256;
    pub const DEFAULT_LANCE_METADATA_CACHE_MB: u64 = 64;
    pub const DEFAULT_INDEX_REBUILD_MIN_SECS: u64 = 300;

    /// Resolved index-cache cap (MiB). `0` opts out to lance's default.
    pub fn resolved_lance_index_cache_mb(&self) -> u64 {
        self.lance_index_cache_mb
            .unwrap_or(Self::DEFAULT_LANCE_INDEX_CACHE_MB)
    }

    /// Resolved metadata-cache cap (MiB). `0` opts out to lance's default.
    pub fn resolved_lance_metadata_cache_mb(&self) -> u64 {
        self.lance_metadata_cache_mb
            .unwrap_or(Self::DEFAULT_LANCE_METADATA_CACHE_MB)
    }

    /// Resolved rebuild throttle (seconds). `0` disables throttling.
    pub fn resolved_index_rebuild_min_secs(&self) -> u64 {
        self.index_rebuild_min_secs
            .unwrap_or(Self::DEFAULT_INDEX_REBUILD_MIN_SECS)
    }
}

/// R3 (v0.24) — opt-in retention windows. Daemon-wide (not per-kb): the
/// day windows are uniform across corpora — there is no reason to vary a
/// visit-history retention policy per kb, and the existing daemon-wide
/// sections (`[indexer]`, `[defaults]`) are the precedent.
///
/// Every field is `Option<u32>` days; `None` (the default for every field)
/// means "keep forever", so an absent `[retention]` section is a no-op. A
/// set window arms one background prune task (see `spawn_retention_prune`
/// in kb-server) that deletes rows OLDER than `now - window` on a daily
/// tick (and once at boot).
///
/// Only two tables are prunable by age: `history` (keyed on `started_at`)
/// and `reading_sections` (keyed on `last_at`). `reading_sections` is a FK
/// child of `history` — pruning a history row already cascades its section
/// rows away — so `reading_sections_days` is only useful to prune section
/// rows MORE aggressively than their parent visit. `edges` has NO timestamp
/// column, so it CANNOT be time-pruned and is deliberately absent here
/// (dangling edges are swept by the R2 delete cascade + reconcile orphan
/// pass, not by age).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RetentionSection {
    /// `history` window in days. `None` → keep history forever (the
    /// default). When set, the prune task deletes every history row whose
    /// `started_at` is older than `now - history_days`, cascading each
    /// row's child `reading_sections`. `Some(0)` is rejected by `validate`
    /// (it would delete ALL history on the next tick).
    pub history_days: Option<u32>,

    /// `reading_sections` window in days. `None` → section rows share their
    /// parent visit's lifetime (the default). When set, the prune task
    /// deletes section rows whose `last_at` is older than `now -
    /// reading_sections_days` WITHOUT touching the parent history row — an
    /// independent, more-aggressive section prune. `Some(0)` is rejected by
    /// `validate`.
    pub reading_sections_days: Option<u32>,
}

impl RetentionSection {
    /// Fixed prune cadence: the background task wakes once per day (plus
    /// once at boot). Retention windows are coarse (whole days), so a finer
    /// cadence buys nothing and a daily wake is negligible. Not operator-
    /// configurable by design — mirrors the metrics ticker's fixed period.
    pub const PRUNE_INTERVAL_SECS: u64 = 24 * 60 * 60;

    /// GC-B6 — bound on `PRAGMA incremental_vacuum(N)` at the end of every
    /// prune run: a per-tick reclaim ceiling (~20 MiB at the default 4 KiB
    /// page size) so a database with a huge one-time backlog of freed pages
    /// can't stall the (single-threaded, one-actor-per-kb) storage actor for
    /// long in one prune tick — it just reclaims the rest on the next daily
    /// tick. Not operator-configurable, same rationale as
    /// `PRUNE_INTERVAL_SECS`.
    pub const INCREMENTAL_VACUUM_PAGES: i64 = 5_000;

    /// GC-B6 — minimum file size before an EXISTING (pre-retention,
    /// `auto_vacuum=NONE`) database pays for the one-time `VACUUM` that
    /// switches it to incremental auto-vacuum. `auto_vacuum` can only be
    /// changed on a database with no data yet, short of a full `VACUUM`
    /// rewrite (see `Db::ensure_incremental_auto_vacuum`); a freshly
    /// migrated kb sqlite file is already ~300 KiB of schema, so the
    /// threshold sits comfortably above that baseline — a brand-new or
    /// lightly used kb never pays for a VACUUM it doesn't need yet.
    pub const AUTO_VACUUM_UPGRADE_MIN_BYTES: i64 = 2 * 1024 * 1024;

    const SECS_PER_DAY: i64 = 24 * 60 * 60;

    /// The `history` window in seconds, or `None` to keep history forever.
    pub fn history_max_age_secs(&self) -> Option<i64> {
        self.history_days.map(|d| d as i64 * Self::SECS_PER_DAY)
    }

    /// The `reading_sections` window in seconds, or `None` (section rows
    /// then share their parent visit's lifetime).
    pub fn reading_sections_max_age_secs(&self) -> Option<i64> {
        self.reading_sections_days
            .map(|d| d as i64 * Self::SECS_PER_DAY)
    }

    /// True when at least one window is set. The daemon spawns the prune
    /// task ONLY when this holds — no idle task when the feature is off.
    pub fn any_window_set(&self) -> bool {
        self.history_days.is_some() || self.reading_sections_days.is_some()
    }
}

/// v0.34 X1 — multi-user attribution (kb-users/1). Daemon-wide like
/// `[retention]`/`[defaults]`: the operator name and trusted identity
/// header are host-level choices. Users are plain username strings used
/// for ATTRIBUTION only (not authorization); unknown users still
/// attribute verbatim via the header/token ladder.
///
/// `operator` and each `users[].name` must already be lowercase-valid
/// (`identity::username_is_valid`) — config validation hard-rejects
/// uppercase rather than silently folding (case forks in append-only
/// history are permanent). Pure helpers live in [`crate::identity`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IdentitySection {
    /// Attribution for loopback + legacy-shared-token callers.
    /// Default `"operator"`.
    #[serde(default = "default_identity_operator")]
    pub operator: String,

    /// Trusted identity header name (e.g. Traefik/Authelia `Remote-User`).
    /// Default `"Remote-User"`.
    #[serde(default = "default_identity_header")]
    pub header: String,

    /// Optional display metadata; unknown users still attribute verbatim.
    #[serde(default)]
    pub users: Vec<crate::identity::IdentityUser>,
}

fn default_identity_operator() -> String {
    crate::identity::DEFAULT_OPERATOR.to_string()
}

fn default_identity_header() -> String {
    crate::identity::DEFAULT_HEADER.to_string()
}

impl Default for IdentitySection {
    fn default() -> Self {
        Self {
            operator: default_identity_operator(),
            header: default_identity_header(),
            users: Vec::new(),
        }
    }
}

/// GC-B4 — off-host copy step for `kb backup`, plus an optional daemon
/// period. `kb backup` on its own only ever writes a local tarball under
/// `<state>/exports/` — a SPOF (see docs/self-host.md "Backups must leave
/// the box"). When both remote fields are set, the CLI runs `remote_cmd`
/// (with `{src}`/`{dest}` substituted) right after a successful local
/// backup, as a best-effort extra step: a failed remote copy is loudly
/// reported but never fails the backup itself (the local tarball is still
/// the source of truth).
///
/// `schedule_hours` is the operator's request that backups happen on a
/// period. Absent (serde default) and `Some(0)` are unset. A positive
/// value arms an in-process export task. It does not shell out to the
/// CLI. A positive schedule with no `remote_cmd` still writes local
/// tarballs and WARNs that the off-host copy will not run.
///
/// Remote fields are `None` by default — an absent `[backup]` section (or
/// one with either remote field unset) changes nothing; no remote command
/// ever runs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BackupSection {
    /// Explicit argv template for the remote-copy command — NOT a shell
    /// string, so no shell is ever invoked and there is no quoting/
    /// injection surface. `{src}` and `{dest}` are substituted (see
    /// `BackupSection::build_argv`) with the local tarball path and
    /// `remote_dest` respectively. E.g. `["rclone", "copyto", "{src}",
    /// "{dest}"]` or `["scp", "{src}", "{dest}"]`.
    #[serde(default)]
    pub remote_cmd: Option<Vec<String>>,

    /// Destination argument substituted for `{dest}`, e.g.
    /// `remote:bucket/path` (rclone) or `user@host:/path/to/backups/`
    /// (scp/rsync). Opaque to kb — passed through verbatim.
    #[serde(default)]
    pub remote_dest: Option<String>,

    /// Daemon backup period in hours. Absent (`None`, the serde default)
    /// and `Some(0)` are unset — zero is not a period. A positive value
    /// is a configured schedule. Skipped on serialize when absent so an
    /// existing `kb.toml` round-trip does not grow the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_hours: Option<u64>,

    /// Wall-clock deadline, in seconds, for ONE off-host copy command.
    /// The uploader runs in its own process group and the whole group is
    /// killed at the deadline, which is then reported as a failed copy.
    /// Absent = [`BackupSection::DEFAULT_REMOTE_TIMEOUT_SECS`]; `0` is
    /// not a deadline and also means the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_timeout_secs: Option<u64>,

    /// How many scheduled tarballs to keep PER KB under `<state>/exports/`.
    /// Pruned by the daemon schedule after a successful write. Absent =
    /// [`BackupSection::DEFAULT_KEEP_EXPORTS`]; `0` disables pruning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_exports: Option<u64>,
}

/// MI-W2.1 — `[memory]`: daemon-wide agent-memory scoring knobs. Same
/// precedent as `[retention]`/`[backup]` — an operator-level toggle, not a
/// per-corpus one (a memory's `RecallHit` already spans corpora inside one
/// `/api/memory/recall` fan-out, so a per-kb override would have to pick
/// "whose flag wins" for every cross-corpus merge; the daemon-wide cell
/// sidesteps that entirely).
///
/// **MI-W5.R (2026-08-08 operator ruling, on W5.1 bench evidence)** — the
/// single `scoring_v2` flag was SPLIT into two independent flags because the
/// W5.1 live-corpus bench measured its two factors unequally: **relevance**
/// (25 queries, 14 better / 11 wash / 0 worse, 23/25 returning a different id
/// set, +3% mean latency) is strongly evidenced and now ships ON by default;
/// **stability** (the FSRS term) was NOT exercised at all — every hit had
/// `recall_count == 0` because the `memory_recalls` ledger lives in the
/// sessions corpus, which the probe never loaded — so it stays fixture-tested
/// only and OFF by default pending a bench that actually loads that corpus.
/// A single flag gating both would have shipped the unmeasured factor
/// alongside the measured one the moment an operator flipped it on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemorySection {
    /// MI-W5.R split of MI-W2.1's relevance term — **default `true`**: the
    /// W5.1 bench measured a real, positive effect on the live corpus (see
    /// the struct doc above), so this factor ships on. `false` drops the
    /// per-corpus min-max normalized search-engine relevance factor from
    /// `kb_core::memory::rerank_with_policy_scored` entirely (not multiplied
    /// by a neutral `1.0` — skipped, so no rounding can creep in).
    #[serde(default = "default_scoring_v2_relevance")]
    pub scoring_v2_relevance: bool,

    /// MI-W5.R split of MI-W2.2's stability term — **default `false`**: the
    /// W5.1 bench never exercised this factor (see the struct doc above), so
    /// it stays off pending a bench that loads the sessions corpus. `true`
    /// folds in the FSRS-inspired stability multiplier derived from the
    /// memory's own W1 `memory_recalls` ledger.
    #[serde(default)]
    pub scoring_v2_stability: bool,

    /// DEPRECATED (MI-W5.R) — the original single flag that gated both
    /// terms together. Kept ONLY as a backward-compatible alias so an
    /// existing `kb.toml` that still sets `scoring_v2 = <bool>` doesn't
    /// silently change meaning now that the two replacement flags have
    /// DIFFERENT defaults: when present, this OVERRIDES both
    /// `scoring_v2_relevance` and `scoring_v2_stability` to its own value
    /// (reproducing the pre-split "one flag gates both" behavior bit-for-
    /// bit) and logs a one-line `tracing::warn!` at parse time
    /// (`KbConfig::from_toml_str` → `MemorySection::apply_deprecated_alias`)
    /// naming the two keys to migrate to. `None` (the key absent — the
    /// normal case for any config written after this split) is a no-op.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scoring_v2: Option<bool>,

    /// The least cosine similarity (0 to 1) between a query and a memory that
    /// shares no word with it. Recall drops a memory below it that the text
    /// search did not find either, pinned ones included. Absent = off. The
    /// right value depends on the embedding model and the corpus: calibrate it
    /// with `kb bench recall` before setting it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_similarity: Option<f32>,
}

fn default_scoring_v2_relevance() -> bool {
    true
}

impl Default for MemorySection {
    fn default() -> Self {
        Self {
            scoring_v2_relevance: true,
            scoring_v2_stability: false,
            scoring_v2: None,
            min_similarity: None,
        }
    }
}

impl MemorySection {
    /// MI-W5.R — apply the deprecated `scoring_v2` alias, if present: force
    /// both new flags to its value and log a one-line deprecation warning.
    /// Called once, at parse time. See the `scoring_v2` field doc for the
    /// full rationale.
    fn apply_deprecated_alias(&mut self) {
        if let Some(v) = self.scoring_v2 {
            tracing::warn!(
                value = v,
                "config: [memory] scoring_v2 is deprecated — set scoring_v2_relevance and \
                 scoring_v2_stability independently instead; both are forced to {v} for now"
            );
            self.scoring_v2_relevance = v;
            self.scoring_v2_stability = v;
        }
    }

    /// The floor recall applies: `min_similarity`, or none when it is out of
    /// range. Validation is only advisory at a first boot, and a value above 1
    /// (a percentage, say) would hide every memory that shares no word with
    /// the query.
    pub fn match_floor(&self) -> Option<f32> {
        // NaN is in no range.
        self.min_similarity.filter(|v| (0.0..=1.0).contains(v))
    }
}

impl BackupSection {
    /// True only when BOTH knobs are set — a partially-configured
    /// section (one field present, the other absent) never runs a
    /// remote copy (see `KbConfig::validate`, which warns on that case).
    pub fn is_configured(&self) -> bool {
        self.remote_cmd.as_ref().is_some_and(|c| !c.is_empty()) && self.remote_dest.is_some()
    }

    /// Build the concrete argv by substituting every `{src}`/`{dest}`
    /// occurrence in each template argument. Returns `None` when the
    /// section isn't fully configured (see `is_configured`).
    pub fn build_argv(&self, src: &Path) -> Option<Vec<String>> {
        if !self.is_configured() {
            return None;
        }
        let src_str = src.to_string_lossy();
        let dest = self.remote_dest.as_deref().unwrap_or_default();
        Some(
            self.remote_cmd
                .as_ref()
                .unwrap()
                .iter()
                .map(|arg| arg.replace("{src}", &src_str).replace("{dest}", dest))
                .collect(),
        )
    }

    /// Default deadline for one off-host copy (2 hours).
    pub const DEFAULT_REMOTE_TIMEOUT_SECS: u64 = 2 * 3_600;
    /// Default scheduled-tarball retention per kb.
    pub const DEFAULT_KEEP_EXPORTS: u64 = 7;

    /// The off-host copy deadline in force (`None`/`0` → the default).
    pub fn remote_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(
            self.remote_timeout_secs
                .filter(|s| *s > 0)
                .unwrap_or(Self::DEFAULT_REMOTE_TIMEOUT_SECS),
        )
    }

    /// Scheduled tarballs kept per kb; `0` = keep everything.
    pub fn keep_exports_count(&self) -> u64 {
        self.keep_exports.unwrap_or(Self::DEFAULT_KEEP_EXPORTS)
    }

    /// This section with `{dest}` made specific to `tarball`: the
    /// tarball's basename is appended to `remote_dest`
    /// (`remote:bucket/kb-backups` becomes
    /// `remote:bucket/kb-backups/docs-20260922-120000.tar.gz`).
    ///
    /// Both multi-kb paths (`kb backup --all` and the daemon's schedule)
    /// MUST copy through this. `rclone copyto {src} {dest}` with one
    /// shared `{dest}` writes every kb onto the same object, keeps only
    /// the last, and reports every copy as ok. A single `kb backup <kb>`
    /// leaves `remote_dest` verbatim. A trailing `/` is not doubled.
    pub fn for_tarball(&self, tarball: &Path) -> BackupSection {
        let mut cfg = self.clone();
        if let Some(dest) = &self.remote_dest {
            let base = tarball
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.is_empty())
                .unwrap_or("backup.tar.gz");
            cfg.remote_dest = Some(format!("{}/{base}", dest.trim_end_matches('/')));
        }
        cfg
    }

    /// Positive `schedule_hours`. `None` and `0` are unset.
    pub fn schedule_hours_set(&self) -> bool {
        self.schedule_hours.is_some_and(|h| h > 0)
    }

    /// A positive schedule and no usable `remote_cmd`. Local exports still
    /// run; the off-host copy does not.
    pub fn schedule_without_remote_cmd(&self) -> bool {
        self.schedule_hours_set() && self.remote_cmd.as_ref().is_none_or(|c| c.is_empty())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DaemonSection {
    /// Override for the daemon name (`default` when absent).
    pub name: Option<String>,
}

/// Is `s` a syntactically valid DNS name for a `[server] trusted_proxies`
/// entry? RFC 1123 labels (letters, digits, interior `-`, 1-63 bytes),
/// at most 253 bytes, and a final label that is not all digits, so an
/// IP-shaped typo such as `999.999.999.999` is rejected rather than
/// treated as a hostname.
pub fn is_valid_proxy_hostname(s: &str) -> bool {
    let s = s.strip_suffix('.').unwrap_or(s);
    if s.is_empty() || s.len() > 253 {
        return false;
    }
    let mut last_all_digits = false;
    for label in s.split('.') {
        let b = label.as_bytes();
        if b.is_empty()
            || b.len() > 63
            || b[0] == b'-'
            || b[b.len() - 1] == b'-'
            || !b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
        {
            return false;
        }
        last_all_digits = b.iter().all(|c| c.is_ascii_digit());
    }
    !last_all_digits
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerSection {
    /// Listen address. Default `127.0.0.1:4000` per topic 11.
    #[serde(default = "ServerSection::default_addr")]
    pub addr: String,

    /// v0.4 C1 — opt-in mDNS daemon advertise. When `true`, the daemon
    /// publishes `_kb._tcp.local.` with TXT record `v=<crate-version>`,
    /// so other kb daemons / fleet tooling on the same LAN can
    /// auto-discover. Off by default — single-host operators don't
    /// pay the multicast traffic cost. See docs/self-host.md.
    #[serde(default)]
    pub mdns: bool,

    /// v0.5 Q1 — per-route rate-limit overrides. `None` (the default)
    /// keeps the v0.4 baked-in 60/min/token policy on /api/search,
    /// /api/kb/{kb}/atlas/recompute, and /api/kb/{kb}/review/{id}
    /// (POST). Operators can dial individual buckets up or down via
    /// kb.toml `[server.rate_limit]`.
    #[serde(default)]
    pub rate_limit: Option<RateLimitSection>,

    /// v0.6 — host suffix that identifies artifact subdomains. Default
    /// `.artifacts.localhost` matches the local-dev origin. Set to e.g.
    /// `.artifacts.example.com` in production (with a wildcard cert +
    /// DNS in front). See docs/self-host.md.
    #[serde(default = "ServerSection::default_artifact_host_suffix")]
    pub artifact_host_suffix: String,

    /// v0.6 — parent origin (scheme+host[+port]) the SPA is served from.
    /// Used by the origin allowlist for the "trusted parent" case; the
    /// same-origin (Origin==Host) path keeps working regardless. Default
    /// `http://localhost:4000`.
    #[serde(default = "ServerSection::default_parent_origin")]
    pub parent_origin: String,

    /// v0.7.1 — reverse-proxy IPs the daemon trusts to set
    /// `X-Forwarded-For`. Empty by default: the local-only deployment
    /// has no proxy, so the TCP peer IP is authoritative. When the
    /// daemon runs behind a reverse proxy, `X-Forwarded-For` is consulted
    /// only once the immediate peer is a trusted hop — loopback always
    /// counts (a same-host Traefik/Caddy/nginx), and any IP listed here
    /// counts too (e.g. a dockerised proxy reaching the host over a
    /// bridge network). The header is then walked right-to-left, skipping
    /// loopback + listed proxies, so a client cannot spoof the leftmost
    /// entry to claim a loopback origin. An entry may also be a DNS name
    /// (e.g. a docker-compose service name such as `"traefik"`): it is
    /// resolved at boot and re-resolved every 30 s, and a failed lookup
    /// keeps the last good addresses. IP literals keep exact-match
    /// semantics. Entries that are neither are dropped with a warn log at
    /// boot. See docs/self-host.md.
    #[serde(default)]
    pub trusted_proxies: Vec<String>,

    /// Extra `Host` labels this daemon answers on, for the
    /// `/api` Host guard (`kb_server::middleware::host_guard`, the
    /// DNS-rebinding defence). Loopback labels (`localhost`,
    /// `127.0.0.1`, `[::1]`, `::1`) and the host literal of `addr`
    /// are ALWAYS admitted with no configuration; this list is how an
    /// operator adds the names a LAN/proxy deployment is actually
    /// reached on (`my-laptop`, `kb.example.com`).
    ///
    /// Empty (the default) is a real, documented mode, not a
    /// placeholder: `Host` is then enforced for LOOPBACK peers and for
    /// peers listed in `trusted_proxies` (decided on the raw TCP peer,
    /// never `X-Forwarded-For`), and the host of `parent_origin` is always
    /// admitted — which is what keeps a reverse-proxy deploy working with
    /// no `hostnames`. A peer that is neither (an unlisted proxy, a LAN
    /// client) is left alone so upgrading cannot take a deployed daemon
    /// down; the moment this list is non-empty the check applies to EVERY
    /// peer. A trailing `:port` is stripped when the list is resolved.
    /// Entries must be exact lower-case ASCII names (no `*` wildcards, no
    /// IDN — use punycode); validation rejects ones that could never
    /// match. Artifact-iframe hosts (`*.artifacts.<suffix>`) are refused
    /// by the guard unconditionally; do NOT list them.
    #[serde(default)]
    pub hostnames: Vec<String>,

    /// Y-track — comment attachment limits. `None` (the default) keeps the
    /// built-in defaults (10 MiB/file, 20/comment, 24 h staged-GC grace).
    /// Configured via kb.toml `[server.attachments]`. See docs/self-host.md.
    #[serde(default)]
    pub attachments: Option<AttachmentsSection>,

    /// U1 (v0.25 quick capture) — quick-capture upload limits + the Web
    /// Share Target destination kb. `None` (the default) keeps the
    /// built-in default (10 MiB/file) and no `default_kb` (U2's share-target
    /// route then falls back to the first configured kb). Configured via
    /// kb.toml `[server.capture]`. See docs/self-host.md.
    #[serde(default)]
    pub capture: Option<CaptureSection>,

    /// TM-track — opt-in detailed metrics. Off by default. The coarse
    /// per-route latency histograms + `metrics.tick` SSE are ALWAYS on (cheap
    /// lock-free atomics); this flag additionally enables the richer,
    /// slightly-more-expensive layer surfaced via `GET /api/metrics`:
    /// per-search-stage (embed/bm25/vector/hybrid) + per-kb request timing,
    /// and the ingest-pipeline timing (indexer throughput, index-side embed
    /// latency, storage-actor queue-wait + handler-time). View with `kb
    /// metrics` or the SPA Settings → Traffic tab. See docs/configuration.md.
    #[serde(default)]
    pub metrics: bool,

    /// L2 (v0.24) — retention window, in days, for the daemon's ndjson log
    /// files under `<state>/log/` (see `tracing_init`). Files whose mtime
    /// is older than the window are deleted at boot + daily by the
    /// log-retention sweep. Default 14. Unlike `[retention]` (user data,
    /// opt-in, keep-forever default) this is ALWAYS on: logs are the
    /// daemon's own diagnostics, and an unbounded daily-rolled ndjson dir
    /// is the L1 disk-fill risk — the same rationale that pins the file
    /// layer to `info`. Must be ≥ 1 (`validate()` hard-rejects 0 — it
    /// would reap every log file, including today's active one).
    #[serde(default = "ServerSection::default_log_retention_days")]
    pub log_retention_days: u32,

    /// PF-R1 — concurrency cap for federated (`scope=all`) read handlers'
    /// per-corpus fan-out (invariant #28's `routes::buffered_join`).
    /// Default 8 (matches the pre-existing hardcoded `routes::FANOUT_CAP`
    /// kb-server ships with — see docs/configuration.md). Bounds the
    /// `spawn_blocking` pool + embedder IPC pressure a single scope=all
    /// request puts on the daemon; raising it trades that headroom for
    /// lower fan-out latency on many-kb fleets. `0` is accepted (the
    /// consumer clamps to at least 1 — see `buffered_join`), never a
    /// panic or unbounded concurrency.
    #[serde(default = "ServerSection::default_fanout_cap")]
    pub fanout_cap: usize,

    /// Count the requests per day, registered route and kind of caller, in
    /// `<state>/usage-counts/`. On by default. The counts stay on this
    /// machine: nothing sends them anywhere.
    #[serde(default = "ServerSection::default_usage_counts")]
    pub usage_counts: bool,

    /// How the hits of a search are put in order (`GET /api/search`). Never
    /// touches agent-memory recall or the search in conversations.
    #[serde(default)]
    pub search_ranking: SearchRanking,
}

/// `[server] search_ranking`. Neither value needs a new index.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SearchRanking {
    /// All corpora in one list; in a question meaning counts three times as
    /// much as words; common words lift no title (`fusion::one_list`).
    #[default]
    OneList,
    /// The order before 2026-12: each corpus makes its own list, the lists are
    /// put together by place.
    PerCorpus,
}

/// Per-route rate-limit overrides. Each field overrides the v0.4
/// default of 60 req/min/token; `None` keeps the default.
///
/// The `history` family (open/scroll/search) has a HIGHER default
/// because scroll updates are debounced to 1/s in the SPA — under
/// active reading we expect ~60-180/min legitimately, and the
/// limiter exists to bound an adversarial / buggy client, not throttle
/// real use. Deep-review M7 added the gate; pre-M7 these routes were
/// unrate-limited and a runaway tab could fan out hundreds of QPS into
/// sqlite writes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RateLimitSection {
    pub search: Option<u32>,
    pub atlas_recompute: Option<u32>,
    pub review_post: Option<u32>,
    /// Per-token cap for `/api/kb/{kb}/history/{open,scroll,search}`.
    /// Defaults to 600/min (~10/s) — well above legitimate use.
    pub history_post: Option<u32>,
}

impl RateLimitSection {
    pub const DEFAULT_PER_MIN: u32 = 60;
    pub const DEFAULT_HISTORY_PER_MIN: u32 = 600;
    /// R5 — the review family fans one logical edit into several
    /// fine-grained requests (add + reply + resolve + edit are now
    /// separate calls, not one whole-document POST). A burst of
    /// annotations on a non-loopback (token-authed) daemon would 429
    /// under the shared 60/min cap, so the review family gets a higher
    /// default. Loopback (local CLI/SPA) bypasses rate-limiting entirely.
    pub const DEFAULT_REVIEW_PER_MIN: u32 = 240;

    pub fn search_per_min(&self) -> u32 {
        self.search.unwrap_or(Self::DEFAULT_PER_MIN)
    }

    pub fn atlas_per_min(&self) -> u32 {
        self.atlas_recompute.unwrap_or(Self::DEFAULT_PER_MIN)
    }

    pub fn review_per_min(&self) -> u32 {
        self.review_post.unwrap_or(Self::DEFAULT_REVIEW_PER_MIN)
    }

    pub fn history_per_min(&self) -> u32 {
        self.history_post.unwrap_or(Self::DEFAULT_HISTORY_PER_MIN)
    }
}

/// Y-track — comment attachment limits (`[server.attachments]`). Each
/// `None` field falls back to the built-in default in `crate::attachments`.
/// The allowed content types are a fixed allowlist in v1 (raster images +
/// PDF + UTF-8 text), not operator-configurable — see `attachments::sniff_allowed`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AttachmentsSection {
    /// Max bytes for a single uploaded attachment. Default 10 MiB.
    pub max_file_bytes: Option<u64>,
    /// Max attachments adopted onto one comment or reply. Default 20.
    pub max_per_comment: Option<usize>,
    /// Hours a staged-but-never-adopted blob survives before GC. Default 24.
    pub gc_grace_hours: Option<i64>,
}

impl AttachmentsSection {
    pub fn max_file_bytes(&self) -> u64 {
        self.max_file_bytes
            .unwrap_or(crate::attachments::DEFAULT_MAX_FILE_BYTES)
    }

    pub fn max_per_comment(&self) -> usize {
        self.max_per_comment
            .unwrap_or(crate::attachments::DEFAULT_MAX_PER_COMMENT)
    }

    pub fn gc_grace_hours(&self) -> i64 {
        self.gc_grace_hours
            .unwrap_or(crate::attachments::DEFAULT_GC_GRACE_HOURS)
    }
}

/// U1 (v0.25 quick capture) — `[server.capture]` upload limits + the Web
/// Share Target destination kb.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CaptureSection {
    /// Max bytes for a SINGLE captured file. Default 10 MiB (same default
    /// as `[server.attachments]`, a distinct knob — captures and comment
    /// attachments are unrelated upload surfaces).
    pub max_file_bytes: Option<u64>,
    /// U2 follow-up — max COMBINED bytes for one capture request (the
    /// endpoint accepts a multi-file batch, so this is a distinct budget
    /// from `max_file_bytes`, which bounds only one file within the
    /// batch). Default 64 MiB. Sets the `DefaultBodyLimit` on both capture
    /// routes (`router.rs`) — `max(max_request_bytes, max_file_bytes +
    /// slack)`, so a generous `max_file_bytes` still widens the request
    /// cap even if this key is left at its default.
    pub max_request_bytes: Option<u64>,
    /// Destination kb for the Web Share Target route (`POST /capture`,
    /// U2), which carries no `{kb}` path segment. `None` → the daemon's
    /// first configured kb (`KbConfig.kb`'s first `BTreeMap` entry, i.e.
    /// lexicographically-first name — deterministic without this key set).
    pub default_kb: Option<String>,
    /// The corpus of the desk: where `kb desk offer`, `ls`, `update` and
    /// `wait` go when no `--kb` is given. `None` = not chosen, and nothing
    /// chooses in its place: with several corpora those verbs then ask for
    /// `--kb`. Read it through [`KbConfig::desk_kb`].
    #[serde(default)]
    pub desk_kb: Option<String>,
}

impl CaptureSection {
    pub fn max_file_bytes(&self) -> u64 {
        self.max_file_bytes
            .unwrap_or(crate::capture::DEFAULT_MAX_FILE_BYTES)
    }

    pub fn max_request_bytes(&self) -> u64 {
        self.max_request_bytes
            .unwrap_or(crate::capture::DEFAULT_MAX_REQUEST_BYTES)
    }
}

impl Default for ServerSection {
    fn default() -> Self {
        Self {
            addr: Self::default_addr(),
            mdns: false,
            rate_limit: None,
            artifact_host_suffix: Self::default_artifact_host_suffix(),
            parent_origin: Self::default_parent_origin(),
            trusted_proxies: Vec::new(),
            hostnames: Vec::new(),
            attachments: None,
            capture: None,
            metrics: false,
            log_retention_days: Self::default_log_retention_days(),
            fanout_cap: Self::default_fanout_cap(),
            usage_counts: Self::default_usage_counts(),
            search_ranking: SearchRanking::default(),
        }
    }
}

impl ServerSection {
    fn default_addr() -> String {
        "127.0.0.1:4000".to_string()
    }

    /// L2 — two weeks of daily ndjson files. Enough to debug "it was slow
    /// last Tuesday" without letting the log dir grow forever.
    fn default_log_retention_days() -> u32 {
        14
    }

    /// PF-R1 — mirrors kb-server's pre-existing hardcoded `routes::FANOUT_CAP`
    /// so an absent/default config is byte-identical to today's behaviour.
    fn default_fanout_cap() -> usize {
        8
    }

    fn default_usage_counts() -> bool {
        true
    }

    fn default_artifact_host_suffix() -> String {
        ".artifacts.localhost".to_string()
    }

    fn default_parent_origin() -> String {
        Self::DEFAULT_PARENT_ORIGIN.to_string()
    }

    /// The `parent_origin` default. Exposed so kb-server can recognise
    /// it as the "not configured for production" sentinel — see the
    /// `postmessage_target` / `artifact_csp_header` helpers in
    /// `routes/artifact.rs`. The dev SPA reaches the daemon from
    /// either `localhost:4000` or `127.0.0.1:4000`; treating either
    /// of those as a strict postMessage target would silently drop
    /// messages whenever the user happened to be at the other.
    pub const DEFAULT_PARENT_ORIGIN: &'static str = "http://localhost:4000";
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UiSection {
    /// Theme: `paper` or `ink`.
    pub theme: Option<String>,
    /// Accent identifier from a fixed palette.
    pub accent: Option<String>,
    /// Density: `compact`, `normal`, `spacious`.
    pub density: Option<String>,
    /// kbc-theme/1 palette family id (`[a-z0-9-]{1,40}`), e.g. `kb-classic`.
    /// Set by the SPA's theme picker via `PATCH /api/settings`; read by the
    /// sibling kb-code daemon (`GET /api/kb/ui` relay) so its SPA can follow
    /// kb's family until the user picks one there. Unknown ids are ignored
    /// by the client, never rejected here.
    #[serde(default)]
    pub theme_family: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbSection {
    /// Source folder watched by this kb.
    pub path: PathBuf,

    /// Glob patterns to skip during indexing (e.g. `.git`, `*.tmp`).
    #[serde(default)]
    pub skip_patterns: Vec<String>,

    /// Per-kb UI overrides.
    #[serde(default)]
    pub ui: UiSection,

    /// Embedding model name (per topic 02 §Decisions). Must match a
    /// `kb_core::embed::SUPPORTED_MODELS` entry. If `None`, this kb has no
    /// embedder — indexer skips the embed step (Doc.embedding stays null),
    /// and `/api/search?mode=hybrid|semantic` returns 400.
    pub embedding_model: Option<String>,

    /// SQ4 — optional cross-encoder reranker name (must match a
    /// `kb_core::embed::SUPPORTED_RERANKERS` entry). When set, the daemon
    /// loads the reranker in-process and re-orders the fused top-N of
    /// hybrid/semantic search results. Opt-in per kb (the model is ~1 GB);
    /// `None` = no reranking. Failure to load is non-fatal — the daemon
    /// logs and search continues unranked-by-cross-encoder.
    #[serde(default)]
    pub reranker_model: Option<String>,

    /// SQ5 — opt-in passage/chunk embeddings. When true, the indexer also
    /// embeds each document's passages into a sibling `artifact_chunks`
    /// table and semantic/hybrid search vector-queries the chunks (fixing
    /// the 512-token whole-body truncation for long artifacts). Off by
    /// default — the extra embeds multiply reindex cost; enable per kb and
    /// run `kb reindex` to populate the chunk table.
    #[serde(default)]
    pub chunked_embeddings: bool,

    /// GS-track — opt-in graph-degree ranking signal. When set, hybrid
    /// search adds a small additive post-fusion boost per hit:
    /// `weight/60 × sqrt(in_degree)/sqrt(max_in_degree)` over the kb's
    /// `edges` table (the same in-degree behind the backlinks chip).
    /// Query-time only — flipping it needs no reindex. Bench-gated: the
    /// ship rule is "no regression on `kb bench`, or it stays off";
    /// `None` (the default) = off. Sane weights are (0, 4]; values
    /// outside warn at validate time and still apply verbatim.
    #[serde(default)]
    pub graph_boost: Option<f32>,

    /// v0.3 G3 — outbound scrubbing rules applied when an artifact's
    /// HTML leaves the daemon for a non-loopback origin (e.g. when
    /// proxied to an outside reviewer or pasted into an external
    /// service). Loopback requests skip the layer entirely. `None`
    /// means "no scrubbing" (the v0.0.1 behavior).
    #[serde(default)]
    pub outbound: Option<OutboundSection>,

    /// v0.5 P2 — per-kb atlas overrides. `None` keeps the v0.3
    /// defaults (UMAP layout, √n cluster count). Set k explicitly
    /// to surface a fixed cluster count in the SPA legend; pick
    /// "pca" when the corpus's UMAP layout collapses (rare, but
    /// the fallback is useful as an explicit override).
    #[serde(default)]
    pub atlas: Option<AtlasSection>,

    /// v0.7 N1 — named HTML templates resolvable by `kb new --template
    /// <name>`. Keys are short names (e.g. "idea", "fix"); values are
    /// paths to template files on disk. Path resolution is verbatim —
    /// relative paths are interpreted against the current working
    /// directory at `kb new` invocation, so prefer absolute paths.
    /// Templates contain `{{title}}` / `{{date}}` / `{{slug}}` / `{{key}}`
    /// placeholders; see `kb new --help` for the substitution rules.
    #[serde(default)]
    pub templates: BTreeMap<String, PathBuf>,

    /// v0.9 M2 — marks this corpus as an agent-memory corpus and sets
    /// its scope: `"global"` (cross-project memories) or `"project"`
    /// (this-project memories). `None` → an ordinary artifact corpus.
    /// Read by `GET /api/memory/recall` to resolve the fan-out set.
    #[serde(default)]
    pub memory_scope: Option<String>,

    /// ux-01 — git main-checkout basenames that resolve to THIS corpus
    /// instead of a derived `memory-<basename>`. Empty (the default, so an
    /// existing `kb.toml` with no key still parses) means no aliases. A
    /// basename listed here maps to this kb's name on both the recall read
    /// ladder and the memory write ladder.
    #[serde(default)]
    pub project_slugs: Vec<String>,

    /// R0-opt-in — per-kb default for `GET /api/search`'s `category` filter
    /// (`routes/search.rs` `Filters::keep`). Sessions are hidden from search
    /// unless the caller explicitly asks for them
    /// (`?category=memory-session`); that's correct for `scope=all`
    /// (federated search must not get polluted with transcript noise) but
    /// bad UX once a user has directly scoped to this kb. Set this to
    /// `"memory-session"` on a sessions corpus and a `?category`-less
    /// `scope=one` request against it defaults to that category, so
    /// transcripts are searchable without typing it every time. `None` →
    /// no default (today's behavior). Applies ONLY to the single-kb search
    /// path; `scope=all` never resolves or applies it (R0 stays
    /// default-exclude there).
    #[serde(default)]
    pub default_search_category: Option<String>,

    /// DCB — base URL of the kb-code daemon that indexes the repos this
    /// corpus's docs cite (e.g. `https://kbc.example.com`, or
    /// `http://127.0.0.1:4747` for a colocated local dev daemon). kb NEVER
    /// opens an HTTP client to it (invariant #2/#4 — one live call
    /// direction, kb-code→kb): this value is INERT config, surfaced on
    /// `GET /api/kbs` so the SPA's Code section knows where to send the
    /// browser's own fetch. `None` ⇒ the Code section renders extracted
    /// refs as inert rows with "not linked to a code repo" — never an
    /// error, never a blocked tab.
    ///
    /// Field shape copied from `ProjectSection::code_url`.
    /// `ProjectSection::code_repo` is DELIBERATELY NOT carried over here: a
    /// singular repo name fights the multi-checkout design — the repo LIST
    /// comes from kb-code's own scorecard, picked at read time by a human.
    /// The ONE sanctioned pin is [`KbSection::code_repos`] below: an
    /// operator-DECLARED table, a claim and never a trust class.
    #[serde(default)]
    pub code_url: Option<String>,

    /// CONVREADER — operator-declared map from an ABSOLUTE repo root as it
    /// appears in captured session paths to the kb-code repo name, e.g.
    /// `code_repos = { "/work/example" = "example" }`. Used only by the
    /// SPA's Conversation view to open a file or commit chip in the kb-code
    /// reader (`code_url` + `/r/<repo>/<path>`), and by a terminal's Changes
    /// tab for a branch. Copies (git worktrees) of a root need no entry. INERT like `code_url`: kb
    /// makes no call to kb-code, persists nothing and mints no trust class
    /// (invariant #2) — the reader validates the path itself on open. Keys
    /// are normalised absolute paths (no trailing slash, no `//`, no `.`/`..`
    /// segment); names match `[A-Za-z0-9][A-Za-z0-9._-]*`. `validate`
    /// HARD-rejects a bad entry. Empty = omitted on the wire and on save.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub code_repos: BTreeMap<String, String>,

    /// v0.13 — per-kb decay-policy override. Accepts `"strict"` /
    /// `"balanced"` / `"loose"`; anything else logs a warn and falls
    /// back to the daemon-wide default. Only meaningful on a memory
    /// corpus; ignored on regular kbs (the recall route only consults
    /// it for in-scope memory corpora). `None` → use the daemon cell
    /// from `<state>/memory-policy.json`.
    #[serde(default)]
    pub decay_policy: Option<String>,

    /// Track V — per-kb source for the artifact Versions/Diff timeline:
    /// `"auto"` (default) / `"git"` / `"index"` / `"both"` / `"off"`.
    /// `auto` uses git history when the file is tracked and falls back to
    /// kb index snapshots otherwise; `both` unions them; `git`/`index`
    /// force one source; `off` disables the feature for this kb. Unknown
    /// values warn at validate time and the daemon falls back to `auto`.
    /// `None` → `auto`. Resolved to `kb_core::vcs::VersionsMode` at boot
    /// and memoised on `KbContext`.
    #[serde(default)]
    pub versions: Option<String>,

    /// GITX — explicit git binding for a corpus whose mount hides its repo
    /// (a bind-mounted SUBDIRECTORY of a repo has no `.git` above it).
    /// A directory that CONTAINS the repo's `.git` (mount the repo's `.git`
    /// read-only at `<git_dir>/.git`, outside every corpus path). When set it
    /// replaces the ancestor walk; absent = the walk, byte-identical.
    /// Stored paths, ids and source slugs never change.
    #[serde(default)]
    pub git_dir: Option<PathBuf>,

    /// GITX — where the corpus sits inside the `git_dir` repo, e.g.
    /// `docs/research` (relative, no `..`, no leading `/`). Absent with a
    /// `git_dir` = the corpus is the repo root. Invalid, or set without
    /// `git_dir`, is a hard validation error.
    #[serde(default)]
    pub git_prefix: Option<String>,

    /// RP-track — per-kb reading-progress capture toggle. Default ON
    /// (`None` → true). When false, `POST …/history/reading` no-ops (204)
    /// so nothing per-section is stored; scroll-resume + the TOC mini-spy
    /// are unaffected (they predate this and aren't gated). `kb history
    /// purge` clears any captured rows.
    #[serde(default)]
    pub reading_progress: Option<bool>,

    /// GC-D1 — spike: opt-in typo tolerance for this kb's keyword (BM25)
    /// search arm. See `SearchSection`. Off by default — a bare `[kb.*]`
    /// (or one with an empty `[kb.*.search]`) behaves exactly as before.
    #[serde(default)]
    pub search: SearchSection,

    /// X1 (v0.24) — per-kb indexable-extension override: a TOML table of bare
    /// extension → parse-pipeline name (`"html"` / `"markdown"`). `None` (the
    /// default) inherits the daemon-wide `[indexer] indexable_extensions`,
    /// else the built-in default set. When set, it REPLACES (does not merge
    /// with) the inherited map for this kb — so a kb that maps only
    /// `txt = "markdown"` indexes `.txt` and nothing else. Resolved by
    /// [`KbConfig::resolved_extension_map`]; `validate` HARD-rejects unknown
    /// pipeline names / empty|dotted keys. See [`crate::extmap`].
    #[serde(default)]
    pub indexable_extensions: Option<BTreeMap<String, String>>,

    /// PF-I1 — per-kb override of the daemon-wide `[indexer] reconcile_secs`
    /// periodic-reconciliation interval (see `IndexerSection::reconcile_secs`
    /// for what the pass does — same semantics apply here: `Some(0)` disables
    /// the background walk for JUST this kb, and the explicit
    /// `POST /api/kb/{kb}/reindex` endpoint still works regardless). `None`
    /// (the default) inherits the daemon-wide value. Resolved by
    /// [`IndexerSection::resolved_reconcile_secs_for`], where the
    /// `KB_RECONCILE_SECS` env var STILL trumps everything — including this
    /// per-kb override — since it's the daemon-wide test/container escape
    /// hatch and a per-kb knob must never weaken it. The periodic
    /// auto-compact ticker (kb-server's `compact_check_interval_secs`) is
    /// ALSO spawned per kb and follows this same resolved value for free.
    #[serde(default)]
    pub reconcile_secs: Option<u64>,

    /// U1 (v0.25 quick capture) — per-kb subfolder captures land in,
    /// relative to `path`. `None` → [`crate::capture::DEFAULT_CAPTURE_DIR`]
    /// (`"capture"`). Resolved by [`KbSection::resolved_capture_dir`].
    #[serde(default)]
    pub capture_dir: Option<String>,

    /// W2.9 — per-kb override of the resurfacing queue's scoring weights
    /// (`kb_core::resurface::ResurfaceWeights`). `None` (or any absent
    /// field within) keeps the shipped defaults. Tuning-only — like
    /// `graph_boost`, a nonsensical value warns at `validate()` time and
    /// boot still applies the shipped default for that ONE field (never
    /// fails to boot). Resolved by
    /// [`crate::resurface::ResurfaceWeights::from_section`] and cached on
    /// `KbContext` at daemon bring-up.
    #[serde(default)]
    pub resurface: Option<ResurfaceSection>,

    /// CT-F5 — per-kb corpus-health SLO targets. Its own section (the
    /// `[kb.<name>.atlas]`/`[kb.<name>.search]`/`[kb.<name>.resurface]`
    /// precedent) rather than four loose `KbSection` fields, because the four
    /// keys are one concept and a future indicator belongs beside them.
    ///
    /// EVERY key is optional and the whole section is optional: a kb with no
    /// `[slo]` still gets a full four-indicator report from
    /// `GET /api/kb/{kb}/slo` — every indicator MEASURED, every status
    /// `unknown` for want of a target. Configuring a target adds a verdict; it
    /// never adds an indicator, and it never changes behaviour anywhere
    /// (surfaced, never enforced — see [`crate::slo`]).
    #[serde(default)]
    pub slo: Option<SloSection>,

    /// Item 20 — dated-slug regexes for the lookup ticket arm
    /// (`GET /api/kb/{kb}/lookup`). Empty (the default, so a `kb.toml`
    /// with no key still parses) means that arm does not run and lookup
    /// is unchanged. A non-empty list also enables bare-digit and
    /// `#`+digit tokens. Each entry is a regex, compiled once; an invalid
    /// pattern is ignored (warn here, never a route 500).
    #[serde(default)]
    pub id_patterns: Vec<String>,
}

/// CT-F5 — `[kb.<name>.slo]`: the four operator-seeded corpus-health targets.
///
/// Each key is named EXACTLY for its indicator
/// ([`crate::slo::SloKey::as_str`]) — the config key, the JSON `key`, the
/// `slo_snapshots.indicator` value and the CLI column header are one string,
/// so there is never a translation table between "what I configured" and
/// "what the report calls it". The DIRECTION each target reads (minimum vs
/// maximum) is a property of the indicator, not of the config, and lives on
/// [`crate::slo::SloKey::direction`]; it is documented per field below and in
/// `docs/configuration.md`.
///
/// Nonsensical values (a negative count, a percentage outside 0..=100) warn
/// at `validate()` time and are still applied VERBATIM — the `graph_boost`
/// precedent. A target is an operator's claim about their own corpus; kb
/// reports against it rather than second-guessing it, and an out-of-range
/// target that pins an indicator permanently to `warn` (or permanently to
/// `ok`) is a self-correcting mistake, never a boot failure.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct SloSection {
    /// MINIMUM acceptable percentage of extracted code-ref hints that carry a
    /// local-tree path shape. `None` = measured, unjudged.
    #[serde(default)]
    pub coderef_resolution_pct: Option<f64>,

    /// MAXIMUM acceptable number of docs whose `kb_session` resolves to no
    /// `sessions` row anywhere on this daemon. `None` = measured, unjudged.
    #[serde(default)]
    pub orphan_kb_sessions: Option<f64>,

    /// MAXIMUM acceptable percentage of injected recall hits that parsed via
    /// neither the `kb-recall/1` marker nor the free-text fallback. `None` =
    /// measured, unjudged.
    #[serde(default)]
    pub ledger_parse_failure_pct: Option<f64>,

    /// MAXIMUM acceptable hours between now and the newest captured session's
    /// `started_at`. `None` = measured, unjudged.
    #[serde(default)]
    pub capture_freshness_hours: Option<f64>,

    /// MINIMUM acceptable percentage of served memory injections that landed
    /// in a capture (`recall_coverage_pct`). `None` = measured, unjudged.
    #[serde(default)]
    pub recall_coverage_pct: Option<f64>,

    /// Trailing window, in days, the `recall_coverage_pct` indicator is
    /// measured over. A WINDOW, not a target: it is not part of
    /// [`crate::slo::SloTargets`]. Absent = 7. Out-of-range values (below 1 or
    /// above 365) warn at `validate()` and are clamped by
    /// [`SloSection::recall_window_days`]; never a boot failure.
    #[serde(default)]
    pub recall_coverage_window_days: Option<i64>,
}

impl SloSection {
    /// The effective recall-coverage window in days (absent = 7, clamped).
    pub fn recall_window_days(&self) -> u32 {
        crate::slo::clamp_recall_coverage_days(self.recall_coverage_window_days)
    }

    /// Project onto the pure [`crate::slo::SloTargets`] the indicator
    /// computation takes. A straight field copy — the two types are kept
    /// separate so `kb_core::slo` stays free of any config/serde dependency
    /// and every indicator test can build targets without a TOML round-trip.
    pub fn targets(&self) -> crate::slo::SloTargets {
        crate::slo::SloTargets {
            coderef_resolution_pct: self.coderef_resolution_pct,
            orphan_kb_sessions: self.orphan_kb_sessions,
            ledger_parse_failure_pct: self.ledger_parse_failure_pct,
            capture_freshness_hours: self.capture_freshness_hours,
            recall_coverage_pct: self.recall_coverage_pct,
        }
    }
}

/// GC-D1 — `[kb.<name>.search]`: query-time keyword-search knobs. Currently
/// one field; structured as its own section (mirroring `[kb.<name>.atlas]`/
/// `[kb.<name>.outbound]`) so future search-tuning knobs land here without
/// another schema break.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchSection {
    /// When `true`, the BM25 arm (`mode=keyword`, and the keyword half of
    /// `mode=hybrid`) matches terms through lance's native fuzzy full-text
    /// query (`FullTextSearchQuery::new_fuzzy`, max edit distance 1 — a
    /// Levenshtein automaton over the FTS index's own term dictionary, not
    /// a hand-rolled one) instead of the exact-match query. `false` (the
    /// default) is byte-identical to the pre-GC-D1 query — deterministic
    /// tie order (root invariant #1/GC-B1) is unaffected either way.
    /// Bench findings: `docs/research/typo-tolerance-spike-2026-07.html`.
    #[serde(default)]
    pub typo_tolerance: bool,
}

impl KbSection {
    /// Resolved reading-progress capture flag (default ON when unset).
    pub fn reading_progress_enabled(&self) -> bool {
        self.reading_progress.unwrap_or(true)
    }

    /// U1 — resolved capture subfolder (default `"capture"`).
    pub fn resolved_capture_dir(&self) -> &str {
        self.capture_dir
            .as_deref()
            .unwrap_or(crate::capture::DEFAULT_CAPTURE_DIR)
    }
}

/// Per-kb atlas overrides. Both fields optional — leaving either
/// `None` falls back to the v0.3 defaults.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AtlasSection {
    /// Override the √n cluster count (clamped to [1, MAX_CLUSTERS]).
    pub k: Option<usize>,
    /// `"umap"` (default) or `"pca"`. Unknown values fall back to
    /// `"umap"` with a warn log at boot time.
    pub layout: Option<String>,
}

/// W2.9 — `[kb.<name>.resurface]`: per-kb override of the resurfacing
/// queue's scoring weights. All five fields independently optional
/// (mirroring `AtlasSection`) — an absent field keeps the shipped
/// default for THAT knob alone. See `kb_core::resurface::ResurfaceWeights`
/// for the semantics of each field and `ResurfaceWeights::from_section`
/// for the warn+fallback resolution.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ResurfaceSection {
    /// Weight of the open-comments term. Default `0.6`.
    pub comment_weight: Option<f32>,
    /// Weight of the unfinished-read term. Default `0.4`.
    pub read_weight: Option<f32>,
    /// Open-comment count where the comment term saturates at 1.0.
    /// Default `4`.
    pub comment_saturation: Option<u32>,
    /// Half-life (days) of the unfinished-read term's decay. Default
    /// `45.0`.
    pub read_halflife_days: Option<f32>,
    /// Items scoring below this are dropped entirely. Default `0.05`.
    pub score_floor: Option<f32>,
}

/// Per-kb outbound scrubbing config. Both knobs are independently
/// optional — a kb can drop just the kb-prompt without any regex
/// rules, or vice versa.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OutboundSection {
    /// When `true`, the artifact serve middleware drops any
    /// `<template id="kb-prompt">` element (the prompt-leak guard
    /// from topic 02 §Decisions). Off by default — local development
    /// usually wants the prompt visible in DevTools.
    #[serde(default)]
    pub strip_kb_prompt: bool,

    /// Regex-based redactions applied in order. Each rule's pattern
    /// is searched and replaced (across the full body, not per line)
    /// before the response is sent. Compiled lazily + cached on
    /// first request per kb.
    #[serde(default)]
    pub redactions: Vec<RegexRule>,
}

/// A single redaction rule. The pattern is parsed by the `regex`
/// crate; an invalid pattern silently no-ops + logs at warn level.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegexRule {
    pub pattern: String,
    pub replacement: String,
}

/// `kb share` publishing config. Both hosts are independently optional;
/// `live_origin` backs `--links absolute` permalink rewrites. The share
/// engine runs inside the daemon, so the secrets named here are read from
/// the *daemon's* environment (injected at launch via pass), not the CLI.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ShareSection {
    /// Cloudflare Pages + Access (gated shares). `None` → `kb share
    /// --host cloudflare-pages` errors with a setup hint.
    #[serde(default)]
    pub cloudflare: Option<CloudflareShareConfig>,

    /// GitHub Pages (public shares). `None` → `kb share --host
    /// github-pages` errors with a setup hint.
    #[serde(default)]
    pub github: Option<GithubShareConfig>,

    /// Live kb origin (e.g. `https://kb.example.com`) used to rewrite
    /// out-of-share cross-artifact links to permalinks under
    /// `--links absolute`. Required only when that mode is used.
    #[serde(default)]
    pub live_origin: Option<String>,
}

/// Cloudflare account + token-source for Pages Direct Upload + Access.
/// The API token is NOT stored here — `api_token_env` names the
/// environment variable the daemon reads it from at share time (never
/// inlined in kb.toml; kb has no `pass://` resolver, by design).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudflareShareConfig {
    /// Cloudflare account id — every API path is `/accounts/{id}/…`.
    pub account_id: String,
    /// Zero-Trust team domain `<team>.cloudflareaccess.com` — the login
    /// origin for gated shares.
    pub team_domain: String,
    /// Pre-registered Google identity-provider UUID (`--gate google`).
    #[serde(default)]
    pub google_idp: Option<String>,
    /// Pre-registered GitHub identity-provider UUID (`--gate github`).
    #[serde(default)]
    pub github_idp: Option<String>,
    /// Env var holding the API token. Default `KB_CF_API_TOKEN`.
    #[serde(default = "default_cf_token_env")]
    pub api_token_env: String,
}

fn default_cf_token_env() -> String {
    "KB_CF_API_TOKEN".to_string()
}

impl CloudflareShareConfig {
    /// Read the Cloudflare API token from the configured env var.
    pub fn api_token(&self) -> Result<String> {
        read_secret_env(&self.api_token_env, "Cloudflare API token")
    }
}

/// GitHub account + token-source for the public Pages lane.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GithubShareConfig {
    /// Owner (user or org) under which share repos are created.
    pub owner: String,
    /// Env var holding the token. Default `KB_GH_TOKEN`.
    #[serde(default = "default_gh_token_env")]
    pub token_env: String,
}

fn default_gh_token_env() -> String {
    "KB_GH_TOKEN".to_string()
}

impl GithubShareConfig {
    /// Read the GitHub token from the configured env var.
    pub fn token(&self) -> Result<String> {
        read_secret_env(&self.token_env, "GitHub token")
    }
}

/// Read a secret from the named environment variable. kb does NOT
/// resolve `pass://` references itself (its precedent is env-only): the
/// daemon's launcher injects the value (the compose `environment:` from
/// `~/deploy/.env`, or systemd `EnvironmentFile=`), itself populated
/// from Pass out-of-band. The error points the operator there.
pub fn read_secret_env(var: &str, what: &str) -> Result<String> {
    match std::env::var(var) {
        Ok(v) if !v.trim().is_empty() => Ok(v),
        _ => Err(crate::Error::Config(format!(
            "{what} not found: set ${var} in the daemon's environment \
             (inject it at launch via pass — e.g. the compose `environment:` \
             from ~/deploy/.env, or systemd EnvironmentFile=)"
        ))),
    }
}

/// X1 — `[webhooks]` reactive event-bridge config. One daemon-wide task
/// subscribes to the event firehose and POSTs every envelope whose `type`
/// is in `types` to `url`. Deliberately a single endpoint + an explicit
/// allowlist (never "all events") so a misconfig can't fan the whole
/// firehose at an unsuspecting URL. The bridge is fire-and-forget and
/// eventually-consistent — a slow endpoint gets dropped events
/// (`broadcast` lag), never daemon backpressure (the bounded-bus
/// invariant). Outbound targets are SSRF-gated by
/// [`crate::webhook_url::prepare_webhook_dial`] (loopback + public OK;
/// RFC1918/ULA need `allow_private`; link-local/metadata always denied).
/// See `docs/extending.md`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebhooksSection {
    /// Destination URL. Must be `http://` or `https://`. Empty disables
    /// the bridge (no task spawned).
    pub url: String,

    /// Event-type allowlist — exact match on the envelope `type`
    /// (`artifact.indexed`, `comment.added`, `session.captured`, …).
    /// Empty forwards nothing (the bridge stays idle).
    #[serde(default)]
    pub types: Vec<String>,

    /// Per-request timeout in milliseconds. `None` → 5000. The await is
    /// bounded by this so one hung endpoint can't wedge the subscriber.
    #[serde(default)]
    pub timeout_ms: Option<u64>,

    /// When `false` (default), only loopback + public unicast. When
    /// `true`, also RFC1918 + ULA. Link-local / cloud metadata always
    /// refused. Set only for intentional LAN receivers.
    #[serde(default)]
    pub allow_private: bool,
}

/// Severity of a config validation issue. `Hard` blocks a write — the
/// config would fail to boot or behave dangerously (an unbindable addr,
/// an uncompilable redaction regex). `Warn` is advisory: the daemon
/// already tolerates it at boot by falling back (an unknown model name,
/// a not-yet-created kb dir), so the write proceeds but the editor
/// surfaces the note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Hard,
    Warn,
}

/// A single config validation finding. `pointer` is a JSON-pointer-style
/// path into the config (`/server/addr`, `/kb/canon/atlas/layout`) so the
/// web editor can map the issue back to the offending field; the
/// `PUT /api/config` handler echoes these in its problem+json body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationIssue {
    pub pointer: String,
    pub message: String,
    pub severity: Severity,
}

impl ValidationIssue {
    fn hard(pointer: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            pointer: pointer.into(),
            message: message.into(),
            severity: Severity::Hard,
        }
    }
    fn warn(pointer: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            pointer: pointer.into(),
            message: message.into(),
            severity: Severity::Warn,
        }
    }
    pub fn is_hard(&self) -> bool {
        self.severity == Severity::Hard
    }
}

impl KbConfig {
    /// Read and parse a `kb.toml` from disk.
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)?;
        Self::from_toml_str(&raw)
    }

    /// Parse from a TOML string. (Named `from_toml_str` to sidestep the
    /// `FromStr` trait method-name collision flagged by clippy.)
    pub fn from_toml_str(s: &str) -> Result<Self> {
        let mut cfg: Self = toml::from_str(s)?;
        // MI-W5.R — deprecated `[memory] scoring_v2` alias, applied once at
        // parse time so every caller (boot, `save_preserving`'s reload, the
        // web config editor) sees it without re-checking.
        cfg.memory.apply_deprecated_alias();
        if let (Some(v), None) = (cfg.memory.min_similarity, cfg.memory.match_floor()) {
            tracing::warn!(
                value = v,
                "config: [memory] min_similarity is not between 0 and 1; recall runs without a match floor"
            );
        }
        Ok(cfg)
    }

    /// Serialise to TOML.
    pub fn to_string_pretty(&self) -> Result<String> {
        toml::to_string_pretty(self)
            .map_err(|e| crate::Error::Config(format!("toml serialize: {e}")))
    }

    /// D1 — resolve the embedding-model name for a kb section, walking
    /// the three-layer precedence chain:
    ///
    /// 1. **Per-kb** — `kb_section.embedding_model` wins if set to a name
    ///    that exists in `embed::SUPPORTED_MODELS`.
    /// 2. **Daemon defaults** — `[defaults] embedding_model` wins next if
    ///    set to a known name.
    /// 3. **Registry default** — `embed::default_model()` (currently
    ///    `bge-small-en-v1.5`) is the final fallback so a freshly
    ///    `kb add`-ed kb gets semantic + hybrid search out of the box.
    ///
    /// Unknown names at any layer are skipped (they don't pre-empt later
    /// layers); the daemon also logs a `warn` for an unknown name in
    /// `[defaults]` at boot. Returns `None` only if a future refactor
    /// removes the `default: true` flag from every entry in
    /// `SUPPORTED_MODELS` — defensive, so the daemon falls back to
    /// today's "no embedder" behaviour rather than panicking.
    ///
    /// Tests that need the legacy raw-lookup behaviour (no fallback)
    /// should read `kb_section.embedding_model` directly.
    pub fn resolved_embedding_model<'a>(&'a self, kb_section: &'a KbSection) -> Option<&'a str> {
        if let Some(name) = kb_section.embedding_model.as_deref() {
            if crate::embed::model_info(name).is_some() {
                return Some(name);
            }
        }
        if let Some(name) = self.defaults.embedding_model.as_deref() {
            if crate::embed::model_info(name).is_some() {
                return Some(name);
            }
        }
        if self.defaults.disable_embedder_fallback {
            return None;
        }
        crate::embed::SUPPORTED_MODELS
            .iter()
            .find(|m| m.default)
            .map(|m| m.name)
    }

    /// X1 — resolve the indexable-extension map for a kb section, walking the
    /// same three-layer precedence as [`Self::resolved_embedding_model`]:
    ///
    /// 1. **Per-kb** — `kb_section.indexable_extensions`, if set and every
    ///    entry is valid, wins outright (it REPLACES, not merges).
    /// 2. **Daemon default** — `[indexer] indexable_extensions`, if set and
    ///    valid, is next.
    /// 3. **Built-in default** — [`crate::extmap::ExtensionMap::default`]
    ///    (today's `html`/`htm` → HTML, `md`/`markdown` → Markdown).
    ///
    /// Defensive like the embedding resolver: an INVALID layer (a hand-edited
    /// file that skipped `validate`) is logged + skipped, falling through to
    /// the next — the daemon boots on the built-in default rather than
    /// crashing. `validate` is the write-time gate that turns the same
    /// badness into a hard rejection.
    pub fn resolved_extension_map(&self, kb_section: &KbSection) -> crate::extmap::ExtensionMap {
        for (raw, layer) in [
            (&kb_section.indexable_extensions, "kb"),
            (&self.indexer.indexable_extensions, "[indexer]"),
        ] {
            if let Some(raw) = raw {
                // A present-but-EMPTY table (`[indexer.indexable_extensions]`
                // with every row commented out, or a bare header) parses to
                // `Some(empty)` — distinct from `None`. It must NOT win as an
                // empty map: an empty map is indexable-of-nothing, which the
                // reconcile delete pass reads as "every existing file is
                // de-mapped" and mass-deletes the whole kb's index. Treat it
                // like an invalid layer — warn + fall through to the next
                // (ultimately the built-in default), never returning it.
                // `validate` HARD-rejects the same shape at write time.
                if raw.is_empty() {
                    tracing::warn!(
                        layer,
                        "ignoring empty indexable_extensions table; falling back to the next layer",
                    );
                    continue;
                }
                match crate::extmap::ExtensionMap::from_config(raw) {
                    Ok(m) => return m,
                    Err(e) => tracing::warn!(
                        layer,
                        error = %e,
                        "ignoring invalid indexable_extensions; falling back to the next layer",
                    ),
                }
            }
        }
        crate::extmap::ExtensionMap::default()
    }

    /// Atomically write to disk via tmpfile + rename. Re-renders the
    /// whole file from the struct, so any comments/formatting in an
    /// existing file are lost — `kb add` uses this. The web config
    /// editor uses `save_preserving` instead.
    pub fn save(&self, path: &Path) -> Result<()> {
        let body = self.to_string_pretty()?;
        crate::fsx::write_atomic(path, body.as_bytes())
    }

    /// Like `save`, but preserves comments + key ordering in an existing
    /// file by splicing changed values via `toml_edit` rather than
    /// re-rendering from scratch (root CLAUDE.md invariant #12 — kb
    /// values byte-preserving edits). Falls back to a full
    /// `to_string_pretty` render when the target doesn't exist yet.
    /// Atomic (tmpfile + rename) like `save`.
    pub fn save_preserving(&self, path: &Path) -> Result<()> {
        let body = match std::fs::read_to_string(path) {
            Ok(text) => {
                let mut doc = text.parse::<toml_edit::DocumentMut>().map_err(|e| {
                    crate::Error::Config(format!("parse existing kb.toml for edit: {e}"))
                })?;
                // Diff against the file's CURRENT config so we splice only
                // the fields that actually changed — unchanged lines (and
                // their comments, inline ones included) stay byte-identical,
                // and defaults the operator omitted aren't materialised
                // (no `ui = {}` / `parent_origin = …` cruft on first save).
                let old = Self::from_toml_str(&text).unwrap_or_default();
                let old_doc = toml_edit::ser::to_document(&old)
                    .map_err(|e| crate::Error::Config(format!("toml serialize: {e}")))?;
                let new_doc = toml_edit::ser::to_document(self)
                    .map_err(|e| crate::Error::Config(format!("toml serialize: {e}")))?;
                merge_changes(
                    doc.as_item_mut(),
                    Some(old_doc.as_item()),
                    new_doc.as_item(),
                );
                doc.to_string()
            }
            // Missing (or unreadable) file: nothing to preserve.
            Err(_) => self.to_string_pretty()?,
        };
        crate::fsx::write_atomic(path, body.as_bytes())
    }

    /// Validate a config before it's written + booted. Returns every
    /// issue found — both `Hard` and `Warn`; the caller sets policy. The
    /// `PUT /api/config` handler rejects when any `Hard` issue is present
    /// and echoes the `Warn`s in its 200 body. The only I/O is a
    /// best-effort `is_dir()` existence probe per kb; otherwise pure, so
    /// it's cheap to call from both the HTTP handler and a CLI verb.
    ///
    /// Note: a changed `[daemon] name` is NOT checked here (this fn only
    /// sees the candidate config, not the running daemon's name) — the
    /// HTTP handler enforces "name unchanged vs running" since paths are
    /// pinned for the daemon's lifetime.
    pub fn validate(&self) -> Vec<ValidationIssue> {
        let mut issues = Vec::new();

        // [server] addr must be bindable.
        if !addr_looks_bindable(&self.server.addr) {
            issues.push(ValidationIssue::hard(
                "/server/addr",
                format!(
                    "`{}` is not a bindable address (expected host:port, e.g. 127.0.0.1:4000)",
                    self.server.addr
                ),
            ));
        }

        if let Some(v) = self.memory.min_similarity {
            if self.memory.match_floor().is_none() {
                issues.push(ValidationIssue::hard(
                    "/memory/min_similarity",
                    format!("`{v}` is not a similarity between 0 and 1"),
                ));
            }
        }

        // [server] trusted_proxies must each be an IP literal or a DNS name
        // (boot drops bad entries with a warn; a write API rejects them
        // outright).
        for (i, p) in self.server.trusted_proxies.iter().enumerate() {
            if p.trim().parse::<std::net::IpAddr>().is_err() && !is_valid_proxy_hostname(p.trim()) {
                issues.push(ValidationIssue::hard(
                    format!("/server/trusted_proxies/{i}"),
                    format!("`{p}` is neither an IP address nor a DNS name"),
                ));
            }
        }

        // [server] hostnames must be bare host labels. A scheme, a
        // path, or an embedded space means the operator wrote an
        // ORIGIN or a URL, which this key never accepts — such an
        // entry would silently never match a `Host:` header, so the
        // guard it was written to enable would be off with no error
        // anywhere. Hard, like trusted_proxies above, for the same
        // reason: a bad entry must not pass boot review. A trailing
        // `:port` IS accepted and stripped at resolve time.
        for (i, h) in self.server.hostnames.iter().enumerate() {
            let t = h.trim();
            let bad = t.is_empty()
                || t.contains("://")
                || t.contains('/')
                || t.chars().any(char::is_whitespace);
            if bad {
                issues.push(ValidationIssue::hard(
                    format!("/server/hostnames/{i}"),
                    format!("`{h}` is not a bare host label (no scheme, no path, no spaces; e.g. kb.example.com)"),
                ));
            } else if let Some(why) = hostname_never_matches(t) {
                issues.push(ValidationIssue::hard(
                    format!("/server/hostnames/{i}"),
                    format!("`{h}` can never match a `Host:` header: {why}"),
                ));
            }
        }

        // [identity] — operator + users[].name must already be
        // lowercase-valid (no silent fold); header must be an HTTP token.
        if !crate::identity::username_is_assignable(&self.identity.operator) {
            issues.push(ValidationIssue::hard(
                "/identity/operator",
                format!(
                    "`{}` is not a valid username (expected ^[a-z0-9._@-]{{1,64}}$, \
                     already lowercase — config does not fold; names ending in `@reader` or `@guest` \
                     are reserved for reader and guest links)",
                    self.identity.operator
                ),
            ));
        }
        if !crate::identity::header_name_is_valid(&self.identity.header) {
            issues.push(ValidationIssue::hard(
                "/identity/header",
                format!(
                    "`{}` is not a valid HTTP header token",
                    self.identity.header
                ),
            ));
        }
        for (i, u) in self.identity.users.iter().enumerate() {
            if !crate::identity::username_is_assignable(&u.name) {
                issues.push(ValidationIssue::hard(
                    format!("/identity/users/{i}/name"),
                    format!(
                        "`{}` is not a valid username (expected ^[a-z0-9._@-]{{1,64}}$, \
                         already lowercase — config does not fold; names ending in `@reader` or `@guest` \
                         are reserved for reader and guest links)",
                        u.name
                    ),
                ));
            }
        }

        // [server.rate_limit] caps must be > 0 — a 0/min cap would 429
        // every request to that route family.
        if let Some(rl) = &self.server.rate_limit {
            for (field, val) in [
                ("search", rl.search),
                ("atlas_recompute", rl.atlas_recompute),
                ("review_post", rl.review_post),
                ("history_post", rl.history_post),
            ] {
                if val == Some(0) {
                    issues.push(ValidationIssue::hard(
                        format!("/server/rate_limit/{field}"),
                        "rate-limit cap must be greater than 0 (0 rejects every request)"
                            .to_string(),
                    ));
                }
            }
        }

        // [server.attachments] — a 0 file cap rejects every upload; a 0
        // per-comment cap rejects every adopt; a 0 grace reaps a staged
        // blob before the composer can adopt it.
        if let Some(at) = &self.server.attachments {
            if at.max_file_bytes == Some(0) {
                issues.push(ValidationIssue::hard(
                    "/server/attachments/max_file_bytes",
                    "max_file_bytes must be greater than 0 (0 rejects every upload)".to_string(),
                ));
            }
            if at.max_per_comment == Some(0) {
                issues.push(ValidationIssue::hard(
                    "/server/attachments/max_per_comment",
                    "max_per_comment must be greater than 0 (0 rejects every attachment)"
                        .to_string(),
                ));
            }
            if at.gc_grace_hours == Some(0) {
                issues.push(ValidationIssue::warn(
                    "/server/attachments/gc_grace_hours",
                    "gc_grace_hours = 0 reaps a staged upload before the composer can adopt it"
                        .to_string(),
                ));
            }
        }

        // U1 — [server.capture]: a 0 file cap rejects every upload (hard,
        // same rationale as attachments above); a `default_kb` naming no
        // configured kb would silently 404 every Web Share Target POST
        // (warn — the daemon still boots, since kbs can be added later).
        // U2 follow-up: a 0 request cap rejects every request the same way
        // (hard); a request cap smaller than the file cap can never fit
        // even ONE file plus multipart overhead (warn — surfaces the
        // misconfiguration without refusing to boot).
        if let Some(cap) = &self.server.capture {
            if cap.max_file_bytes == Some(0) {
                issues.push(ValidationIssue::hard(
                    "/server/capture/max_file_bytes",
                    "max_file_bytes must be greater than 0 (0 rejects every upload)".to_string(),
                ));
            }
            if cap.max_request_bytes == Some(0) {
                issues.push(ValidationIssue::hard(
                    "/server/capture/max_request_bytes",
                    "max_request_bytes must be greater than 0 (0 rejects every upload)".to_string(),
                ));
            }
            if cap.max_request_bytes() < cap.max_file_bytes() {
                issues.push(ValidationIssue::warn(
                    "/server/capture/max_request_bytes",
                    format!(
                        "max_request_bytes ({}) is smaller than max_file_bytes ({}) — even a \
                         single file at the per-file cap can never fit in one request",
                        cap.max_request_bytes(),
                        cap.max_file_bytes()
                    ),
                ));
            }
            if let Some(name) = &cap.default_kb {
                let known = KbName::new(name)
                    .map(|n| self.kb.contains_key(&n))
                    .unwrap_or(false);
                if !known {
                    issues.push(ValidationIssue::warn(
                        "/server/capture/default_kb",
                        format!(
                            "`{name}` is not a configured kb; the Web Share Target route falls \
                             back to the first configured kb until this is fixed"
                        ),
                    ));
                }
            }
        }
        for message in self.desk_warnings() {
            issues.push(ValidationIssue::warn("/server/capture/desk_kb", message));
        }

        // [webhooks] — a malformed / SSRF-blocked url is a hard error (the
        // bridge could never POST it safely); an empty url or empty
        // type-list is a warn (the bridge simply doesn't start / forwards
        // nothing).
        if let Some(wh) = &self.webhooks {
            let url = wh.url.trim();
            if url.is_empty() {
                issues.push(ValidationIssue::warn(
                    "/webhooks/url",
                    "webhook url is empty; the event→webhook bridge will not start".to_string(),
                ));
            } else if let Err(msg) = crate::webhook_url::validate_webhook_url(url, wh.allow_private)
            {
                issues.push(ValidationIssue::hard("/webhooks/url", msg));
            }
            if wh.types.is_empty() {
                issues.push(ValidationIssue::warn(
                    "/webhooks/types",
                    "no event types selected; the webhook bridge will forward nothing".to_string(),
                ));
            }
            if wh.timeout_ms == Some(0) {
                issues.push(ValidationIssue::warn(
                    "/webhooks/timeout_ms",
                    "timeout_ms = 0 makes every webhook POST time out immediately".to_string(),
                ));
            }
        }

        // [ebook]: one Folio key without the other sends nothing. A warning,
        // because the daemon runs as well without a Folio.
        if let Some(ebook) = &self.ebook {
            let url = ebook.folio_url.as_deref().map_or("", str::trim);
            let has_token_file = ebook
                .folio_token_file
                .as_deref()
                .is_some_and(|p| !p.as_os_str().is_empty());
            if url.is_empty() {
                if has_token_file {
                    issues.push(ValidationIssue::warn(
                        "/ebook/folio_url",
                        "`folio_token_file` is set without `folio_url`; no book can be sent"
                            .to_string(),
                    ));
                }
            } else {
                if !has_token_file {
                    issues.push(ValidationIssue::warn(
                        "/ebook/folio_token_file",
                        "`folio_url` is set without `folio_token_file`; no book can be sent"
                            .to_string(),
                    ));
                }
                if let Some(problem) = folio_url_problem(url) {
                    issues.push(ValidationIssue::hard(
                        "/ebook/folio_url",
                        format!("folio_url {problem}"),
                    ));
                }
            }
            // A comment belongs to its user, and nobody could edit or delete
            // those of one that does not exist.
            if let Some(name) = ebook.notes_user() {
                let known = name == self.identity.operator
                    || self.identity.users.iter().any(|u| u.name == name);
                if !known {
                    issues.push(ValidationIssue::hard(
                        "/ebook/notes_for",
                        format!(
                            "`{name}` is not a user of kb; use `{}`, or a name under \
                             [identity] users",
                            self.identity.operator
                        ),
                    ));
                } else if ebook.folio().is_none() {
                    issues.push(ValidationIssue::warn(
                        "/ebook/notes_for",
                        "`notes_for` is set without a Folio; no notes come back".to_string(),
                    ));
                }
            }
            for (key, entries) in [("new_skip", &ebook.new_skip), ("new_only", &ebook.new_only)] {
                for (at, entry) in entries.iter().enumerate() {
                    let pointer = format!("/ebook/{key}/{at}");
                    match NewRule::parse(entry).map(NewRule::kb) {
                        Err(problem) => {
                            issues.push(ValidationIssue::hard(pointer, format!("{key}: {problem}")))
                        }
                        Ok(Some(kb)) if !self.kb.keys().any(|name| name.as_str() == kb) => issues
                            .push(ValidationIssue::warn(
                                pointer,
                                format!(
                                    "{key}: there is no kb `{kb}`, so `{entry}` matches nothing"
                                ),
                            )),
                        Ok(_) => {}
                    }
                }
            }
            if let Some(days) = ebook
                .new_kindle_days
                .filter(|days| !KINDLE_DAYS.contains(days))
            {
                issues.push(ValidationIssue::hard(
                    "/ebook/new_kindle_days",
                    format!(
                        "new_kindle_days must be {} to {} days, not {days}; without the key the \
                         book stays on the Kindle",
                        KINDLE_DAYS.start(),
                        KINDLE_DAYS.end()
                    ),
                ));
            }
        }

        // [retention] — a 0-day window sets the cutoff to `now`, so the very
        // next prune tick deletes EVERY row in that table. Retention is
        // opt-in data loss; a 0 is almost certainly a typo for "off" (drop
        // the key) — reject it outright rather than silently wiping history.
        if self.retention.history_days == Some(0) {
            issues.push(ValidationIssue::hard(
                "/retention/history_days",
                "history_days must be greater than 0 (0 deletes ALL history on the next prune; \
                 remove the key to keep history forever)"
                    .to_string(),
            ));
        }
        if self.retention.reading_sections_days == Some(0) {
            issues.push(ValidationIssue::hard(
                "/retention/reading_sections_days",
                "reading_sections_days must be greater than 0 (0 deletes ALL reading sections on \
                 the next prune; remove the key to keep them forever)"
                    .to_string(),
            ));
        }

        // [server] log_retention_days — L2. A 0-day window sets the cutoff
        // to `now`, so the next sweep deletes EVERY log file including
        // today's active one. Logs have no keep-forever mode (bounded on
        // purpose — they are daemon diagnostics, not user data), so a 0 is
        // a typo, not an off switch: reject it.
        if self.server.log_retention_days == 0 {
            issues.push(ValidationIssue::hard(
                "/server/log_retention_days",
                "log_retention_days must be greater than 0 (0 deletes ALL daemon log files, \
                 including today's, on the next sweep; raise the window instead — log pruning \
                 has no keep-forever mode)"
                    .to_string(),
            ));
        }

        // [backup] — GC-B4 off-host copy step. A partially-configured
        // section (only one of the two knobs set) never runs the remote
        // copy — warn so the operator notices instead of silently getting
        // no off-host backup. An explicitly-empty argv is a hard error
        // (there is nothing to execute).
        if let Some(cmd) = &self.backup.remote_cmd {
            if cmd.is_empty() {
                issues.push(ValidationIssue::hard(
                    "/backup/remote_cmd",
                    "remote_cmd is an empty argv; there is nothing to execute".to_string(),
                ));
            } else if self.backup.remote_dest.is_none() {
                issues.push(ValidationIssue::warn(
                    "/backup/remote_dest",
                    "remote_cmd is set but remote_dest is not; the off-host copy never runs"
                        .to_string(),
                ));
            }
        } else if self.backup.remote_dest.is_some() {
            issues.push(ValidationIssue::warn(
                "/backup/remote_cmd",
                "remote_dest is set but remote_cmd is not; the off-host copy never runs"
                    .to_string(),
            ));
        }
        // Local exports run without remote_cmd. Off-host copy does not.
        if self.backup.schedule_without_remote_cmd() {
            issues.push(ValidationIssue::warn(
                "/backup/schedule_hours",
                "schedule_hours is set but remote_cmd is not; local exports still run, \
                 off-host copy does not"
                    .to_string(),
            ));
        }

        // [sessions] — W7/LF-1. `live_window_secs = 0` doesn't disable
        // Tier-1 (the dir stays configured, the route stays live) — it
        // makes EVERY transcript instantly read "not live" regardless of
        // how recently it was written, which is surprising rather than
        // useful (an operator wanting Tier-1 off should unset
        // `live_transcripts_dir` instead). Warn, don't hard-fail: the
        // accessor already floors it back to the default (120s), so the
        // daemon boots and behaves sanely either way.
        if self.sessions.live_window_secs == Some(0) {
            issues.push(ValidationIssue::warn(
                "/sessions/live_window_secs",
                "live_window_secs = 0 makes every live transcript read as not-live regardless of \
                 recency; unset `live_transcripts_dir` to disable Tier-1 instead — this falls \
                 back to the default (120s)"
                    .to_string(),
            ));
        }

        // [defaults] embedding_model — warn if unknown (boot falls back).
        if let Some(m) = self.defaults.embedding_model.as_deref() {
            if crate::embed::model_info(m).is_none() {
                issues.push(ValidationIssue::warn(
                    "/defaults/embedding_model",
                    format!(
                        "`{m}` is not a known embedding model; the daemon falls back to the registry default"
                    ),
                ));
            }
        }

        // X1 — [indexer] indexable_extensions (daemon-wide default map). Unlike
        // an unknown embedding model (a WARN that falls back), a bad extension
        // entry is a HARD reject: silently indexing nothing (empty/dotted key)
        // or a phantom pipeline (unknown name) is data loss, not a graceful
        // fallback. D1: only `html`/`markdown` are valid pipelines.
        if let Some(exts) = &self.indexer.indexable_extensions {
            // A present-but-empty table maps NO extensions → the kb indexes
            // nothing AND the reconcile delete pass mass-deletes every existing
            // row (each file reads as de-mapped). That is data loss, never an
            // intentional config — HARD-reject it (`resolved_extension_map`
            // additionally falls through to the default at boot, defence in
            // depth). Empty is a distinct failure from a bad entry (the
            // per-entry loop below sees nothing to reject).
            if exts.is_empty() {
                issues.push(ValidationIssue::hard(
                    "/indexer/indexable_extensions",
                    "indexable_extensions is present but empty: a kb that maps no \
                     extensions indexes nothing and deletes every existing row on the \
                     next reconcile. Remove the table to inherit the default set.",
                ));
            }
            for (ext, pipeline) in exts {
                if let Err(e) = crate::extmap::validate_entry(ext, pipeline) {
                    issues.push(ValidationIssue::hard(
                        format!("/indexer/indexable_extensions/{ext}"),
                        e,
                    ));
                }
            }
        }

        // [host_paths]: both sides are compared component by component, so a
        // relative one or a `..` could never match what is meant.
        for (host, served) in &self.host_paths {
            let pointer = "/host_paths";
            let mut sound = true;
            for (side, folder) in [("host", host), ("served", served)] {
                let folder = Path::new(folder);
                let climbs = folder
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir));
                if !folder.is_absolute() || climbs {
                    sound = false;
                    issues.push(ValidationIssue::hard(
                        pointer,
                        format!(
                            "the {side} folder `{}` must be an absolute path without `..`",
                            folder.display()
                        ),
                    ));
                }
            }
            if sound
                && !self
                    .kb
                    .values()
                    .any(|kb| crate::sessions::folders_overlap(Path::new(served), &kb.path))
            {
                issues.push(ValidationIssue::warn(
                    pointer,
                    format!(
                        "`{served}` neither contains nor lies under the folder of a kb, so this \
                         line links nothing"
                    ),
                ));
            }
        }

        // Per-kb checks.
        for (name, kb) in &self.kb {
            if crate::paths::is_reserved_kb_name(name) {
                issues.push(ValidationIssue::hard(
                    format!("/kb/{name}"),
                    format!(
                        "`{name}` is the name of one of the daemon's own state directories, so \
                         resetting or restoring this kb would delete daemon data; pick another name"
                    ),
                ));
            }
            if !kb.path.is_dir() {
                issues.push(ValidationIssue::warn(
                    format!("/kb/{name}/path"),
                    format!("`{}` is not an existing directory", kb.path.display()),
                ));
            }
            if let Some(m) = kb.embedding_model.as_deref() {
                if crate::embed::model_info(m).is_none() {
                    issues.push(ValidationIssue::warn(
                        format!("/kb/{name}/embedding_model"),
                        format!(
                            "`{m}` is not a known embedding model; this kb falls back to [defaults] / registry default"
                        ),
                    ));
                }
            }
            if let Some(layout) = kb.atlas.as_ref().and_then(|a| a.layout.as_deref()) {
                let l = layout.to_ascii_lowercase();
                if l != "umap" && l != "pca" {
                    issues.push(ValidationIssue::warn(
                        format!("/kb/{name}/atlas/layout"),
                        format!(
                            "`{layout}` is not a known atlas layout (expected umap|pca); boot falls back to umap"
                        ),
                    ));
                }
            }
            if let Some(scope) = kb.memory_scope.as_deref() {
                if scope != "global" && scope != "project" {
                    issues.push(ValidationIssue::warn(
                        format!("/kb/{name}/memory_scope"),
                        format!("`{scope}` is not a known memory scope (expected global|project)"),
                    ));
                }
            }
            for (i, pat) in kb.id_patterns.iter().enumerate() {
                if regex::Regex::new(pat).is_err() {
                    issues.push(ValidationIssue::warn(
                        format!("/kb/{name}/id_patterns/{i}"),
                        format!(
                            "invalid id_patterns regex `{pat}` is ignored; lookup will not 500"
                        ),
                    ));
                }
            }
            if let Some(w) = kb.graph_boost {
                if !w.is_finite() || w <= 0.0 || w > 4.0 {
                    issues.push(ValidationIssue::warn(
                        format!("/kb/{name}/graph_boost"),
                        format!(
                            "`{w}` is outside the sane weight range (0, 4]; 1.0 grants the most-linked artifact one full top-rank RRF arm — the boost still applies verbatim"
                        ),
                    ));
                }
            }
            if let Some(dp) = kb.decay_policy.as_deref() {
                if crate::memory::DecayPolicy::parse(dp).is_none() {
                    issues.push(ValidationIssue::warn(
                        format!("/kb/{name}/decay_policy"),
                        format!(
                            "`{dp}` is not a known decay policy (expected strict|balanced|loose)"
                        ),
                    ));
                }
            }
            if let Some(v) = kb.versions.as_deref() {
                if crate::vcs::VersionsMode::parse(v).is_none() {
                    issues.push(ValidationIssue::warn(
                        format!("/kb/{name}/versions"),
                        format!(
                            "`{v}` is not a known versions mode (expected auto|git|index|both|off); boot falls back to auto"
                        ),
                    ));
                }
            }
            for (root, repo) in &kb.code_repos {
                if let Err(e) = validate_code_repo_entry(root, repo) {
                    issues.push(ValidationIssue::hard(format!("/kb/{name}/code_repos"), e));
                }
            }
            if let Some(prefix) = kb.git_prefix.as_deref() {
                if let Err(e) = crate::vcs::normalize_git_prefix(prefix) {
                    issues.push(ValidationIssue::hard(format!("/kb/{name}/git_prefix"), e));
                } else if kb.git_dir.is_none() {
                    issues.push(ValidationIssue::hard(
                        format!("/kb/{name}/git_prefix"),
                        "git_prefix is set without git_dir".to_string(),
                    ));
                }
            }
            // Soft: the daemon boots without git for this kb (never a hard
            // error: the operator may mount the `.git` after validating).
            if let Some(dir) = kb.git_dir.as_deref() {
                if !dir.join(".git").exists() {
                    issues.push(ValidationIssue::warn(
                        format!("/kb/{name}/git_dir"),
                        format!(
                            "{} has no `.git` (missing directory or unmounted repo); this kb will have no git history",
                            dir.display()
                        ),
                    ));
                }
            }
            if let Some(ob) = &kb.outbound {
                for (i, rule) in ob.redactions.iter().enumerate() {
                    if let Err(e) = regex::Regex::new(&rule.pattern) {
                        issues.push(ValidationIssue::hard(
                            format!("/kb/{name}/outbound/redactions/{i}/pattern"),
                            format!("invalid redaction regex `{}`: {e}", rule.pattern),
                        ));
                    }
                }
            }
            // W2.9 — per-kb resurface weight overrides. Same warn-and-fall-
            // back-verbatim shape as `graph_boost` above: a nonsensical
            // value never fails boot, it just applies the shipped default
            // for that ONE field (see `ResurfaceWeights::from_section`,
            // which performs the identical check at resolve time).
            if let Some(rs) = &kb.resurface {
                if let Some(w) = rs.comment_weight {
                    if !w.is_finite() || w <= 0.0 {
                        issues.push(ValidationIssue::warn(
                            format!("/kb/{name}/resurface/comment_weight"),
                            format!(
                                "`{w}` is not a positive finite weight; falling back to the default 0.6"
                            ),
                        ));
                    }
                }
                if let Some(w) = rs.read_weight {
                    if !w.is_finite() || w <= 0.0 {
                        issues.push(ValidationIssue::warn(
                            format!("/kb/{name}/resurface/read_weight"),
                            format!(
                                "`{w}` is not a positive finite weight; falling back to the default 0.4"
                            ),
                        ));
                    }
                }
                if rs.comment_saturation == Some(0) {
                    issues.push(ValidationIssue::warn(
                        format!("/kb/{name}/resurface/comment_saturation"),
                        "comment_saturation must be greater than 0 (it divides the comment \
                         component); falling back to the default 4"
                            .to_string(),
                    ));
                }
                if let Some(h) = rs.read_halflife_days {
                    if !h.is_finite() || h <= 0.0 {
                        issues.push(ValidationIssue::warn(
                            format!("/kb/{name}/resurface/read_halflife_days"),
                            format!(
                                "`{h}` is not a positive finite half-life; falling back to the default 45.0"
                            ),
                        ));
                    }
                }
                if let Some(f) = rs.score_floor {
                    if !f.is_finite() || f < 0.0 {
                        issues.push(ValidationIssue::warn(
                            format!("/kb/{name}/resurface/score_floor"),
                            format!(
                                "`{f}` is not a non-negative finite floor; falling back to the default 0.05"
                            ),
                        ));
                    }
                }
            }
            // X1 — per-kb indexable_extensions override. Same HARD-reject rules
            // as the daemon-wide table above (unknown pipeline / empty|dotted
            // key). D1: only `html`/`markdown` pipelines.
            if let Some(exts) = &kb.indexable_extensions {
                // Same empty-table trap as the daemon-wide map above: an empty
                // per-kb override indexes nothing and cascade-deletes this kb's
                // existing rows on the next reconcile. HARD-reject.
                if exts.is_empty() {
                    issues.push(ValidationIssue::hard(
                        format!("/kb/{name}/indexable_extensions"),
                        "indexable_extensions is present but empty: this kb would map no \
                         extensions, indexing nothing and deleting every existing row on \
                         the next reconcile. Remove the table to inherit the default set.",
                    ));
                }
                for (ext, pipeline) in exts {
                    if let Err(e) = crate::extmap::validate_entry(ext, pipeline) {
                        issues.push(ValidationIssue::hard(
                            format!("/kb/{name}/indexable_extensions/{ext}"),
                            e,
                        ));
                    }
                }
            }
            // CT-F5 — per-kb SLO targets. Warn-and-apply-VERBATIM (the
            // `graph_boost` precedent), never a hard reject and never a
            // silent clamp: a target is the operator's own claim about their
            // corpus, and an out-of-range one pins its indicator to a
            // constant status — visible on the very next read, which is a
            // faster correction loop than a boot failure. Nothing downstream
            // acts on any of these values, so a bad one can't break anything
            // beyond its own row (surfaced, never enforced).
            if let Some(s) = &kb.slo {
                for (field, v, is_pct) in [
                    ("coderef_resolution_pct", s.coderef_resolution_pct, true),
                    ("orphan_kb_sessions", s.orphan_kb_sessions, false),
                    ("ledger_parse_failure_pct", s.ledger_parse_failure_pct, true),
                    ("capture_freshness_hours", s.capture_freshness_hours, false),
                    ("recall_coverage_pct", s.recall_coverage_pct, true),
                ] {
                    let Some(v) = v else { continue };
                    if !v.is_finite() || v < 0.0 {
                        issues.push(ValidationIssue::warn(
                            format!("/kb/{name}/slo/{field}"),
                            format!(
                                "`{v}` is not a non-negative finite target; it still applies \
                                 verbatim, so this indicator will read a constant status"
                            ),
                        ));
                    } else if is_pct && v > 100.0 {
                        issues.push(ValidationIssue::warn(
                            format!("/kb/{name}/slo/{field}"),
                            format!(
                                "`{v}` is above 100 for a percentage target; it still applies \
                                 verbatim, so this indicator can never leave `warn`"
                            ),
                        ));
                    }
                }
                if let Some(d) = s.recall_coverage_window_days {
                    if d < 1 || d > i64::from(crate::slo::RECALL_COVERAGE_MAX_DAYS) {
                        issues.push(ValidationIssue::warn(
                            format!("/kb/{name}/slo/recall_coverage_window_days"),
                            format!(
                                "`{d}` is outside 1..={}; it is clamped to {}",
                                crate::slo::RECALL_COVERAGE_MAX_DAYS,
                                s.recall_window_days()
                            ),
                        ));
                    }
                }
            }
        }

        // W3.A — [projects.*]: a root must be an absolute path (a relative
        // root can never prefix-match the absolute `cwd`/`repo_root` values
        // sessions carry, so it would silently match nothing — HARD, the
        // same "would do nothing" bar as the empty-extension-table checks
        // above); an entry with zero roots matches no session (WARN — legal
        // but useless, likely a forgotten `roots =`).
        for (id, proj) in &self.projects {
            if proj.roots.is_empty() {
                issues.push(ValidationIssue::warn(
                    format!("/projects/{id}/roots"),
                    "no roots declared: this project will never match a session (it stays \
                     reachable only if a session's auto-derived key happens to equal the id)"
                        .to_string(),
                ));
            }
            for (i, name) in proj.corpora.iter().enumerate() {
                if !self.kb.keys().any(|k| k.as_str() == name) {
                    issues.push(ValidationIssue::warn(
                        format!("/projects/{id}/corpora/{i}"),
                        format!("`{name}` is not a configured [kb.*] corpus, so it is left out"),
                    ));
                }
            }
            if proj.public && proj.roots.is_empty() {
                issues.push(ValidationIssue::warn(
                    format!("/projects/{id}/public"),
                    "public = true needs roots: without them only a corpus in the folder where \
                     the project's sessions ran is known to be in the public repository"
                        .to_string(),
                ));
            }
            for (i, root) in proj.roots.iter().enumerate() {
                if !root.starts_with('/') {
                    issues.push(ValidationIssue::hard(
                        format!("/projects/{id}/roots/{i}"),
                        format!(
                            "`{root}` is not an absolute path — it can never prefix-match a \
                             session's cwd/repo_root"
                        ),
                    ));
                }
            }
        }

        // [terminal.files] browse_roots: lexical validation (BROWSEROOT).
        for (i, msg) in validate_browse_roots(self.terminal.browse_roots()) {
            issues.push(ValidationIssue::hard(
                format!("/terminal/files/browse_roots/{i}"),
                format!("browse_roots: {msg}"),
            ));
        }

        // [terminal.files] kb must name a configured corpus.
        if let Some(name) = self.terminal.files_kb() {
            if !self.kb.keys().any(|k| k.as_str() == name) {
                issues.push(ValidationIssue::hard(
                    "/terminal/files/kb",
                    format!("`{name}` is not a configured [kb.*] corpus"),
                ));
            }
        }

        self.validate_reader(&mut issues);
        self.validate_guest(&mut issues);

        issues
    }
}

impl KbConfig {
    /// `[reader]` checks. Every one is hard, and all but the cheap shape
    /// checks only run when the surface is enabled: a disabled section is
    /// inert and must never block a boot.
    fn validate_reader(&self, issues: &mut Vec<ValidationIssue>) {
        let r = &self.reader;
        if !r.enabled {
            return;
        }
        let host = r.hostname.trim();
        let bad_shape = host.is_empty()
            || host.contains("://")
            || host.contains('/')
            || host.contains(':')
            || host.chars().any(char::is_whitespace);
        if bad_shape {
            issues.push(ValidationIssue::hard(
                "/reader/hostname",
                "`hostname` is required when the reader is enabled: a bare host label with no \
                 scheme, port or path (e.g. reader.example.com)"
                    .to_string(),
            ));
        } else {
            let lower = host.trim_end_matches('.').to_ascii_lowercase();
            if let Some(why) = hostname_never_matches(host) {
                issues.push(ValidationIssue::hard(
                    "/reader/hostname",
                    format!("`{host}` can never match a `Host:` header: {why}"),
                ));
            }
            let loopback = lower == "localhost"
                || lower.ends_with(".localhost")
                || lower
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified());
            if loopback {
                issues.push(ValidationIssue::hard(
                    "/reader/hostname",
                    "the reader Host must be a real public name, not a loopback or wildcard one"
                        .to_string(),
                ));
            }
            let same = |other: &str| {
                other
                    .trim()
                    .split(':')
                    .next()
                    .is_some_and(|o| o.trim_end_matches('.').eq_ignore_ascii_case(&lower))
            };
            if self.server.hostnames.iter().any(|h| same(h)) {
                issues.push(ValidationIssue::hard(
                    "/reader/hostname",
                    "the reader Host must not also be listed in `[server] hostnames`: the \
                     operator surface and the reader surface never share a Host"
                        .to_string(),
                ));
            }
            let parent = self
                .server
                .parent_origin
                .split("://")
                .nth(1)
                .unwrap_or("")
                .split('/')
                .next()
                .unwrap_or("");
            if same(parent) {
                issues.push(ValidationIssue::hard(
                    "/reader/hostname",
                    "the reader Host must not be the `[server] parent_origin` host".to_string(),
                ));
            }
            let suffix = self.server.artifact_host_suffix.trim_start_matches('.');
            if !suffix.is_empty() && lower.ends_with(&format!(".{}", suffix.to_ascii_lowercase())) {
                issues.push(ValidationIssue::hard(
                    "/reader/hostname",
                    "the reader Host must not sit under `[server] artifact_host_suffix`"
                        .to_string(),
                ));
            }
        }
        if r.corpora.is_empty() {
            issues.push(ValidationIssue::hard(
                "/reader/corpora",
                "`corpora` is empty: the reader would serve nothing (list the kbs it may expose)"
                    .to_string(),
            ));
        }
        for (i, name) in r.corpora.iter().enumerate() {
            if let Some(why) = self.reader_refusal(name) {
                issues.push(ValidationIssue::hard(
                    format!("/reader/corpora/{i}"),
                    format!("`{name}` cannot be exposed by the reader: {why}"),
                ));
            }
        }
        for (i, name) in r.acknowledge_capture_corpora.iter().enumerate() {
            if !self.kb.keys().any(|k| k.as_str() == name) {
                issues.push(ValidationIssue::hard(
                    format!("/reader/acknowledge_capture_corpora/{i}"),
                    format!("`{name}` is not a configured [kb.*] corpus"),
                ));
            }
        }
        for (i, name) in r.comment_corpora.iter().enumerate() {
            if !r.corpora.iter().any(|c| c == name) {
                issues.push(ValidationIssue::hard(
                    format!("/reader/comment_corpora/{i}"),
                    format!("`{name}` must also be listed in `[reader] corpora`"),
                ));
            }
        }
        if r.comments_per_hour == 0 || r.comments_per_hour > 600 {
            issues.push(ValidationIssue::hard(
                "/reader/comments_per_hour",
                "`comments_per_hour` must be between 1 and 600".to_string(),
            ));
        }
        for (i, name) in r.reading_users.iter().enumerate() {
            if !crate::identity::username_is_assignable(name) {
                issues.push(ValidationIssue::hard(
                    format!("/reader/reading_users/{i}"),
                    format!(
                        "`{name}` is not a valid username (expected ^[a-z0-9._@-]{{1,64}}$, \
                         already lowercase; names ending in `@reader` or `@guest` are reserved \
                         for links)"
                    ),
                ));
            }
        }
        if r.frame_ancestors.len() > READER_MAX_FRAME_ANCESTORS {
            issues.push(ValidationIssue::hard(
                "/reader/frame_ancestors",
                format!("`frame_ancestors` takes at most {READER_MAX_FRAME_ANCESTORS} origins"),
            ));
        }
        for (i, entry) in r.frame_ancestors.iter().enumerate() {
            if let Some(why) = frame_ancestor_refusal(entry) {
                issues.push(ValidationIssue::hard(
                    format!("/reader/frame_ancestors/{i}"),
                    format!(
                        "`{entry}` is not an exact origin for `frame_ancestors`: {why} (e.g. \
                         http://reader.local:8765)"
                    ),
                ));
            }
        }
        if r.page_size == 0 || r.page_size > 200 {
            issues.push(ValidationIssue::hard(
                "/reader/page_size",
                "`page_size` must be between 1 and 200".to_string(),
            ));
        }
        if r.max_doc_bytes == 0 || r.max_doc_bytes > 5_000_000 {
            issues.push(ValidationIssue::hard(
                "/reader/max_doc_bytes",
                "`max_doc_bytes` must be between 1 and 5000000".to_string(),
            ));
        }
        if r.rate_per_minute == 0 || r.fail_per_minute == 0 {
            issues.push(ValidationIssue::hard(
                "/reader/rate_per_minute",
                "`rate_per_minute` and `fail_per_minute` must be at least 1".to_string(),
            ));
        }
        if r.max_expiry_days == 0 || r.max_expiry_days > READER_MAX_EXPIRY_DAYS {
            issues.push(ValidationIssue::hard(
                "/reader/max_expiry_days",
                format!("`max_expiry_days` must be between 1 and {READER_MAX_EXPIRY_DAYS}"),
            ));
        }
        if r.default_expiry_days == 0 || r.default_expiry_days > r.max_expiry_days {
            issues.push(ValidationIssue::hard(
                "/reader/default_expiry_days",
                "`default_expiry_days` must be at least 1 and not above `max_expiry_days`"
                    .to_string(),
            ));
        }
    }
}

impl KbConfig {
    /// `[guest]` checks: the twin of `validate_reader`, pointers under
    /// `/guest/...`. Inert when the section is disabled.
    fn validate_guest(&self, issues: &mut Vec<ValidationIssue>) {
        let g = &self.guest;
        if !g.enabled {
            return;
        }
        let host = g.hostname.trim();
        let bad_shape = host.is_empty()
            || host.contains("://")
            || host.contains('/')
            || host.contains(':')
            || host.chars().any(char::is_whitespace);
        if bad_shape {
            issues.push(ValidationIssue::hard(
                "/guest/hostname",
                "`hostname` is required when the guest surface is enabled: a bare host label \
                 with no scheme, port or path (e.g. guest.example.com)"
                    .to_string(),
            ));
        } else {
            let lower = host.trim_end_matches('.').to_ascii_lowercase();
            if let Some(why) = hostname_never_matches(host) {
                issues.push(ValidationIssue::hard(
                    "/guest/hostname",
                    format!("`{host}` can never match a `Host:` header: {why}"),
                ));
            }
            let loopback = lower == "localhost"
                || lower.ends_with(".localhost")
                || lower
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified());
            if loopback {
                issues.push(ValidationIssue::hard(
                    "/guest/hostname",
                    "the guest Host must be a real public name, not a loopback or wildcard one"
                        .to_string(),
                ));
            }
            let same = |other: &str| {
                other
                    .trim()
                    .split(':')
                    .next()
                    .is_some_and(|o| o.trim_end_matches('.').eq_ignore_ascii_case(&lower))
            };
            if self.server.hostnames.iter().any(|h| same(h)) {
                issues.push(ValidationIssue::hard(
                    "/guest/hostname",
                    "the guest Host must not also be listed in `[server] hostnames`: the \
                     operator surface and the guest surface never share a Host"
                        .to_string(),
                ));
            }
            let parent = self
                .server
                .parent_origin
                .split("://")
                .nth(1)
                .unwrap_or("")
                .split('/')
                .next()
                .unwrap_or("");
            if same(parent) {
                issues.push(ValidationIssue::hard(
                    "/guest/hostname",
                    "the guest Host must not be the `[server] parent_origin` host".to_string(),
                ));
            }
            let suffix = self.server.artifact_host_suffix.trim_start_matches('.');
            if !suffix.is_empty() && lower.ends_with(&format!(".{}", suffix.to_ascii_lowercase())) {
                issues.push(ValidationIssue::hard(
                    "/guest/hostname",
                    "the guest Host must not sit under `[server] artifact_host_suffix`".to_string(),
                ));
            }
            if self.reader.enabled && same(&self.reader.hostname) {
                issues.push(ValidationIssue::hard(
                    "/guest/hostname",
                    "the guest Host must not be the `[reader] hostname`: the two surfaces \
                     never share a Host"
                        .to_string(),
                ));
            }
        }
        let norm = |d: &str| d.trim().trim_end_matches('/').to_string();
        if !g.tokens_dir.trim().is_empty()
            && !self.reader.tokens_dir.trim().is_empty()
            && norm(&g.tokens_dir) == norm(&self.reader.tokens_dir)
        {
            issues.push(ValidationIssue::hard(
                "/guest/tokens_dir",
                "`tokens_dir` must differ from `[reader] tokens_dir`: a guest token store \
                 never shares a directory with reader links"
                    .to_string(),
            ));
        }
        if g.corpora.is_empty() {
            issues.push(ValidationIssue::hard(
                "/guest/corpora",
                "`corpora` is empty: the guest surface would serve nothing (list the kbs it \
                 may expose)"
                    .to_string(),
            ));
        }
        for (i, name) in g.corpora.iter().enumerate() {
            if let Some(why) = self.guest_refusal(name) {
                issues.push(ValidationIssue::hard(
                    format!("/guest/corpora/{i}"),
                    format!("`{name}` cannot be exposed to guests: {why}"),
                ));
            }
        }
        for (i, name) in g.acknowledge_capture_corpora.iter().enumerate() {
            if !self.kb.keys().any(|k| k.as_str() == name) {
                issues.push(ValidationIssue::hard(
                    format!("/guest/acknowledge_capture_corpora/{i}"),
                    format!("`{name}` is not a configured [kb.*] corpus"),
                ));
            }
        }
        let mut range = |ok: bool, key: &str, msg: &str| {
            if !ok {
                issues.push(ValidationIssue::hard(
                    format!("/guest/{key}"),
                    format!("`{key}` {msg}"),
                ));
            }
        };
        range(
            g.rate_per_minute >= 1,
            "rate_per_minute",
            "must be at least 1",
        );
        range(
            g.fail_per_minute >= 1,
            "fail_per_minute",
            "must be at least 1",
        );
        range(
            (1..=GUEST_MAX_EXPIRY_DAYS).contains(&g.max_expiry_days),
            "max_expiry_days",
            &format!("must be between 1 and {GUEST_MAX_EXPIRY_DAYS}"),
        );
        range(
            g.default_expiry_days >= 1 && g.default_expiry_days <= g.max_expiry_days,
            "default_expiry_days",
            "must be at least 1 and not above `max_expiry_days`",
        );
        range(
            (1..=5_000_000).contains(&g.max_doc_bytes),
            "max_doc_bytes",
            "must be between 1 and 5000000",
        );
        range(
            (1024..=1_048_576).contains(&g.max_read_bytes),
            "max_read_bytes",
            "must be between 1024 and 1048576",
        );
        range(
            g.bytes_per_day >= g.max_read_bytes,
            "bytes_per_day",
            "must be at least `max_read_bytes`",
        );
        range(g.docs_per_day >= 1, "docs_per_day", "must be at least 1");
        range(
            (1..=1_048_576).contains(&g.max_drop_bytes),
            "max_drop_bytes",
            "must be between 1 and 1048576",
        );
        range(
            (1..=200).contains(&g.max_pending_drops),
            "max_pending_drops",
            "must be between 1 and 200",
        );
        range(
            (1..=1000).contains(&g.drops_per_day),
            "drops_per_day",
            "must be between 1 and 1000",
        );
        range(
            (30..=86_400).contains(&g.poll_min_seconds),
            "poll_min_seconds",
            "must be between 30 and 86400",
        );
        let mut seen: Vec<String> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        for (i, raw) in g.session_roots.iter().enumerate() {
            let root = raw.trim_end_matches('/');
            let ptr = format!("/guest/session_roots/{i}");
            if let Some(why) = session_root_problem(root) {
                issues.push(ValidationIssue::hard(
                    ptr,
                    format!("`{raw}` is not a usable session root: it {why}"),
                ));
                continue;
            }
            if seen.iter().any(|s| s == root) {
                issues.push(ValidationIssue::hard(
                    ptr,
                    format!("`{raw}` is listed twice"),
                ));
                continue;
            }
            seen.push(root.to_string());
            if let Some(name) = session_root_name(root) {
                if names.contains(&name) {
                    issues.push(ValidationIssue::hard(
                        ptr,
                        format!(
                            "`{raw}` has the same last component (`{name}`) as another root: \
                             the guest sees the project by that name alone"
                        ),
                    ));
                } else {
                    names.push(name);
                }
            }
        }
    }
}

/// Does `s` look like an address `TcpListener::bind` would accept? Accepts
/// numeric `IP:port` (incl. bracketed IPv6) via `SocketAddr`, plus the
/// `hostname:port` form (e.g. `localhost:4000`) that `SocketAddr` rejects
/// but bind resolves. Deliberately lenient — the restart loop's
/// last-good rollback is the real backstop for a bind that still fails.
fn addr_looks_bindable(s: &str) -> bool {
    if s.parse::<std::net::SocketAddr>().is_ok() {
        return true;
    }
    match s.rsplit_once(':') {
        Some((host, port)) => !host.is_empty() && port.parse::<u16>().is_ok_and(|p| p > 0),
        None => false,
    }
}

/// Compare two freshly-serialised items for value equality, ignoring
/// decor. Both come from `toml_edit::ser::to_document` (no comments,
/// consistent formatting), so equal values render identically.
fn item_value_differs(a: &toml_edit::Item, b: &toml_edit::Item) -> bool {
    a.to_string().trim() != b.to_string().trim()
}

/// Splice the CHANGES between `old` and `new` into `dst` (the parsed
/// on-disk document), leaving unchanged keys — and their comments /
/// formatting — byte-identical. `old`/`new` are decor-free serialisations
/// of the previous + next config; `dst` is the real file. A key is:
///   - recursed into when it exists in `dst` (so unchanged leaves keep
///     their decor, and only genuinely-changed leaves get overwritten);
///   - inserted when `new` has it but `dst` doesn't AND it differs from
///     `old` (a real edit, not a default serde emitted — this is what
///     stops `ui = {}` / `parent_origin = …` cruft on the first save);
///   - removed when `new` dropped it.
///
/// Backs `save_preserving`.
fn merge_changes(dst: &mut toml_edit::Item, old: Option<&toml_edit::Item>, new: &toml_edit::Item) {
    if let (Some(dst_tbl), Some(new_tbl)) = (dst.as_table_like_mut(), new.as_table_like()) {
        let old_tbl = old.and_then(|o| o.as_table_like());
        let removed: Vec<String> = dst_tbl
            .iter()
            .map(|(k, _)| k.to_string())
            .filter(|k| !new_tbl.contains_key(k))
            .collect();
        for k in removed {
            dst_tbl.remove(&k);
        }
        for (k, nv) in new_tbl.iter() {
            let ov = old_tbl.and_then(|o| o.get(k));
            if dst_tbl.contains_key(k) {
                if let Some(dv) = dst_tbl.get_mut(k) {
                    merge_changes(dv, ov, nv);
                }
            } else {
                let changed = ov.map(|o| item_value_differs(o, nv)).unwrap_or(true);
                if changed {
                    dst_tbl.insert(k, nv.clone());
                }
            }
        }
    } else {
        let changed = old.map(|o| item_value_differs(o, new)).unwrap_or(true);
        if changed {
            *dst = new.clone();
        }
    }
}

/// Multi-daemon list — `~/.config/kb/daemons.toml` (cluster-4).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DaemonsConfig {
    #[serde(default)]
    pub daemon: BTreeMap<String, DaemonEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonEntry {
    pub endpoint: String,
}

impl DaemonsConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)?;
        toml::from_str(&raw).map_err(Into::into)
    }

    /// Load from `path` if present, else return a single-entry default
    /// pointing at `http://127.0.0.1:4000` (the local daemon). Used by
    /// `kb fleet` so first-run users don't need to author a daemons.toml.
    pub fn load_or_default(path: &Path) -> Self {
        Self::load(path).unwrap_or_else(|_| Self::default_local())
    }

    pub fn default_local() -> Self {
        let mut daemon = BTreeMap::new();
        daemon.insert(
            "local".to_string(),
            DaemonEntry {
                endpoint: "http://127.0.0.1:4000".to_string(),
            },
        );
        Self { daemon }
    }
}

impl DaemonEntry {
    /// Endpoint with trailing slashes trimmed. Use as the base URL when
    /// constructing API requests (`format!("{base}/api/identity")`).
    pub fn base_url(&self) -> &str {
        self.endpoint.trim_end_matches('/')
    }
}

/// Why a (non-empty, scheme-free, whitespace-free) `[server] hostnames`
/// entry could never equal a request `Host` label, or `None` when it can.
/// The Host guard compares exact lower-case ASCII labels (browsers send
/// IDNs as punycode and never send wildcards), so such an entry used to
/// pass validation, turn the guard ON for every peer, and 403 the very
/// name the operator believed they had listed.
fn hostname_never_matches(entry: &str) -> Option<&'static str> {
    if entry.contains('*') {
        return Some("wildcards are not supported; list each name exactly");
    }
    if !entry.is_ascii() {
        return Some("non-ASCII name; browsers send the punycode form (xn--...), list that");
    }
    let host = if let Some(rest) = entry.strip_prefix('[') {
        match rest.split_once(']') {
            Some((inner, _)) => inner,
            None => return Some("unterminated `[` in IPv6 literal"),
        }
    } else {
        match entry.rsplit_once(':') {
            Some((h, _port)) if !h.contains(':') => h,
            _ => entry,
        }
    };
    if host.trim_end_matches('.').is_empty() {
        return Some("no host name left after stripping the port and trailing dot");
    }
    None
}

/// CONVREADER — one `[kb.*] code_repos` entry. The root must be an absolute,
/// already-normalised path (the SPA matches it byte-for-byte on `/`
/// boundaries) and the repo name a safe single `/r/<repo>` path segment.
fn validate_code_repo_entry(root: &str, repo: &str) -> std::result::Result<(), String> {
    if !root.starts_with('/') {
        return Err(format!("code_repos root `{root}` is not an absolute path"));
    }
    if root == "/" {
        return Err("code_repos root `/` would claim every path".to_string());
    }
    if root.chars().any(char::is_control) {
        return Err("code_repos root contains a control character".to_string());
    }
    if root.ends_with('/') {
        return Err(format!("code_repos root `{root}` has a trailing slash"));
    }
    if root
        .split('/')
        .skip(1)
        .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(format!(
            "code_repos root `{root}` has an empty, `.` or `..` segment (use a normalised path)"
        ));
    }
    let mut chars = repo.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphanumeric());
    let rest_ok = chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !first_ok || !rest_ok {
        return Err(format!(
            "code_repos name `{repo}` for `{root}` must match [A-Za-z0-9][A-Za-z0-9._-]*"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {

    fn hostname_issues(entries: &str) -> Vec<ValidationIssue> {
        KbConfig::from_toml_str(&format!("[server]\nhostnames = [{entries}]\n"))
            .unwrap()
            .validate()
            .into_iter()
            .filter(|i| i.pointer.starts_with("/server/hostnames"))
            .collect()
    }

    /// A1-6: entries that can never equal a browser's `Host` label used to
    /// pass validation, switch the guard ON for every peer, and 403 the
    /// name the operator believed they had listed.
    #[test]
    fn hostnames_that_can_never_match_are_hard_errors() {
        for bad in [
            "\"*.example.com\"",
            "\"kb.ex\u{e4}mple.com\"",
            "\"[::1\"",
            "\".\"",
            "\":4000\"",
        ] {
            let issues = hostname_issues(bad);
            assert!(
                issues.iter().any(|i| i.is_hard()),
                "{bad} must be a hard validation error, got {issues:?}"
            );
        }
        for good in [
            "\"kb.example.com\"",
            "\"KB.Example.com:8443\"",
            "\"kb.example.com.\"",
            "\"my-laptop\"",
            "\"[::1]:4000\"",
            "\"xn--exmple-cua.com\"",
        ] {
            assert!(
                hostname_issues(good).is_empty(),
                "{good} must validate clean"
            );
        }
    }
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn empty_config_parses_with_defaults() {
        let c = KbConfig::from_toml_str("").unwrap();
        assert!(c.daemon.name.is_none());
        assert_eq!(c.server.addr, "127.0.0.1:4000");
        assert!(c.kb.is_empty());
    }

    #[test]
    fn server_addr_overrideable() {
        let toml_str = r#"
            [server]
            addr = "0.0.0.0:5000"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        assert_eq!(c.server.addr, "0.0.0.0:5000");
    }

    // ---- R3 (v0.24) — opt-in retention windows ----

    /// An absent `[retention]` section leaves every window unset → the
    /// feature is OFF (keep forever) and no prune task is spawned.
    #[test]
    fn retention_absent_is_all_none() {
        let c = KbConfig::from_toml_str("").unwrap();
        assert_eq!(c.retention.history_days, None);
        assert_eq!(c.retention.reading_sections_days, None);
        assert_eq!(c.retention.history_max_age_secs(), None);
        assert_eq!(c.retention.reading_sections_max_age_secs(), None);
        assert!(
            !c.retention.any_window_set(),
            "no window set → the prune task must not spawn"
        );
    }

    /// A `[retention]` section parses its day windows and resolves them to
    /// seconds; `any_window_set` flips true.
    #[test]
    fn retention_parses_windows_and_resolves_seconds() {
        let toml_str = r#"
            [retention]
            history_days = 30
            reading_sections_days = 7
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        assert_eq!(c.retention.history_days, Some(30));
        assert_eq!(c.retention.reading_sections_days, Some(7));
        assert_eq!(c.retention.history_max_age_secs(), Some(30 * 86_400));
        assert_eq!(
            c.retention.reading_sections_max_age_secs(),
            Some(7 * 86_400)
        );
        assert!(c.retention.any_window_set());
    }

    /// Only one window need be set — the other stays "keep forever".
    #[test]
    fn retention_history_only_is_valid() {
        let toml_str = r#"
            [retention]
            history_days = 90
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        assert_eq!(c.retention.history_max_age_secs(), Some(90 * 86_400));
        assert_eq!(c.retention.reading_sections_max_age_secs(), None);
        assert!(c.retention.any_window_set());
        assert!(
            c.validate()
                .iter()
                .all(|i| !i.pointer.starts_with("/retention")),
            "a positive history window is valid"
        );
    }

    /// A 0-day window is rejected (Hard) — it would delete every row on the
    /// next tick. Both fields are checked independently.
    #[test]
    fn retention_zero_window_rejected() {
        let c = KbConfig::from_toml_str("[retention]\nhistory_days = 0\n").unwrap();
        let issues = c.validate();
        let hist = issues
            .iter()
            .find(|i| i.pointer == "/retention/history_days")
            .expect("history_days = 0 is a hard error");
        assert!(hist.is_hard());

        let c = KbConfig::from_toml_str("[retention]\nreading_sections_days = 0\n").unwrap();
        let issues = c.validate();
        let rs = issues
            .iter()
            .find(|i| i.pointer == "/retention/reading_sections_days")
            .expect("reading_sections_days = 0 is a hard error");
        assert!(rs.is_hard());
    }

    /// The `...@reader` namespace belongs to reader links: an operator-tier
    /// identity in config may not take it.
    #[test]
    fn identity_in_the_reader_namespace_is_rejected() {
        let c = KbConfig::from_toml_str("[identity]\noperator = \"me@reader\"\n").unwrap();
        let issues = c.validate();
        assert!(issues
            .iter()
            .any(|i| i.pointer == "/identity/operator" && i.is_hard()));
        let c = KbConfig::from_toml_str("[identity]\noperator = \"me\"\n").unwrap();
        assert!(c
            .validate()
            .iter()
            .all(|i| i.pointer != "/identity/operator"));
    }

    #[test]
    fn usage_counts_are_on_unless_switched_off() {
        assert!(ServerSection::default().usage_counts);
        let c = KbConfig::from_toml_str("[server]\nmdns = false\n").unwrap();
        assert!(c.server.usage_counts);
        let c = KbConfig::from_toml_str("[server]\nusage_counts = false\n").unwrap();
        assert!(!c.server.usage_counts);
    }

    // ---- L2 (v0.24) — [server] log_retention_days ----

    /// Absent key → the 14-day default (log pruning is always on, unlike
    /// the opt-in `[retention]` windows); an explicit key parses; and the
    /// default passes validation.
    #[test]
    fn log_retention_days_defaults_to_14_and_parses_override() {
        let c = KbConfig::from_toml_str("").unwrap();
        assert_eq!(c.server.log_retention_days, 14);
        assert!(
            c.validate()
                .iter()
                .all(|i| i.pointer != "/server/log_retention_days"),
            "the default window is valid"
        );

        let c = KbConfig::from_toml_str("[server]\nlog_retention_days = 3\n").unwrap();
        assert_eq!(c.server.log_retention_days, 3);
    }

    /// A 0-day window is rejected (Hard) — it would reap every log file,
    /// including today's active one, on the next sweep.
    #[test]
    fn log_retention_zero_window_rejected() {
        let c = KbConfig::from_toml_str("[server]\nlog_retention_days = 0\n").unwrap();
        let issue = c
            .validate()
            .into_iter()
            .find(|i| i.pointer == "/server/log_retention_days")
            .expect("log_retention_days = 0 is a hard error");
        assert!(issue.is_hard());
    }

    #[test]
    fn search_ranking_is_one_list_unless_the_old_order_is_named() {
        assert_eq!(
            ServerSection::default().search_ranking,
            SearchRanking::OneList
        );
        let of = |toml: &str| KbConfig::from_toml_str(toml).map(|c| c.server.search_ranking);
        assert_eq!(of("").unwrap(), SearchRanking::OneList);
        for (word, want) in [
            ("one-list", SearchRanking::OneList),
            ("per-corpus", SearchRanking::PerCorpus),
        ] {
            let toml = format!("[server]\nsearch_ranking = \"{word}\"\n");
            assert_eq!(of(&toml).unwrap(), want);
        }
        assert!(of("[server]\nsearch_ranking = \"best\"\n").is_err());
    }

    // ---- PF-R1 (v0.40) — [server] fanout_cap ----

    /// Absent key → the byte-identical default of 8 (kb-server's
    /// pre-existing hardcoded `routes::FANOUT_CAP`); an explicit key parses.
    #[test]
    fn fanout_cap_defaults_to_eight_and_parses_override() {
        let c = KbConfig::from_toml_str("").unwrap();
        assert_eq!(c.server.fanout_cap, 8);

        let c = KbConfig::from_toml_str("[server]\nfanout_cap = 16\n").unwrap();
        assert_eq!(c.server.fanout_cap, 16);
    }

    #[test]
    fn server_trusted_proxies_parses_and_defaults_empty() {
        let c = KbConfig::from_toml_str("").unwrap();
        assert!(
            c.server.trusted_proxies.is_empty(),
            "trusted_proxies defaults to empty (local-only deployment)"
        );

        let toml_str = r#"
            [server]
            trusted_proxies = ["10.0.0.1", "172.17.0.1"]
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        assert_eq!(c.server.trusted_proxies, vec!["10.0.0.1", "172.17.0.1"]);
    }

    // ---- v0.34 X1 — [identity] multi-user attribution ----

    /// Absent `[identity]` → operator/header defaults; empty users.
    #[test]
    fn identity_section_defaults() {
        let c = KbConfig::from_toml_str("").unwrap();
        assert_eq!(c.identity.operator, "operator");
        assert_eq!(c.identity.header, "Remote-User");
        assert!(c.identity.users.is_empty());
        assert!(
            c.validate()
                .iter()
                .all(|i| !i.pointer.starts_with("/identity")),
            "default identity is valid"
        );
    }

    /// Full round-trip: operator + header + `[[identity.users]]` entries.
    #[test]
    fn identity_section_parses_operator_header_and_users() {
        let toml_str = r#"
            [identity]
            operator = "carol"
            header = "X-Forwarded-User"

            [[identity.users]]
            name = "carol"
            display = "Carol"

            [[identity.users]]
            name = "alice"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        assert_eq!(c.identity.operator, "carol");
        assert_eq!(c.identity.header, "X-Forwarded-User");
        assert_eq!(c.identity.users.len(), 2);
        assert_eq!(c.identity.users[0].name, "carol");
        assert_eq!(c.identity.users[0].display.as_deref(), Some("Carol"));
        assert_eq!(c.identity.users[1].name, "alice");
        assert!(c.identity.users[1].display.is_none());
        assert!(
            c.validate()
                .iter()
                .all(|i| !i.pointer.starts_with("/identity")),
            "valid identity must pass validate"
        );
    }

    /// Uppercase operator is a hard config error (no silent fold).
    #[test]
    fn identity_uppercase_operator_rejected() {
        let c = KbConfig::from_toml_str(
            r#"
            [identity]
            operator = "Operator"
        "#,
        )
        .unwrap();
        let issue = c
            .validate()
            .into_iter()
            .find(|i| i.pointer == "/identity/operator")
            .expect("uppercase operator is a hard error");
        assert!(issue.is_hard());
    }

    /// Invalid header token is a hard config error.
    #[test]
    fn identity_bad_header_rejected() {
        let c = KbConfig::from_toml_str(
            r#"
            [identity]
            header = "Remote User"
        "#,
        )
        .unwrap();
        let issue = c
            .validate()
            .into_iter()
            .find(|i| i.pointer == "/identity/header")
            .expect("space in header is a hard error");
        assert!(issue.is_hard());
    }

    /// Uppercase users[].name is a hard config error.
    #[test]
    fn identity_uppercase_user_name_rejected() {
        let c = KbConfig::from_toml_str(
            r#"
            [identity]
            [[identity.users]]
            name = "Alice"
        "#,
        )
        .unwrap();
        let issue = c
            .validate()
            .into_iter()
            .find(|i| i.pointer == "/identity/users/0/name")
            .expect("uppercase user name is a hard error");
        assert!(issue.is_hard());
    }

    #[test]
    fn kb_atlas_section_parses_k_and_layout() {
        let toml_str = r#"
            [kb.canon]
            path = "/tmp/kb-canon"

            [kb.canon.atlas]
            k = 8
            layout = "pca"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let canon = KbName::new("canon").unwrap();
        let kb = c.kb.get(&canon).unwrap();
        let atlas = kb.atlas.as_ref().unwrap();
        assert_eq!(atlas.k, Some(8));
        assert_eq!(atlas.layout.as_deref(), Some("pca"));
    }

    #[test]
    fn kb_atlas_section_is_optional() {
        let toml_str = r#"
            [kb.canon]
            path = "/tmp/kb-canon"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let canon = KbName::new("canon").unwrap();
        let kb = c.kb.get(&canon).unwrap();
        assert!(kb.atlas.is_none());
    }

    // GC-D1 — `[kb.<name>.search] typo_tolerance` parses to `true`, and an
    // absent section (or kb) defaults to `false` — the flag is off unless
    // an operator opts a kb in explicitly.
    #[test]
    fn kb_search_section_parses_typo_tolerance() {
        let toml_str = r#"
            [kb.canon]
            path = "/tmp/kb-canon"

            [kb.canon.search]
            typo_tolerance = true
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let canon = KbName::new("canon").unwrap();
        let kb = c.kb.get(&canon).unwrap();
        assert!(kb.search.typo_tolerance);
    }

    #[test]
    fn kb_search_section_defaults_off() {
        let toml_str = r#"
            [kb.canon]
            path = "/tmp/kb-canon"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let canon = KbName::new("canon").unwrap();
        let kb = c.kb.get(&canon).unwrap();
        assert!(!kb.search.typo_tolerance, "typo_tolerance must default off");
    }

    // W2.9 — `[kb.<name>.resurface]` round-trips all five fields; an
    // absent section resolves to `None` (the atlas-section precedent).
    #[test]
    fn kb_resurface_section_parses_all_fields() {
        let toml_str = r#"
            [kb.canon]
            path = "/tmp/kb-canon"

            [kb.canon.resurface]
            comment_weight = 0.8
            read_weight = 0.2
            comment_saturation = 6
            read_halflife_days = 20.0
            score_floor = 0.1
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let canon = KbName::new("canon").unwrap();
        let kb = c.kb.get(&canon).unwrap();
        let rs = kb.resurface.as_ref().unwrap();
        assert_eq!(rs.comment_weight, Some(0.8));
        assert_eq!(rs.read_weight, Some(0.2));
        assert_eq!(rs.comment_saturation, Some(6));
        assert_eq!(rs.read_halflife_days, Some(20.0));
        assert_eq!(rs.score_floor, Some(0.1));
    }

    #[test]
    fn kb_resurface_section_is_optional() {
        let toml_str = r#"
            [kb.canon]
            path = "/tmp/kb-canon"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let canon = KbName::new("canon").unwrap();
        let kb = c.kb.get(&canon).unwrap();
        assert!(kb.resurface.is_none());
    }

    // A partial override (one field set) leaves the rest `None` on the
    // parsed section — `ResurfaceWeights::from_section` (kb-core
    // resurface.rs) is what falls the unset fields back to the shipped
    // defaults; this test only pins the TOML→struct parse.
    #[test]
    fn kb_resurface_section_partial_override_leaves_rest_none() {
        let toml_str = r#"
            [kb.canon]
            path = "/tmp/kb-canon"

            [kb.canon.resurface]
            comment_weight = 1.2
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let canon = KbName::new("canon").unwrap();
        let kb = c.kb.get(&canon).unwrap();
        let rs = kb.resurface.as_ref().unwrap();
        assert_eq!(rs.comment_weight, Some(1.2));
        assert!(rs.read_weight.is_none());
        assert!(rs.comment_saturation.is_none());
        assert!(rs.read_halflife_days.is_none());
        assert!(rs.score_floor.is_none());
    }

    // Nonsense values warn (never hard-reject — tuning knobs, not
    // architecture) at EVERY field's own pointer, mirroring the
    // `graph_boost` out-of-range precedent.
    #[test]
    fn validate_resurface_nonsense_values_warn_not_hard() {
        let mut c = KbConfig::default();
        let mut sec = kb_section_with_model(None);
        sec.path = PathBuf::from(".");
        sec.resurface = Some(ResurfaceSection {
            comment_weight: Some(-1.0),
            read_weight: Some(f32::NAN),
            comment_saturation: Some(0),
            read_halflife_days: Some(0.0),
            score_floor: Some(f32::NEG_INFINITY),
        });
        c.kb.insert(KbName::new("k").unwrap(), sec);
        let issues = c.validate();
        for pointer in [
            "/kb/k/resurface/comment_weight",
            "/kb/k/resurface/read_weight",
            "/kb/k/resurface/comment_saturation",
            "/kb/k/resurface/read_halflife_days",
            "/kb/k/resurface/score_floor",
        ] {
            assert!(
                issues.iter().any(|i| i.pointer == pointer && !i.is_hard()),
                "expected a warn at {pointer}: {issues:?}"
            );
        }
    }

    #[test]
    fn validate_resurface_absent_or_sane_values_produce_no_issues() {
        let mut c = KbConfig::default();
        let mut sec = kb_section_with_model(None);
        sec.path = PathBuf::from(".");
        sec.resurface = Some(ResurfaceSection {
            comment_weight: Some(0.8),
            read_weight: Some(0.2),
            comment_saturation: Some(6),
            read_halflife_days: Some(20.0),
            score_floor: Some(0.1),
        });
        c.kb.insert(KbName::new("k").unwrap(), sec);
        let issues = c.validate();
        assert!(
            issues
                .iter()
                .all(|i| !i.pointer.starts_with("/kb/k/resurface")),
            "sane resurface weights must not raise any issue: {issues:?}"
        );
    }

    #[test]
    fn kb_section_with_path() {
        let toml_str = r#"
            [daemon]
            name = "smoke"

            [kb.canon]
            path = "/tmp/kb-canon"
            skip_patterns = ["*.tmp", ".git"]

            [kb.canon.ui]
            theme = "ink"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        assert_eq!(c.daemon.name.as_deref(), Some("smoke"));

        let canon = KbName::new("canon").unwrap();
        let kb = c.kb.get(&canon).expect("canon section present");
        assert_eq!(kb.path, PathBuf::from("/tmp/kb-canon"));
        assert_eq!(kb.skip_patterns, vec!["*.tmp", ".git"]);
        assert_eq!(kb.ui.theme.as_deref(), Some("ink"));
    }

    #[test]
    fn invalid_kb_name_rejected() {
        let toml_str = r#"
            [kb."Bad Name"]
            path = "/tmp/x"
        "#;
        let result = KbConfig::from_toml_str(toml_str);
        assert!(result.is_err());
    }

    #[test]
    fn save_load_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("kb.toml");

        let mut c = KbConfig::default();
        c.daemon.name = Some("smoke".into());
        c.kb.insert(
            KbName::new("canon").unwrap(),
            KbSection {
                path: PathBuf::from("/tmp/canon"),
                skip_patterns: vec![".git".into()],
                ui: UiSection::default(),
                embedding_model: None,
                reranker_model: None,
                chunked_embeddings: false,
                graph_boost: None,
                outbound: None,
                atlas: None,
                templates: std::collections::BTreeMap::new(),
                memory_scope: Some("global".into()),
                project_slugs: Vec::new(),
                default_search_category: Some("memory-session".into()),
                code_url: None,
                code_repos: Default::default(),
                decay_policy: None,
                versions: None,
                git_dir: None,
                git_prefix: None,
                reading_progress: None,
                search: Default::default(),
                indexable_extensions: None,
                reconcile_secs: None,
                capture_dir: None,
                resurface: None,
                slo: None,
                id_patterns: Vec::new(),
            },
        );
        c.save(&path).unwrap();

        let back = KbConfig::load(&path).unwrap();
        assert_eq!(back.daemon.name, c.daemon.name);
        assert_eq!(back.kb.len(), 1);
        // M2 — memory_scope survives the TOML round-trip.
        let kb = back.kb.get(&KbName::new("canon").unwrap()).unwrap();
        assert_eq!(kb.memory_scope.as_deref(), Some("global"));
        // R0-opt-in — default_search_category survives the TOML round-trip.
        assert_eq!(
            kb.default_search_category.as_deref(),
            Some("memory-session")
        );
    }

    #[test]
    fn memory_scope_parses_from_toml() {
        let toml_str = r#"
            [kb.mem]
            path = "/tmp/mem"
            memory_scope = "project"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let kb = c.kb.get(&KbName::new("mem").unwrap()).unwrap();
        assert_eq!(kb.memory_scope.as_deref(), Some("project"));
    }

    #[test]
    fn corpus_kind_table() {
        let cfg = KbConfig::from_toml_str(
            r#"
            [kb.notes]
            path = "/srv/notes"
            [kb.memory]
            path = "/srv/memory"
            memory_scope = "global"
            [kb.memory-alpha]
            path = "/srv/memory-alpha"
            memory_scope = "project"
            [kb.memory-notes]
            path = "/srv/memory-notes"
            [kb.sessions]
            path = "/srv/sessions"
            memory_scope = "global"
            [kb.transcripts]
            path = "/srv/transcripts"
            default_search_category = "memory-session"
            [kb.uploads]
            path = "/srv/uploads"
            [terminal.files]
            kb = "uploads"
            "#,
        )
        .unwrap();
        for (name, want) in [
            ("notes", CorpusKind::Documents),
            ("memory", CorpusKind::Memory),
            ("memory-alpha", CorpusKind::Memory),
            // A name alone never makes a memory corpus.
            ("memory-notes", CorpusKind::Documents),
            // Sessions is tested before the scope.
            ("sessions", CorpusKind::Sessions),
            ("transcripts", CorpusKind::Sessions),
            ("uploads", CorpusKind::Files),
            ("no-such-kb", CorpusKind::Documents),
        ] {
            assert_eq!(cfg.corpus_kind(name), want, "{name}");
        }
        // The display kind does not relax the exposure floor.
        assert!(cfg.reader_refusal("memory-notes").is_some());
        assert!(cfg.guest_refusal("memory-notes").is_some());

        // The shape the setup command writes (no scope at all), and no
        // [terminal.files]: the same name is then an ordinary corpus.
        let bare = KbConfig::from_toml_str(
            "[kb.sessions]\npath = \"/srv/sessions\"\n[kb.uploads]\npath = \"/srv/uploads\"\n",
        )
        .unwrap();
        assert_eq!(bare.corpus_kind("sessions"), CorpusKind::Sessions);
        assert_eq!(bare.corpus_kind("uploads"), CorpusKind::Documents);
    }

    #[test]
    fn corpus_kind_is_lowercase_on_the_wire() {
        for (kind, want) in [
            (CorpusKind::Documents, "\"documents\""),
            (CorpusKind::Memory, "\"memory\""),
            (CorpusKind::Sessions, "\"sessions\""),
            (CorpusKind::Files, "\"files\""),
        ] {
            assert_eq!(serde_json::to_string(&kind).unwrap(), want);
        }
    }

    #[test]
    fn absent_memory_scope_defaults_none() {
        let toml_str = r#"
            [kb.plain]
            path = "/tmp/plain"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let kb = c.kb.get(&KbName::new("plain").unwrap()).unwrap();
        assert!(kb.memory_scope.is_none());
    }

    #[test]
    fn project_slugs_defaults_empty_and_parses() {
        let plain = r#"
            [kb.plain]
            path = "/tmp/plain"
        "#;
        let c = KbConfig::from_toml_str(plain).unwrap();
        let kb = c.kb.get(&KbName::new("plain").unwrap()).unwrap();
        assert!(kb.project_slugs.is_empty());

        let aliased = r#"
            [kb.memory-acme]
            path = "/tmp/m"
            memory_scope = "project"
            project_slugs = ["storefront", "acme-iac"]
        "#;
        let c = KbConfig::from_toml_str(aliased).unwrap();
        let kb = c.kb.get(&KbName::new("memory-acme").unwrap()).unwrap();
        assert_eq!(
            kb.project_slugs,
            vec!["storefront".to_string(), "acme-iac".to_string()]
        );
    }

    #[test]
    fn id_patterns_defaults_empty_and_parses() {
        let plain = r#"
            [kb.plain]
            path = "/tmp/plain"
        "#;
        let c = KbConfig::from_toml_str(plain).unwrap();
        let kb = c.kb.get(&KbName::new("plain").unwrap()).unwrap();
        assert!(kb.id_patterns.is_empty());

        let with = r#"
            [kb.tickets]
            path = "/tmp/t"
            id_patterns = ["^\\d{4}-\\d{2}-\\d{2}-[a-z0-9-]+$", "(unclosed"]
        "#;
        let c = KbConfig::from_toml_str(with).unwrap();
        let kb = c.kb.get(&KbName::new("tickets").unwrap()).unwrap();
        assert_eq!(
            kb.id_patterns,
            vec![
                r"^\d{4}-\d{2}-\d{2}-[a-z0-9-]+$".to_string(),
                "(unclosed".to_string(),
            ]
        );
    }

    #[test]
    fn default_search_category_parses_from_toml() {
        let toml_str = r#"
            [kb.sessions]
            path = "/tmp/sessions"
            default_search_category = "memory-session"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let kb = c.kb.get(&KbName::new("sessions").unwrap()).unwrap();
        assert_eq!(
            kb.default_search_category.as_deref(),
            Some("memory-session")
        );
    }

    #[test]
    fn absent_default_search_category_defaults_none() {
        let toml_str = r#"
            [kb.plain]
            path = "/tmp/plain"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let kb = c.kb.get(&KbName::new("plain").unwrap()).unwrap();
        assert!(kb.default_search_category.is_none());
    }

    // ---- DCB W1.B — `[kb.*] code_url` ----

    #[test]
    fn code_url_parses_from_toml() {
        let toml_str = r#"
            [kb.platform]
            path = "/tmp/platform"
            code_url = "https://kbc.example.com"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let kb = c.kb.get(&KbName::new("platform").unwrap()).unwrap();
        assert_eq!(kb.code_url.as_deref(), Some("https://kbc.example.com"));
    }

    // --- CT-F5 [kb.*.slo] -----------------------------------------------

    #[test]
    fn slo_section_parses_recall_coverage_window_days() {
        let parse = |body: &str| {
            let toml_str = format!("[kb.notes]\npath = \"/tmp/notes\"\n[kb.notes.slo]\n{body}\n");
            KbConfig::from_toml_str(&toml_str).unwrap()
        };
        let window = |c: &KbConfig| {
            c.kb.get(&KbName::new("notes").unwrap())
                .unwrap()
                .slo
                .unwrap()
                .recall_window_days()
        };
        // Absent key (and absent section values) = 7, byte-identical default.
        let c = parse("recall_coverage_pct = 85");
        assert_eq!(window(&c), 7);
        assert!(slo_issues(&c).is_empty());
        let c = parse("recall_coverage_window_days = 14");
        assert_eq!(window(&c), 14);
        assert!(slo_issues(&c).is_empty());
        // 0 and above-max clamp, with a warning, never an error.
        let c = parse("recall_coverage_window_days = 0");
        assert_eq!(window(&c), 1);
        assert_eq!(slo_issues(&c).len(), 1);
        let c = parse("recall_coverage_window_days = 100000");
        assert_eq!(window(&c), 365);
        assert_eq!(slo_issues(&c).len(), 1);
        let c = parse("recall_coverage_window_days = -3");
        assert_eq!(window(&c), 1);
        // It is a window, not a target.
        let t =
            c.kb.get(&KbName::new("notes").unwrap())
                .unwrap()
                .slo
                .unwrap()
                .targets();
        assert_eq!(t, crate::slo::SloTargets::default());
    }

    #[test]
    fn slo_section_parses_from_toml() {
        let toml_str = r#"
            [kb.notes]
            path = "/tmp/notes"

            [kb.notes.slo]
            coderef_resolution_pct = 80.0
            orphan_kb_sessions = 0
            ledger_parse_failure_pct = 1.5
            capture_freshness_hours = 48
            recall_coverage_pct = 85
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let kb = c.kb.get(&KbName::new("notes").unwrap()).unwrap();
        let t = kb.slo.expect("section present").targets();
        assert_eq!(t.recall_coverage_pct, Some(85.0));
        assert_eq!(t.coderef_resolution_pct, Some(80.0));
        assert_eq!(t.orphan_kb_sessions, Some(0.0));
        assert_eq!(t.ledger_parse_failure_pct, Some(1.5));
        assert_eq!(t.capture_freshness_hours, Some(48.0));
        // Filtered to `/slo/` pointers: the fixture's `path` doesn't exist on
        // disk, which validate() warns about independently of this section.
        assert!(
            slo_issues(&c).is_empty(),
            "a sane target set warns nothing: {:?}",
            slo_issues(&c)
        );
    }

    /// Only the `[kb.*.slo]` validation issues — every fixture here uses a
    /// non-existent `path`, whose own warn is unrelated noise.
    fn slo_issues(c: &KbConfig) -> Vec<ValidationIssue> {
        c.validate()
            .into_iter()
            .filter(|i| i.pointer.contains("/slo/"))
            .collect()
    }

    /// Every key is independently optional: a section naming ONE target still
    /// yields a full four-indicator report, three of them measured-but-unjudged.
    #[test]
    fn a_partial_slo_section_leaves_the_other_targets_none() {
        let toml_str = r#"
            [kb.notes]
            path = "/tmp/notes"

            [kb.notes.slo]
            capture_freshness_hours = 6
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let t =
            c.kb.get(&KbName::new("notes").unwrap())
                .unwrap()
                .slo
                .expect("section present")
                .targets();
        assert_eq!(t.capture_freshness_hours, Some(6.0));
        assert_eq!(t.coderef_resolution_pct, None);
        assert_eq!(t.orphan_kb_sessions, None);
        assert_eq!(t.ledger_parse_failure_pct, None);
    }

    #[test]
    fn absent_slo_section_is_none_and_yields_empty_targets() {
        let toml_str = r#"
            [kb.plain]
            path = "/tmp/plain"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let kb = c.kb.get(&KbName::new("plain").unwrap()).unwrap();
        assert!(kb.slo.is_none());
        assert_eq!(
            kb.slo.unwrap_or_default().targets(),
            crate::slo::SloTargets::default()
        );
    }

    /// Warn-and-apply-VERBATIM (the `graph_boost` precedent) — never a hard
    /// reject, never a silent clamp.
    #[test]
    fn nonsensical_slo_targets_warn_but_still_parse() {
        let toml_str = r#"
            [kb.notes]
            path = "/tmp/notes"

            [kb.notes.slo]
            coderef_resolution_pct = 140.0
            orphan_kb_sessions = -3
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let issues = slo_issues(&c);
        assert_eq!(issues.len(), 2, "{issues:?}");
        assert!(
            issues.iter().all(|i| !i.is_hard()),
            "an out-of-range target must never fail boot: {issues:?}"
        );
        assert!(issues
            .iter()
            .any(|i| i.pointer == "/kb/notes/slo/coderef_resolution_pct"));
        assert!(issues
            .iter()
            .any(|i| i.pointer == "/kb/notes/slo/orphan_kb_sessions"));
        // Applied verbatim: the parse keeps exactly what was written.
        let t =
            c.kb.get(&KbName::new("notes").unwrap())
                .unwrap()
                .slo
                .unwrap()
                .targets();
        assert_eq!(t.coderef_resolution_pct, Some(140.0));
        assert_eq!(t.orphan_kb_sessions, Some(-3.0));
    }

    #[test]
    fn absent_code_url_defaults_none() {
        let toml_str = r#"
            [kb.plain]
            path = "/tmp/plain"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let kb = c.kb.get(&KbName::new("plain").unwrap()).unwrap();
        assert!(kb.code_url.is_none());
    }

    #[test]
    fn code_url_survives_toml_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("kb.toml");

        let mut c = KbConfig::default();
        c.daemon.name = Some("smoke".into());
        c.kb.insert(
            KbName::new("platform").unwrap(),
            KbSection {
                path: PathBuf::from("/tmp/platform"),
                skip_patterns: Vec::new(),
                ui: UiSection::default(),
                embedding_model: None,
                reranker_model: None,
                chunked_embeddings: false,
                graph_boost: None,
                outbound: None,
                atlas: None,
                templates: std::collections::BTreeMap::new(),
                memory_scope: None,
                project_slugs: Vec::new(),
                default_search_category: None,
                code_url: Some("https://kbc.example.com".into()),
                code_repos: Default::default(),
                decay_policy: None,
                versions: None,
                git_dir: None,
                git_prefix: None,
                reading_progress: None,
                search: Default::default(),
                indexable_extensions: None,
                reconcile_secs: None,
                capture_dir: None,
                resurface: None,
                slo: None,
                id_patterns: Vec::new(),
            },
        );
        c.save(&path).unwrap();

        let back = KbConfig::load(&path).unwrap();
        let kb = back.kb.get(&KbName::new("platform").unwrap()).unwrap();
        assert_eq!(kb.code_url.as_deref(), Some("https://kbc.example.com"));
    }

    #[test]
    fn reading_progress_parses_and_defaults_on() {
        let toml_str = r#"
            [kb.off]
            path = "/tmp/off"
            reading_progress = false

            [kb.plain]
            path = "/tmp/plain"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let off = c.kb.get(&KbName::new("off").unwrap()).unwrap();
        assert_eq!(off.reading_progress, Some(false));
        assert!(!off.reading_progress_enabled());
        let plain = c.kb.get(&KbName::new("plain").unwrap()).unwrap();
        assert!(plain.reading_progress.is_none());
        assert!(plain.reading_progress_enabled(), "default ON when unset");
    }

    #[test]
    fn daemons_config_parses_entries() {
        let toml_str = r#"
            [daemon.work]
            endpoint = "http://127.0.0.1:4000"

            [daemon.research]
            endpoint = "http://research.local:4000"
        "#;
        let d: DaemonsConfig = toml::from_str(toml_str).unwrap();
        assert_eq!(d.daemon.len(), 2);
        assert_eq!(d.daemon["work"].endpoint, "http://127.0.0.1:4000");
    }

    #[test]
    fn daemons_default_local_is_localhost_4000() {
        let d = DaemonsConfig::default_local();
        assert_eq!(d.daemon.len(), 1);
        assert_eq!(d.daemon["local"].endpoint, "http://127.0.0.1:4000");
    }

    #[test]
    fn daemons_load_or_default_falls_back_when_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("nope.toml");
        let d = DaemonsConfig::load_or_default(&missing);
        assert_eq!(d.daemon.len(), 1);
    }

    #[test]
    fn indexer_section_defaults_when_absent() {
        let c = KbConfig::from_toml_str("").unwrap();
        assert!(c.indexer.debounce_ms.is_none());
        assert!(c.indexer.reconcile_secs.is_none());
        let _guard = ENV_TEST_LOCK.lock().unwrap();
        std::env::remove_var("KB_DEBOUNCE_MS");
        std::env::remove_var("KB_RECONCILE_SECS");
        assert_eq!(
            c.indexer.resolved_debounce_ms(),
            crate::watcher::DEFAULT_DEBOUNCE_MS,
        );
        assert_eq!(
            c.indexer.resolved_reconcile_secs(),
            IndexerSection::DEFAULT_RECONCILE_SECS,
        );
    }

    #[test]
    fn indexer_section_parses_config_values() {
        let toml_str = r#"
            [indexer]
            debounce_ms = 800
            reconcile_secs = 30
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let _guard = ENV_TEST_LOCK.lock().unwrap();
        std::env::remove_var("KB_DEBOUNCE_MS");
        std::env::remove_var("KB_RECONCILE_SECS");
        assert_eq!(c.indexer.resolved_debounce_ms(), 800);
        assert_eq!(c.indexer.resolved_reconcile_secs(), 30);
    }

    #[test]
    fn indexer_section_env_overrides_config() {
        let toml_str = r#"
            [indexer]
            debounce_ms = 800
            reconcile_secs = 30
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let _guard = ENV_TEST_LOCK.lock().unwrap();
        std::env::set_var("KB_DEBOUNCE_MS", "150");
        std::env::set_var("KB_RECONCILE_SECS", "0");
        let dbms = c.indexer.resolved_debounce_ms();
        let rsecs = c.indexer.resolved_reconcile_secs();
        std::env::remove_var("KB_DEBOUNCE_MS");
        std::env::remove_var("KB_RECONCILE_SECS");
        assert_eq!(dbms, 150);
        assert_eq!(rsecs, 0, "reconcile_secs=0 disables the pass");
    }

    // ---- PF-I1 — resolved_reconcile_secs_for precedence chain ----
    //
    // Config-only ladder (per-kb override vs. `[indexer]` vs. default) is
    // covered here without touching env; env-trumps-everything is covered
    // separately using the same `ENV_TEST_LOCK` pattern as
    // `indexer_section_env_overrides_config` above.

    #[test]
    fn resolved_reconcile_secs_for_defaults_to_daemon_value_when_kb_unset() {
        let c = KbConfig::from_toml_str("[indexer]\nreconcile_secs = 45\n").unwrap();
        let kb = kb_section_with_model(None);
        assert!(kb.reconcile_secs.is_none());
        let _guard = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::remove_var("KB_RECONCILE_SECS");
        assert_eq!(c.indexer.resolved_reconcile_secs_for(&kb), 45);
    }

    #[test]
    fn resolved_reconcile_secs_for_per_kb_override_wins_over_indexer_section() {
        let c = KbConfig::from_toml_str("[indexer]\nreconcile_secs = 45\n").unwrap();
        let mut kb = kb_section_with_model(None);
        kb.reconcile_secs = Some(10);
        let _guard = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::remove_var("KB_RECONCILE_SECS");
        assert_eq!(c.indexer.resolved_reconcile_secs_for(&kb), 10);
    }

    #[test]
    fn resolved_reconcile_secs_for_falls_back_to_default_when_unset_everywhere() {
        let c = KbConfig::from_toml_str("").unwrap();
        let kb = kb_section_with_model(None);
        let _guard = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::remove_var("KB_RECONCILE_SECS");
        assert_eq!(
            c.indexer.resolved_reconcile_secs_for(&kb),
            IndexerSection::DEFAULT_RECONCILE_SECS,
        );
    }

    #[test]
    fn resolved_reconcile_secs_for_env_trumps_per_kb_override() {
        let c = KbConfig::from_toml_str("[indexer]\nreconcile_secs = 45\n").unwrap();
        let mut kb = kb_section_with_model(None);
        kb.reconcile_secs = Some(10);
        let _guard = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("KB_RECONCILE_SECS", "0");
        let resolved = c.indexer.resolved_reconcile_secs_for(&kb);
        std::env::remove_var("KB_RECONCILE_SECS");
        assert_eq!(
            resolved, 0,
            "KB_RECONCILE_SECS env still trumps the per-kb override (the escape hatch)",
        );
    }

    #[test]
    fn storage_section_absent_resolves_capped_shipped_defaults() {
        let c = KbConfig::from_toml_str("").unwrap();
        assert_eq!(
            c.storage.resolved_lance_index_cache_mb(),
            StorageSection::DEFAULT_LANCE_INDEX_CACHE_MB
        );
        assert_eq!(
            c.storage.resolved_lance_metadata_cache_mb(),
            StorageSection::DEFAULT_LANCE_METADATA_CACHE_MB
        );
        assert_eq!(
            c.storage.resolved_index_rebuild_min_secs(),
            StorageSection::DEFAULT_INDEX_REBUILD_MIN_SECS
        );
    }

    #[test]
    fn storage_section_parses_config_values_and_zero_opts_out() {
        let toml_str = r#"
            [storage]
            lance_index_cache_mb = 512
            lance_metadata_cache_mb = 128
            index_rebuild_min_secs = 60
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        assert_eq!(c.storage.resolved_lance_index_cache_mb(), 512);
        assert_eq!(c.storage.resolved_lance_metadata_cache_mb(), 128);
        assert_eq!(c.storage.resolved_index_rebuild_min_secs(), 60);

        // Explicit 0 = opt out to pre-knob lance behavior (uncapped caches,
        // rebuild on every dirty) — NOT the shipped capped defaults.
        let c = KbConfig::from_toml_str(
            "[storage]\nlance_index_cache_mb = 0\nindex_rebuild_min_secs = 0\n",
        )
        .unwrap();
        assert_eq!(c.storage.resolved_lance_index_cache_mb(), 0);
        assert_eq!(c.storage.resolved_index_rebuild_min_secs(), 0);
        // Unset knobs still resolve to their shipped defaults.
        assert_eq!(
            c.storage.resolved_lance_metadata_cache_mb(),
            StorageSection::DEFAULT_LANCE_METADATA_CACHE_MB
        );
    }

    #[test]
    fn resolved_watch_mode_and_poll_interval_precedence() {
        use crate::watcher::{WatchMode, DEFAULT_POLL_INTERVAL_MS};
        let c = KbConfig::from_toml_str("[indexer]\nwatch_mode = \"poll\"\n").unwrap();
        let _guard = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::remove_var("KB_WATCH_MODE");
        std::env::remove_var("KB_POLL_INTERVAL_MS");
        // config value honoured when no env
        assert_eq!(c.indexer.resolved_watch_mode(), WatchMode::Poll);
        // empty env must NOT mask the configured value
        std::env::set_var("KB_WATCH_MODE", "");
        assert_eq!(c.indexer.resolved_watch_mode(), WatchMode::Poll);
        // non-empty env wins
        std::env::set_var("KB_WATCH_MODE", "native");
        assert_eq!(c.indexer.resolved_watch_mode(), WatchMode::Native);
        std::env::remove_var("KB_WATCH_MODE");
        // poll interval: default, env override, and invalid/zero → default
        assert_eq!(
            c.indexer.resolved_poll_interval_ms(),
            DEFAULT_POLL_INTERVAL_MS
        );
        std::env::set_var("KB_POLL_INTERVAL_MS", "500");
        assert_eq!(c.indexer.resolved_poll_interval_ms(), 500);
        std::env::set_var("KB_POLL_INTERVAL_MS", "0");
        assert_eq!(
            c.indexer.resolved_poll_interval_ms(),
            DEFAULT_POLL_INTERVAL_MS
        );
        std::env::remove_var("KB_POLL_INTERVAL_MS");
    }

    /// Serialises env-touching tests so they don't trample each
    /// other's `KB_*` vars when run with `--test-threads > 1`.
    static ENV_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn daemon_entry_base_url_trims_trailing_slash() {
        let e = DaemonEntry {
            endpoint: "http://x:4000/".to_string(),
        };
        assert_eq!(e.base_url(), "http://x:4000");
        let e2 = DaemonEntry {
            endpoint: "http://x:4000".to_string(),
        };
        assert_eq!(e2.base_url(), "http://x:4000");
    }

    #[test]
    fn share_section_absent_is_empty() {
        let c = KbConfig::from_toml_str("").unwrap();
        assert!(c.share.cloudflare.is_none());
        assert!(c.share.github.is_none());
        assert!(c.share.live_origin.is_none());
    }

    #[test]
    fn share_section_parses_cloudflare_and_github() {
        let toml_str = r#"
            [share]
            live_origin = "https://kb.example.com"

            [share.cloudflare]
            account_id = "acc123"
            team_domain = "myteam.cloudflareaccess.com"
            google_idp = "uuid-g"

            [share.github]
            owner = "octocat"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        let cf = c.share.cloudflare.as_ref().unwrap();
        assert_eq!(cf.account_id, "acc123");
        assert_eq!(cf.team_domain, "myteam.cloudflareaccess.com");
        assert_eq!(cf.google_idp.as_deref(), Some("uuid-g"));
        assert!(cf.github_idp.is_none());
        assert_eq!(cf.api_token_env, "KB_CF_API_TOKEN"); // default
        let gh = c.share.github.as_ref().unwrap();
        assert_eq!(gh.owner, "octocat");
        assert_eq!(gh.token_env, "KB_GH_TOKEN"); // default
        assert_eq!(
            c.share.live_origin.as_deref(),
            Some("https://kb.example.com")
        );
    }

    #[test]
    fn share_custom_token_env_name() {
        let toml_str = r#"
            [share.cloudflare]
            account_id = "a"
            team_domain = "t.cloudflareaccess.com"
            api_token_env = "MY_CF_TOKEN"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        assert_eq!(c.share.cloudflare.unwrap().api_token_env, "MY_CF_TOKEN");
    }

    #[test]
    fn read_secret_env_errors_when_unset_with_hint() {
        // Uniquely-named var that won't be set; read-only, no env mutation.
        let res = read_secret_env("KB_TEST_DEFINITELY_UNSET_XYZ", "Test secret");
        let err = res.unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("KB_TEST_DEFINITELY_UNSET_XYZ"));
        assert!(msg.contains("Test secret"));
    }

    // ---- D1 — resolved_embedding_model precedence chain ----

    fn kb_section_with_model(model: Option<&str>) -> KbSection {
        KbSection {
            path: PathBuf::from("/tmp/x"),
            skip_patterns: Vec::new(),
            ui: Default::default(),
            embedding_model: model.map(str::to_string),
            reranker_model: None,
            chunked_embeddings: false,
            graph_boost: None,
            outbound: None,
            atlas: None,
            templates: Default::default(),
            memory_scope: None,
            project_slugs: Vec::new(),
            default_search_category: None,
            code_url: None,
            code_repos: Default::default(),
            decay_policy: None,
            versions: None,
            git_dir: None,
            git_prefix: None,
            reading_progress: None,
            search: Default::default(),
            indexable_extensions: None,
            reconcile_secs: None,
            capture_dir: None,
            resurface: None,
            slo: None,
            id_patterns: Vec::new(),
        }
    }

    #[test]
    fn defaults_section_round_trips_through_toml() {
        let toml_str = r#"
            [defaults]
            embedding_model = "bge-large-en-v1.5"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        assert_eq!(
            c.defaults.embedding_model.as_deref(),
            Some("bge-large-en-v1.5")
        );
        // Re-serialise + re-parse: same value.
        let body = c.to_string_pretty().unwrap();
        let c2 = KbConfig::from_toml_str(&body).unwrap();
        assert_eq!(c.defaults.embedding_model, c2.defaults.embedding_model);
    }

    #[test]
    fn defaults_section_optional_and_defaults_to_none() {
        let c = KbConfig::from_toml_str("").unwrap();
        assert!(c.defaults.embedding_model.is_none());
    }

    #[test]
    fn resolved_embedding_model_per_kb_wins() {
        let mut c = KbConfig::default();
        c.defaults.embedding_model = Some("bge-base-en-v1.5".into());
        let kb = kb_section_with_model(Some("bge-large-en-v1.5"));
        assert_eq!(
            c.resolved_embedding_model(&kb),
            Some("bge-large-en-v1.5"),
            "per-kb must beat [defaults]"
        );
    }

    #[test]
    fn resolved_embedding_model_defaults_when_kb_omits() {
        let mut c = KbConfig::default();
        c.defaults.embedding_model = Some("bge-large-en-v1.5".into());
        let kb = kb_section_with_model(None);
        assert_eq!(
            c.resolved_embedding_model(&kb),
            Some("bge-large-en-v1.5"),
            "[defaults] fires when kb omits embedding_model"
        );
    }

    #[test]
    fn resolved_embedding_model_falls_back_to_registry_default() {
        let c = KbConfig::default();
        let kb = kb_section_with_model(None);
        let registry = crate::embed::default_model().name;
        assert_eq!(
            c.resolved_embedding_model(&kb),
            Some(registry),
            "with neither per-kb nor [defaults], the registry default fires"
        );
        assert_eq!(registry, "bge-small-en-v1.5", "today's registry default");
    }

    #[test]
    fn resolved_embedding_model_unknown_name_skips_layer() {
        // Unknown name in [defaults] doesn't pre-empt the registry fallback,
        // and unknown name on the kb doesn't pre-empt [defaults].
        let mut c = KbConfig::default();
        c.defaults.embedding_model = Some("bge-base-en-v1.5".into());
        let kb = kb_section_with_model(Some("not-a-real-model"));
        assert_eq!(
            c.resolved_embedding_model(&kb),
            Some("bge-base-en-v1.5"),
            "unknown per-kb name falls through to [defaults]"
        );

        c.defaults.embedding_model = Some("also-not-real".into());
        let kb = kb_section_with_model(Some("still-not-real"));
        assert_eq!(
            c.resolved_embedding_model(&kb),
            Some("bge-small-en-v1.5"),
            "unknown at every configured layer falls through to registry default"
        );
    }

    #[test]
    fn resolved_embedding_model_respects_disable_fallback() {
        let mut c = KbConfig::default();
        c.defaults.disable_embedder_fallback = true;
        let kb = kb_section_with_model(None);
        assert_eq!(
            c.resolved_embedding_model(&kb),
            None,
            "disable_embedder_fallback suppresses the registry default"
        );

        // Per-kb still wins.
        let kb = kb_section_with_model(Some("bge-large-en-v1.5"));
        assert_eq!(
            c.resolved_embedding_model(&kb),
            Some("bge-large-en-v1.5"),
            "disable_embedder_fallback does not override an explicit per-kb model"
        );

        // [defaults] still fires.
        c.defaults.embedding_model = Some("bge-base-en-v1.5".into());
        let kb = kb_section_with_model(None);
        assert_eq!(
            c.resolved_embedding_model(&kb),
            Some("bge-base-en-v1.5"),
            "disable_embedder_fallback does not override an explicit [defaults] model"
        );
    }

    #[test]
    fn resolved_embedding_model_validates_all_three_layers() {
        // Sanity: every name returned must be in the registry, regardless
        // of which layer fired.
        let mut c = KbConfig::default();
        let kb = kb_section_with_model(None);
        let resolved = c.resolved_embedding_model(&kb).unwrap();
        assert!(crate::embed::model_info(resolved).is_some());

        c.defaults.embedding_model = Some("bge-base-en-v1.5".into());
        let kb = kb_section_with_model(Some("bge-large-en-v1.5"));
        let resolved = c.resolved_embedding_model(&kb).unwrap();
        assert!(crate::embed::model_info(resolved).is_some());
    }

    // ---- X1 (v0.24) — indexable-extension map: config parse + precedence +
    // validate ----

    fn ext_table(pairs: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn indexable_extensions_round_trip_through_toml() {
        let toml_str = r#"
            [indexer.indexable_extensions]
            txt = "markdown"
            html = "html"

            [kb.canon]
            path = "/tmp/canon"
            [kb.canon.indexable_extensions]
            rst = "markdown"
        "#;
        let c = KbConfig::from_toml_str(toml_str).unwrap();
        assert_eq!(
            c.indexer
                .indexable_extensions
                .as_ref()
                .unwrap()
                .get("txt")
                .map(String::as_str),
            Some("markdown")
        );
        let kb = &c.kb[&KbName::new("canon").unwrap()];
        assert_eq!(
            kb.indexable_extensions
                .as_ref()
                .unwrap()
                .get("rst")
                .map(String::as_str),
            Some("markdown")
        );
        // Re-serialise + re-parse round-trips the tables.
        let body = c.to_string_pretty().unwrap();
        let c2 = KbConfig::from_toml_str(&body).unwrap();
        assert_eq!(
            c.indexer.indexable_extensions,
            c2.indexer.indexable_extensions
        );
    }

    #[test]
    fn resolved_extension_map_defaults_to_builtin_when_unset() {
        let c = KbConfig::default();
        let kb = kb_section_with_model(None);
        let m = c.resolved_extension_map(&kb);
        assert_eq!(m, crate::extmap::ExtensionMap::default());
        assert!(m.is_indexable(std::path::Path::new("a.html")));
        assert!(!m.is_indexable(std::path::Path::new("a.txt")));
    }

    #[test]
    fn resolved_extension_map_daemon_layer_fires_when_kb_omits() {
        let mut c = KbConfig::default();
        c.indexer.indexable_extensions = Some(ext_table(&[("txt", "markdown")]));
        let kb = kb_section_with_model(None);
        let m = c.resolved_extension_map(&kb);
        assert_eq!(
            m.pipeline(std::path::Path::new("a.txt")),
            Some(crate::extmap::Pipeline::Markdown)
        );
        // The layer REPLACES (not merges) the built-in default: html is gone.
        assert!(!m.is_indexable(std::path::Path::new("a.html")));
    }

    #[test]
    fn resolved_extension_map_per_kb_wins_over_daemon() {
        let mut c = KbConfig::default();
        c.indexer.indexable_extensions = Some(ext_table(&[("txt", "markdown")]));
        let mut kb = kb_section_with_model(None);
        kb.indexable_extensions = Some(ext_table(&[("adoc", "html")]));
        let m = c.resolved_extension_map(&kb);
        assert_eq!(
            m.pipeline(std::path::Path::new("a.adoc")),
            Some(crate::extmap::Pipeline::Html)
        );
        // per-kb replaces the daemon layer entirely: txt is no longer mapped.
        assert!(!m.is_indexable(std::path::Path::new("a.txt")));
    }

    #[test]
    fn resolved_extension_map_skips_invalid_layer() {
        // A hand-edited invalid per-kb layer (one that skipped `validate`)
        // falls through to the daemon layer rather than crashing the boot.
        let mut c = KbConfig::default();
        c.indexer.indexable_extensions = Some(ext_table(&[("txt", "markdown")]));
        let mut kb = kb_section_with_model(None);
        kb.indexable_extensions = Some(ext_table(&[("pdf", "pdf")])); // unknown pipeline
        let m = c.resolved_extension_map(&kb);
        assert!(m.is_indexable(std::path::Path::new("a.txt")));
        assert!(!m.is_indexable(std::path::Path::new("a.pdf")));
    }

    #[test]
    fn validate_hard_rejects_unknown_daemon_pipeline() {
        let mut c = KbConfig::default();
        c.indexer.indexable_extensions = Some(ext_table(&[("pdf", "pdf")]));
        assert!(c
            .validate()
            .iter()
            .any(|i| i.pointer == "/indexer/indexable_extensions/pdf" && i.is_hard()));
    }

    #[test]
    fn validate_hard_rejects_bad_per_kb_extension_keys() {
        let mut c = KbConfig::default();
        let mut kb = kb_section_with_model(None);
        // A dotted key AND an unknown pipeline — both HARD.
        kb.indexable_extensions = Some(ext_table(&[(".txt", "markdown"), ("md", "nope")]));
        c.kb.insert(KbName::new("canon").unwrap(), kb);
        let issues = c.validate();
        assert!(issues
            .iter()
            .any(|i| i.pointer == "/kb/canon/indexable_extensions/.txt" && i.is_hard()));
        assert!(issues
            .iter()
            .any(|i| i.pointer == "/kb/canon/indexable_extensions/md" && i.is_hard()));
    }

    #[test]
    fn validate_git_binding_keys() {
        let issue = |dir: Option<&str>, prefix: Option<&str>| {
            let mut c = KbConfig::default();
            let mut kb = kb_section_with_model(None);
            kb.git_dir = dir.map(PathBuf::from);
            kb.git_prefix = prefix.map(str::to_string);
            c.kb.insert(KbName::new("canon").unwrap(), kb);
            c.validate()
                .iter()
                .any(|i| i.pointer == "/kb/canon/git_prefix" && i.is_hard())
        };
        assert!(issue(Some("/g"), Some("../escape")), "`..` is hard");
        assert!(issue(Some("/g"), Some("/abs")), "leading `/` is hard");
        assert!(issue(None, Some("docs")), "prefix without git_dir is hard");
        assert!(!issue(Some("/g"), Some("docs/research")));
        assert!(!issue(Some("/g"), None));
        assert!(!issue(None, None));
    }

    #[test]
    fn code_repos_parse_and_default_empty() {
        let c = KbConfig::from_toml_str(
            r#"
            [kb.sess]
            path = "/tmp/sess"
            code_repos = { "/work/example" = "example", "/work/example-two" = "two" }
            [kb.plain]
            path = "/tmp/plain"
        "#,
        )
        .unwrap();
        let sess = c.kb.get(&KbName::new("sess").unwrap()).unwrap();
        assert_eq!(sess.code_repos.len(), 2);
        assert_eq!(sess.code_repos["/work/example"], "example");
        let plain = c.kb.get(&KbName::new("plain").unwrap()).unwrap();
        assert!(plain.code_repos.is_empty());
        assert!(c.validate().iter().all(|i| !i.is_hard()));
    }

    #[test]
    fn code_repos_empty_serialises_byte_identically() {
        let mut c = KbConfig::default();
        c.kb.insert(KbName::new("canon").unwrap(), kb_section_with_model(None));
        let out = toml::to_string(&c).unwrap();
        assert!(!out.contains("code_repos"), "{out}");
        let mut c2 = c.clone();
        c2.kb
            .get_mut(&KbName::new("canon").unwrap())
            .unwrap()
            .code_repos
            .insert("/work/example".into(), "example".into());
        let out2 = toml::to_string(&c2).unwrap();
        assert!(out2.contains("code_repos"), "{out2}");
        let back = KbConfig::from_toml_str(&out2).unwrap();
        assert_eq!(
            back.kb.values().next().unwrap().code_repos["/work/example"],
            "example"
        );
    }

    #[test]
    fn validate_code_repos_entries() {
        let issue = |root: &str, repo: &str| {
            let mut c = KbConfig::default();
            let mut kb = kb_section_with_model(None);
            kb.code_repos.insert(root.to_string(), repo.to_string());
            c.kb.insert(KbName::new("canon").unwrap(), kb);
            c.validate()
                .iter()
                .any(|i| i.pointer == "/kb/canon/code_repos" && i.is_hard())
        };
        assert!(!issue("/work/example", "example"));
        assert!(!issue("/a/b.c/d", "Repo_1.x-y"));
        assert!(issue("work/example", "example"), "relative");
        assert!(issue("./work", "example"), "dot-relative");
        assert!(issue("/work/example/", "example"), "trailing slash");
        assert!(issue("/work//example", "example"), "double slash");
        assert!(issue("/work/../example", "example"), "dotdot");
        assert!(issue("/work/./example", "example"), "dot segment");
        assert!(issue("/", "example"), "root");
        assert!(issue("/work/ex\u{7}ample", "example"), "control char");
        assert!(issue("/work/example", ""), "empty name");
        assert!(issue("/work/example", "a/b"), "slash in name");
        assert!(issue("/work/example", ".."), "dotdot name");
        assert!(issue("/work/example", "-lead"), "leading dash");
        assert!(issue("/work/example", "sp ace"), "space");
    }

    #[test]
    fn validate_warns_on_git_dir_without_dot_git() {
        let warns = |dir: &std::path::Path| {
            let mut c = KbConfig::default();
            let mut kb = kb_section_with_model(None);
            kb.git_dir = Some(dir.to_path_buf());
            c.kb.insert(KbName::new("canon").unwrap(), kb);
            c.validate()
                .iter()
                .any(|i| i.pointer == "/kb/canon/git_dir" && !i.is_hard())
        };
        let tmp = tempfile::tempdir().unwrap();
        assert!(warns(&tmp.path().join("nonexistent")), "missing dir warns");
        assert!(warns(tmp.path()), "dir without .git warns");
        std::fs::create_dir(tmp.path().join(".git")).unwrap();
        assert!(!warns(tmp.path()), "dir with .git is quiet");
    }

    #[test]
    fn validate_accepts_valid_extension_maps() {
        let mut c = KbConfig::default();
        c.indexer.indexable_extensions = Some(ext_table(&[("txt", "markdown"), ("html", "html")]));
        let mut kb = kb_section_with_model(None);
        kb.indexable_extensions = Some(ext_table(&[("md", "markdown")]));
        c.kb.insert(KbName::new("canon").unwrap(), kb);
        assert!(
            c.validate().iter().all(|i| !i.is_hard()),
            "valid extension maps must produce no hard issues"
        );
    }

    #[test]
    fn validate_hard_rejects_empty_extension_tables() {
        // A present-but-empty table (distinct from `None`) maps nothing → the
        // reconcile delete pass would mass-delete the kb. Both layers must
        // HARD-reject it so the empty-map wipe is impossible at write time.
        let mut c = KbConfig::default();
        c.indexer.indexable_extensions = Some(ext_table(&[]));
        let mut kb = kb_section_with_model(None);
        kb.indexable_extensions = Some(ext_table(&[]));
        c.kb.insert(KbName::new("canon").unwrap(), kb);
        let issues = c.validate();
        assert!(
            issues
                .iter()
                .any(|i| i.pointer == "/indexer/indexable_extensions" && i.is_hard()),
            "an empty daemon-wide table is a HARD issue"
        );
        assert!(
            issues
                .iter()
                .any(|i| i.pointer == "/kb/canon/indexable_extensions" && i.is_hard()),
            "an empty per-kb table is a HARD issue"
        );
    }

    #[test]
    fn resolved_extension_map_skips_empty_layer() {
        // A hand-edited empty table (one that bypassed `validate`) must NOT
        // resolve to an empty map (which would make the reconcile delete pass
        // wipe the kb). It falls through: empty per-kb → daemon layer; empty
        // daemon + unset per-kb → the built-in default set.
        let mut c = KbConfig::default();
        c.indexer.indexable_extensions = Some(ext_table(&[("txt", "markdown")]));
        let mut kb = kb_section_with_model(None);
        kb.indexable_extensions = Some(ext_table(&[])); // empty per-kb → skip to daemon
        let m = c.resolved_extension_map(&kb);
        assert!(
            !m.is_empty(),
            "an empty layer must never resolve to an empty map"
        );
        assert!(m.is_indexable(std::path::Path::new("a.txt")));

        // Empty daemon layer AND unset per-kb → built-in default (never empty).
        let mut c2 = KbConfig::default();
        c2.indexer.indexable_extensions = Some(ext_table(&[]));
        let kb2 = kb_section_with_model(None);
        let m2 = c2.resolved_extension_map(&kb2);
        assert_eq!(m2, crate::extmap::ExtensionMap::default());
        assert!(m2.is_indexable(std::path::Path::new("a.html")));
    }

    // ---- CE1 — validate + save_preserving ----

    #[test]
    fn validate_refuses_a_kb_named_after_a_daemon_state_directory() {
        for name in crate::paths::RESERVED_KB_NAMES {
            let mut c = KbConfig::default();
            c.kb.insert(KbName::new(*name).unwrap(), kb_section_with_model(None));
            let issues = c.validate();
            assert!(
                issues
                    .iter()
                    .any(|i| i.is_hard() && i.pointer == format!("/kb/{name}")),
                "{name}: {issues:?}"
            );
        }
        // A name that merely contains a reserved word is an ordinary name.
        let mut c = KbConfig::default();
        c.kb.insert(
            KbName::new("export-notes").unwrap(),
            kb_section_with_model(None),
        );
        assert!(c.validate().iter().all(|i| !i.is_hard()));
    }

    #[test]
    fn validate_default_config_has_no_hard_issues() {
        let issues = KbConfig::default().validate();
        assert!(
            issues.iter().all(|i| !i.is_hard()),
            "default config must have no hard issues: {issues:?}"
        );
    }

    #[test]
    fn validate_webhook_loopback_ok_private_hard_fails() {
        let mut c = KbConfig {
            webhooks: Some(WebhooksSection {
                url: "http://127.0.0.1:9000/kb-hook".into(),
                types: vec!["artifact.indexed".into()],
                timeout_ms: None,
                allow_private: false,
            }),
            ..Default::default()
        };
        assert!(
            !c.validate()
                .iter()
                .any(|i| i.pointer == "/webhooks/url" && i.is_hard()),
            "loopback webhook must validate: {:?}",
            c.validate()
        );

        c.webhooks = Some(WebhooksSection {
            url: "http://10.0.0.1/hook".into(),
            types: vec!["artifact.indexed".into()],
            timeout_ms: None,
            allow_private: false,
        });
        assert!(
            c.validate()
                .iter()
                .any(|i| i.pointer == "/webhooks/url" && i.is_hard()),
            "RFC1918 without allow_private must hard-fail"
        );

        c.webhooks = Some(WebhooksSection {
            url: "http://10.0.0.1/hook".into(),
            types: vec!["artifact.indexed".into()],
            timeout_ms: None,
            allow_private: true,
        });
        assert!(
            !c.validate()
                .iter()
                .any(|i| i.pointer == "/webhooks/url" && i.is_hard()),
            "allow_private unlocks LAN"
        );
    }

    #[test]
    fn webhooks_allow_private_defaults_false_when_key_absent() {
        let toml = r#"
            [webhooks]
            url = "http://127.0.0.1:9/h"
            types = ["artifact.indexed"]
        "#;
        let c: KbConfig = toml::from_str(toml).expect("deserialize");
        let wh = c.webhooks.expect("webhooks present");
        assert!(
            !wh.allow_private,
            "missing allow_private must default false"
        );
    }

    #[test]
    fn ebook_section_names_a_folio_only_with_both_keys() {
        assert_eq!(KbConfig::from_toml_str("").unwrap().ebook, None);
        let ebook = |toml: &str| {
            KbConfig::from_toml_str(&format!("[ebook]\n{toml}"))
                .unwrap()
                .ebook
                .expect("section present")
        };
        let full = ebook(
            "author = \"Serena Bianchi\"\nlanguage = \"it\"\n\
             folio_url = \"https://folio.example.com/\"\n\
             folio_token_file = \"/etc/kb/folio-token\"\n",
        );
        assert_eq!(full.author.as_deref(), Some("Serena Bianchi"));
        assert_eq!(full.language.as_deref(), Some("it"));
        assert_eq!(
            full.folio(),
            Some((
                "https://folio.example.com",
                PathBuf::from("/etc/kb/folio-token")
            ))
        );
        for lone in [
            "",
            "folio_url = \"https://folio.example.com\"\n",
            "folio_token_file = \"/etc/kb/folio-token\"\n",
            "folio_url = \" \"\nfolio_token_file = \"/etc/kb/folio-token\"\n",
        ] {
            assert_eq!(ebook(lone).folio(), None, "{lone}");
        }
    }

    #[test]
    fn validate_reports_a_lone_folio_key_and_a_bad_address() {
        let issues = |toml: &str| -> Vec<(String, bool)> {
            KbConfig::from_toml_str(&format!("[ebook]\n{toml}"))
                .unwrap()
                .validate()
                .into_iter()
                .filter(|i| i.pointer.starts_with("/ebook"))
                .map(|i| (i.pointer.clone(), i.is_hard()))
                .collect()
        };
        let token = "folio_token_file = \"/etc/kb/folio-token\"\n";
        for fine in [
            "author = \"Elmer\"\n".to_string(),
            format!("folio_url = \"http://192.0.2.7:3000/folio\"\n{token}"),
        ] {
            assert!(issues(&fine).is_empty(), "{fine}");
        }
        assert_eq!(
            issues("folio_url = \"https://folio.example.com\"\n"),
            [("/ebook/folio_token_file".to_string(), false)]
        );
        assert_eq!(issues(token), [("/ebook/folio_url".to_string(), false)]);
        for bad in [
            "folio.example.com",
            "ftp://folio.example.com",
            "https://elmer:pass@folio.example.com",
            "https://folio.example.com/?a=1",
        ] {
            assert_eq!(
                issues(&format!("folio_url = \"{bad}\"\n{token}")),
                [("/ebook/folio_url".to_string(), true)],
                "{bad}"
            );
        }
    }

    #[test]
    fn notes_come_back_only_for_a_user_of_kb() {
        let issues = |toml: &str| -> Vec<(String, bool)> {
            KbConfig::from_toml_str(toml)
                .unwrap()
                .validate()
                .into_iter()
                .filter(|i| i.pointer.starts_with("/ebook"))
                .map(|i| (i.pointer.clone(), i.is_hard()))
                .collect()
        };
        let folio = "folio_url = \"https://folio.example.com\"\n\
                     folio_token_file = \"/etc/kb/folio-token\"\n";
        let users = "[identity]\noperator = \"serena\"\nusers = [{ name = \"elmer\" }]\n";
        for name in ["serena", "elmer", ""] {
            let toml = format!("{users}[ebook]\n{folio}notes_for = \"{name}\"\n");
            assert!(issues(&toml).is_empty(), "{name}");
        }
        for name in ["egon", "Serena"] {
            let toml = format!("{users}[ebook]\n{folio}notes_for = \"{name}\"\n");
            assert_eq!(
                issues(&toml),
                [("/ebook/notes_for".to_string(), true)],
                "{name:?}"
            );
        }
        assert_eq!(
            issues(&format!("{users}[ebook]\nnotes_for = \"serena\"\n")),
            [("/ebook/notes_for".to_string(), false)]
        );
    }

    #[test]
    fn a_filter_that_can_match_nothing_is_an_error_and_an_unknown_kb_a_warning() {
        let issues = |toml: &str| -> Vec<(String, bool, String)> {
            KbConfig::from_toml_str(&format!("[kb.libri]\npath = \"/tmp/a\"\n[ebook]\n{toml}"))
                .unwrap()
                .validate()
                .into_iter()
                .filter(|i| i.pointer.starts_with("/ebook"))
                .map(|i| (i.pointer.clone(), i.is_hard(), i.message))
                .collect()
        };
        for fine in [
            "libri/**/lavorazione/**",
            "libri/faro.md",
            "*/bozze/*",
            "lib[a-z]*/a.md",
            "**/bozza_*",
            "**",
            "tag:da-rivedere",
            "category:notes",
        ] {
            let toml = format!("new_skip = [\"{fine}\"]\nnew_only = [\"{fine}\"]\n");
            assert_eq!(issues(&toml), [], "{fine}");
        }
        for (bad, why) in [
            ("", "`<kb>/<path>`"),
            ("bozza", "`<kb>/<path>`"),
            ("tags:bozza", "`tag:<tag>`"),
            ("*", "`<kb>/<path>`"),
            ("/libri/**", "the name of the kb"),
            ("libri/", "`libri/**`"),
            ("tag:", "names no tag"),
            ("tag:Da Rivedere", "`tag:da-rivedere`"),
            ("category: ", "names no category"),
        ] {
            for key in ["new_skip", "new_only"] {
                let found = issues(&format!("{key} = [\"tag:bozza\", \"{bad}\"]\n"));
                assert_eq!(found.len(), 1, "{bad:?}: {found:?}");
                let (pointer, hard, message) = &found[0];
                assert_eq!((pointer, *hard), (&format!("/ebook/{key}/1"), true));
                assert!(message.contains(why), "{bad:?}: {message}");
            }
        }
        let found = issues("new_skip = [\"altra/bozze/**\"]\n");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            (found[0].0.as_str(), found[0].1),
            ("/ebook/new_skip/0", false)
        );
        assert!(found[0].2.contains("`altra`"), "{found:?}");
    }

    #[test]
    fn a_book_stays_on_the_kindle_for_a_day_to_a_year() {
        let issues = |days: u32| -> Vec<(String, bool)> {
            KbConfig::from_toml_str(&format!("[ebook]\nnew_kindle_days = {days}\n"))
                .unwrap()
                .validate()
                .into_iter()
                .filter(|i| i.pointer.starts_with("/ebook"))
                .map(|i| (i.pointer.clone(), i.is_hard()))
                .collect()
        };
        for fine in [1, 14, 365] {
            assert_eq!(issues(fine), [], "{fine}");
        }
        for bad in [0, 366] {
            assert_eq!(
                issues(bad),
                [("/ebook/new_kindle_days".to_string(), true)],
                "{bad}"
            );
        }
    }

    #[test]
    fn validate_flags_unbindable_addr_but_accepts_host_port() {
        let mut c = KbConfig::default();
        c.server.addr = "not-an-addr".into();
        assert!(c
            .validate()
            .iter()
            .any(|i| i.pointer == "/server/addr" && i.is_hard()));
        for ok in [
            "127.0.0.1:4000",
            "0.0.0.0:5000",
            "[::1]:4001",
            "localhost:4000",
        ] {
            c.server.addr = ok.into();
            assert!(
                !c.validate().iter().any(|i| i.pointer == "/server/addr"),
                "{ok} should be accepted as bindable"
            );
        }
    }

    #[test]
    fn trusted_proxies_accepts_dns_names_and_rejects_garbage() {
        for ok in ["traefik", "proxy.internal", "a-b.c1", "10.0.0.1", "::1"] {
            let mut c = KbConfig::default();
            c.server.trusted_proxies = vec![ok.into()];
            assert!(
                !c.validate()
                    .iter()
                    .any(|i| i.pointer == "/server/trusted_proxies/0"),
                "{ok} must validate"
            );
        }
        for bad in [
            "",
            "-x",
            "x-",
            "a..b",
            "has space",
            "999.999.999.999",
            "http://x",
        ] {
            let mut c = KbConfig::default();
            c.server.trusted_proxies = vec![bad.into()];
            assert!(
                c.validate()
                    .iter()
                    .any(|i| i.pointer == "/server/trusted_proxies/0" && i.is_hard()),
                "{bad:?} must be a hard issue"
            );
        }
    }

    #[test]
    fn validate_flags_bad_proxy_and_zero_rate_limit() {
        let mut c = KbConfig::default();
        c.server.trusted_proxies = vec!["10.0.0.1".into(), "not a host!".into()];
        c.server.rate_limit = Some(RateLimitSection {
            search: Some(0),
            ..Default::default()
        });
        let issues = c.validate();
        assert!(issues
            .iter()
            .any(|i| i.pointer == "/server/trusted_proxies/1" && i.is_hard()));
        assert!(
            !issues
                .iter()
                .any(|i| i.pointer == "/server/trusted_proxies/0"),
            "the valid proxy must not be flagged"
        );
        assert!(issues
            .iter()
            .any(|i| i.pointer == "/server/rate_limit/search" && i.is_hard()));
    }

    // ---- U1 — [server.capture] validation ----

    #[test]
    fn validate_capture_zero_max_file_bytes_is_hard() {
        let mut c = KbConfig::default();
        c.server.capture = Some(CaptureSection {
            max_file_bytes: Some(0),
            max_request_bytes: None,
            default_kb: None,
            desk_kb: None,
        });
        assert!(c
            .validate()
            .iter()
            .any(|i| i.pointer == "/server/capture/max_file_bytes" && i.is_hard()));
    }

    #[test]
    fn validate_capture_zero_max_request_bytes_is_hard() {
        let mut c = KbConfig::default();
        c.server.capture = Some(CaptureSection {
            max_file_bytes: None,
            max_request_bytes: Some(0),
            default_kb: None,
            desk_kb: None,
        });
        assert!(c
            .validate()
            .iter()
            .any(|i| i.pointer == "/server/capture/max_request_bytes" && i.is_hard()));
    }

    #[test]
    fn validate_capture_max_request_bytes_below_max_file_bytes_is_warn_not_hard() {
        let mut c = KbConfig::default();
        c.server.capture = Some(CaptureSection {
            max_file_bytes: Some(10 * 1024 * 1024),
            max_request_bytes: Some(1024),
            default_kb: None,
            desk_kb: None,
        });
        let issues = c.validate();
        assert!(issues
            .iter()
            .any(|i| i.pointer == "/server/capture/max_request_bytes" && !i.is_hard()));
        // A request cap at or above the file cap is clean.
        c.server.capture = Some(CaptureSection {
            max_file_bytes: Some(10 * 1024 * 1024),
            max_request_bytes: Some(20 * 1024 * 1024),
            default_kb: None,
            desk_kb: None,
        });
        assert!(!c
            .validate()
            .iter()
            .any(|i| i.pointer == "/server/capture/max_request_bytes"));
    }

    #[test]
    fn validate_capture_unknown_default_kb_is_warn_not_hard() {
        let mut c = KbConfig::default();
        c.server.capture = Some(CaptureSection {
            max_file_bytes: None,
            max_request_bytes: None,
            default_kb: Some("nope".into()),
            desk_kb: None,
        });
        let issues = c.validate();
        assert!(issues
            .iter()
            .any(|i| i.pointer == "/server/capture/default_kb" && !i.is_hard()));
        // A known kb name is clean.
        c.kb.insert(KbName::new("canon").unwrap(), kb_section_with_model(None));
        c.server.capture = Some(CaptureSection {
            max_file_bytes: None,
            max_request_bytes: None,
            default_kb: Some("canon".into()),
            desk_kb: None,
        });
        assert!(!c
            .validate()
            .iter()
            .any(|i| i.pointer == "/server/capture/default_kb"));
    }

    /// The warnings on `desk_kb`, over three plain corpora and `extra`.
    fn desk_issues(extra: &str) -> Vec<String> {
        let c = KbConfig::from_toml_str(&format!(
            "[kb.alpha]\npath = \"/tmp/a\"\n[kb.beta]\npath = \"/tmp/b\"\n\
             [kb.gamma]\npath = \"/tmp/g\"\n{extra}"
        ))
        .unwrap();
        c.validate()
            .into_iter()
            .filter(|i| i.pointer == "/server/capture/desk_kb")
            .map(|i| {
                assert!(!i.is_hard(), "{}", i.message);
                i.message
            })
            .collect()
    }

    const DESK_BETA: &str = "[server.capture]\ndesk_kb = \"beta\"\n";

    #[test]
    fn the_desk_corpus_is_only_what_the_key_names() {
        let desk = |toml: &str| {
            let c = KbConfig::from_toml_str(toml).unwrap();
            c.desk_kb().map(str::to_string)
        };
        let one = "[kb.only]\npath = \"/tmp/o\"\n";
        assert_eq!(desk(one), None, "never derived");
        assert_eq!(
            desk(&format!("{one}[server.capture]\ndefault_kb = \"only\"\n")),
            None,
            "the share target is another choice"
        );
        assert_eq!(desk("[server.capture]\ndesk_kb = \"  \"\n"), None);
        assert_eq!(desk(DESK_BETA).as_deref(), Some("beta"));
    }

    #[test]
    fn a_desk_corpus_that_is_missing_is_a_warning() {
        assert!(desk_issues("").is_empty());
        assert!(desk_issues(DESK_BETA).is_empty());
        let gone = desk_issues("[server.capture]\ndesk_kb = \"nope\"\n");
        assert_eq!(gone.len(), 1);
        assert!(
            gone[0].contains("`nope` is not a configured kb"),
            "{gone:?}"
        );
    }

    #[test]
    fn a_desk_corpus_served_by_a_boundary_is_a_warning() {
        let reader = |on: bool, corpora: &str| {
            format!(
                "{DESK_BETA}[reader]\nenabled = {on}\nhostname = \"reader.example.com\"\n\
                 corpora = {corpora}\n"
            )
        };
        let guest = "[guest]\nenabled = true\nhostname = \"guest.example.com\"\n\
                     corpora = [\"beta\"]\n";
        let found = desk_issues(&reader(true, "[\"beta\"]"));
        assert_eq!(found.len(), 1);
        assert!(
            found[0].contains("`[reader] corpora` lists it"),
            "{found:?}"
        );
        assert!(desk_issues(&reader(true, "[\"gamma\"]")).is_empty());
        assert!(desk_issues(&reader(false, "[\"beta\"]")).is_empty());
        let found = desk_issues(&format!("{DESK_BETA}{guest}"));
        assert_eq!(found.len(), 1);
        assert!(found[0].contains("`[guest] corpora` lists it"), "{found:?}");
        let both = desk_issues(&format!("{}{guest}", reader(true, "[\"beta\"]")));
        assert_eq!(both.len(), 2);
        // A corpus the boundary refuses is not served there. This one is refused
        // as the upload corpus, and that is a warning of its own.
        let refused = format!("[terminal.files]\nkb = \"beta\"\n{DESK_BETA}{guest}");
        let found = desk_issues(&refused);
        assert_eq!(found.len(), 1);
        assert!(found[0].contains("the upload corpus"), "{found:?}");
    }

    #[test]
    fn resolved_capture_dir_defaults_and_overrides() {
        let mut sec = kb_section_with_model(None);
        assert_eq!(sec.resolved_capture_dir(), "capture");
        sec.capture_dir = Some("inbox/staged".into());
        assert_eq!(sec.resolved_capture_dir(), "inbox/staged");
    }

    #[test]
    fn capture_section_max_file_bytes_defaults_to_10mib() {
        let sec = CaptureSection::default();
        assert_eq!(sec.max_file_bytes(), crate::capture::DEFAULT_MAX_FILE_BYTES);
        let sec = CaptureSection {
            max_file_bytes: Some(42),
            max_request_bytes: None,
            default_kb: None,
            desk_kb: None,
        };
        assert_eq!(sec.max_file_bytes(), 42);
    }

    #[test]
    fn capture_section_max_request_bytes_defaults_to_64mib() {
        let sec = CaptureSection::default();
        assert_eq!(
            sec.max_request_bytes(),
            crate::capture::DEFAULT_MAX_REQUEST_BYTES
        );
        let sec = CaptureSection {
            max_file_bytes: None,
            max_request_bytes: Some(99),
            default_kb: None,
            desk_kb: None,
        };
        assert_eq!(sec.max_request_bytes(), 99);
    }

    #[test]
    fn validate_bad_redaction_regex_is_hard() {
        let mut c = KbConfig::default();
        let mut sec = kb_section_with_model(None);
        sec.outbound = Some(OutboundSection {
            strip_kb_prompt: false,
            redactions: vec![RegexRule {
                pattern: "(".into(), // unbalanced — won't compile
                replacement: String::new(),
            }],
        });
        c.kb.insert(KbName::new("k").unwrap(), sec);
        assert!(c
            .validate()
            .iter()
            .any(|i| i.pointer == "/kb/k/outbound/redactions/0/pattern" && i.is_hard()));
    }

    #[test]
    fn validate_unknown_model_and_missing_dir_are_warnings() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = KbConfig::default();
        let mut sec = kb_section_with_model(Some("no-such-model"));
        sec.path = tmp.path().join("does-not-exist");
        c.kb.insert(KbName::new("k").unwrap(), sec);
        let issues = c.validate();
        assert!(issues
            .iter()
            .any(|i| i.pointer == "/kb/k/embedding_model" && !i.is_hard()));
        assert!(issues
            .iter()
            .any(|i| i.pointer == "/kb/k/path" && !i.is_hard()));
        assert!(
            issues.iter().all(|i| !i.is_hard()),
            "unknown model + missing dir are warnings, not hard: {issues:?}"
        );
    }

    #[test]
    fn validate_backup_partial_config_warns_both_directions() {
        let mut c = KbConfig::default();
        c.backup.remote_cmd = Some(vec!["rclone".into(), "copyto".into()]);
        // remote_dest absent → warn.
        assert!(c
            .validate()
            .iter()
            .any(|i| i.pointer == "/backup/remote_dest" && !i.is_hard()));

        let mut c2 = KbConfig::default();
        c2.backup.remote_dest = Some("remote:bucket/path".into());
        // remote_cmd absent → warn.
        assert!(c2
            .validate()
            .iter()
            .any(|i| i.pointer == "/backup/remote_cmd" && !i.is_hard()));
    }

    #[test]
    fn validate_backup_empty_argv_is_hard() {
        let mut c = KbConfig::default();
        c.backup.remote_cmd = Some(vec![]);
        c.backup.remote_dest = Some("remote:bucket/path".into());
        assert!(c
            .validate()
            .iter()
            .any(|i| i.pointer == "/backup/remote_cmd" && i.is_hard()));
    }

    #[test]
    fn validate_backup_fully_configured_is_clean() {
        let mut c = KbConfig::default();
        c.backup.remote_cmd = Some(vec![
            "rclone".into(),
            "copyto".into(),
            "{src}".into(),
            "{dest}".into(),
        ]);
        c.backup.remote_dest = Some("remote:bucket/path".into());
        assert!(c
            .validate()
            .iter()
            .all(|i| !i.pointer.starts_with("/backup")));
    }

    /// v0.44 B1 / A3-1 — every multi-kb path copies through `for_tarball`,
    /// so two kbs never share one `{dest}` object.
    #[test]
    fn backup_for_tarball_gives_every_kb_its_own_dest() {
        let sec = BackupSection {
            remote_cmd: Some(vec![
                "rclone".into(),
                "copyto".into(),
                "{src}".into(),
                "{dest}".into(),
            ]),
            remote_dest: Some("remote:bucket/kb-backups/".into()),
            ..Default::default()
        };
        let docs = Path::new("/state/exports/docs-20260922-120000.tar.gz");
        let memory = Path::new("/state/exports/memory-20260922-120000.tar.gz");
        let a = sec.for_tarball(docs).build_argv(docs).unwrap();
        let b = sec.for_tarball(memory).build_argv(memory).unwrap();
        assert_eq!(a[3], "remote:bucket/kb-backups/docs-20260922-120000.tar.gz");
        assert_eq!(
            b[3],
            "remote:bucket/kb-backups/memory-20260922-120000.tar.gz"
        );
        assert_ne!(a[3], b[3]);
        // The original section is untouched, and an unset dest stays unset.
        assert_eq!(
            sec.remote_dest.as_deref(),
            Some("remote:bucket/kb-backups/")
        );
        assert!(BackupSection::default()
            .for_tarball(docs)
            .remote_dest
            .is_none());
    }

    #[test]
    fn backup_timeout_and_retention_defaults() {
        let sec = BackupSection::default();
        assert_eq!(
            sec.remote_timeout().as_secs(),
            BackupSection::DEFAULT_REMOTE_TIMEOUT_SECS
        );
        assert_eq!(sec.keep_exports_count(), 7);
        let zero = BackupSection {
            remote_timeout_secs: Some(0),
            keep_exports: Some(0),
            ..Default::default()
        };
        assert_eq!(
            zero.remote_timeout().as_secs(),
            BackupSection::DEFAULT_REMOTE_TIMEOUT_SECS,
            "0 is not a deadline"
        );
        assert_eq!(zero.keep_exports_count(), 0, "0 disables pruning");
    }

    #[test]
    fn backup_section_build_argv_substitutes_src_and_dest() {
        let mut sec = BackupSection {
            remote_cmd: Some(vec![
                "rclone".into(),
                "copyto".into(),
                "{src}".into(),
                "{dest}".into(),
            ]),
            remote_dest: Some("remote:bucket/path".into()),
            ..Default::default()
        };
        let argv = sec
            .build_argv(Path::new("/tmp/x/kb-20260710.tar.gz"))
            .expect("fully configured");
        assert_eq!(
            argv,
            vec![
                "rclone",
                "copyto",
                "/tmp/x/kb-20260710.tar.gz",
                "remote:bucket/path",
            ]
        );

        // Not configured (missing remote_dest) → None.
        sec.remote_dest = None;
        assert!(sec.build_argv(Path::new("/tmp/x/kb.tar.gz")).is_none());
    }

    /// Absent `[backup]` leaves `schedule_hours` unset. A doctor's raw
    /// `schedule = "daily"` key is not this field and must still parse.
    #[test]
    fn backup_schedule_hours_defaults_absent_and_ignores_legacy_schedule_key() {
        let absent = KbConfig::from_toml_str("").unwrap();
        assert_eq!(absent.backup.schedule_hours, None);
        assert!(!absent.backup.schedule_hours_set());
        assert!(!absent.backup.schedule_without_remote_cmd());

        let legacy = KbConfig::from_toml_str(
            "[backup]\nremote_cmd = [\"rclone\", \"copyto\", \"{src}\", \"{dest}\"]\n\
             remote_dest = \"remote:bucket\"\nschedule = \"daily\"\n",
        )
        .unwrap();
        assert_eq!(legacy.backup.schedule_hours, None);
        assert!(legacy.backup.is_configured());
        assert!(legacy
            .validate()
            .iter()
            .all(|i| i.pointer != "/backup/schedule_hours"));
    }

    #[test]
    fn backup_schedule_hours_parses_and_warns_without_remote_cmd() {
        let c = KbConfig::from_toml_str("[backup]\nschedule_hours = 24\n").unwrap();
        assert_eq!(c.backup.schedule_hours, Some(24));
        assert!(c.backup.schedule_without_remote_cmd());
        assert!(c
            .validate()
            .iter()
            .any(|i| i.pointer == "/backup/schedule_hours" && !i.is_hard()));

        // Zero is not a period — unset, so it must not look like a schedule.
        let zero = KbConfig::from_toml_str("[backup]\nschedule_hours = 0\n").unwrap();
        assert_eq!(zero.backup.schedule_hours, Some(0));
        assert!(!zero.backup.schedule_hours_set());
        assert!(!zero.backup.schedule_without_remote_cmd());
        assert!(zero
            .validate()
            .iter()
            .all(|i| i.pointer != "/backup/schedule_hours"));
    }

    #[test]
    fn backup_schedule_hours_with_remote_cmd_is_not_the_boot_warn() {
        let c = KbConfig::from_toml_str(
            "[backup]\nschedule_hours = 12\n\
             remote_cmd = [\"rclone\", \"copyto\", \"{src}\", \"{dest}\"]\n\
             remote_dest = \"remote:bucket/path\"\n",
        )
        .unwrap();
        assert!(c.backup.schedule_hours_set());
        assert!(!c.backup.schedule_without_remote_cmd());
        assert!(c
            .validate()
            .iter()
            .all(|i| !i.pointer.starts_with("/backup")));
    }

    // ---- MI-W2.1 / MI-W5.R — [memory] scoring_v2_relevance/_stability ----

    /// An absent `[memory]` section resolves to the MI-W5.R shipped default:
    /// relevance ON (measured, wins), stability OFF (unmeasured, pending a
    /// bench that loads the sessions corpus).
    #[test]
    fn memory_section_absent_defaults_to_relevance_on_stability_off() {
        let c = KbConfig::from_toml_str("").unwrap();
        assert!(c.memory.scoring_v2_relevance);
        assert!(!c.memory.scoring_v2_stability);
        assert_eq!(c.memory.scoring_v2, None);
    }

    #[test]
    fn memory_section_parses_the_two_flags_independently() {
        let c = KbConfig::from_toml_str(
            "[memory]\nscoring_v2_relevance = false\nscoring_v2_stability = true\n",
        )
        .unwrap();
        assert!(!c.memory.scoring_v2_relevance);
        assert!(c.memory.scoring_v2_stability);
    }

    /// A `[memory]` section that sets ONLY `scoring_v2_stability` must not
    /// disturb `scoring_v2_relevance`'s own default (`true`) — the two keys
    /// are independent, not a package deal.
    #[test]
    fn memory_section_partial_stability_only_keeps_relevance_default() {
        let c = KbConfig::from_toml_str("[memory]\nscoring_v2_stability = true\n").unwrap();
        assert!(
            c.memory.scoring_v2_relevance,
            "relevance keeps its own default"
        );
        assert!(c.memory.scoring_v2_stability);
    }

    #[test]
    fn memory_min_similarity_is_off_by_default_and_stays_in_range() {
        let of = |toml: &str| KbConfig::from_toml_str(toml).unwrap();
        assert_eq!(of("[memory]\n").memory.min_similarity, None);
        let refused = |value: &str| {
            let c = of(&format!("[memory]\nmin_similarity = {value}\n"));
            let issues = c.validate();
            issues
                .iter()
                .any(|i| i.is_hard() && i.pointer == "/memory/min_similarity")
        };
        let floor = |value: &str| {
            let c = of(&format!("[memory]\nmin_similarity = {value}\n"));
            c.memory.match_floor()
        };
        for value in ["0.0", "0.35", "1.0"] {
            assert!(!refused(value), "{value}");
            assert!(floor(value).is_some(), "{value}");
        }
        for value in ["-0.1", "1.01", "35.0", "nan", "inf"] {
            assert!(refused(value), "{value}");
            assert_eq!(floor(value), None, "{value}");
        }
    }

    /// MI-W5.R — the deprecated `scoring_v2` alias sets BOTH new flags to
    /// its value, reproducing the pre-split "one flag gates both" behavior,
    /// so an existing `kb.toml` doesn't silently change meaning.
    #[test]
    fn memory_section_deprecated_scoring_v2_alias_sets_both_flags_true() {
        let c = KbConfig::from_toml_str("[memory]\nscoring_v2 = true\n").unwrap();
        assert!(c.memory.scoring_v2_relevance);
        assert!(c.memory.scoring_v2_stability);
        assert_eq!(c.memory.scoring_v2, Some(true));
    }

    #[test]
    fn memory_section_deprecated_scoring_v2_alias_sets_both_flags_false() {
        let c = KbConfig::from_toml_str("[memory]\nscoring_v2 = false\n").unwrap();
        assert!(!c.memory.scoring_v2_relevance);
        assert!(!c.memory.scoring_v2_stability);
    }

    // invariant:13 minimal-diff
    #[test]
    fn save_preserving_keeps_comments_on_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("kb.toml");
        std::fs::write(
            &path,
            "# top-of-file note\n\
             [server]\n\
             # the listen address\n\
             addr = \"127.0.0.1:4000\"\n\
             \n\
             [indexer]\n\
             debounce_ms = 400  # inline note\n",
        )
        .unwrap();

        let mut c = KbConfig::load(&path).unwrap();
        c.server.addr = "127.0.0.1:4100".into();
        c.save_preserving(&path).unwrap();

        let after = std::fs::read_to_string(&path).unwrap();
        assert!(
            after.contains("# top-of-file note"),
            "top comment survived:\n{after}"
        );
        assert!(
            after.contains("# the listen address"),
            "addr comment survived:\n{after}"
        );
        // Inline comment on an UNCHANGED line survives — the diff-merge
        // never touches debounce_ms, so its trailing comment is intact.
        assert!(
            after.contains("# inline note"),
            "inline comment on the unchanged line survived:\n{after}"
        );
        assert!(
            after.contains("127.0.0.1:4100"),
            "addr was updated:\n{after}"
        );
        assert!(
            !after.contains("127.0.0.1:4000"),
            "old addr is gone:\n{after}"
        );
        // Minimal edit: no default fields materialised (the cruft live
        // verification caught — empty tables prepended above the header).
        assert!(!after.contains("ui = {}"), "no empty-table cruft:\n{after}");
        assert!(
            after.trim_start().starts_with("# top-of-file note"),
            "leading comment stays first (no cruft prepended):\n{after}"
        );

        let back = KbConfig::load(&path).unwrap();
        assert_eq!(back.server.addr, "127.0.0.1:4100");
        assert_eq!(
            back.indexer.debounce_ms,
            Some(400),
            "untouched field intact"
        );
    }

    #[test]
    fn save_preserving_adds_changed_field_in_place() {
        // A field absent from the file is inserted into the right section
        // (not at the top), comments preserved.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("kb.toml");
        std::fs::write(&path, "# header\n[server]\naddr = \"127.0.0.1:4000\"\n").unwrap();
        let mut c = KbConfig::load(&path).unwrap();
        c.server.mdns = true; // absent in the file (default false)
        c.save_preserving(&path).unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.contains("mdns = true"), "mdns added:\n{after}");
        assert!(
            after.trim_start().starts_with("# header"),
            "header stays first:\n{after}"
        );
        let server_idx = after.find("[server]").unwrap();
        assert!(
            after.find("mdns = true").unwrap() > server_idx,
            "mdns landed under [server], not above the header:\n{after}"
        );
        assert!(KbConfig::load(&path).unwrap().server.mdns);
    }

    #[test]
    fn save_preserving_falls_back_when_file_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("new.toml");
        let mut c = KbConfig::default();
        c.daemon.name = Some("fresh".into());
        c.save_preserving(&path).unwrap();
        assert!(path.exists());
        assert_eq!(
            KbConfig::load(&path).unwrap().daemon.name.as_deref(),
            Some("fresh")
        );
    }

    // ---- kb-term — [terminal] (T11) ----

    #[test]
    fn terminal_section_defaults_when_absent() {
        // The derive(Default)-bypasses-serde-defaults trap this struct's doc
        // comment warns about: an absent `[terminal]` table must NOT resolve
        // to enabled/TTL 0 / timeout 0 / refuse=false.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("kb.toml");
        std::fs::write(&path, "[daemon]\nname = \"preset\"\n").unwrap();
        let c = KbConfig::load(&path).unwrap();
        assert!(!c.terminal.enabled());
        assert_eq!(
            c.terminal.ticket_ttl_secs(),
            TerminalSection::DEFAULT_TICKET_TTL_SECS
        );
        assert_eq!(
            c.terminal.runner_timeout_secs(),
            TerminalSection::DEFAULT_RUNNER_TIMEOUT_SECS
        );
        assert!(c.terminal.refuse_token_callers());
        assert_eq!(
            c.terminal.resolved_runner_socket(),
            PathBuf::from(TerminalSection::DEFAULT_RUNNER_SOCKET)
        );
    }

    #[test]
    fn ticket_ttl_is_clamped() {
        let zero = TerminalSection {
            ticket_ttl_secs: Some(0),
            ..Default::default()
        };
        assert_eq!(
            zero.ticket_ttl_secs(),
            TerminalSection::DEFAULT_TICKET_TTL_SECS
        );
        let huge = TerminalSection {
            ticket_ttl_secs: Some(9999),
            ..Default::default()
        };
        assert_eq!(huge.ticket_ttl_secs(), TerminalSection::MAX_TICKET_TTL_SECS);
        let sane = TerminalSection {
            ticket_ttl_secs: Some(45),
            ..Default::default()
        };
        assert_eq!(sane.ticket_ttl_secs(), 45);
        let timeout = TerminalSection {
            runner_timeout_secs: Some(999),
            ..Default::default()
        };
        assert_eq!(timeout.runner_timeout_secs(), 60);
    }

    #[test]
    fn terminal_section_roundtrips_through_toml() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("kb.toml");
        std::fs::write(
            &path,
            "[terminal]\nenabled = true\nrunner_socket = \"/tmp/runner.sock\"\nticket_ttl_secs = 45\nrefuse_token_callers = false\nrunner_timeout_secs = 9\n",
        )
        .unwrap();
        let c = KbConfig::load(&path).unwrap();
        assert!(c.terminal.enabled());
        assert_eq!(
            c.terminal.resolved_runner_socket(),
            PathBuf::from("/tmp/runner.sock")
        );
        assert_eq!(c.terminal.ticket_ttl_secs(), 45);
        assert!(!c.terminal.refuse_token_callers());
        assert_eq!(c.terminal.runner_timeout_secs(), 9);
        // Serde write→read keeps the same resolved values.
        let toml = toml::to_string(&c.terminal).unwrap();
        let back: TerminalSection = toml::from_str(&toml).unwrap();
        assert!(back.enabled());
        assert_eq!(back.ticket_ttl_secs(), 45);
        assert_eq!(back.runner_timeout_secs(), 9);
        assert!(!back.refuse_token_callers());
    }

    #[test]
    fn the_shared_browser_is_off_unless_it_is_switched_on() {
        assert!(!TerminalSection::default().browser());
        let absent: KbConfig = toml::from_str("[terminal]\nenabled = true\n").unwrap();
        assert!(!absent.terminal.browser());
        let on: KbConfig = toml::from_str("[terminal]\nbrowser = true\n").unwrap();
        assert!(on.terminal.browser() && !on.terminal.enabled());
    }

    #[test]
    fn exec_defaults_off_and_roundtrips() {
        assert!(!TerminalSection::default().exec());
        let absent: KbConfig = toml::from_str("[terminal]\nenabled = true\n").unwrap();
        assert!(
            !absent.terminal.exec(),
            "enabling the tier must not turn exec on"
        );
        let off: KbConfig = toml::from_str("[terminal]\nexec = false\n").unwrap();
        assert!(!off.terminal.exec());
        let on: KbConfig = toml::from_str("[terminal]\nenabled = true\nexec = true\n").unwrap();
        assert!(on.terminal.exec());
        let back: TerminalSection =
            toml::from_str(&toml::to_string(&on.terminal).unwrap()).unwrap();
        assert!(back.exec());
    }

    #[test]
    fn move_in_defaults_off_and_roundtrips() {
        assert!(!TerminalSection::default().move_in());
        let absent: KbConfig = toml::from_str("[terminal]\nenabled = true\n").unwrap();
        assert!(!absent.terminal.move_in());
        let on: KbConfig = toml::from_str("[terminal]\nmove_in = true\n").unwrap();
        assert!(on.terminal.move_in());
        let back: TerminalSection =
            toml::from_str(&toml::to_string(&on.terminal).unwrap()).unwrap();
        assert!(back.move_in());
    }

    #[test]
    fn max_terms_defaults_to_eight_and_zero_is_not_unlimited() {
        assert_eq!(TerminalSection::default().max_terms(), 8);
        assert_eq!(TerminalSection::DEFAULT_MAX_TERMS, 8);
        let zero = TerminalSection {
            max_terms: Some(0),
            ..Default::default()
        };
        assert_eq!(zero.max_terms(), 0);
        let c: KbConfig = toml::from_str("[terminal]\nmax_terms = 3\n").unwrap();
        assert_eq!(c.terminal.max_terms(), 3);
        let back: TerminalSection = toml::from_str(&toml::to_string(&c.terminal).unwrap()).unwrap();
        assert_eq!(back.max_terms(), 3);
        let absent: KbConfig = toml::from_str("[terminal]\nenabled = true\n").unwrap();
        assert_eq!(absent.terminal.max_terms(), 8);
    }

    #[test]
    fn terminal_files_kb_accessor_and_roundtrip() {
        assert_eq!(TerminalSection::default().files_kb(), None);
        let absent: KbConfig = toml::from_str("[terminal]\nenabled = true\n").unwrap();
        assert_eq!(absent.terminal.files_kb(), None);
        let c: KbConfig = toml::from_str("[terminal.files]\nkb = \"files\"\n").unwrap();
        assert_eq!(c.terminal.files_kb(), Some("files"));
        let back: TerminalSection = toml::from_str(&toml::to_string(&c.terminal).unwrap()).unwrap();
        assert_eq!(back.files_kb(), Some("files"));
        for blank in ["", "   "] {
            let s = TerminalSection {
                files: Some(TerminalFilesSection {
                    kb: Some(blank.to_string()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            assert_eq!(s.files_kb(), None);
        }
        let empty_table = TerminalSection {
            files: Some(TerminalFilesSection::default()),
            ..Default::default()
        };
        assert_eq!(empty_table.files_kb(), None);
    }

    #[test]
    fn terminal_files_federated_defaults_off_and_roundtrips() {
        let c: KbConfig = toml::from_str("[terminal.files]\nkb = \"files\"\n").unwrap();
        assert!(!c.terminal.files_kb_federated());
        assert!(!TerminalSection::default().files_kb_federated());
        let text = toml::to_string(&c.terminal).unwrap();
        assert!(
            !text.contains("federated"),
            "unset must not serialize: {text}"
        );
        let on: KbConfig =
            toml::from_str("[terminal.files]\nkb = \"files\"\nfederated = true\n").unwrap();
        assert!(on.terminal.files_kb_federated());
        let back: TerminalSection =
            toml::from_str(&toml::to_string(&on.terminal).unwrap()).unwrap();
        assert!(back.files_kb_federated());
    }

    #[test]
    fn validate_terminal_files_kb_must_exist() {
        let mut c = KbConfig::default();
        assert!(!c
            .validate()
            .iter()
            .any(|i| i.pointer == "/terminal/files/kb"));
        c.terminal.files = Some(TerminalFilesSection {
            kb: Some("files".to_string()),
            ..Default::default()
        });
        let hard: Vec<_> = c
            .validate()
            .into_iter()
            .filter(|i| i.pointer == "/terminal/files/kb")
            .collect();
        assert_eq!(hard.len(), 1);
        assert!(hard[0].is_hard());
        let with_kb: KbConfig = toml::from_str(
            "[terminal.files]\nkb = \"files\"\n[kb.files]\npath = \"/tmp/files-src\"\n",
        )
        .expect("deserialize");
        assert!(!with_kb
            .validate()
            .iter()
            .any(|i| i.pointer == "/terminal/files/kb"));
    }

    fn browse_cfg(roots: &[&str]) -> KbConfig {
        let mut c = KbConfig::default();
        c.terminal.files = Some(TerminalFilesSection {
            browse_roots: roots.iter().map(PathBuf::from).collect(),
            ..Default::default()
        });
        c
    }

    fn browse_issues(c: &KbConfig) -> Vec<ValidationIssue> {
        c.validate()
            .into_iter()
            .filter(|i| i.pointer.starts_with("/terminal/files/browse_roots"))
            .collect()
    }

    #[test]
    fn browse_roots_default_is_empty() {
        assert!(TerminalSection::default().browse_roots().is_empty());
        let absent: KbConfig = toml::from_str("[terminal]\nenabled = true\n").unwrap();
        assert!(absent.terminal.browse_roots().is_empty());
        let table_only: KbConfig = toml::from_str("[terminal.files]\nkb = \"files\"\n").unwrap();
        assert!(table_only.terminal.browse_roots().is_empty());
        assert!(browse_issues(&KbConfig::default()).is_empty());
        // An empty list is not serialised at all (a saved config stays
        // byte-identical for an operator who never set the key).
        let none = toml::to_string(&TerminalFilesSection::default()).unwrap();
        assert!(!none.contains("browse_roots"), "{none}");
        // A populated list round-trips.
        let c: KbConfig =
            toml::from_str("[terminal.files]\nbrowse_roots = [\"/srv/a\", \"/srv/b/\"]\n").unwrap();
        assert_eq!(c.terminal.browse_roots().len(), 2);
        assert_eq!(c.terminal.browse_root_strings(), vec!["/srv/a", "/srv/b"]);
        let back: TerminalSection = toml::from_str(&toml::to_string(&c.terminal).unwrap()).unwrap();
        assert_eq!(back.browse_roots().len(), 2);
    }

    #[test]
    fn browse_roots_valid_list_passes_validation() {
        let c = browse_cfg(&["/srv/a", "/srv/b/", "//srv//c"]);
        assert!(browse_issues(&c).is_empty(), "{:?}", browse_issues(&c));
        assert_eq!(
            c.terminal.browse_root_strings(),
            vec!["/srv/a", "/srv/b", "/srv/c"]
        );
    }

    #[test]
    fn browse_roots_each_rejection_is_a_hard_issue_naming_the_key() {
        let nine: Vec<String> = (0..9).map(|i| format!("/srv/r{i}")).collect();
        let nine_refs: Vec<&str> = nine.iter().map(String::as_str).collect();
        let cases: Vec<(&str, Vec<&str>)> = vec![
            ("relative", vec!["srv/a"]),
            ("dot-relative", vec!["./a"]),
            ("root", vec!["/"]),
            ("root-slashes", vec!["///"]),
            ("empty", vec![""]),
            ("blank", vec!["   "]),
            ("dotdot", vec!["/srv/../etc"]),
            ("dot", vec!["/srv/./a"]),
            ("trailing-dotdot", vec!["/srv/a/.."]),
            ("duplicate", vec!["/srv/a", "/srv/a"]),
            ("duplicate-after-normalising", vec!["/srv/a", "/srv/a/"]),
            ("nul", vec!["/srv/a\0b"]),
            ("nine-entries", nine_refs),
        ];
        for (label, roots) in cases {
            let issues = browse_issues(&browse_cfg(&roots));
            assert!(!issues.is_empty(), "{label}: must be rejected");
            assert!(issues.iter().all(ValidationIssue::is_hard), "{label}");
            assert!(
                issues.iter().all(|i| i.message.contains("browse_roots")),
                "{label}: the message names the key: {issues:?}"
            );
        }
        // Eight entries is the cap, not over it.
        let eight: Vec<String> = (0..8).map(|i| format!("/srv/r{i}")).collect();
        let refs: Vec<&str> = eight.iter().map(String::as_str).collect();
        assert!(browse_issues(&browse_cfg(&refs)).is_empty());
    }

    #[test]
    fn terminal_runner_socket_tilde_expands() {
        // `~/` expansion is pinned under a controlled `HOME` (the
        // `HOME_ENV_LOCK` pattern below): an actual assertion on the
        // `~/runner.sock` case, not a bare construction.
        let _guard = HOME_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let orig = std::env::var_os("HOME");
        std::env::set_var("HOME", "/home/tildetest");
        let s = TerminalSection {
            runner_socket: Some(PathBuf::from("~/runner.sock")),
            ..Default::default()
        };
        let resolved = s.resolved_runner_socket();
        match orig {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        assert_eq!(resolved, PathBuf::from("/home/tildetest/runner.sock"));
        // The default never tilde-expands (absolute); a relative path
        // without a leading `~/` passes through unchanged per the
        // `expand_tilde` contract.
        let rel = TerminalSection {
            runner_socket: Some(PathBuf::from("runner.sock")),
            ..Default::default()
        };
        assert_eq!(rel.resolved_runner_socket(), PathBuf::from("runner.sock"));
        // Absolute paths are used verbatim.
        let abs = TerminalSection {
            runner_socket: Some(PathBuf::from("/var/run/x.sock")),
            ..Default::default()
        };
        assert_eq!(
            abs.resolved_runner_socket(),
            PathBuf::from("/var/run/x.sock")
        );
    }

    // ---- W7/LF-1 — [sessions] ----

    #[test]
    fn sessions_section_absent_from_toml_keeps_the_real_default_window() {
        // The derive(Default)-bypasses-serde-defaults trap this struct's doc
        // comment warns about: an absent `[sessions]` table must NOT resolve
        // `live_window_secs()` to 0.
        let c = KbConfig::default();
        assert_eq!(c.sessions.live_transcripts_dir, None);
        assert_eq!(
            c.sessions.live_window_secs(),
            SessionsSection::DEFAULT_LIVE_WINDOW_SECS
        );
    }

    #[test]
    fn sessions_section_parses_from_toml() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("kb.toml");
        std::fs::write(
            &path,
            "[sessions]\nlive_transcripts_dir = \"/tmp/live\"\nlive_window_secs = 30\n\
             everything_said = true\n",
        )
        .unwrap();
        let c = KbConfig::load(&path).unwrap();
        assert_eq!(
            c.sessions.live_transcripts_dir,
            Some(PathBuf::from("/tmp/live"))
        );
        assert_eq!(c.sessions.live_window_secs(), 30);
        assert!(c.sessions.everything_said());
        assert!(!KbConfig::default().sessions.everything_said());
    }

    #[test]
    fn live_window_secs_zero_floors_to_the_default() {
        let s = SessionsSection {
            live_window_secs: Some(0),
            ..Default::default()
        };
        assert_eq!(
            s.live_window_secs(),
            SessionsSection::DEFAULT_LIVE_WINDOW_SECS
        );
    }

    #[test]
    fn validate_sessions_zero_window_is_warn_not_hard() {
        let mut c = KbConfig::default();
        c.sessions.live_window_secs = Some(0);
        let issues = c.validate();
        let issue = issues
            .iter()
            .find(|i| i.pointer == "/sessions/live_window_secs")
            .expect("zero window must be flagged");
        assert!(!issue.is_hard(), "zero window should warn, not hard-fail");
    }

    // `expand_tilde` reads the process-global `$HOME` — serialise the two
    // tests that override it (embed_ipc.rs's `ENV_LOCK` precedent) and
    // always restore the original value, since other tests elsewhere in
    // this binary (e.g. anything touching `KbPaths::new`/`directories`)
    // read the real `$HOME` and must not observe the fake one.
    static HOME_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn expand_tilde_bare_expands_to_home() {
        let _guard = HOME_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let orig = std::env::var_os("HOME");
        std::env::set_var("HOME", "/home/tildetest");
        let got = expand_tilde(Path::new("~"));
        match orig {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        assert_eq!(got, PathBuf::from("/home/tildetest"));
    }

    #[test]
    fn expand_tilde_prefix_expands_and_joins_rest() {
        let _guard = HOME_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let orig = std::env::var_os("HOME");
        std::env::set_var("HOME", "/home/tildetest");
        let got = expand_tilde(Path::new("~/.claude/projects"));
        match orig {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        assert_eq!(got, PathBuf::from("/home/tildetest/.claude/projects"));
    }

    #[test]
    fn expand_tilde_leaves_absolute_and_relative_paths_alone() {
        assert_eq!(
            expand_tilde(Path::new("/already/absolute")),
            PathBuf::from("/already/absolute")
        );
        assert_eq!(
            expand_tilde(Path::new("relative/dir")),
            PathBuf::from("relative/dir")
        );
        // `~otheruser/...` is deliberately NOT expanded — kb has no portable
        // way to resolve another user's home.
        assert_eq!(
            expand_tilde(Path::new("~otheruser/projects")),
            PathBuf::from("~otheruser/projects")
        );
    }

    #[test]
    fn resolved_live_dir_none_when_unset() {
        let s = SessionsSection::default();
        assert_eq!(s.resolved_live_dir(), None);
    }
}

#[cfg(test)]
mod host_paths_tests {
    use super::*;

    fn issues(lines: &str) -> Vec<ValidationIssue> {
        KbConfig::from_toml_str(&format!(
            "[host_paths]\n{lines}\n[kb.notes]\npath = \"/srv/notes\"\n"
        ))
        .unwrap()
        .validate()
        .into_iter()
        .filter(|i| i.pointer == "/host_paths")
        .collect()
    }

    #[test]
    fn host_paths_is_empty_unless_it_is_configured() {
        let c = KbConfig::from_toml_str("[kb.notes]\npath = \"/srv/notes\"\n").unwrap();
        assert!(c.host_paths.is_empty());
    }

    #[test]
    fn a_host_folder_of_a_corpus_is_accepted_above_at_and_below_its_root() {
        for served in ["/srv", "/srv/notes", "/srv/notes/daily"] {
            let found = issues(&format!("\"/home/me/x\" = \"{served}\""));
            assert!(found.is_empty(), "{served}: {found:?}");
        }
    }

    #[test]
    fn a_relative_or_climbing_side_is_an_error() {
        for line in [
            "\"home/me/notes\" = \"/srv/notes\"",
            "\"/home/me/notes\" = \"srv/notes\"",
            "\"/home/me/../notes\" = \"/srv/notes\"",
            "\"/home/me/notes\" = \"/srv/x/../notes\"",
        ] {
            let found = issues(line);
            assert_eq!(found.len(), 1, "{line}: {found:?}");
            assert!(found[0].is_hard(), "{line}: {found:?}");
        }
    }

    #[test]
    fn a_line_that_serves_no_corpus_is_a_warning() {
        // `/srv/notes-old` shares a prefix as text, not as a folder.
        for served in ["/var/lib/other", "/srv/notes-old"] {
            let found = issues(&format!("\"/home/me/x\" = \"{served}\""));
            assert_eq!(found.len(), 1, "{served}: {found:?}");
            assert!(!found[0].is_hard(), "{served}: {found:?}");
        }
    }
}

#[cfg(test)]
mod reader_tests {
    //! `[reader]` section: defaults, parsing, and every refusal the surface
    //! depends on (a corpus that must never be reachable, a Host that must
    //! not be shared).
    use super::*;

    fn cfg(extra: &str) -> KbConfig {
        let base = r#"
[kb.alpha]
path = "/tmp/reader-alpha"
[kb.beta]
path = "/tmp/reader-beta"
[kb.gamma]
path = "/tmp/reader-gamma"
"#;
        toml::from_str(&format!("{base}\n{extra}")).expect("config parses")
    }

    fn hard(c: &KbConfig) -> Vec<String> {
        c.validate()
            .into_iter()
            .filter(|i| i.is_hard())
            .map(|i| format!("{}: {}", i.pointer, i.message))
            .collect()
    }

    const ENABLED: &str = "[reader]\nenabled = true\nhostname = \"reader.example.com\"\n";

    #[test]
    fn reader_is_off_by_default_and_inert_when_off() {
        let c = cfg("");
        assert!(!c.reader.enabled);
        assert!(c.reader.corpora.is_empty());
        assert_eq!(c.reader.default_expiry_days(), 90);
        assert_eq!(c.reader.max_expiry_days(), 365);
        // A disabled section with junk in it must not block a boot.
        let junk = cfg("[reader]\nhostname = \"not a host\"\ncorpora = [\"nope\"]\n");
        assert!(hard(&junk).is_empty(), "{:?}", hard(&junk));
    }

    #[test]
    fn partial_section_keeps_the_other_defaults() {
        let c = cfg("[reader]\npage_size = 10\n");
        assert_eq!(c.reader.page_size, 10);
        assert_eq!(c.reader.max_doc_bytes, 400_000);
        assert_eq!(c.reader.rate_per_minute, 60);
        assert_eq!(c.reader.default_expiry_days, 90);
    }

    #[test]
    fn reader_requires_hostname() {
        let c = cfg("[reader]\nenabled = true\ncorpora = [\"beta\"]\n");
        let h = hard(&c);
        assert!(h.iter().any(|m| m.starts_with("/reader/hostname")), "{h:?}");
        for bad in [
            "https://reader.example.com",
            "reader.example.com:443",
            "a b",
        ] {
            let c = cfg(&format!(
                "[reader]\nenabled = true\nhostname = \"{bad}\"\ncorpora = [\"beta\"]\n"
            ));
            assert!(
                hard(&c).iter().any(|m| m.starts_with("/reader/hostname")),
                "{bad} must be refused"
            );
        }
    }

    #[test]
    fn reader_requires_a_non_empty_corpora_ceiling() {
        let c = cfg(ENABLED);
        assert!(hard(&c).iter().any(|m| m.starts_with("/reader/corpora")));
    }

    #[test]
    fn reader_rejects_memory_scope_corpus() {
        let c = cfg(&format!(
            "[kb.mem]\npath = \"/tmp/reader-mem\"\nmemory_scope = \"global\"\n{ENABLED}corpora = [\"mem\", \"beta\"]\n"
        ));
        let h = hard(&c);
        assert!(
            h.iter().any(|m| m.starts_with("/reader/corpora/0")),
            "{h:?}"
        );
        assert!(
            !h.iter().any(|m| m.starts_with("/reader/corpora/1")),
            "{h:?}"
        );
    }

    #[test]
    fn reader_rejects_memory_and_sessions_names_and_categories() {
        let c = cfg(&format!(
            "[kb.memory-x]\npath = \"/tmp/m\"\n[kb.sessions]\npath = \"/tmp/s\"\n\
             [kb.hist]\npath = \"/tmp/h\"\ndefault_search_category = \"memory-session\"\n\
             {ENABLED}corpora = [\"memory-x\", \"sessions\", \"hist\", \"beta\"]\n"
        ));
        let h = hard(&c);
        for i in 0..3 {
            assert!(
                h.iter()
                    .any(|m| m.starts_with(&format!("/reader/corpora/{i}"))),
                "entry {i} must be refused: {h:?}"
            );
        }
        assert!(
            !h.iter().any(|m| m.starts_with("/reader/corpora/3")),
            "{h:?}"
        );
    }

    #[test]
    fn reader_rejects_the_terminal_files_corpus() {
        let c = cfg(&format!(
            "[terminal.files]\nkb = \"gamma\"\n{ENABLED}corpora = [\"gamma\", \"beta\"]\n"
        ));
        assert!(hard(&c).iter().any(|m| m.starts_with("/reader/corpora/0")));
    }

    #[test]
    fn reader_rejects_the_capture_target_unless_acknowledged() {
        // `alpha` is the first kb, so it is the implicit /capture target.
        let c = cfg(&format!("{ENABLED}corpora = [\"alpha\", \"beta\"]\n"));
        assert_eq!(c.capture_target_kb().as_deref(), Some("alpha"));
        assert!(hard(&c).iter().any(|m| m.starts_with("/reader/corpora/0")));
        let acked = cfg(&format!(
            "{ENABLED}corpora = [\"alpha\", \"beta\"]\nacknowledge_capture_corpora = [\"alpha\"]\n"
        ));
        assert!(hard(&acked).is_empty(), "{:?}", hard(&acked));
        // A default_kb that names no kb does NOT move the target (the
        // runtime falls back to the first kb), so it still needs the ack.
        let typo = cfg(&format!(
            "[server.capture]\ndefault_kb = \"nope\"\n{ENABLED}corpora = [\"alpha\", \"beta\"]\n"
        ));
        assert_eq!(typo.capture_target_kb().as_deref(), Some("alpha"));
        assert!(hard(&typo)
            .iter()
            .any(|m| m.starts_with("/reader/corpora/0")));
        // An explicit default_kb that names a configured kb moves the target.
        let moved = cfg(&format!(
            "[server.capture]\ndefault_kb = \"gamma\"\n{ENABLED}corpora = [\"alpha\", \"gamma\"]\n"
        ));
        let h = hard(&moved);
        assert!(
            !h.iter().any(|m| m.starts_with("/reader/corpora/0")),
            "{h:?}"
        );
        assert!(
            h.iter().any(|m| m.starts_with("/reader/corpora/1")),
            "{h:?}"
        );
    }

    #[test]
    fn reader_unsafe_flag_waives_the_personal_refusals() {
        let c = cfg(&format!(
            "[kb.sessions]\npath = \"/tmp/s\"\n{ENABLED}corpora = [\"sessions\", \"beta\"]\nunsafe_allow_personal_corpora = true\n"
        ));
        assert!(hard(&c).is_empty(), "{:?}", hard(&c));
    }

    #[test]
    fn reader_unknown_corpus_is_refused() {
        let c = cfg(&format!("{ENABLED}corpora = [\"nope\", \"beta\"]\n"));
        assert!(hard(&c).iter().any(|m| m.starts_with("/reader/corpora/0")));
    }

    #[test]
    fn reader_host_must_not_be_shared_with_the_operator_surface() {
        let shared = cfg(&format!(
            "[server]\nhostnames = [\"reader.example.com\"]\n{ENABLED}corpora = [\"beta\"]\n"
        ));
        assert!(hard(&shared)
            .iter()
            .any(|m| m.starts_with("/reader/hostname")));
        let parent = cfg(&format!(
            "[server]\nparent_origin = \"https://reader.example.com\"\n{ENABLED}corpora = [\"beta\"]\n"
        ));
        assert!(hard(&parent)
            .iter()
            .any(|m| m.starts_with("/reader/hostname")));
        let local =
            cfg("[reader]\nenabled = true\nhostname = \"localhost\"\ncorpora = [\"beta\"]\n");
        assert!(hard(&local)
            .iter()
            .any(|m| m.starts_with("/reader/hostname")));
    }

    #[test]
    fn reader_expiry_bounds() {
        let c = cfg(&format!(
            "{ENABLED}corpora = [\"beta\"]\nmax_expiry_days = 400\n"
        ));
        assert!(hard(&c)
            .iter()
            .any(|m| m.starts_with("/reader/max_expiry_days")));
        let c = cfg(&format!(
            "{ENABLED}corpora = [\"beta\"]\ndefault_expiry_days = 120\nmax_expiry_days = 100\n"
        ));
        assert!(hard(&c)
            .iter()
            .any(|m| m.starts_with("/reader/default_expiry_days")));
        let ok = cfg(&format!("{ENABLED}corpora = [\"beta\"]\n"));
        assert!(hard(&ok).is_empty(), "{:?}", hard(&ok));
    }

    #[test]
    fn reader_comments_are_off_by_default() {
        let c = cfg("");
        assert!(c.reader.comment_corpora.is_empty());
        assert_eq!(c.reader.comments_per_hour, 20);
        let ok = cfg(&format!("{ENABLED}corpora = [\"beta\"]\n"));
        assert!(hard(&ok).is_empty(), "{:?}", hard(&ok));
    }

    #[test]
    fn reader_comment_corpora_must_be_inside_corpora() {
        let c = cfg(&format!(
            "{ENABLED}corpora = [\"beta\"]\ncomment_corpora = [\"beta\", \"alpha\"]\n"
        ));
        let h = hard(&c);
        assert!(!h.iter().any(|m| m.starts_with("/reader/comment_corpora/0")));
        assert!(
            h.iter().any(|m| m.starts_with("/reader/comment_corpora/1")),
            "{h:?}"
        );
    }

    #[test]
    fn reader_comments_per_hour_bounds() {
        for bad in [0, 601] {
            let c = cfg(&format!(
                "{ENABLED}corpora = [\"beta\"]\ncomments_per_hour = {bad}\n"
            ));
            assert!(hard(&c)
                .iter()
                .any(|m| m.starts_with("/reader/comments_per_hour")));
        }
        for good in [1, 600] {
            let c = cfg(&format!(
                "{ENABLED}corpora = [\"beta\"]\ncomments_per_hour = {good}\n"
            ));
            assert!(hard(&c).is_empty());
        }
    }

    #[test]
    fn reader_reading_users_are_off_by_default_and_take_plain_usernames_only() {
        assert!(cfg("").reader.reading_users.is_empty());
        let with = |users: &str| {
            hard(&cfg(&format!(
                "{ENABLED}corpora = [\"beta\"]\nreading_users = {users}\n"
            )))
        };
        assert!(with("[\"alice\"]").is_empty());
        for bad in ["Alice", "", "a b", "phone.0a1b2c3d@reader", "x@guest"] {
            let h = with(&format!("[\"alice\", \"{bad}\"]"));
            assert!(
                h.len() == 1 && h[0].starts_with("/reader/reading_users/1: "),
                "`{bad}`: {h:?}"
            );
        }
    }

    fn with_frame_ancestors(entries: &[&str]) -> KbConfig {
        cfg(&format!(
            "{ENABLED}corpora = [\"beta\"]\nframe_ancestors = {entries:?}\n"
        ))
    }

    #[test]
    fn reader_frame_ancestors_accept_exact_origins_only() {
        let good = with_frame_ancestors(&[
            "http://reader.local:8765",
            "https://pages.example.com",
            "http://192.0.2.7:80",
            "http://e-reader:65535",
        ]);
        assert!(hard(&good).is_empty(), "{:?}", hard(&good));
        // Each entry with the word its own refusal must contain.
        for (bad, why) in [
            ("*", "wildcard"),
            ("https://*.example.com", "wildcard"),
            ("http://reader.local:*", "wildcard"),
            ("http://Reader.local:8765", "lower case"),
            ("HTTP://reader.local:8765", "lower case"),
            ("", "starts with http"),
            ("reader.local:8765", "starts with http"),
            ("ftp://reader.local", "starts with http"),
            ("'self'", "starts with http"),
            (" http://reader.local", "starts with http"),
            ("http://reader.local:8765/", "trailing slash"),
            ("http://reader.local/page", "path"),
            ("http://reader.local?x=1", "path"),
            ("http://", "the host"),
            ("http://:8765", "the host"),
            ("http://a.example http://b.example", "path"),
            ("http://a.example b.example", "the host"),
            ("http://a.example; script-src x", "the host"),
            ("http://a.example,b.example", "the host"),
            ("http://user@a.example", "the host"),
            ("http://[2001:db8::1]:80", "the host"),
            ("http://reader.local:", "the port"),
            ("http://reader.local:0", "the port"),
            ("http://reader.local:+80", "the port"),
            ("http://reader.local:080", "the port"),
            ("http://reader.local:65536", "the port"),
            ("http://reader.local:80; script-src x", "the port"),
        ] {
            let h = hard(&with_frame_ancestors(&["http://reader.local:8765", bad]));
            assert_eq!(h.len(), 1, "`{bad}`: {h:?}");
            assert!(
                h[0].starts_with("/reader/frame_ancestors/1: ")
                    && h[0].contains("`frame_ancestors`")
                    && h[0].contains(why),
                "`{bad}`: {h:?}"
            );
        }
    }

    #[test]
    fn reader_frame_ancestors_are_at_most_four() {
        let all = [
            "http://a.example",
            "http://b.example",
            "http://c.example",
            "http://d.example",
            "http://e.example",
        ];
        assert!(hard(&with_frame_ancestors(&all[..4])).is_empty());
        let h = hard(&with_frame_ancestors(&all));
        assert!(
            h.len() == 1 && h[0].starts_with("/reader/frame_ancestors: "),
            "{h:?}"
        );
    }

    #[test]
    fn reader_section_round_trips_through_toml() {
        let c = cfg(&format!("{ENABLED}corpora = [\"beta\"]\n"));
        let back: KbConfig = toml::from_str(&c.to_string_pretty().unwrap()).unwrap();
        assert!(back.reader.enabled);
        assert_eq!(back.reader.hostname, "reader.example.com");
        assert_eq!(back.reader.corpora, vec!["beta".to_string()]);
    }
}

#[cfg(test)]
mod docs_coverage_tests {
    //! v044-D1 (A14.f3) — every `pub` key of the operator-facing config
    //! tables must be documented in docs/configuration.md, so the next
    //! undocumented key fails here instead of shipping silently.

    /// The `pub` field names of `struct <name>` in this file's own source.
    fn pub_fields(name: &str) -> Vec<String> {
        let src = include_str!("config.rs");
        let head = format!("pub struct {name} {{");
        let start = src
            .find(&head)
            .unwrap_or_else(|| panic!("struct {name} not found in config.rs"));
        let body = &src[start + head.len()..];
        let end = body.find("\n}\n").expect("struct end");
        body[..end]
            .lines()
            .filter_map(|l| l.strip_prefix("    pub "))
            .filter_map(|l| l.split(':').next())
            .map(|f| f.trim().to_string())
            .collect()
    }

    fn assert_documented(section: &str, structs: &[&str]) {
        let doc = include_str!("../../../docs/configuration.md");
        for st in structs {
            let fields = pub_fields(st);
            assert!(!fields.is_empty(), "{st}: no pub fields parsed");
            for f in fields {
                let as_key = format!("`{f}`");
                let as_table = format!("[{section}.{f}]");
                assert!(
                    doc.contains(&as_key) || doc.contains(&as_table),
                    "docs/configuration.md does not document `{st}.{f}` \
                     (expected `{f}` in a table or a [{section}.{f}] heading)"
                );
            }
        }
    }

    #[test]
    fn every_terminal_key_is_documented() {
        assert_documented("terminal", &["TerminalSection"]);
    }

    #[test]
    fn every_reader_key_is_documented() {
        assert_documented("reader", &["ReaderSection"]);
    }

    #[test]
    fn every_guest_key_is_documented() {
        assert_documented("guest", &["GuestSection"]);
    }

    #[test]
    fn every_ebook_key_is_documented() {
        assert_documented("ebook", &["EbookSection"]);
    }

    #[test]
    fn every_capture_key_is_documented() {
        assert_documented("server.capture", &["CaptureSection"]);
    }

    #[test]
    fn every_dispatch_key_is_documented() {
        assert_documented("dispatch", &["DispatchSection"]);
    }

    #[test]
    fn dispatch_defaults_off_and_round_trips_through_toml() {
        assert!(!crate::config::DispatchSection::default().enabled());
        assert!(!crate::config::DispatchSection::default().permission_hook());
        assert!(!crate::config::DispatchSection::default().keys_fallback());
        assert!(!crate::config::DispatchSection::default().token_agents_free());
        let agents: crate::config::KbConfig =
            toml::from_str("[dispatch]\nenabled = true\ntoken_agents_free = true\n").unwrap();
        assert!(agents.dispatch.token_agents_free());
        let keys: crate::config::KbConfig =
            toml::from_str("[dispatch]\nenabled = true\nkeys_fallback = true\n").unwrap();
        assert!(keys.dispatch.keys_fallback());
        assert_eq!(
            crate::config::DispatchSection::default().draft_guard(),
            crate::config::DraftGuard::Clear
        );
        for (v, want) in [
            ("hold", crate::config::DraftGuard::Hold),
            ("clear", crate::config::DraftGuard::Clear),
            ("sometimes", crate::config::DraftGuard::Clear),
        ] {
            let c: crate::config::KbConfig =
                toml::from_str(&format!("[dispatch]\ndraft_guard = \"{v}\"\n")).unwrap();
            assert_eq!(c.dispatch.draft_guard(), want, "{v}");
        }
        let hook: crate::config::KbConfig =
            toml::from_str("[dispatch]\nenabled = true\npermission_hook = true\n").unwrap();
        assert!(hook.dispatch.permission_hook());
        assert!(!crate::config::KbConfig::default().dispatch.enabled());
        let on: crate::config::KbConfig = toml::from_str("[dispatch]\nenabled = true\n").unwrap();
        assert!(on.dispatch.enabled());
        let back: crate::config::KbConfig =
            toml::from_str(&on.to_string_pretty().unwrap()).unwrap();
        assert!(back.dispatch.enabled());
        let bare: crate::config::KbConfig = toml::from_str("").unwrap();
        assert!(!bare.dispatch.enabled());
    }

    #[test]
    fn dispatch_ask_keys_default_off_and_clamp() {
        let d = crate::config::DispatchSection::default();
        assert!(!d.ask_hook());
        assert_eq!(d.ask_wait_secs(), 20);
        let on: crate::config::KbConfig =
            toml::from_str("[dispatch]\nask_hook = true\nask_wait_secs = 500\n").unwrap();
        assert!(on.dispatch.ask_hook());
        assert_eq!(on.dispatch.ask_wait_secs(), 120);
        let low: crate::config::KbConfig =
            toml::from_str("[dispatch]\nask_wait_secs = 0\n").unwrap();
        assert_eq!(low.dispatch.ask_wait_secs(), 1);
    }

    #[test]
    fn every_terminal_pause_key_is_documented() {
        assert_documented("terminal.pause", &["TerminalPauseSection"]);
    }

    #[test]
    fn terminal_pause_defaults_off_and_clamps() {
        let d = crate::config::TerminalSection::default().pause();
        assert_eq!(d.mode(), crate::config::PauseMode::Off);
        assert_eq!(d.idle_secs(), 1800);
        assert_eq!(d.idle_floor_secs(), 600);
        assert_eq!(d.arm_psi(), 30);
        assert_eq!(d.warn_secs(), 20);
        assert_eq!(d.max_per_hour(), 6);
        assert!(d.notify());
        assert!(!d.reclaim_cache());
        for (v, want) in [
            ("on", crate::config::PauseMode::On),
            ("dry_run", crate::config::PauseMode::DryRun),
            ("off", crate::config::PauseMode::Off),
            ("sometimes", crate::config::PauseMode::Off),
        ] {
            let c: crate::config::KbConfig =
                toml::from_str(&format!("[terminal.pause]\nmode = \"{v}\"\n")).unwrap();
            assert_eq!(c.terminal.pause().mode(), want, "{v}");
        }
        let wild: crate::config::KbConfig = toml::from_str(
            "[terminal.pause]\narm_psi = 99\nrelease_psi = 50\nidle_secs = 1\nwarn_secs = 9999\nmax_per_hour = 0\n",
        )
        .unwrap();
        let p = wild.terminal.pause();
        assert_eq!(p.arm_psi(), 75, "never above oomd's own 80");
        assert_eq!(p.release_psi(), 50);
        assert_eq!(p.idle_secs(), 300);
        assert_eq!(p.warn_secs(), 120);
        assert_eq!(p.max_per_hour(), 1);
        let back: crate::config::KbConfig =
            toml::from_str(&wild.to_string_pretty().unwrap()).unwrap();
        assert_eq!(back.terminal.pause(), p);
    }

    #[test]
    fn every_terminal_files_key_is_documented() {
        assert_documented("terminal.files", &["TerminalFilesSection"]);
    }

    #[test]
    fn every_backup_key_is_documented() {
        assert_documented("backup", &["BackupSection"]);
    }

    #[test]
    fn every_server_key_is_documented() {
        assert_documented("server", &["ServerSection"]);
    }

    #[test]
    fn the_git_binding_keys_are_documented() {
        let doc = include_str!("../../../docs/configuration.md");
        for k in ["git_dir", "git_prefix"] {
            assert!(
                doc.contains(&format!("`{k}`")),
                "docs/configuration.md lacks `{k}`"
            );
        }
    }

    #[test]
    fn the_code_repos_key_is_documented() {
        let doc = include_str!("../../../docs/configuration.md");
        assert!(
            doc.contains("`code_repos`"),
            "docs/configuration.md lacks `code_repos`"
        );
    }

    #[test]
    fn the_field_scanner_sees_the_known_keys() {
        // Guards the scanner itself: a refactor that makes it parse nothing
        // (or the wrong struct) must not turn the two tests above vacuous.
        let backup = pub_fields("BackupSection");
        for k in [
            "remote_cmd",
            "remote_dest",
            "schedule_hours",
            "keep_exports",
        ] {
            assert!(backup.iter().any(|f| f == k), "{backup:?} lacks {k}");
        }
        assert!(pub_fields("ServerSection").iter().any(|f| f == "hostnames"));
        assert!(pub_fields("TerminalSection")
            .iter()
            .any(|f| f == "runner_socket"));
    }
}

#[cfg(test)]
mod guest_tests {
    //! `[guest]` section: defaults, the one exposure rule, and every hard
    //! validation the surface depends on.
    use super::*;

    fn cfg(extra: &str) -> KbConfig {
        let base = r#"
[kb.alpha]
path = "/tmp/guest-alpha"
[kb.beta]
path = "/tmp/guest-beta"
[kb.gamma]
path = "/tmp/guest-gamma"
"#;
        toml::from_str(&format!("{base}\n{extra}")).expect("config parses")
    }

    fn hard(c: &KbConfig) -> Vec<String> {
        c.validate()
            .into_iter()
            .filter(|i| i.is_hard())
            .map(|i| format!("{}: {}", i.pointer, i.message))
            .collect()
    }

    fn has(c: &KbConfig, prefix: &str) -> bool {
        hard(c).iter().any(|m| m.starts_with(prefix))
    }

    const ENABLED: &str = "[guest]\nenabled = true\nhostname = \"guest.example.com\"\n";

    #[test]
    fn guest_is_off_by_default_and_inert_when_off() {
        let c = cfg("");
        assert!(!c.guest.enabled);
        assert!(c.guest.corpora.is_empty());
        assert!(c.guest.refuse_token_callers);
        assert!(!c.guest.drops);
        assert_eq!(c.guest.default_expiry_days(), 30);
        assert_eq!(c.guest.max_expiry_days(), 90);
        let junk =
            cfg("[guest]\nhostname = \"not a host\"\ncorpora = [\"nope\"]\nrate_per_minute = 0\n");
        assert!(hard(&junk).is_empty(), "{:?}", hard(&junk));
    }

    #[test]
    fn guest_defaults_survive_a_partial_section() {
        let c = cfg("[guest]\ndrops = true\n");
        assert!(c.guest.drops);
        assert_eq!(c.guest.rate_per_minute, 60);
        assert_eq!(c.guest.fail_per_minute, 10);
        assert_eq!(c.guest.max_doc_bytes, 400_000);
        assert_eq!(c.guest.max_read_bytes, 65_536);
        assert_eq!(c.guest.bytes_per_day, 16_777_216);
        assert_eq!(c.guest.docs_per_day, 200);
        assert_eq!(c.guest.max_drop_bytes, 262_144);
        assert_eq!(c.guest.max_pending_drops, 20);
        assert_eq!(c.guest.drops_per_day, 50);
        assert_eq!(c.guest.poll_min_seconds, 300);
        assert!(c.guest.refuse_token_callers);
    }

    #[test]
    fn guest_max_expiry_equals_the_guest_token_family_cap() {
        assert_eq!(
            i64::from(GUEST_MAX_EXPIRY_DAYS),
            crate::reader_tokens::GUEST.max_lifetime_secs / 86_400
        );
    }

    #[test]
    fn guest_section_round_trips_through_toml() {
        let c = cfg(&format!("{ENABLED}corpora = [\"beta\"]\ndrops = true\n"));
        let back: KbConfig = toml::from_str(&c.to_string_pretty().unwrap()).unwrap();
        assert!(back.guest.enabled && back.guest.drops);
        assert_eq!(back.guest.hostname, "guest.example.com");
        assert_eq!(back.guest.corpora, vec!["beta".to_string()]);
    }

    #[test]
    fn guest_enabled_with_good_config_validates_clean() {
        let c = cfg(&format!("{ENABLED}corpora = [\"beta\"]\n"));
        assert!(hard(&c).is_empty(), "{:?}", hard(&c));
    }

    #[test]
    fn guest_requires_hostname_and_a_non_empty_ceiling() {
        let c = cfg("[guest]\nenabled = true\ncorpora = [\"beta\"]\n");
        assert!(has(&c, "/guest/hostname"));
        for bad in ["https://guest.example.com", "guest.example.com:443", "a b"] {
            let c = cfg(&format!(
                "[guest]\nenabled = true\nhostname = \"{bad}\"\ncorpora = [\"beta\"]\n"
            ));
            assert!(has(&c, "/guest/hostname"), "{bad}");
        }
        assert!(has(&cfg(ENABLED), "/guest/corpora"));
    }

    #[test]
    fn guest_host_must_be_distinct_from_every_other_surface_host() {
        let c = cfg(&format!(
            "[server]\nhostnames = [\"guest.example.com\"]\n{ENABLED}corpora = [\"beta\"]\n"
        ));
        assert!(has(&c, "/guest/hostname"));
        let c = cfg(&format!(
            "[server]\nparent_origin = \"https://guest.example.com\"\n{ENABLED}corpora = [\"beta\"]\n"
        ));
        assert!(has(&c, "/guest/hostname"));
        let c = cfg(&format!(
            "[server]\nartifact_host_suffix = \".example.com\"\n{ENABLED}corpora = [\"beta\"]\n"
        ));
        assert!(has(&c, "/guest/hostname"));
        let c = cfg("[guest]\nenabled = true\nhostname = \"localhost\"\ncorpora = [\"beta\"]\n");
        assert!(has(&c, "/guest/hostname"));
        let c = cfg(&format!(
            "[reader]\nenabled = true\nhostname = \"Guest.Example.com.\"\ncorpora = [\"beta\"]\n{ENABLED}corpora = [\"beta\"]\n"
        ));
        assert!(has(&c, "/guest/hostname"), "{:?}", hard(&c));
        // A disabled reader does not own its name.
        let c = cfg(&format!(
            "[reader]\nenabled = false\nhostname = \"guest.example.com\"\n{ENABLED}corpora = [\"beta\"]\n"
        ));
        assert!(!has(&c, "/guest/hostname"), "{:?}", hard(&c));
    }

    #[test]
    fn guest_tokens_dir_must_differ_from_the_readers() {
        let c = cfg(&format!(
            "[reader]\ntokens_dir = \"/tmp/t/\"\n{ENABLED}corpora = [\"beta\"]\ntokens_dir = \" /tmp/t\"\n"
        ));
        assert!(has(&c, "/guest/tokens_dir"), "{:?}", hard(&c));
        let c = cfg(&format!(
            "[reader]\ntokens_dir = \"/tmp/r\"\n{ENABLED}corpora = [\"beta\"]\ntokens_dir = \"/tmp/g\"\n"
        ));
        assert!(!has(&c, "/guest/tokens_dir"));
        // One side empty means the default directory: distinct by construction.
        let c = cfg(&format!(
            "[reader]\ntokens_dir = \"/tmp/r\"\n{ENABLED}corpora = [\"beta\"]\n"
        ));
        assert!(!has(&c, "/guest/tokens_dir"));
    }

    #[test]
    fn guest_refuses_memory_sessions_terminal_files_and_capture_corpora() {
        let c = cfg(&format!(
            "[kb.mem]\npath = \"/tmp/guest-mem\"\nmemory_scope = \"global\"\n{ENABLED}corpora = [\"mem\", \"beta\"]\n"
        ));
        assert!(has(&c, "/guest/corpora/0"));
        assert!(!has(&c, "/guest/corpora/1"));
        let c = cfg(&format!(
            "[kb.memory-x]\npath = \"/tmp/g1\"\n[kb.sessions-x]\npath = \"/tmp/g2\"\n[kb.cat]\npath = \"/tmp/g3\"\ndefault_search_category = \"memory-session\"\n{ENABLED}corpora = [\"memory-x\", \"sessions-x\", \"cat\"]\n"
        ));
        for i in 0..3 {
            assert!(has(&c, &format!("/guest/corpora/{i}")), "{i}");
        }
        // The `[terminal.files]` upload corpus is refused, with its own reason.
        let c = cfg(&format!(
            "[kb.upl]\npath = \"/tmp/guest-upl\"\n[terminal.files]\nkb = \"upl\"\n{ENABLED}corpora = [\"upl\", \"beta\"]\n"
        ));
        assert!(has(&c, "/guest/corpora/0"), "{:?}", hard(&c));
        assert!(!has(&c, "/guest/corpora/1"));
        assert!(c
            .guest_refusal("upl")
            .is_some_and(|m| m.contains("[terminal.files]")));
        assert!(c.guest_refusal("beta").is_none());
        // alpha is the first kb, hence the /capture destination.
        let c = cfg(&format!("{ENABLED}corpora = [\"alpha\"]\n"));
        let h = hard(&c);
        assert!(
            h.iter()
                .any(|m| m.contains("[guest] acknowledge_capture_corpora")),
            "{h:?}"
        );
        let c = cfg(&format!(
            "{ENABLED}corpora = [\"alpha\"]\nacknowledge_capture_corpora = [\"alpha\"]\n"
        ));
        assert!(!has(&c, "/guest/corpora/0"), "{:?}", hard(&c));
        // The reader's acknowledgement does not cover the guest.
        let c = cfg(&format!(
            "[reader]\nacknowledge_capture_corpora = [\"alpha\"]\n{ENABLED}corpora = [\"alpha\"]\n"
        ));
        assert!(has(&c, "/guest/corpora/0"));
        let c = cfg(&format!("{ENABLED}corpora = [\"nope\"]\n"));
        assert!(has(&c, "/guest/corpora/0"));
        let c = cfg(&format!(
            "{ENABLED}corpora = [\"beta\"]\nacknowledge_capture_corpora = [\"nope\"]\n"
        ));
        assert!(has(&c, "/guest/acknowledge_capture_corpora/0"));
    }

    #[test]
    fn no_unsafe_personal_corpora_key_under_guest_waives_the_memory_floor() {
        let c = cfg(&format!(
            "[kb.mem]\npath = \"/tmp/guest-mem\"\nmemory_scope = \"global\"\n[kb.notes]\npath = \"/tmp/guest-notes\"\nmemory_scope = \"global\"\n{ENABLED}corpora = [\"mem\", \"notes\"]\nunsafe_allow_personal_corpora = true\n"
        ));
        assert!(c.guest_refusal("mem").is_some());
        assert!(c.guest_refusal("notes").is_some());
        assert!(has(&c, "/guest/corpora/0") && has(&c, "/guest/corpora/1"));
        // The reader's own waiver stays the reader's: it changes nothing here.
        let c = cfg(&format!(
            "[reader]\nunsafe_allow_personal_corpora = true\n[kb.notes]\npath = \"/tmp/guest-notes\"\nmemory_scope = \"global\"\n{ENABLED}corpora = [\"notes\"]\n"
        ));
        assert!(c.reader_refusal("notes").is_none());
        assert!(c.guest_refusal("notes").is_some());
    }

    #[test]
    fn the_reader_refusal_messages_are_unchanged_by_the_shared_function() {
        let c = cfg("");
        assert_eq!(
            c.reader_refusal("alpha").unwrap(),
            "it is the `/capture` destination (list it in \
             `[reader] acknowledge_capture_corpora` to expose it anyway)"
        );
        assert_eq!(
            c.guest_refusal("alpha").unwrap(),
            "it is the `/capture` destination (list it in \
             `[guest] acknowledge_capture_corpora` to expose it anyway)"
        );
        assert_eq!(
            c.reader_refusal("zzz").unwrap(),
            "not a configured [kb.*] corpus"
        );
    }

    #[test]
    fn guest_numeric_ranges_are_hard() {
        let cases: &[(&str, &str)] = &[
            ("rate_per_minute = 0", "/guest/rate_per_minute"),
            ("fail_per_minute = 0", "/guest/fail_per_minute"),
            ("max_expiry_days = 0", "/guest/max_expiry_days"),
            ("max_expiry_days = 91", "/guest/max_expiry_days"),
            ("default_expiry_days = 0", "/guest/default_expiry_days"),
            (
                "default_expiry_days = 31\nmax_expiry_days = 30",
                "/guest/default_expiry_days",
            ),
            ("max_doc_bytes = 0", "/guest/max_doc_bytes"),
            ("max_doc_bytes = 5000001", "/guest/max_doc_bytes"),
            ("max_read_bytes = 1023", "/guest/max_read_bytes"),
            ("max_read_bytes = 1048577", "/guest/max_read_bytes"),
            ("bytes_per_day = 65535", "/guest/bytes_per_day"),
            ("docs_per_day = 0", "/guest/docs_per_day"),
            ("max_drop_bytes = 0", "/guest/max_drop_bytes"),
            ("max_drop_bytes = 1048577", "/guest/max_drop_bytes"),
            ("max_pending_drops = 0", "/guest/max_pending_drops"),
            ("max_pending_drops = 201", "/guest/max_pending_drops"),
            ("drops_per_day = 0", "/guest/drops_per_day"),
            ("drops_per_day = 1001", "/guest/drops_per_day"),
            ("poll_min_seconds = 29", "/guest/poll_min_seconds"),
            ("poll_min_seconds = 86401", "/guest/poll_min_seconds"),
        ];
        for (line, ptr) in cases {
            let c = cfg(&format!("{ENABLED}corpora = [\"beta\"]\n{line}\n"));
            assert!(has(&c, ptr), "{line}: {:?}", hard(&c));
        }
        let ok = cfg(&format!(
            "{ENABLED}corpora = [\"beta\"]\nmax_expiry_days = 90\ndefault_expiry_days = 90\nmax_read_bytes = 1024\nbytes_per_day = 1024\npoll_min_seconds = 30\n"
        ));
        assert!(hard(&ok).is_empty(), "{:?}", hard(&ok));
    }

    #[test]
    fn session_roots_default_empty_and_round_trip() {
        assert!(cfg("[guest]\n").guest.session_roots.is_empty());
        let c = cfg(&format!(
            "{ENABLED}corpora = [\"beta\"]\nsession_roots = [\"/home/op/alpha/\", \"/home/op/beta\"]\n"
        ));
        assert!(hard(&c).is_empty(), "{:?}", hard(&c));
        let back: KbConfig = toml::from_str(&c.to_string_pretty().unwrap()).unwrap();
        assert_eq!(back.guest.session_roots, c.guest.session_roots);
        // The trailing `/` is dropped.
        assert_eq!(
            back.guest.session_roots_clean(),
            vec!["/home/op/alpha".to_string(), "/home/op/beta".to_string()]
        );
        assert_eq!(
            back.guest.session_projects(),
            vec!["alpha".to_string(), "beta".to_string()]
        );
    }

    #[test]
    fn session_roots_hard_errors() {
        for bad in [
            "\"relative/dir\"",
            "\"/\"",
            "\"/home/op/../etc\"",
            "\"/home/op/./alpha\"",
            "\"/home//alpha\"",
            "\"\"",
        ] {
            let c = cfg(&format!(
                "{ENABLED}corpora = [\"beta\"]\nsession_roots = [{bad}]\n"
            ));
            assert!(has(&c, "/guest/session_roots/0"), "{bad}: {:?}", hard(&c));
        }
        let dup = cfg(&format!(
            "{ENABLED}corpora = [\"beta\"]\nsession_roots = [\"/a/x\", \"/a/x/\"]\n"
        ));
        assert!(has(&dup, "/guest/session_roots/1"));
        let same_name = cfg(&format!(
            "{ENABLED}corpora = [\"beta\"]\nsession_roots = [\"/a/x\", \"/b/x\"]\n"
        ));
        assert!(has(&same_name, "/guest/session_roots/1"));
        let ok = cfg(&format!(
            "{ENABLED}corpora = [\"beta\"]\nsession_roots = [\"/a/x\", \"/b/y\"]\n"
        ));
        assert!(hard(&ok).is_empty(), "{:?}", hard(&ok));
    }

    #[test]
    fn a_cwd_is_under_a_root_only_by_whole_components() {
        let c = cfg("[guest]\nsession_roots = [\"/a/kb\", \"/a/kb/inner\"]\n");
        let of = |p: &str| c.guest.session_project_of(p);
        assert_eq!(of("/a/kb").as_deref(), Some("kb"));
        assert_eq!(of("/a/kb/").as_deref(), Some("kb"));
        assert_eq!(of("/a/kb/src/x").as_deref(), Some("kb"));
        // The longest root wins.
        assert_eq!(of("/a/kb/inner/z").as_deref(), Some("inner"));
        // A sibling that shares the prefix is NOT under the root.
        assert_eq!(of("/a/kb2"), None);
        assert_eq!(of("/a/kb2/x"), None);
        assert_eq!(of("/a"), None);
        // `..`, a relative path and an empty one are never inside.
        assert_eq!(of("/a/kb/../other"), None);
        assert_eq!(of("/a/other/../kb/x"), None);
        assert_eq!(of("a/kb"), None);
        assert_eq!(of(""), None);
        // Nothing configured, nothing visible.
        assert_eq!(cfg("[guest]\n").guest.session_project_of("/a/kb"), None);
    }

    #[test]
    fn identity_names_ending_in_guest_are_rejected() {
        let c = KbConfig::from_toml_str("[identity]\noperator = \"me@guest\"\n").unwrap();
        assert!(c
            .validate()
            .iter()
            .any(|i| i.pointer == "/identity/operator" && i.is_hard()));
        let c = KbConfig::from_toml_str(
            "[identity]\noperator = \"me\"\n[[identity.users]]\nname = \"bob@guest\"\n",
        )
        .unwrap();
        assert!(c
            .validate()
            .iter()
            .any(|i| i.pointer == "/identity/users/0/name" && i.is_hard()));
    }
}

#[cfg(test)]
mod project_corpora_tests {
    use super::*;

    fn parsed(lines: &str) -> KbConfig {
        KbConfig::from_toml_str(&format!(
            "[projects.garden]\n{lines}\n[kb.notes]\npath = \"/srv/notes\"\n"
        ))
        .unwrap()
    }

    fn pointers(lines: &str) -> Vec<(String, bool)> {
        let found = parsed(lines).validate().into_iter();
        let ours = found.filter(|i| i.pointer.starts_with("/projects/"));
        ours.map(|i| (i.pointer.clone(), i.is_hard())).collect()
    }

    #[test]
    fn the_two_lines_are_optional_and_kb_goes_on_working() {
        let old = parsed("roots = [\"/w/garden\"]\nkb = \"notes\"");
        let old = &old.projects["garden"];
        assert_eq!(old.kb.as_deref(), Some("notes"));
        assert!(old.corpora.is_empty() && !old.public);
        let new = parsed("roots = [\"/w/garden\"]\ncorpora = [\"notes\"]\npublic = true");
        assert_eq!(new.projects["garden"].corpora, ["notes"]);
        assert!(new.projects["garden"].public);
    }

    #[test]
    fn a_line_that_does_nothing_is_a_warning() {
        let fine = "roots = [\"/w/garden\"]\ncorpora = [\"notes\"]\npublic = true";
        assert!(pointers(fine).is_empty());
        let gone = "roots = [\"/w/garden\"]\ncorpora = [\"notes\", \"gone\"]";
        assert_eq!(
            pointers(gone),
            [("/projects/garden/corpora/1".to_string(), false)]
        );
        assert!(pointers("public = true").contains(&("/projects/garden/public".into(), false)));
    }
}
