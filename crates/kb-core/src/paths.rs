//! XDG-style path resolver. Constructed once at daemon start; threaded
//! through state. Topic 01 §Decisions specifies
//! `~/.local/state/kb/<daemon>/<kb>/` for storage.

use crate::slate::SlateSlug;
use crate::types::KbName;
use crate::{Error, Result};
use directories::ProjectDirs;
use std::path::{Component, Path, PathBuf};

/// Names the daemon uses directly under `<state>/` that a [`KbName`] could
/// also spell. A kb's own state lives at `<state>/<kb>/`, so a kb with one of
/// these names would share a directory with daemon data, and resetting or
/// restoring that kb would delete it. Names holding a `.` are left out:
/// [`KbName`] refuses them.
pub const RESERVED_KB_NAMES: &[&str] = &[
    "dispatch",
    "exports",
    "guest",
    "guest-access",
    "guest-tokens",
    "log",
    "quarantine",
    "reader-tokens",
    "runs",
    "slates",
    "state-instance",
    "term-pauses",
    "term-prompts",
    "usage-counts",
];

/// True when `kb` is one of [`RESERVED_KB_NAMES`].
pub fn is_reserved_kb_name(kb: &KbName) -> bool {
    RESERVED_KB_NAMES.contains(&kb.as_str())
}

/// Daemon-scoped paths. `<daemon>` is interpolated by `KbPaths::new`.
#[derive(Debug, Clone)]
pub struct KbPaths {
    /// `<XDG_STATE_HOME>/kb/<daemon>/`
    pub state: PathBuf,
    /// `<XDG_CONFIG_HOME>/kb/`
    pub config: PathBuf,
    /// `<XDG_CACHE_HOME>/kb/`
    pub cache: PathBuf,
    /// `<state>/log/`
    pub log: PathBuf,
    /// `<state>/runs/`
    pub runs: PathBuf,
    /// `<state>/quarantine/`
    pub quarantine: PathBuf,
    /// `<state>/exports/`
    pub exports: PathBuf,
    /// Daemon name (also segment in state path).
    pub daemon_name: String,
}

impl KbPaths {
    pub fn new(daemon_name: impl Into<String>) -> Result<Self> {
        let daemon_name = daemon_name.into();
        if daemon_name.is_empty() {
            return Err(Error::Config("daemon name must not be empty".into()));
        }

        // Resolve the three base dirs. Precedence (highest first):
        //   per-dir override  KB_STATE_DIR / KB_CONFIG_DIR / KB_CACHE_DIR
        //   single-root       KB_HOME  (→ <home>/{state,config,cache})
        //   platform-native   directories::ProjectDirs
        // These env overrides are the portable, cross-platform knob:
        // `ProjectDirs` only honours `XDG_*` on Linux; tests and
        // containers still need `KB_HOME` (and the per-dir overrides)
        // to redirect paths deterministically.
        // `<daemon>` is joined onto the state root below; `KB_STATE_DIR` is
        // that root (the per-daemon segment is still appended).
        let env_dir = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };

        let (mut state_root, mut config, mut cache) = if let Some(home) = env_dir("KB_HOME") {
            (home.join("state"), home.join("config"), home.join("cache"))
        } else {
            let dirs = ProjectDirs::from("", "", "kb").ok_or_else(|| {
                Error::Config("could not resolve platform project directories".into())
            })?;
            let state_root = dirs
                .state_dir()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| dirs.data_local_dir().to_path_buf());
            (
                state_root,
                dirs.config_dir().to_path_buf(),
                dirs.cache_dir().to_path_buf(),
            )
        };
        if let Some(s) = env_dir("KB_STATE_DIR") {
            state_root = s;
        }
        if let Some(c) = env_dir("KB_CONFIG_DIR") {
            config = c;
        }
        if let Some(c) = env_dir("KB_CACHE_DIR") {
            cache = c;
        }

        let state = state_root.join(&daemon_name);
        Ok(Self {
            log: state.join("log"),
            runs: state.join("runs"),
            quarantine: state.join("quarantine"),
            exports: state.join("exports"),
            state,
            config,
            cache,
            daemon_name,
        })
    }

    /// Construct a `KbPaths` rooted at an arbitrary directory. For tests.
    pub fn rooted_at(root: &Path, daemon_name: impl Into<String>) -> Self {
        let daemon_name = daemon_name.into();
        let state = root.join("state").join(&daemon_name);
        Self {
            log: state.join("log"),
            runs: state.join("runs"),
            quarantine: state.join("quarantine"),
            exports: state.join("exports"),
            state,
            config: root.join("config"),
            cache: root.join("cache"),
            daemon_name,
        }
    }

    /// `<state>/<kb>/`
    pub fn kb_state(&self, kb: &KbName) -> PathBuf {
        self.state.join(kb.as_str())
    }

    /// `<state>/<kb>/lance/`
    pub fn kb_lance(&self, kb: &KbName) -> PathBuf {
        self.kb_state(kb).join("lance")
    }

    /// `<state>/<kb>/index.db`
    pub fn kb_sqlite(&self, kb: &KbName) -> PathBuf {
        self.kb_state(kb).join("index.db")
    }

    /// `<state>/<kb>/said.db` — the words of the conversations
    /// ([`crate::storage::said`]).
    pub fn kb_said_file(&self, kb: &KbName) -> PathBuf {
        self.kb_state(kb).join(SAID_FILE)
    }

    /// `<state>/<kb>/.review/` — directory where per-artifact review JSON
    /// files (kb-comments/1) live. Hidden so it doesn't pollute the
    /// kb's source folder if someone points one at the state dir.
    pub fn kb_review_dir(&self, kb: &KbName) -> PathBuf {
        self.kb_state(kb).join(".review")
    }

    /// `<state>/<kb>/.deletes-held` — exists while reconcile holds back the
    /// deletes of files that went missing in bulk. Empty; only its presence
    /// counts.
    pub fn kb_deletes_held_file(&self, kb: &KbName) -> PathBuf {
        self.kb_state(kb).join(DELETES_HELD_FILE)
    }

    /// `<state>/<kb>/.review/<id>.json` — review file for a single artifact.
    pub fn kb_review_file(&self, kb: &KbName, id: &str) -> PathBuf {
        self.kb_review_dir(kb).join(format!("{id}.json"))
    }

    /// `<state>/<kb>/.attachments/<artifact_id>/` — per-artifact blob dir
    /// for comment attachments (Y-track). Sibling of `.review/`; daemon
    /// state, never the kb source folder. The caller MUST validate
    /// `artifact_id` (no `..`, no path separators) before constructing this
    /// — the `join` would otherwise traverse.
    pub fn kb_attachment_dir(&self, kb: &KbName, artifact_id: &str) -> PathBuf {
        self.kb_state(kb).join(".attachments").join(artifact_id)
    }

    /// `<state>/<kb>/.attachments/<artifact_id>/<aid>` — one attachment blob
    /// (raw bytes, no extension; the content-type lives in the manifest).
    /// Validate `artifact_id` AND `aid` before calling.
    pub fn kb_attachment_blob(&self, kb: &KbName, artifact_id: &str, aid: &str) -> PathBuf {
        self.kb_attachment_dir(kb, artifact_id).join(aid)
    }

    /// `<state>/<kb>/.attachments/<artifact_id>/_manifest.json` — the
    /// per-artifact attachment metadata map. `_manifest.json` can never
    /// collide with an `a_<hex>` blob name. Guarded by the same per-kb
    /// `review_lock` as the review file.
    pub fn kb_attachment_manifest(&self, kb: &KbName, artifact_id: &str) -> PathBuf {
        self.kb_attachment_dir(kb, artifact_id)
            .join("_manifest.json")
    }

    /// `<state>/<kb>/.proposals/` — W2.15b tribal-knowledge proposal inbox.
    /// Sibling of `.review/`: per-kb sidecar dir of `kb-proposal/1` JSON
    /// files, each a memory CANDIDATE awaiting human approve/reject.
    /// Guarded by its own per-kb lock (`KbHandles::proposal_lock_for`) —
    /// distinct from the `.review/` lock, since proposals never touch
    /// comments.
    pub fn kb_proposals_dir(&self, kb: &KbName) -> PathBuf {
        self.kb_state(kb).join(".proposals")
    }

    /// `<state>/<kb>/.proposals/<id>.json` — one queued proposal.
    pub fn kb_proposal_file(&self, kb: &KbName, id: &str) -> PathBuf {
        self.kb_proposals_dir(kb).join(format!("{id}.json"))
    }

    /// `<state>/quarantine/<kb>/` — per-kb quarantine bucket. Mirrors
    /// the `quarantine_dir` computed inside `kb-server::lib::run_indexer`
    /// so the un-quarantine HTTP route lands on the same files.
    pub fn quarantine_kb_dir(&self, kb: &KbName) -> PathBuf {
        self.quarantine.join(kb.as_str())
    }

    /// `<config>/kb.toml`
    pub fn config_file(&self) -> PathBuf {
        self.config.join("kb.toml")
    }

    /// `<config>/daemons.toml`
    pub fn daemons_file(&self) -> PathBuf {
        self.config.join("daemons.toml")
    }

    /// `<config>/token` — v0.4 bearer-token file. Single shared token
    /// in v0.4; per-kb ACLs + multi-token defer to v0.5+. Intended file
    /// mode: 0600 (the `kb token generate` CLI sets this).
    pub fn token_file(&self) -> PathBuf {
        self.config.join("token")
    }

    /// `<config>/tokens` — v0.34 Y1 multi-user token registry.
    /// One entry per line: `<user>:sha256:<hex>` (preferred) or
    /// `<user>:<plaintext>`. Parsed by
    /// [`crate::identity::parse_tokens_file`]. Missing file = empty
    /// registry (not an error).
    pub fn tokens_file(&self) -> PathBuf {
        self.config.join("tokens")
    }

    /// `<state>/memory-policy.json` — daemon-wide decay-policy
    /// persistence (v0.12). The /api/memory/policy PUT writes here;
    /// boot reads it back. Survives restart without baking the policy
    /// into kb.toml (per-kb override stays a v0.13 task).
    pub fn memory_policy_file(&self) -> PathBuf {
        self.state.join("memory-policy.json")
    }

    /// `<state>/query-embed-cache.json` — daemon-wide persisted query-embedding
    /// LRU. Saved on shutdown, reloaded on boot so a restart (incl. the CE
    /// in-process config restart) doesn't re-pay the embed for hot queries.
    pub fn embed_cache_file(&self) -> PathBuf {
        self.state.join("query-embed-cache.json")
    }

    /// `<state>/saved-queries.json` — daemon-wide saved-query store
    /// (v0.13 Q4). The SPA POSTs/DELETEs here; reads come from a
    /// single GET that returns the full list. Cross-device sync via
    /// the daemon; the SPA's localStorage still serves as an
    /// offline-first cache.
    pub fn saved_queries_file(&self) -> PathBuf {
        self.state.join("saved-queries.json")
    }

    /// `<state>/term-prompts/` — the kbt2 PQSTORE per-project prompt-queue
    /// ledgers (`kb-term-prompts/1`), one `<slug>.json` each. Daemon-wide
    /// (keyed on the project slug, like `slates/`), outside every kb's
    /// source root so the indexer can never see it.
    pub fn term_prompts_dir(&self) -> PathBuf {
        self.state.join("term-prompts")
    }

    /// `<state>/term-prompts/<slug>.json` — one project's prompt queue.
    /// The [`SlateSlug`] grammar (`[a-z0-9_-]{1,64}`) is what keeps a
    /// request-supplied project name from ever reaching a path join as
    /// anything but a flat file name.
    pub fn term_prompts_file(&self, slug: &SlateSlug) -> PathBuf {
        self.term_prompts_dir()
            .join(format!("{}.json", slug.as_str()))
    }

    /// `<state>/term-commands.json` — the kbt2 CMDSTORE command-catalogue
    /// overlay (`kb-term-commands/1`): ONE daemon-wide file, outside every
    /// kb's state dir and source root, so `kb reset` and the indexer never
    /// touch it.
    pub fn term_commands_file(&self) -> PathBuf {
        self.state.join("term-commands.json")
    }

    /// `<state>/term-launches.json` — the operator's saved terminal launches
    /// (`kb-term-launches/1`, `/2` while one has a timer): ONE daemon-wide file
    /// beside the command overlay, for the same reasons.
    pub fn term_launches_file(&self) -> PathBuf {
        self.state.join("term-launches.json")
    }

    /// `<state>/term-go-on.json` — the terminals that go on by themselves after a
    /// turn that failed, and what each waits for (`kb-term-go-on/1`).
    pub fn term_go_on_file(&self) -> PathBuf {
        self.state.join("term-go-on.json")
    }

    /// `<state>/term-merges.json` — the merges the operator waits for
    /// (`kb-term-merges/1`).
    pub fn term_merges_file(&self) -> PathBuf {
        self.state.join("term-merges.json")
    }

    /// `<state>/term-looked.json` — when each session was last looked at, on
    /// any device (`kb-term-looked/1`).
    pub fn term_looked_file(&self) -> PathBuf {
        self.state.join("term-looked.json")
    }

    /// `<state>/term-rules.json` — the operator's rules for new terminal
    /// sessions, everywhere and per project (`kb-term-rules/1`).
    pub fn term_rules_file(&self) -> PathBuf {
        self.state.join("term-rules.json")
    }

    /// `<state>/ideas.json` — the ideas for each project, and which were started
    /// (`kb-ideas/2`, `/3` while their line has hours).
    pub fn ideas_file(&self) -> PathBuf {
        self.state.join("ideas.json")
    }

    /// `<state>/term-order.json` — the operator's own order of the terminals, and
    /// which of them go on from one another (`kb-term-order/1`).
    pub fn term_order_file(&self) -> PathBuf {
        self.state.join("term-order.json")
    }

    /// `<state>/groups.json` — the named groups of terminals, and which session or
    /// terminal stands in which (`kb-groups/1`).
    pub fn groups_file(&self) -> PathBuf {
        self.state.join("groups.json")
    }

    /// `<state>/session-links.jsonl` — which session was opened from which, by
    /// whom and when: one line for each step of an act (`kb-session-link/1`).
    pub fn session_links_file(&self) -> PathBuf {
        self.state.join("session-links.jsonl")
    }

    /// `<state>/session-names.json` — the names a person gave to sessions
    /// (`kb-session-names/1`).
    pub fn session_names_file(&self) -> PathBuf {
        self.state.join("session-names.json")
    }

    /// `<state>/ebooks.json` — the books sent to Folio, which of them are kept
    /// up to date, and which comment came from which note (`kb-ebooks/1`).
    pub fn ebooks_file(&self) -> PathBuf {
        self.state.join("ebooks.json")
    }

    /// `<state>/term-push.json` — the devices that get push messages from the
    /// terminals, with the key that signs them (`kb-term-push/1`). A secret:
    /// never packed into a backup.
    pub fn term_push_file(&self) -> PathBuf {
        self.state.join("term-push.json")
    }

    /// `<state>/dispatch/` — the `kb-dispatch/1` ledger directory (kbt2
    /// DISP11): one daemon-wide ledger plus its rotated archives, outside
    /// every kb's state dir and source root, so `kb reset` and the indexer
    /// never touch it.
    pub fn dispatch_dir(&self) -> PathBuf {
        self.state.join("dispatch")
    }

    /// `<state>/term-pauses/` — the `kb-term-pauses/1` ledger directory
    /// (BPH-S2): one daemon-wide ledger of pause, resume, keep and ended
    /// facts for terminals, outside every kb's state dir and source root.
    pub fn term_pauses_dir(&self) -> PathBuf {
        self.state.join("term-pauses")
    }

    /// `<state>/term-pauses/ledger.jsonl` — the current generation.
    pub fn term_pauses_ledger_file(&self) -> PathBuf {
        self.term_pauses_dir().join("ledger.jsonl")
    }

    /// `<state>/term-pauses/ledger.<gen>.jsonl` — a rotated generation.
    pub fn term_pauses_archive_file(&self, generation: u32) -> PathBuf {
        self.term_pauses_dir()
            .join(format!("ledger.{generation}.jsonl"))
    }

    /// `<state>/term-open.json` — the terminals that run on this machine now
    /// (`kb-term-open/1`), read once after a restart of it.
    pub fn term_open_file(&self) -> PathBuf {
        self.state.join("term-open.json")
    }

    /// `<state>/term-restart.json` — the terminals the last restart of this
    /// machine closed and how far they were opened again (`kb-term-restart/1`).
    pub fn term_restart_file(&self) -> PathBuf {
        self.state.join("term-restart.json")
    }

    /// `<state>/guest/` — the guest tier's daemon-wide state (GCONF): the
    /// acts ledger (`acts.jsonl` plus rotated archives) and the drop store.
    /// A persistent state member: packed into backups.
    pub fn guest_dir(&self) -> PathBuf {
        self.state.join("guest")
    }

    /// `<state>/guest/` holds `acts.jsonl` directly; this is the directory
    /// the acts ledger opens.
    pub fn guest_acts_dir(&self) -> PathBuf {
        self.guest_dir()
    }

    /// `<state>/guest/drops/` — one `<id>.json` meta + `<id>.md` body per
    /// drop. Inert: never indexed.
    pub fn guest_drops_dir(&self) -> PathBuf {
        self.guest_dir().join("drops")
    }

    /// `<state>/guest-access/` — the guest access log. A TOP-LEVEL entry on
    /// purpose, not under `guest/`: the state registry and the backup skip
    /// probe work per top-level entry, and this log must be neither packed
    /// nor a reason to take a backup.
    pub fn guest_access_dir(&self) -> PathBuf {
        self.state.join("guest-access")
    }

    /// `<state>/usage-counts/`: requests per route, one file per UTC day.
    pub fn usage_counts_dir(&self) -> PathBuf {
        self.state.join("usage-counts")
    }

    /// `<state>/guest-tokens/` — the default guest token directory
    /// (`[guest] tokens_dir` overrides it). Like the reader's token
    /// directory it is not a registered state member.
    pub fn guest_tokens_dir(&self) -> PathBuf {
        self.state.join("guest-tokens")
    }

    /// `<state>/dispatch/ledger.jsonl` — the current generation of the
    /// dispatch ledger.
    pub fn dispatch_ledger_file(&self) -> PathBuf {
        self.dispatch_dir().join("ledger.jsonl")
    }

    /// `<state>/dispatch/ledger.<gen>.jsonl` — a rotated generation.
    pub fn dispatch_archive_file(&self, generation: u32) -> PathBuf {
        self.dispatch_dir()
            .join(format!("ledger.{generation}.jsonl"))
    }

    /// `<state>/tombstone-era.json` — MI-W2.4c EPOCH HONESTY marker.
    /// Written ONCE, the first time this daemon process observes it's
    /// absent (`kb_server::state::ensure_tombstone_era`, called at
    /// `KbHandles::new` — every boot, idempotent), holding the unix
    /// timestamp this specific daemon started being able to honestly
    /// tombstone a delete (MI-W2.3's soft forget) instead of destroying it
    /// with no trace. `kb memory log` / `kb diff --between` compare a
    /// requested window's start against this marker and print an explicit
    /// caveat when it predates it — pre-marker deletions are genuinely
    /// unrecoverable and undetectable, so silence would UNDER-report a
    /// real gap rather than admit the daemon can't see that far back.
    pub fn tombstone_era_file(&self) -> PathBuf {
        self.state.join("tombstone-era.json")
    }

    /// `<state>/state-instance` — a random per-state-dir instance marker
    /// (32 lowercase hex chars, no paths, not derivable from anything).
    /// The daemon writes it once at boot ([`KbPaths::ensure_state_instance`])
    /// and serves it on `GET /api/identity` as `state_instance`, so a CLI
    /// can tell POSITIVELY whether the state dir it can read is the one the
    /// daemon it reached is using (`kb doctor --hooks`'s `backup-age`). It is
    /// `Regenerable`: never packed into a backup, so a restored copy of a
    /// state dir mints its own marker instead of impersonating the original.
    pub fn state_instance_file(&self) -> PathBuf {
        self.state.join("state-instance")
    }

    /// The marker in `<state>/state-instance`, if present and well-formed
    /// (exactly 32 lowercase hex digits after trimming whitespace). Never
    /// creates anything: the CLI side only ever reads.
    pub fn read_state_instance(&self) -> Option<String> {
        let raw = std::fs::read_to_string(self.state_instance_file()).ok()?;
        let id = raw.trim();
        (id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .then(|| id.to_string())
    }

    /// Read-or-create the marker (daemon boot, idempotent). A create race
    /// between two processes is settled by `create_new`: the loser re-reads
    /// the winner's value. `None` when the state dir is unwritable and no
    /// valid marker exists: the daemon then serves no marker, which a CLI
    /// reads as "not verified", never as a mismatch.
    pub fn ensure_state_instance(&self) -> Option<String> {
        use std::io::Write;
        if let Some(id) = self.read_state_instance() {
            return Some(id);
        }
        let mut buf = [0u8; 16];
        getrandom::fill(&mut buf).ok()?;
        let id = hex::encode(buf);
        let path = self.state_instance_file();
        let _ = std::fs::create_dir_all(&self.state);
        // A corrupt leftover is replaced (it can never match a daemon's
        // served value anyway); a valid one was returned above.
        let _ = std::fs::remove_file(&path);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => f.write_all(id.as_bytes()).ok().map(|()| id),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => self.read_state_instance(),
            Err(_) => None,
        }
    }

    /// `<state>/slates/<slug>/` — SL1/D2: the slate store is DAEMON-WIDE
    /// and keyed on the project SLUG, not on a corpus. A project maps to
    /// several kbs and not every project has one, so a per-kb home would
    /// be the wrong join; sqlite would drag in schema-epoch and
    /// refuse-boot coupling (#2's `kb-sibling/1`) for no coordination
    /// gain. One directory per slug, always — `rotate` archives inside it
    /// rather than minting a `<slug>@2` the slug grammar refuses.
    pub fn slate_dir(&self, slug: &SlateSlug) -> PathBuf {
        self.state.join("slates").join(slug.as_str())
    }

    /// `<state>/slates/<slug>/ledger.jsonl` — the append-only truth.
    /// JSONL rather than one JSON per entry because ORDERING is the
    /// semantics here (cursors, deltas, supersede chains).
    pub fn slate_ledger_file(&self, slug: &SlateSlug) -> PathBuf {
        self.slate_dir(slug).join("ledger.jsonl")
    }

    /// `<state>/slates/<slug>/meta.json` — `kb-slate/1` schema, slug,
    /// created/closed, `head_seq` (the revision token, not an
    /// mtime-dependent sha), generation and `rotated_from`.
    pub fn slate_meta_file(&self, slug: &SlateSlug) -> PathBuf {
        self.slate_dir(slug).join("meta.json")
    }

    /// `<state>/slates/<slug>/ledger.<gen>.jsonl` — what `rotate` moves
    /// the current ledger to before starting a fresh one at
    /// `generation + 1`. Archives are for distill and for the search on
    /// boards (`slate::find`, which skips carried copies); `history` and `--all`
    /// read the CURRENT generation only.
    pub fn slate_archive_file(&self, slug: &SlateSlug, generation: u32) -> PathBuf {
        self.slate_dir(slug)
            .join(format!("ledger.{generation}.jsonl"))
    }

    /// `<state>/kb-daemon.pid`: `kb daemon` holds an exclusive `flock` on
    /// it for its whole process lifetime and records its pid in it. The
    /// lock is the liveness truth; the content is the hint `kb daemon
    /// stop` signals. Not unlinked by a lock-holding daemon (only the
    /// flock-less fallback removes it on clean exit).
    ///
    /// Located in `state` (not `runs`) so it sits alongside the lance
    /// dataset + sqlite.
    pub fn daemon_pid_file(&self) -> PathBuf {
        self.state.join("kb-daemon.pid")
    }

    /// The classified list of everything the daemon keeps under `<state>/`
    /// for `kb` (v0.44 B1, the persistent-state registry).
    ///
    /// ONE source for every consumer that must agree on "what is state":
    /// the tarball writer ([`crate::storage::backup::write_kb_export`]),
    /// the scheduled-backup skip probe, and `kb restore`'s extraction
    /// order all iterate this list instead of keeping their own. Before it
    /// existed the writers and the probe each hand-listed four families,
    /// and `.attachments/` and `.proposals/` were in none of them.
    ///
    /// A new sidecar belongs here the day it is written. The completeness
    /// test in `storage::backup` writes through the real path helpers and
    /// fails on any entry under a kb's state dir this list does not
    /// classify.
    pub fn state_members(&self, kb: &KbName) -> Vec<StateMember> {
        use Snapshot::{Copy, CopyValidated, VacuumInto};
        use StateClass::{Persistent, Regenerable};
        use StateScope::{Daemon, PerKb};
        let member = |name, path, scope, class| StateMember {
            name,
            path,
            scope,
            class,
        };
        vec![
            member(
                "index.db",
                self.kb_sqlite(kb),
                PerKb,
                Persistent(VacuumInto),
            ),
            member("lance", self.kb_lance(kb), PerKb, Persistent(CopyValidated)),
            member(".review", self.kb_review_dir(kb), PerKb, Persistent(Copy)),
            member(
                ".attachments",
                self.kb_state(kb).join(".attachments"),
                PerKb,
                Persistent(Copy),
            ),
            member(
                ".proposals",
                self.kb_proposals_dir(kb),
                PerKb,
                Persistent(Copy),
            ),
            // Not packed: it is made from the captures, and its words are theirs.
            member(SAID_FILE, self.kb_said_file(kb), PerKb, Regenerable),
            // Not packed: `kb restore` always sets it, and the first reconcile
            // pass that misses no file clears it.
            member(
                DELETES_HELD_FILE,
                self.kb_deletes_held_file(kb),
                PerKb,
                Regenerable,
            ),
            member(
                "slates",
                self.state.join("slates"),
                Daemon,
                Persistent(Copy),
            ),
            member(
                "term-prompts",
                self.term_prompts_dir(),
                Daemon,
                Persistent(Copy),
            ),
            member(
                "term-commands.json",
                self.term_commands_file(),
                Daemon,
                Persistent(Copy),
            ),
            member(
                "term-launches.json",
                self.term_launches_file(),
                Daemon,
                Persistent(Copy),
            ),
            member(
                "term-looked.json",
                self.term_looked_file(),
                Daemon,
                Persistent(Copy),
            ),
            member(
                "term-rules.json",
                self.term_rules_file(),
                Daemon,
                Persistent(Copy),
            ),
            member("ideas.json", self.ideas_file(), Daemon, Persistent(Copy)),
            member("groups.json", self.groups_file(), Daemon, Persistent(Copy)),
            member(
                "term-order.json",
                self.term_order_file(),
                Daemon,
                Persistent(Copy),
            ),
            member(
                "session-links.jsonl",
                self.session_links_file(),
                Daemon,
                Persistent(Copy),
            ),
            member(
                "session-names.json",
                self.session_names_file(),
                Daemon,
                Persistent(Copy),
            ),
            member("ebooks.json", self.ebooks_file(), Daemon, Persistent(Copy)),
            // Not packed: whoever has it can send notifications to the
            // operator's devices. After a restore a device registers again.
            member("term-push.json", self.term_push_file(), Daemon, Regenerable),
            member("dispatch", self.dispatch_dir(), Daemon, Persistent(Copy)),
            member(
                "term-pauses",
                self.term_pauses_dir(),
                Daemon,
                Persistent(Copy),
            ),
            // Not packed, both: they say what runs on this machine at this moment,
            // and what its last restart closed.
            member("term-open.json", self.term_open_file(), Daemon, Regenerable),
            member(
                "term-restart.json",
                self.term_restart_file(),
                Daemon,
                Regenerable,
            ),
            // Not packed, for the same reason.
            member(
                "term-go-on.json",
                self.term_go_on_file(),
                Daemon,
                Regenerable,
            ),
            member(
                "term-merges.json",
                self.term_merges_file(),
                Daemon,
                Regenerable,
            ),
            member("guest", self.guest_dir(), Daemon, Persistent(Copy)),
            // The access log: an operational audit window. Kept across
            // restarts (nothing deletes it), never packed, never an input of
            // the scheduled-backup skip probe (only persistent members are).
            member("guest-access", self.guest_access_dir(), Daemon, Regenerable),
            // Not packed, for the same reason: it changes whenever the daemon is
            // used, so as a persistent member it would make every scheduled
            // backup due.
            member("usage-counts", self.usage_counts_dir(), Daemon, Regenerable),
            member(
                "saved-queries.json",
                self.saved_queries_file(),
                Daemon,
                Persistent(Copy),
            ),
            member(
                "memory-policy.json",
                self.memory_policy_file(),
                Daemon,
                Persistent(Copy),
            ),
            member(
                "tombstone-era.json",
                self.tombstone_era_file(),
                Daemon,
                Persistent(Copy),
            ),
            member(
                "query-embed-cache.json",
                self.embed_cache_file(),
                Daemon,
                Regenerable,
            ),
            member(
                "state-instance",
                self.state_instance_file(),
                Daemon,
                Regenerable,
            ),
            member(
                "kb-daemon.pid",
                self.daemon_pid_file(),
                Daemon,
                StateClass::Runtime,
            ),
        ]
    }

    /// Create every directory listed (state, log, runs, quarantine, exports,
    /// config, cache). Idempotent. Called by the daemon at startup.
    ///
    /// The state tree holds comments, transcripts text and backups, so what
    /// this creates of it is `0700`; a directory that exists keeps its mode.
    pub fn ensure_dirs(&self) -> Result<()> {
        for dir in [
            &self.state,
            &self.log,
            &self.runs,
            &self.quarantine,
            &self.exports,
        ] {
            crate::fsx::create_private_dir_all(dir)?;
        }
        for dir in [&self.config, &self.cache] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

/// Full path of a doc relative to the kb source root, forward-slash
/// separated (e.g. `"changelog/daily/2026-05-13.html"`). Returns `""`
/// when the path doesn't sit under `source_root`.
///
/// This is the canonical identity input for `ArtifactId::from_path`:
/// hashing the source-relative path keeps an artifact's id stable
/// across content edits (and across kb relocation), unlike a content
/// hash.
///
/// Both sides are canonicalised before stripping when possible — the
/// indexer's `Doc.path` is the path the watcher emitted, which on
/// some platforms surfaces symlink-resolved forms, while
/// `KbContext.source_path` may still be the user's pre-canonical form.
/// On canonicalise failure (e.g., the source file got deleted after
/// indexing) we fall back to raw-prefix matching.
pub fn doc_rel_path(absolute_path: &str, source_root: &Path) -> String {
    let path = Path::new(absolute_path);
    doc_rel_path_resolved(path, path.canonicalize().ok().as_deref(), source_root)
}

/// [`doc_rel_path`] for a caller that tries one path against many roots: the
/// canonical form of `path` (`None` when it has none) is computed once.
pub fn doc_rel_path_resolved(path: &Path, canon_path: Option<&Path>, source_root: &Path) -> String {
    let canon_root = cached_canonical_root(source_root);
    let (root, p) = match (canon_root.as_ref(), canon_path) {
        (Some(r), Some(p)) => (r.as_path(), p),
        _ => (source_root, path),
    };
    match p.strip_prefix(root) {
        // Normalise Windows-style separators if they ever appear (kb targets
        // Linux/WSL2, where paths are forward-slash; defensive).
        Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
        Err(_) => String::new(),
    }
}

/// Source-relative form of an ALREADY-CANONICAL absolute path — the zero-
/// syscall fast path for stored `Doc.path` values, which `index_file`
/// writes canonical (invariant #27). Callers pass a once-canonicalised
/// root ([`canonical_abs`]); the strip is then pure string work, so loops
/// over the whole corpus (the wikilink candidate build) don't pay two
/// `canonicalize` syscalls per row like [`doc_rel_path`] does.
///
/// Falls back to stripping against the raw `canonical_root` argument
/// verbatim — identical to [`doc_rel_path`]'s failure path — so a root
/// whose canonicalise failed (deleted mid-run) degrades the same way.
pub fn doc_rel_path_from_canonical(canonical_path: &str, canonical_root: &Path) -> String {
    match Path::new(canonical_path).strip_prefix(canonical_root) {
        Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
        Err(_) => String::new(),
    }
}

/// Per-process memo of `source_root.canonicalize()`. A kb's source root is
/// constant for the daemon's life (`run_with_ingest` resolves it once at
/// startup; reconcile re-canonicalises once per pass), yet `doc_rel_path`
/// used to re-canonicalise it on EVERY call — twice per indexed file via
/// `identity_for`, plus once per corpus row in `doc_folder` scans. Roots
/// are few (one per kb), so this is a tiny map consulted instead of a
/// syscall. Failures are NOT cached (a root created after the first probe
/// — watcher racing mkdir — must still resolve on retry). The one
/// behaviour delta: a root whose canonical TARGET is swapped mid-process
/// keeps its first resolution — consistent with the indexer's own
/// resolve-once-at-startup contract.
fn cached_canonical_root(source_root: &Path) -> Option<PathBuf> {
    static ROOTS: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<PathBuf, PathBuf>>,
    > = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut map = ROOTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = map.get(source_root) {
        return Some(hit.clone());
    }
    let canon = source_root.canonicalize().ok()?;
    map.insert(source_root.to_path_buf(), canon.clone());
    Some(canon)
}

/// Canonicalise an absolute path, falling back to the input unchanged when
/// the filesystem can't resolve it (file just deleted, permission error,
/// non-existent). Stored `Doc.path` values and reconcile's walk root go
/// through this so a symlinked source root — WSL/bind mounts —
/// doesn't produce raw-vs-canonical mismatches in
/// the reconcile delete pass or `get_by_source_path`. Artifact IDs are
/// unaffected: they derive from the source-relative path via
/// [`doc_rel_path`], which canonicalises both sides.
pub fn canonical_abs(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// The canonical form of an EXISTING `path`, when it lies inside
/// `source_root` once every symbolic link is followed. `Ok(None)` means the
/// path exists but leads out of the corpus; `Err` means it does not resolve
/// (deleted, unreadable).
pub fn canonical_in_root(path: &Path, source_root: &Path) -> std::io::Result<Option<PathBuf>> {
    let canon = path.canonicalize()?;
    Ok(match cached_canonical_root(source_root) {
        Some(root) if canon.starts_with(&root) => Some(canon),
        _ => None,
    })
}

/// Where `path` really lands, for a file about to be created, replaced or
/// removed: the deepest component that exists is canonicalised, the missing
/// rest is appended, and the result must lie inside `source_root`. The target
/// itself need not exist.
///
/// Refuses (`BadRequest`) a `..` component, a path that leads out of the
/// corpus, and a dangling link (nothing can say where a write through it
/// would land). A corpus folder that does not exist yet holds no links, so a
/// path under it is returned as given.
pub fn resolve_in_root(source_root: &Path, path: &Path) -> Result<PathBuf> {
    let escapes = || {
        let shown = path.strip_prefix(source_root).unwrap_or(path);
        Error::BadRequest(format!(
            "path does not resolve inside the corpus folder: {}",
            shown.display()
        ))
    };
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(escapes());
    }
    let root = match source_root.canonicalize() {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && path.starts_with(source_root) => {
            return Ok(path.to_path_buf());
        }
        Err(e) => return Err(e.into()),
    };
    let mut existing = path;
    let mut missing = Vec::new();
    while existing.symlink_metadata().is_err() {
        let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else {
            return Err(escapes());
        };
        missing.push(name);
        existing = parent;
    }
    let mut resolved = existing.canonicalize().map_err(|_| escapes())?;
    if !resolved.starts_with(&root) {
        return Err(escapes());
    }
    resolved.extend(missing.into_iter().rev());
    Ok(resolved)
}

/// Derive a doc's folder (its parent directory relative to the kb's
/// source root) from the absolute path stored on the row.
///
/// Returns:
/// - `""` for docs sitting directly under the kb source root
/// - `"changelog/daily"` for `<root>/changelog/daily/2026-05-13.html`
/// - `""` when the path doesn't start with `source_root` (defensive
///   fallback; callers may render this as "(root)" or hide it)
pub fn doc_folder(absolute_path: &str, source_root: &Path) -> String {
    // `rsplit_once('/')` of "foo.html" is None; of "a/b/foo.html" is
    // `("a/b", "foo.html")`.
    match doc_rel_path(absolute_path, source_root).rsplit_once('/') {
        Some((parent, _)) => parent.to_string(),
        None => String::new(),
    }
}

/// File name of [`KbPaths::kb_deletes_held_file`].
pub const DELETES_HELD_FILE: &str = ".deletes-held";

/// The name of [`KbPaths::kb_said_file`].
pub const SAID_FILE: &str = "said.db";

/// Whose state a [`StateMember`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateScope {
    /// Lives under `<state>/<kb>/` and is replaced by a per-kb restore.
    PerKb,
    /// Lives directly under `<state>/` and keys on the daemon (or a
    /// project), not a kb. A per-kb restore must never overwrite it.
    Daemon,
}

/// How a persistent member is captured into a backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Snapshot {
    /// Transactionally consistent sqlite copy (`VACUUM INTO`).
    VacuumInto,
    /// Directory copy, then reopened to validate (lance).
    CopyValidated,
    /// Plain copy. Every writer of these is atomic-rename or append-only.
    Copy,
}

/// What losing a [`StateMember`] costs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateClass {
    /// Operator data that cannot be rebuilt. Must be backed up.
    Persistent(Snapshot),
    /// Rebuilt by the daemon on demand, or an operational log that cannot be
    /// rebuilt but is deliberately not backed up (the guest access log).
    Regenerable,
    /// Process bookkeeping. Deliberately not backed up.
    Runtime,
}

/// One entry of [`KbPaths::state_members`].
#[derive(Debug, Clone)]
pub struct StateMember {
    /// Entry name relative to its scope's root (`<state>/<kb>/` for
    /// [`StateScope::PerKb`], `<state>/` for [`StateScope::Daemon`]).
    pub name: &'static str,
    pub path: PathBuf,
    pub scope: StateScope,
    pub class: StateClass,
}

impl StateMember {
    pub fn is_persistent(&self) -> bool {
        matches!(self.class, StateClass::Persistent(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reserved list is hand-written, so pin it to what [`KbPaths`]
    /// really puts under `<state>/`: a new daemon-wide directory whose name a
    /// kb could take must be added to it.
    #[test]
    fn reserved_kb_names_cover_every_daemon_entry_a_kb_could_be_named_after() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke");
        let mut entries = vec![
            paths.log.clone(),
            paths.runs.clone(),
            paths.quarantine.clone(),
            paths.exports.clone(),
            paths.guest_tokens_dir(),
        ];
        entries.extend(
            paths
                .state_members(&KbName::new("k").unwrap())
                .into_iter()
                .filter(|m| m.scope == StateScope::Daemon)
                .map(|m| m.path),
        );
        for entry in entries {
            assert_eq!(entry.parent(), Some(paths.state.as_path()), "{entry:?}");
            let name = entry.file_name().unwrap().to_str().unwrap();
            if let Ok(kb) = KbName::new(name) {
                assert!(is_reserved_kb_name(&kb), "{name} is not reserved");
            }
        }
        for name in RESERVED_KB_NAMES {
            assert!(KbName::new(*name).is_ok(), "{name} needs no reservation");
        }
        assert!(!is_reserved_kb_name(&KbName::new("notes").unwrap()));
    }

    #[cfg(unix)]
    #[test]
    fn canonical_in_root_tells_inside_outside_and_missing_apart() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("corpus");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("in.md"), "x").unwrap();
        let outside = tmp.path().join("out.md");
        std::fs::write(&outside, "y").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link.md")).unwrap();

        assert_eq!(
            canonical_in_root(&root.join("in.md"), &root).unwrap(),
            Some(root.canonicalize().unwrap().join("in.md"))
        );
        assert_eq!(canonical_in_root(&outside, &root).unwrap(), None);
        assert_eq!(
            canonical_in_root(&root.join("link.md"), &root).unwrap(),
            None
        );
        assert!(canonical_in_root(&root.join("gone.md"), &root).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn resolve_in_root_follows_links_and_refuses_what_leaves_the_corpus() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("corpus");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(root.join("real")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        symlink(&outside, root.join("out")).unwrap();
        symlink(root.join("real"), root.join("alias")).unwrap();
        symlink(tmp.path().join("nowhere"), root.join("dangling")).unwrap();
        let canon = root.canonicalize().unwrap();

        // Missing parents are fine; an in-corpus link resolves to its target.
        assert_eq!(
            resolve_in_root(&root, &root.join("new/deep/a.md")).unwrap(),
            canon.join("new/deep/a.md")
        );
        assert_eq!(
            resolve_in_root(&root, &root.join("alias/a.md")).unwrap(),
            canon.join("real/a.md")
        );
        for bad in [
            "out/a.md",
            "out",
            "dangling/a.md",
            "../a.md",
            "new/../../a.md",
        ] {
            assert!(
                matches!(
                    resolve_in_root(&root, &root.join(bad)),
                    Err(Error::BadRequest(_))
                ),
                "{bad}"
            );
        }
        assert!(resolve_in_root(&root, &outside.join("a.md")).is_err());

        // A corpus folder that is not there yet.
        let absent = tmp.path().join("absent");
        assert_eq!(
            resolve_in_root(&absent, &absent.join("capture/a.md")).unwrap(),
            absent.join("capture/a.md")
        );
        assert!(resolve_in_root(&absent, &outside.join("a.md")).is_err());
    }

    /// The instance marker is minted once, is 32 lowercase hex, survives
    /// re-reads, differs between two state dirs and is never trusted when
    /// malformed (a corrupt file is replaced, not echoed).
    #[test]
    fn state_instance_is_minted_once_well_formed_and_per_state_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let a = KbPaths::rooted_at(tmp.path(), "a");
        let b = KbPaths::rooted_at(tmp.path(), "b");
        assert_eq!(a.read_state_instance(), None, "reading never creates");
        assert!(!a.state_instance_file().exists());

        let first = a.ensure_state_instance().expect("minted");
        assert_eq!(first.len(), 32);
        assert!(first
            .bytes()
            .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')));
        assert_eq!(a.ensure_state_instance().as_deref(), Some(first.as_str()));
        assert_eq!(a.read_state_instance().as_deref(), Some(first.as_str()));
        assert_ne!(b.ensure_state_instance().unwrap(), first);

        for bad in [
            "",
            "short",
            "ZZZZ456789abcdef0123456789abcdef",
            "0123456789ABCDEF0123456789ABCDEF",
        ] {
            std::fs::write(a.state_instance_file(), bad).unwrap();
            assert_eq!(a.read_state_instance(), None, "{bad:?} is not a marker");
            let healed = a.ensure_state_instance().expect("replaced");
            assert_ne!(healed, bad);
            assert_eq!(a.read_state_instance().as_deref(), Some(healed.as_str()));
        }
    }

    #[test]
    fn rooted_at_composes_paths_correctly() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke");
        assert_eq!(paths.daemon_name, "smoke");
        assert_eq!(paths.state, tmp.path().join("state").join("smoke"));
        assert_eq!(paths.log, paths.state.join("log"));
        assert_eq!(paths.runs, paths.state.join("runs"));
        assert_eq!(paths.quarantine, paths.state.join("quarantine"));
        assert_eq!(paths.exports, paths.state.join("exports"));
    }

    #[test]
    fn kb_paths_join_correctly() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke");
        let kb = KbName::new("canon").unwrap();
        assert_eq!(paths.kb_state(&kb), tmp.path().join("state/smoke/canon"));
        assert_eq!(
            paths.kb_lance(&kb),
            tmp.path().join("state/smoke/canon/lance")
        );
        assert_eq!(
            paths.kb_sqlite(&kb),
            tmp.path().join("state/smoke/canon/index.db")
        );
        assert_eq!(
            paths.kb_review_dir(&kb),
            tmp.path().join("state/smoke/canon/.review")
        );
        assert_eq!(
            paths.kb_review_file(&kb, "abc123def456"),
            tmp.path()
                .join("state/smoke/canon/.review/abc123def456.json")
        );
        assert_eq!(
            paths.kb_attachment_dir(&kb, "abc123def456"),
            tmp.path()
                .join("state/smoke/canon/.attachments/abc123def456")
        );
        assert_eq!(
            paths.kb_attachment_blob(&kb, "abc123def456", "a_deadbeef0001"),
            tmp.path()
                .join("state/smoke/canon/.attachments/abc123def456/a_deadbeef0001")
        );
        assert_eq!(
            paths.kb_proposals_dir(&kb),
            tmp.path().join("state/smoke/canon/.proposals")
        );
        assert_eq!(
            paths.kb_proposal_file(&kb, "p_abc123def456"),
            tmp.path()
                .join("state/smoke/canon/.proposals/p_abc123def456.json")
        );
        let slug = SlateSlug::new("kb").unwrap();
        assert_eq!(
            paths.slate_dir(&slug),
            tmp.path().join("state/smoke/slates/kb")
        );
        assert_eq!(
            paths.slate_ledger_file(&slug),
            tmp.path().join("state/smoke/slates/kb/ledger.jsonl")
        );
        assert_eq!(
            paths.slate_meta_file(&slug),
            tmp.path().join("state/smoke/slates/kb/meta.json")
        );
        assert_eq!(
            paths.slate_archive_file(&slug, 2),
            tmp.path().join("state/smoke/slates/kb/ledger.2.jsonl")
        );
        assert_eq!(
            paths.kb_attachment_manifest(&kb, "abc123def456"),
            tmp.path()
                .join("state/smoke/canon/.attachments/abc123def456/_manifest.json")
        );
    }

    /// kbt2 PQSTORE — the prompt-queue dir is a daemon-scope persistent
    /// member (so backup packs it), sits under `<state>/` but outside every
    /// kb's own state dir (so `kb reset`, which only removes entries of
    /// `<state>/<kb>/`, leaves it alone, exactly like `slates/`), and a
    /// project file is a flat `<slug>.json` inside it.
    #[test]
    fn term_prompts_member_is_daemon_persistent_and_outside_every_kb_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke");
        let kb = KbName::new("canon").unwrap();
        let slug = SlateSlug::new("proj").unwrap();
        assert_eq!(
            paths.term_prompts_dir(),
            tmp.path().join("state/smoke/term-prompts")
        );
        assert_eq!(
            paths.term_prompts_file(&slug),
            tmp.path().join("state/smoke/term-prompts/proj.json")
        );
        let members = paths.state_members(&kb);
        let m = members
            .iter()
            .find(|m| m.name == "term-prompts")
            .expect("term-prompts must be registered");
        assert_eq!(m.scope, StateScope::Daemon);
        assert!(m.is_persistent());
        assert_eq!(m.path, paths.term_prompts_dir());
        // `kb reset` removes only lance, index.db(+wal/shm) and `.review`
        // of ONE kb; none of those can contain the prompt queue.
        assert!(!paths.term_prompts_dir().starts_with(paths.kb_state(&kb)));
        // Nor does it sit under a kb source root (the indexer cannot see it).
        assert!(!paths
            .term_prompts_dir()
            .starts_with(tmp.path().join("corpus")));
    }

    /// kbt2 CMDSTORE: the command overlay is ONE daemon-wide file in the
    /// state dir, registered like `term-prompts`, outside every kb dir.
    #[test]
    fn term_commands_member_is_daemon_persistent_and_outside_every_kb_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke");
        let kb = KbName::new("canon").unwrap();
        assert_eq!(
            paths.term_commands_file(),
            tmp.path().join("state/smoke/term-commands.json")
        );
        let members = paths.state_members(&kb);
        let m = members
            .iter()
            .find(|m| m.name == "term-commands.json")
            .expect("term-commands.json must be registered");
        assert_eq!(m.scope, StateScope::Daemon);
        assert!(m.is_persistent());
        assert_eq!(m.path, paths.term_commands_file());
        assert!(!paths.term_commands_file().starts_with(paths.kb_state(&kb)));
        assert!(!paths
            .term_commands_file()
            .starts_with(tmp.path().join("corpus")));
    }

    /// The given names are ONE daemon-wide file in the state dir, outside every
    /// kb dir: `kb reset` and a re-index leave them.
    #[test]
    fn session_names_member_is_daemon_persistent_and_outside_every_kb_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke");
        let kb = KbName::new("canon").unwrap();
        let file = paths.session_names_file();
        assert_eq!(file, tmp.path().join("state/smoke/session-names.json"));
        let members = paths.state_members(&kb);
        let m = members
            .iter()
            .find(|m| m.name == "session-names.json")
            .expect("session-names.json must be registered");
        assert_eq!(m.scope, StateScope::Daemon);
        assert!(m.is_persistent());
        assert_eq!(m.path, file);
        assert!(!file.starts_with(paths.kb_state(&kb)));
    }

    /// The saved launches are ONE daemon-wide file in the state dir,
    /// registered like the command overlay, outside every kb dir.
    #[test]
    fn term_launches_member_is_daemon_persistent_and_outside_every_kb_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke");
        let kb = KbName::new("canon").unwrap();
        assert_eq!(
            paths.term_launches_file(),
            tmp.path().join("state/smoke/term-launches.json")
        );
        let members = paths.state_members(&kb);
        let m = members
            .iter()
            .find(|m| m.name == "term-launches.json")
            .expect("term-launches.json must be registered");
        assert_eq!(m.scope, StateScope::Daemon);
        assert!(m.is_persistent());
        assert_eq!(m.path, paths.term_launches_file());
        assert!(!paths.term_launches_file().starts_with(paths.kb_state(&kb)));
    }

    /// GCONF — `guest` is a persistent daemon member; `guest-access` is a
    /// TOP-LEVEL daemon member that is not persistent (never packed, never a
    /// probe input); the token directory is, like the reader's, unregistered.
    #[test]
    fn guest_state_is_registered_and_the_access_log_is_not_packed() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke");
        let kb = KbName::new("notes").unwrap();
        let members = paths.state_members(&kb);
        let guest = members.iter().find(|m| m.name == "guest").unwrap();
        assert_eq!(guest.scope, StateScope::Daemon);
        assert!(guest.is_persistent());
        assert_eq!(guest.path, paths.guest_dir());
        assert_eq!(paths.guest_acts_dir(), paths.guest_dir());
        assert_eq!(paths.guest_drops_dir(), paths.guest_dir().join("drops"));
        let access = members.iter().find(|m| m.name == "guest-access").unwrap();
        assert_eq!(access.scope, StateScope::Daemon);
        assert!(!access.is_persistent());
        assert_eq!(access.path, paths.guest_access_dir());
        assert_eq!(
            paths.guest_access_dir().parent(),
            Some(paths.state.as_path())
        );
        assert!(!paths.guest_access_dir().starts_with(paths.guest_dir()));
        assert!(members
            .iter()
            .all(|m| m.path != paths.guest_tokens_dir() && m.name != "guest-tokens"));
        assert_eq!(paths.guest_tokens_dir(), paths.state.join("guest-tokens"));
    }

    #[test]
    fn dispatch_member_is_daemon_persistent_and_outside_every_kb_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke");
        let kb = KbName::new("canon").unwrap();
        assert_eq!(
            paths.dispatch_ledger_file(),
            tmp.path().join("state/smoke/dispatch/ledger.jsonl")
        );
        assert_eq!(
            paths.dispatch_archive_file(3),
            tmp.path().join("state/smoke/dispatch/ledger.3.jsonl")
        );
        let members = paths.state_members(&kb);
        let m = members
            .iter()
            .find(|m| m.name == "dispatch")
            .expect("dispatch must be registered");
        assert_eq!(m.scope, StateScope::Daemon);
        assert!(m.is_persistent());
        assert_eq!(m.path, paths.dispatch_dir());
        assert!(!paths.dispatch_dir().starts_with(paths.kb_state(&kb)));
        assert!(!paths.dispatch_dir().starts_with(tmp.path().join("corpus")));
    }

    #[test]
    fn term_pauses_member_is_daemon_persistent_and_outside_every_kb_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke");
        let kb = KbName::new("canon").unwrap();
        assert_eq!(
            paths.term_pauses_ledger_file(),
            tmp.path().join("state/smoke/term-pauses/ledger.jsonl")
        );
        assert_eq!(
            paths.term_pauses_archive_file(2),
            tmp.path().join("state/smoke/term-pauses/ledger.2.jsonl")
        );
        let members = paths.state_members(&kb);
        let m = members
            .iter()
            .find(|m| m.name == "term-pauses")
            .expect("term-pauses must be registered");
        assert_eq!(m.scope, StateScope::Daemon);
        assert!(m.is_persistent());
        assert_eq!(m.path, paths.term_pauses_dir());
        assert!(!paths.term_pauses_dir().starts_with(paths.kb_state(&kb)));
    }

    #[test]
    fn ensure_dirs_creates_everything() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke");
        paths.ensure_dirs().unwrap();
        assert!(paths.state.is_dir());
        assert!(paths.log.is_dir());
        assert!(paths.runs.is_dir());
        assert!(paths.quarantine.is_dir());
        assert!(paths.config.is_dir());
        assert!(paths.cache.is_dir());
        // Idempotent.
        paths.ensure_dirs().unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        for dir in [&paths.state, &paths.exports] {
            let mode = std::fs::metadata(dir).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "{}", dir.display());
        }
    }

    #[test]
    fn empty_daemon_name_is_rejected() {
        assert!(KbPaths::new("").is_err());
    }

    #[test]
    fn token_file_is_under_config_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke");
        assert_eq!(paths.token_file(), tmp.path().join("config").join("token"));
    }

    // --- doc_folder cases --------------------------------------------------

    fn make_tree(root: &Path, rel: &str) -> std::path::PathBuf {
        let full = root.join(rel);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, b"hi").unwrap();
        full
    }

    #[test]
    fn doc_folder_returns_empty_for_root_level_doc() {
        let tmp = tempfile::tempdir().unwrap();
        let p = make_tree(tmp.path(), "INDEX.html");
        assert_eq!(doc_folder(&p.to_string_lossy(), tmp.path()), "");
    }

    #[test]
    fn doc_folder_returns_single_segment_for_one_level_nested() {
        let tmp = tempfile::tempdir().unwrap();
        let p = make_tree(tmp.path(), "ideas/INDEX.html");
        assert_eq!(doc_folder(&p.to_string_lossy(), tmp.path()), "ideas");
    }

    #[test]
    fn doc_folder_returns_full_relative_dir_for_deep_nesting() {
        let tmp = tempfile::tempdir().unwrap();
        let p = make_tree(tmp.path(), "ideas/passwordless-login/02-mechanisms.html");
        assert_eq!(
            doc_folder(&p.to_string_lossy(), tmp.path()),
            "ideas/passwordless-login"
        );
    }

    #[test]
    fn doc_folder_returns_empty_when_path_not_under_source_root() {
        let tmp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let p = make_tree(other.path(), "foo.html");
        assert_eq!(doc_folder(&p.to_string_lossy(), tmp.path()), "");
    }

    #[test]
    fn doc_folder_handles_source_root_with_trailing_slash() {
        let tmp = tempfile::tempdir().unwrap();
        let p = make_tree(tmp.path(), "a/b/c.html");
        // PathBuf::canonicalize normalises the trailing slash, so the
        // helper should still find the right prefix.
        let trailing = format!("{}/", tmp.path().to_string_lossy());
        assert_eq!(
            doc_folder(&p.to_string_lossy(), Path::new(&trailing)),
            "a/b"
        );
    }

    #[test]
    fn doc_rel_path_from_canonical_matches_doc_rel_path_for_stored_paths() {
        // Stored `Doc.path` is canonical (invariant #27); the zero-syscall
        // strip must agree with the canonicalising helper on those inputs.
        let tmp = tempfile::tempdir().unwrap();
        let p = make_tree(tmp.path(), "changelog/daily/2026-05-13.html");
        let canon_root = canonical_abs(tmp.path());
        let stored = canonical_abs(&p).to_string_lossy().to_string();
        assert_eq!(
            doc_rel_path_from_canonical(&stored, &canon_root),
            doc_rel_path(&stored, tmp.path()),
        );
        assert_eq!(
            doc_rel_path_from_canonical(&stored, &canon_root),
            "changelog/daily/2026-05-13.html"
        );
        // Not under the root → "" (same defensive fallback).
        let other = tempfile::tempdir().unwrap();
        let q = make_tree(other.path(), "elsewhere.html");
        let stored_q = canonical_abs(&q).to_string_lossy().to_string();
        assert_eq!(doc_rel_path_from_canonical(&stored_q, &canon_root), "");
    }

    // invariant:27 source-relative-id
    #[cfg(unix)]
    #[test]
    fn doc_rel_path_from_canonical_handles_symlinked_root() {
        // A symlinked source root (WSL/bind-mount shape): the raw
        // root differs from the canonical form the stored paths carry.
        let real = tempfile::tempdir().unwrap();
        let link_holder = tempfile::tempdir().unwrap();
        let link = link_holder.path().join("root-link");
        std::os::unix::fs::symlink(real.path(), &link).unwrap();
        let p = make_tree(real.path(), "notes/deploy.md");
        let stored = canonical_abs(&p).to_string_lossy().to_string();
        let canon_root = canonical_abs(&link);
        assert_eq!(
            doc_rel_path_from_canonical(&stored, &canon_root),
            "notes/deploy.md"
        );
        // And agrees with the full canonicalising path given the raw link.
        assert_eq!(doc_rel_path(&stored, &link), "notes/deploy.md");
    }

    #[test]
    fn doc_folder_does_not_canonicalize_when_path_missing() {
        // Falls back to raw-prefix when canonicalize fails (file gone).
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("changelog").join("daily").join("gone.html");
        assert_eq!(
            doc_folder(&p.to_string_lossy(), tmp.path()),
            "changelog/daily"
        );
    }
}
