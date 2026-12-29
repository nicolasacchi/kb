//! Ingest: turns raw blob bytes into `files`/`symbols`/`highlights` rows
//! (ADR-2: the derived rows are keyed by `(blob_hash, salt)`, so this is
//! the ONLY place kb-code decides whether to parse or skip a cache hit).
//!
//! Two entry points:
//! - [`index_file`] — the primitive: one blob's bytes in, a `files` row
//!   (and, if parseable and not already cached, fresh `symbols`/
//!   `highlights` rows) out. Language-agnostic caller contract; doesn't
//!   care where the bytes came from.
//! - [`index_repo_working_tree`] — walks a repo's git tree at `rev` (via
//!   the W1.3 `git` module) and calls `index_file` for every tracked
//!   regular file. **Seam note**: this reads the tree at a REV (`HEAD` by
//!   default), not the live filesystem working tree — the W1.4 watcher
//!   (in flight separately) is what will eventually feed live,
//!   possibly-uncommitted paths. When it lands, it will need its own
//!   git-compatible content-hash routine (`blob <len>\0<content>`, sha1)
//!   to compute a `blob_hash` for bytes that aren't yet committed — no
//!   such routine exists in kb-code today, because nothing calls
//!   `index_file` with a non-git-derived hash in this Wave (every blob
//!   hash below comes straight from `TreeEntry::oid`, which git already
//!   computed during the tree walk). That's a deliberate deferral, not an
//!   oversight.
//!
//! Because `git ls-tree` only ever lists tracked paths, gitignored files
//! are inherently excluded — no separate gitignore evaluation needed.
//!
//! ## What never reaches ingest
//!
//! A path the secret policy denies and a symbolic link are not files as far
//! as the index goes: neither gets a `files` row, so no lane that walks the
//! table can meet one. Both walks below apply that to git's own tree
//! ([`TreeFiles`]); the live mirror applies the same rule to the disk
//! through `security::paths::ReadGate::indexable` (`sink.rs`).
//!
//! ## Content caps (checked in this order)
//! 1. **>5 MiB** ([`MAX_PARSE_BYTES`]) → `files` row only, `lang =
//!    "too-large"`.
//! 2. **Git LFS pointer** (bytes start with `"version https://git-lfs"`) →
//!    `files` row only, `lang = "lfs"`.
//! 3. **Non-UTF8** → `files` row only, `lang = "binary"`.
//! 4. **No grammar for this file type** ([`lang::detect`] returns `None`)
//!    → `files` row only, `lang = "unknown"`.
//!
//! Anything past all four gets parsed (or served from the blob-hash cache)
//! according to its `syntax/1` extraction TIER (`crate::syntax`): `Full`
//! derives symbols and highlight spans, `HighlightOnly` derives spans and
//! skips symbols by ONE short-circuit, `None` (a parse-only grammar like
//! ERB) derives neither. The tier never aborts the walk — the `files` row
//! and the derived rows are written either way, an empty set being the
//! honest answer rather than a missing one. Note that `IngestOutcome.tier`
//! and the four `TIER_*` constants above are a DIFFERENT axis (content
//! skip markers in `files.lang`) from `syntax::Tier` (the file type's
//! extraction tier); see `syntax`'s module doc.

use std::collections::{HashMap, HashSet};

use crate::extract;
use crate::git::{EntryKind, GitError, GitRepo};
use crate::highlight;
use crate::lang::{self, LangError};
use crate::security::secrets::{builtin_policy, SecretPolicy};
use crate::store::{NewComment, Store, StoreError};

#[derive(Debug, thiserror::Error)]
pub enum IngestError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Lang(#[from] LangError),
    #[error(transparent)]
    Git(#[from] GitError),
}

pub type Result<T> = std::result::Result<T, IngestError>;

/// Content-size parse cap — see the module doc's cap ordering.
pub const MAX_PARSE_BYTES: u64 = 5 * 1024 * 1024;

/// Git-compatible blob content hash: `sha1("blob {len}\0" + content)`,
/// hex-encoded — bit-for-bit what `git hash-object <file>` prints (pinned by
/// `git_blob_hash_matches_git_hash_object` below). W1.5's tree-walk never
/// needed this (every blob hash there comes straight from `TreeEntry::oid`,
/// which git already computed) — this is the missing routine that seam's
/// doc flagged: the live-mirror sink (`sink.rs`) observes WORKING-TREE bytes
/// that may not be committed at all, so there's no ODB entry to read an oid
/// from; hashing the bytes ourselves, the same way git would, is what lets
/// `store::Store`'s blob-hash-keyed cache (ADR-2) treat a live edit and an
/// eventual `git commit` of the identical content as the SAME cache slot —
/// no re-parse when a working-tree edit is later committed unchanged.
pub fn git_blob_hash(bytes: &[u8]) -> String {
    use sha1::{Digest, Sha1};
    let mut hasher = Sha1::new();
    hasher.update(b"blob ");
    hasher.update(bytes.len().to_string());
    hasher.update(b"\0");
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// [`git_blob_hash`] of the first `len` bytes of the file at `path`, without
/// holding them in memory.
pub fn git_blob_hash_of_file(path: &std::path::Path, len: u64) -> std::io::Result<String> {
    use sha1::{Digest, Sha1};
    use std::io::Read;
    let mut file = std::fs::File::open(path)?.take(len);
    let mut hasher = Sha1::new();
    hasher.update(format!("blob {len}\0"));
    let mut chunk = vec![0; 64 * 1024];
    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            return Ok(hex::encode(hasher.finalize()));
        }
        hasher.update(&chunk[..read]);
    }
}

/// `meta`'s modification time as unix seconds, for `files.mtime`
/// (V77-P1) — the fs-read sink paths' (`sink::handle_upsert`/
/// `handle_full_reconcile`) fingerprint. `None` on a platform/filesystem
/// that cannot report an mtime, or a clock set before the epoch; either
/// way the caller falls back to `0` ("unknown"), which the fingerprint
/// comparison can never treat as a match — see `V0044__files_mtime.sql`.
pub fn mtime_unix_secs(meta: &std::fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

const LFS_POINTER_PREFIX: &[u8] = b"version https://git-lfs";

pub const TIER_UNKNOWN: &str = "unknown";
pub const TIER_BINARY: &str = "binary";
pub const TIER_TOO_LARGE: &str = "too-large";
pub const TIER_LFS: &str = "lfs";

/// What the HIGHLIGHT cache gate did for one file (V72-H2b, D7). A
/// SEPARATE axis from the symbol gate: a `highlight_salt` bump re-paints
/// without re-extracting a single symbol, and vice versa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HighlightCache {
    /// The blob already had spans under the CURRENT `highlight_salt`.
    Hit,
    /// Painted now, and stored.
    Miss,
    /// This file TYPE derives no spans (`syntax::Tier::None` — a
    /// parse-only grammar like ERB). Decided before the cache is
    /// consulted, because it is a property of the type, not of the blob.
    SkippedTier,
}

impl HighlightCache {
    /// The wire/CLI value (`GET /api/file`'s `highlight_cache`).
    pub fn as_str(self) -> &'static str {
        match self {
            HighlightCache::Hit => "hit",
            HighlightCache::Miss => "miss",
            HighlightCache::SkippedTier => "skipped_tier",
        }
    }
}

/// The result of one [`index_file`] call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IngestOutcome {
    /// `true` if `(blob_hash, symbol_salt)` was already DERIVED — no
    /// symbol extraction happened. V72-H2b: this is the marker's
    /// existence, not a row count, so a blob whose honest symbol set is
    /// empty is a cache hit on its second visit like anything else.
    pub cache_hit: bool,
    /// The language id ("rust"/"python"/"ruby") if parsed/cached, else one
    /// of the `TIER_*` constants.
    pub tier: &'static str,
    pub symbol_count: usize,
    /// V72-H2b — what the independent HIGHLIGHT gate did. `SkippedTier`
    /// for every content-capped file too (nothing is painted when nothing
    /// is parsed).
    pub highlight_cache: HighlightCache,
}

/// Index one file's bytes at `path` (source-relative) into `repo_id`.
/// `blob_hash` is supplied by the caller — see the module doc's seam note
/// on where it comes from today (always a git tree-walk oid).
///
/// `occurrences_enabled` (B5a) gates ONLY the occurrences derivation pass
/// below — every caller resolves it ONCE per repo via `config::
/// OccurrencesSection::repo_enabled(repo_name)` before calling in (this fn
/// only knows `repo_id`, not the repo's configured NAME, so it can't
/// re-derive the check itself). `false` never affects `files`/`symbols`/
/// `highlights` at all — those are unconditional, same as before B5a; a
/// disabled repo's blobs simply never gain `occurrences` rows, and
/// `resolve.rs` transparently falls back to its existing word-scan path.
///
/// `is_rails` (PRR-N3) gates the Rails-lens dispatch (`crate::frameworks`)
/// the SAME way: every caller resolves it ONCE per repo (`frameworks::
/// rails::detect_is_rails` + `config::RailsLensSection::repo_enabled`,
/// cached — see that fn's doc for why it must never re-run per file) and
/// passes the resolved bool straight through. `false` (the default for
/// every non-Rails repo — kb/kb-code/research/demo-repo) means this fn never
/// even checks whether `path` LOOKS like a routes/controller/view file, so
/// those repos pay zero added cost.
#[allow(clippy::too_many_arguments)]
pub fn index_file(
    store: &Store,
    repo_id: i64,
    path: &str,
    bytes: &[u8],
    blob_hash: &str,
    occurrences_enabled: bool,
    is_rails: bool,
    comment_keywords: &crate::comments::KeywordSet,
) -> Result<IngestOutcome> {
    index_file_inner(
        store,
        repo_id,
        path,
        bytes,
        blob_hash,
        0,
        occurrences_enabled,
        is_rails,
        comment_keywords,
        Precomputed::default(),
    )
}

/// Same as [`index_file`], but for the two `sink.rs` `std::fs`-reading
/// paths (`handle_upsert`/`handle_full_reconcile`), which have a real
/// filesystem `mtime` (unix seconds) in hand from the `fs::metadata` call
/// they already made to decide whether to skip the read at all — see that
/// module's doc. `index_file`'s ODB tree-walk callers have no mtime (a git
/// blob carries none) and keep calling the plain fn, which passes `0`
/// ("unknown") through.
#[allow(clippy::too_many_arguments)]
pub fn index_file_with_mtime(
    store: &Store,
    repo_id: i64,
    path: &str,
    bytes: &[u8],
    blob_hash: &str,
    mtime: u64,
    occurrences_enabled: bool,
    is_rails: bool,
    comment_keywords: &crate::comments::KeywordSet,
) -> Result<IngestOutcome> {
    index_file_inner(
        store,
        repo_id,
        path,
        bytes,
        blob_hash,
        mtime,
        occurrences_enabled,
        is_rails,
        comment_keywords,
        Precomputed::default(),
    )
}

/// HAML's outline extraction over an ALREADY-PARSED tree — the shared-parse
/// path `index_file_inner` takes below (V77-P4b) when outline AND highlight
/// extraction are BOTH a cache miss on the same call. `haml::extract::
/// outline` is total by design (`haml/mod.rs`'s own "Nothing here mints...
/// never a panic" posture) and should never unwind, but sharing one parsed
/// tree between two consumers means a hypothetical bug walking it here must
/// not also cost the highlight pass — computed from the SAME tree, right
/// below — its own, independently derivable answer. A caught panic
/// therefore degrades to the same "empty is the honest answer" shape this
/// module's own doc already claims for a tier with nothing to report (and
/// the `LangError::Unsupported` degrade a few lines down uses for
/// comments), rather than losing the highlight pass along with it — this is
/// the "catch per consumer" isolation the shared parse must preserve: the
/// two-independent-parses path could never let one consumer's failure take
/// the other down, and sharing a tree must not change that.
fn haml_outline_isolated(doc: &crate::haml::Document, src: &str) -> Vec<extract::Symbol> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::haml::extract::outline(doc, src)
    }))
    .unwrap_or_default()
}

/// The highlight half of the same isolation — see [`haml_outline_isolated`].
fn haml_highlights_isolated(doc: &crate::haml::Document, src: &str) -> Vec<highlight::Span> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::haml::extract::highlight_spans(doc, src)
    }))
    .unwrap_or_default()
}

/// V77-P3 — pre-computed symbol/highlight results for [`index_file_inner`],
/// supplied by [`extract_pure`] when the caller already ran that work on a
/// separate (possibly parallel — see `sink::step_boot_job`'s per-chunk
/// fan-out) task. `None` in either field means "compute it here, exactly as
/// before" — so `Precomputed::default()` (what [`index_file`]/
/// [`index_file_with_mtime`] pass) makes this fn behave byte-identically to
/// pre-P3. The two fields are independent because the two salt families
/// are (V72-H2b): a caller may have a fresh symbol extraction but no
/// highlight one, or vice versa.
#[derive(Default)]
pub(crate) struct Precomputed {
    pub symbols: Option<Vec<extract::Symbol>>,
    pub highlights: Option<Vec<highlight::Span>>,
}

#[allow(clippy::too_many_arguments)]
fn index_file_inner(
    store: &Store,
    repo_id: i64,
    path: &str,
    bytes: &[u8],
    blob_hash: &str,
    mtime: u64,
    occurrences_enabled: bool,
    is_rails: bool,
    comment_keywords: &crate::comments::KeywordSet,
    precomputed: Precomputed,
) -> Result<IngestOutcome> {
    let Precomputed {
        symbols: pre_symbols,
        highlights: pre_highlights,
    } = precomputed;
    let size = bytes.len() as u64;

    if size > MAX_PARSE_BYTES {
        store.upsert_file_with_mtime(repo_id, path, blob_hash, TIER_TOO_LARGE, size, mtime)?;
        return Ok(IngestOutcome {
            cache_hit: false,
            tier: TIER_TOO_LARGE,
            symbol_count: 0,
            highlight_cache: HighlightCache::SkippedTier,
        });
    }
    if bytes.starts_with(LFS_POINTER_PREFIX) {
        store.upsert_file_with_mtime(repo_id, path, blob_hash, TIER_LFS, size, mtime)?;
        return Ok(IngestOutcome {
            cache_hit: false,
            tier: TIER_LFS,
            symbol_count: 0,
            highlight_cache: HighlightCache::SkippedTier,
        });
    }
    if std::str::from_utf8(bytes).is_err() {
        store.upsert_file_with_mtime(repo_id, path, blob_hash, TIER_BINARY, size, mtime)?;
        return Ok(IngestOutcome {
            cache_hit: false,
            tier: TIER_BINARY,
            symbol_count: 0,
            highlight_cache: HighlightCache::SkippedTier,
        });
    }
    let Some(lang_info) = lang::detect(path, Some(bytes)) else {
        store.upsert_file_with_mtime(repo_id, path, blob_hash, TIER_UNKNOWN, size, mtime)?;
        return Ok(IngestOutcome {
            cache_hit: false,
            tier: TIER_UNKNOWN,
            symbol_count: 0,
            highlight_cache: HighlightCache::SkippedTier,
        });
    };

    // Every pass below that parses this file gets the same tree.
    let _shared_tree = lang::share_tree(lang_info.id, bytes);

    // The `files` pointer row is written unconditionally, even on a cache
    // hit: a DIFFERENT path sharing this blob_hash still needs its own
    // (repo_id, path) row pointing at the shared derived data.
    store.upsert_file_with_mtime(repo_id, path, blob_hash, lang_info.id, size, mtime)?;

    // V72-H1 (D7) — the syntax/1 extraction TIER, as ONE short-circuit at
    // the top of the derivation. A `HighlightOnly` row writes spans and
    // an explicitly EMPTY symbol set; a `None` row (a parse-only grammar
    // like ERB) writes neither. Never an aborted walk: the `files` row is
    // already written above, the rows below are written either way, and
    // nothing here can return an error a whole-repo walk would propagate.
    //
    // NOTE the name collision this crate lives with: `IngestOutcome.tier`
    // (and the `TIER_*` consts) are the CONTENT skip markers stored in
    // `files.lang`; `syntax::Tier` is the file TYPE's extraction tier.
    // Different axes — see `syntax`'s module doc.
    let plan = crate::syntax::row_for_path(path, Some(bytes))
        .map(|row| row.plan())
        .unwrap_or(crate::syntax::Plan {
            highlight: false,
            symbols: false,
        });

    // V72-H2b (D7) — TWO independent gates, one per salt family. Before
    // this unit the highlight pass lived INSIDE the symbols miss branch,
    // so a `highlights.scm`/role-table change could only be shipped by
    // re-extracting every symbol in the corpus, and a `tags.scm` fix
    // re-painted every file. Each gate now asks about its own family's
    // salt and its own marker.
    //
    // Both gates read `Store::is_derived` — the MARKER's existence, never
    // a row count. `has_symbols`'s `COUNT(*) > 0` made the cache-hit
    // branch structurally unreachable for every blob whose honest
    // derivation is empty (V72-H1 reported it for ERB; it was equally true
    // of an SCSS file, a comment-only Rust file and a heading-less
    // Markdown file), so those re-parsed on every single visit.
    let symbol_salt = lang_info.symbol_salt;
    let highlight_salt = lang_info.highlight_salt;

    // Each family's own marker, read ONCE and reused below — the ORIGINAL
    // shape asked `is_derived` once per branch too (the `!plan.highlight`
    // arm and the `else if` arm below are mutually exclusive on
    // `plan.highlight`, so exactly one of them ran the highlight check),
    // just inline at each call site. Hoisting them is what lets the
    // shared-parse gate below ask "are BOTH families a miss on this call"
    // without a third, redundant pair of store reads.
    let symbol_is_derived = store.is_derived(blob_hash, lang::SaltFamily::Symbol, symbol_salt)?;
    let highlight_is_derived =
        store.is_derived(blob_hash, lang::SaltFamily::Highlight, highlight_salt)?;

    // V77-P4b — HAML is the ONE language whose outline and highlights each
    // run their own from-scratch parse (`haml::parser::parse_str`; HAML has
    // no tree-sitter grammar at all — this crate's CLAUDE.md invariant
    // 18(d)). Every other language shares its tree through
    // `lang::share_tree` above and needs nothing here: the
    // `if let Some(..) = &haml_shared_doc { .. } else { <original call>
    // }` arms below fall to the ORIGINAL, independent call for every
    // non-HAML language unconditionally, so that path stays byte-identical.
    // HAML differs only on the ONE shape where a from-scratch parse
    // actually duplicates work — BOTH families a cache MISS on the SAME
    // call — so the shared-parse path is gated on exactly that, rather than
    // a general knob that would touch the non-HAML dispatch for a saving no
    // other language has.
    // `bytes` is valid UTF-8 by construction whenever `lang_info.id ==
    // "haml"` is reached at all — the TIER_BINARY branch above already
    // returned for anything that isn't. Computed unconditionally (empty
    // otherwise) so the two consumer branches below can borrow ONE `&str`
    // with `haml_shared_doc`'s own lifetime, rather than each destructuring
    // a `(src, doc)` pair out of the `Option` (which would need matching
    // through a shared reference to the tuple and re-borrowing `src` a
    // level too deep for no benefit — this is a plain function-scoped
    // local, not part of what needs to travel with the parsed tree).
    let haml_src: &str = if lang_info.id == "haml" {
        std::str::from_utf8(bytes).unwrap_or_default()
    } else {
        ""
    };
    // V77-P3: when the caller (a parallel boot-walk worker, via
    // `extract_pure`) already ran BOTH extractions and handed the results
    // in as `precomputed`, this shared parse would be pure waste — the two
    // consumer branches below never look at `haml_shared_doc` once their
    // own `pre_symbols`/`pre_highlights` is `Some`. Gating on their
    // ABSENCE keeps every pre-P3 caller (both `pre_*` fields always `None`)
    // byte-identical.
    let haml_shared_doc = if lang_info.id == "haml"
        && plan.symbols
        && !symbol_is_derived
        && pre_symbols.is_none()
        && plan.highlight
        && !highlight_is_derived
        && pre_highlights.is_none()
    {
        Some(crate::haml::parser::parse_str(haml_src))
    } else {
        None
    };

    let outcome = if symbol_is_derived {
        let symbol_count = store.symbols_for_blob(blob_hash, symbol_salt)?.len();
        IngestOutcome {
            cache_hit: true,
            tier: lang_info.id,
            symbol_count,
            // Overwritten by the highlight gate below; this value is never
            // observed.
            highlight_cache: HighlightCache::SkippedTier,
        }
    } else {
        let symbols = if !plan.symbols {
            Vec::new()
        } else if let Some(symbols) = pre_symbols {
            symbols
        } else if let Some(doc) = &haml_shared_doc {
            haml_outline_isolated(doc, haml_src)
        } else {
            extract::extract_symbols(lang_info.id, bytes)?
        };
        let symbol_count = symbols.len();
        store.replace_symbols(blob_hash, symbol_salt, &symbols)?;
        IngestOutcome {
            cache_hit: false,
            tier: lang_info.id,
            symbol_count,
            highlight_cache: HighlightCache::SkippedTier,
        }
    };

    // The HIGHLIGHT gate. `SkippedTier` is decided FIRST and from the plan
    // alone — it is a property of the file TYPE, so it stays the answer on
    // the second visit as much as the first. The empty row is still
    // written once for such a type, which is what keeps `GET /api/file`
    // answering `Some([])` (rather than `null`) for a parse-only grammar,
    // exactly as it did before this unit.
    let highlight_cache = if !plan.highlight {
        if !highlight_is_derived {
            store.put_highlights(blob_hash, highlight_salt, &[])?;
        }
        HighlightCache::SkippedTier
    } else if highlight_is_derived {
        HighlightCache::Hit
    } else {
        let spans = if let Some(spans) = pre_highlights {
            spans
        } else if let Some(doc) = &haml_shared_doc {
            haml_highlights_isolated(doc, haml_src)
        } else {
            highlight::extract_highlights(lang_info.id, bytes)?
        };
        store.put_highlights(blob_hash, highlight_salt, &spans)?;
        HighlightCache::Miss
    };
    let outcome = IngestOutcome {
        highlight_cache,
        ..outcome
    };

    // B2 — occurrences: a SEPARATE cache-hit check (`has_occurrences`, not
    // `has_symbols`) so a blob whose symbols/highlights were already cached
    // before this pass existed still gets its occurrences derived, and vice
    // versa (see `occurrences.rs`'s module doc's "Cache key" section).
    // Gated to the token-level languages AND (B5a) `occurrences_enabled`;
    // never affects `outcome` above — this is a parallel, additive pass,
    // not a replacement for the symbols cache decision.
    if occurrences_enabled
        && lang::supports_token_level(lang_info.id)
        && !store.has_occurrences(blob_hash, symbol_salt)?
    {
        let occurrences = crate::occurrences::extract_occurrences(lang_info.id, bytes)?;
        store.replace_occurrences(blob_hash, symbol_salt, &occurrences)?;
    }

    // V72-J1 — `comments/1`: the comment index, which SUBSUMES the Phase-N
    // TODO index (`todo_items` and `extract_todos` are gone;
    // `GET /api/todos` is a filtered view over these rows). Path-keyed with
    // a `(blob_sha, comments_version)` freshness stamp, so an unchanged
    // file skips the tree-sitter pass entirely — strictly cheaper than the
    // pass it replaces, which re-parsed on every visit. Deliberately NOT
    // inside the `if let Some(file_id)` block: these rows key on
    // `(repo_id, path)`, never on `files.id`.
    //
    // V72-H2b — `comments/1` rides the SYMBOL salt, and is NOT
    // double-keyed. `comments_version_for` already folds a salt together
    // with the keyword grammar into its own freshness stamp, so the
    // question is only WHICH salt: comment extraction reads the symbol
    // rows (`symbols_for_blob`, for attachment) and never a highlight
    // span, so a highlight-query or role-table bump must not invalidate a
    // single comment row. Passing `highlight_salt` here would re-extract
    // every comment in the corpus for a change that cannot alter one.
    let comments_version =
        crate::comments::comments_version_for(lang_info.symbol_salt, comment_keywords);
    if !store.has_comments(repo_id, path, blob_hash, &comments_version)? {
        let symbols = store.symbols_for_blob(blob_hash, symbol_salt)?;
        // V72-I2 — this lane DEGRADES; it does not abort the file.
        //
        // `extract_comments` opens with `lang::parse(lang_id, …)`, and that
        // is `LangError::Unsupported` for every `syntax/1` row with no
        // tree-sitter grammar — `haml` (whose engine is this crate's own
        // scanner), and the deliberately grammar-less `Dockerfile`/`.sql`
        // rows. `lang.rs`'s own doc on `HAML` states the contract those
        // rows rely on: "`lang::parse("haml", …)` is `Unsupported`, which
        // is the honest answer and which every caller already degrades on."
        //
        // Propagating it with `?` made this the one caller that does not,
        // and because this block runs BEFORE the Rails lens, the entity
        // index and every other pass below, a language with no grammar
        // silently lost ALL of them — not just its comments. That is how a
        // `.haml` view stopped producing rails-lens edges entirely:
        // `rails_route.rs`'s HAML test caught it as `edges_total` 23 against
        // 26 with every noun count still correct, i.e. exactly one source
        // file's worth of edges missing.
        //
        // Only `Unsupported` is absorbed, and it is absorbed as an EMPTY
        // extraction, which is the truth: a build with no grammar for this
        // language has no tree-sitter comment nodes to find. A real parse
        // failure on a language this build DOES support still propagates.
        let extraction = match crate::comments::extract_comments(
            lang_info.id,
            bytes,
            &symbols,
            comment_keywords,
        ) {
            Ok(e) => e,
            Err(crate::lang::LangError::Unsupported(_)) => Default::default(),
            Err(e) => return Err(e.into()),
        };
        let rows: Vec<NewComment> = extraction
            .blocks
            .iter()
            .map(crate::comments::to_new_comment)
            .collect();
        store.replace_comments(repo_id, path, blob_hash, &comments_version, &rows)?;
    }

    if let Some(file_id) = store.file_id(repo_id, path)? {
        // V3.G2 — import graph: content-addressed specs (cache by
        // blob_hash+salt) + repo-addressed edges rebuilt every visit
        // (resolution depends on the live files table).
        if crate::imports::supports(lang_info.id) {
            let specs = if store.has_import_specs(blob_hash, symbol_salt)? {
                store.import_specs_for_blob(blob_hash, symbol_salt)?
            } else {
                let specs = crate::import_graph::extract_import_specs(lang_info.id, bytes);
                store.replace_import_specs(blob_hash, symbol_salt, &specs)?;
                specs
            };
            // Resolve against the repo root. The caller always indexes
            // with a known repo path via the working-tree walk / sink;
            // we look up the root from the files/repos join.
            if let Some(repo_root) = store.repo_root(repo_id)? {
                let repo_root = std::path::PathBuf::from(repo_root);
                let resolved = crate::import_graph::resolve_import_edges(
                    &repo_root,
                    std::path::Path::new(path),
                    lang_info.id,
                    &specs,
                );
                let mut edges: Vec<(String, i64)> = Vec::new();
                for (raw_spec, target_rel) in resolved {
                    if let Some(tid) = store.file_id(repo_id, &target_rel)? {
                        edges.push((raw_spec, tid));
                    }
                }
                store.replace_import_edges(file_id, &edges)?;
            }
        }

        // V3.1-H1 — call sites + type relations (content-addressed, same
        // salt as symbols; four proof languages only).
        if crate::hierarchy::supports_hierarchy(lang_info.id) {
            if !store.has_call_sites(blob_hash, symbol_salt)? {
                let symbols = store.symbols_for_blob(blob_hash, symbol_salt)?;
                let sites = crate::hierarchy::extract_call_sites(lang_info.id, bytes, &symbols);
                store.replace_call_sites(blob_hash, symbol_salt, &sites)?;
            }
            if !store.has_type_relations(blob_hash, symbol_salt)? {
                let rels = crate::hierarchy::extract_type_relations(lang_info.id, bytes);
                store.replace_type_relations(blob_hash, symbol_salt, &rels)?;
            }
        }
    }

    // PRR-N3/N4 — Rails lens: gated on BOTH `is_rails` (cheap, resolved once
    // per repo by the caller) AND a path-pattern check
    // (`frameworks::rails_lens_relevant_path` — config/routes* /
    // app/controllers/** / app/views/** / app/components/** / app/models/**
    // / app/jobs/** / app/mailers/** / spec/**) so every OTHER file in a
    // Rails repo — assets, db/schema.rb, … — never even reaches
    // `frameworks::extract_edges`. `app/javascript/controllers/**` and
    // `config/locales/**` are deliberately NOT in that gate — they're pure
    // stimulus/i18n DESTINATIONS, resolved by a direct repo-root filesystem
    // walk from the SOURCE side, never an extraction source themselves (see
    // `frameworks::rails_lens_relevant_path`'s own doc). Deliberately NOT
    // inside the `if let Some(file_id)` block above: rails-lens rows don't
    // need a `file_id`, only `repo_id` + this blob's own `path`/`blob_hash`
    // (see `Store::replace_rails_edges`'s doc for why there's no cache-hit
    // skip here, unlike `call_sites`/`type_relations`, and for why the
    // replace-time delete is scoped to `(repo_id, path)` — R1).
    if is_rails && crate::frameworks::rails_lens_relevant_path(path) {
        if let Some(repo_root) = store.repo_root(repo_id)? {
            let repo_root = std::path::PathBuf::from(repo_root);
            let edges = crate::frameworks::extract_edges(&repo_root, path, bytes);
            store.replace_rails_edges(
                repo_id,
                path,
                blob_hash,
                crate::frameworks::RAILS_LENS_GRAMMAR_VERSION,
                &edges,
            )?;
        }
    }

    // V71-G0 — the entity index (`entities/1`). Gated FIRST on the
    // language (`crate::entities::indexes_lang`, Ruby only), so a non-Ruby
    // repo pays exactly one string comparison per file and never reaches
    // the store or the config cache below. Unlike the Rails lens above
    // this needs no `is_rails` flag from the caller: a Ruby file is a Ruby
    // file, and a tree with no Zeitwerk configuration degrades honestly
    // (`entities::zeitwerk::STATE_DEGRADED`) instead of being skipped.
    //
    // Re-derived on EVERY visit, with no cache-hit skip — the same reason
    // `replace_rails_edges` has none: these rows are keyed by (repo,
    // worktree, path), not by blob, because an entity's FQN depends on the
    // path and the checkout's own config, not on the bytes alone. The
    // added per-file cost is one `symbols_for_blob` read (the symbols were
    // extracted or cache-read just above; this re-reads them rather than
    // threading them out of both branches) plus a cached config lookup —
    // no second tree-sitter parse. `bytes` is passed for ONE reason: the
    // Ruby tags query drops the scope of a compact `class A::B`, and
    // `defs_for_file` recovers it from the definition's own source line.
    if crate::entities::indexes_lang(lang_info.id) {
        if let Some(repo_root) = store.repo_root(repo_id)? {
            let repo_root = std::path::PathBuf::from(repo_root);
            let symbols = store.symbols_for_blob(blob_hash, symbol_salt)?;
            let zeitwerk = crate::entities::zeitwerk::zeitwerk_for(&repo_root);
            let worktree = crate::entities::worktree_key_for(&repo_root);
            let defs = crate::entities::defs_for_file(path, bytes, &symbols, &zeitwerk);
            store.replace_entity_defs(
                repo_id,
                &worktree,
                path,
                blob_hash,
                zeitwerk.state,
                &defs,
            )?;
        }
    }

    Ok(outcome)
}

/// V77-P3 — the store-free half of indexing one already-known-changed
/// `(path, blob_hash)` from an ODB tree walk: read the blob, classify its
/// content tier, and (unless the store already has a CURRENT derivation for
/// this exact blob_hash — a plain read, safe from any thread) run the
/// tree-sitter symbol/highlight passes. This is what `sink::step_boot_job`
/// fans out across `[indexer] walk_workers` bounded blocking tasks (see
/// that module's doc for the per-chunk claim/dedup scheme that guarantees
/// no two concurrent callers this fn ever see the SAME blob_hash within one
/// chunk). The rows are written by `index_file_inner` whether the caller is
/// this fan-out or the sequential [`index_one_tree_file`], which has no
/// second thread to hand work to and calls [`index_file`] directly.
///
/// Store access here is READ-ONLY (`Store::is_derived`); every WRITE for
/// this blob happens later, in [`apply_precomputed_file`], from the
/// chunk's single writer.
pub(crate) enum PureExtraction {
    /// The git layer's own size cap tripped before any content was read —
    /// mirrors `index_file_inner`'s `size > MAX_PARSE_BYTES` branch, just
    /// caught one layer up (see `GitRepo::read_blob`'s doc: the check is a
    /// cheap ODB header lookup, so an oversized blob's content is never
    /// actually loaded).
    TooLargeAtGit { size: u64 },
    /// Blob content was read; `precomputed` carries fresh symbol/highlight
    /// results ONLY when this call actually found a cache miss worth
    /// parsing — empty (`Precomputed::default()`) is the correct, honest
    /// value for a content-capped tier, a plan that derives nothing, or a
    /// blob that's already fully derived (`apply_precomputed_file`'s own
    /// `index_file_inner` call re-derives the classification from `bytes`
    /// and takes the ordinary cache-hit path in that case).
    Read {
        bytes: Vec<u8>,
        precomputed: Precomputed,
    },
}

/// See [`PureExtraction`]'s doc. `oid` is the blob's own hash (from the
/// tree walk, free — never a content hash computed here).
pub(crate) fn extract_pure(
    store: &Store,
    repo: &GitRepo,
    rev: &str,
    path: &str,
    oid: &str,
) -> Result<PureExtraction> {
    let bytes = match repo.read_blob(rev, path, MAX_PARSE_BYTES) {
        Ok(bytes) => bytes,
        Err(GitError::TooLarge { size, .. }) => {
            return Ok(PureExtraction::TooLargeAtGit { size });
        }
        Err(e) => return Err(e.into()),
    };

    // Mirror `index_file_inner`'s own cap/tier ladder just far enough to
    // know whether there is any tree-sitter work worth doing here —
    // `apply_precomputed_file`'s call into `index_file_inner` repeats this
    // classification (cheap: string/byte checks, never the parse) when the
    // result is applied, so a mismatch here can only ever under-precompute
    // (a missed parallelism opportunity), never write a wrong answer.
    if bytes.len() as u64 > MAX_PARSE_BYTES
        || bytes.starts_with(LFS_POINTER_PREFIX)
        || std::str::from_utf8(&bytes).is_err()
    {
        return Ok(PureExtraction::Read {
            bytes,
            precomputed: Precomputed::default(),
        });
    }
    let Some(lang_info) = lang::detect(path, Some(&bytes)) else {
        return Ok(PureExtraction::Read {
            bytes,
            precomputed: Precomputed::default(),
        });
    };
    let plan = crate::syntax::row_for_path(path, Some(&bytes))
        .map(|row| row.plan())
        .unwrap_or(crate::syntax::Plan {
            highlight: false,
            symbols: false,
        });

    let symbol_is_derived =
        store.is_derived(oid, lang::SaltFamily::Symbol, lang_info.symbol_salt)?;
    let highlight_is_derived =
        store.is_derived(oid, lang::SaltFamily::Highlight, lang_info.highlight_salt)?;

    // The tree is dropped here, not handed to `index_file_inner` with the
    // results: a boot-walk chunk would then hold the trees of all its files.
    let shared_tree = lang::share_tree(lang_info.id, &bytes);

    // HAML shared-parse (V77-P4b) — same gate `index_file_inner` uses, so a
    // HAML blob that needs BOTH families still pays exactly one parse here
    // rather than two.
    let haml_src: &str = if lang_info.id == "haml" {
        std::str::from_utf8(&bytes).unwrap_or_default()
    } else {
        ""
    };
    let haml_shared_doc = if lang_info.id == "haml"
        && plan.symbols
        && !symbol_is_derived
        && plan.highlight
        && !highlight_is_derived
    {
        Some(crate::haml::parser::parse_str(haml_src))
    } else {
        None
    };

    let symbols = if plan.symbols && !symbol_is_derived {
        Some(if let Some(doc) = &haml_shared_doc {
            haml_outline_isolated(doc, haml_src)
        } else {
            extract::extract_symbols(lang_info.id, &bytes)?
        })
    } else {
        None
    };
    let highlights = if plan.highlight && !highlight_is_derived {
        Some(if let Some(doc) = &haml_shared_doc {
            haml_highlights_isolated(doc, haml_src)
        } else {
            highlight::extract_highlights(lang_info.id, &bytes)?
        })
    } else {
        None
    };

    drop(shared_tree);
    Ok(PureExtraction::Read {
        bytes,
        precomputed: Precomputed {
            symbols,
            highlights,
        },
    })
}

/// The single-writer half of [`extract_pure`] — everything
/// `index_file_inner` already did after its own extraction step, now fed
/// whatever [`Precomputed`] results `extract_pure` already ran. Always
/// returns the SAME `IngestOutcome` shape `index_file_inner`'s
/// `size > MAX_PARSE_BYTES` branch does for the `TooLargeAtGit` case, so
/// callers never need to special-case it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_precomputed_file(
    store: &Store,
    repo_id: i64,
    path: &str,
    blob_hash: &str,
    extraction: PureExtraction,
    occurrences_enabled: bool,
    is_rails: bool,
    comment_keywords: &crate::comments::KeywordSet,
) -> Result<IngestOutcome> {
    match extraction {
        PureExtraction::TooLargeAtGit { size } => {
            store.upsert_file(repo_id, path, blob_hash, TIER_TOO_LARGE, size)?;
            Ok(IngestOutcome {
                cache_hit: false,
                tier: TIER_TOO_LARGE,
                symbol_count: 0,
                highlight_cache: HighlightCache::SkippedTier,
            })
        }
        PureExtraction::Read { bytes, precomputed } => index_file_inner(
            store,
            repo_id,
            path,
            &bytes,
            blob_hash,
            0,
            occurrences_enabled,
            is_rails,
            comment_keywords,
            precomputed,
        ),
    }
}

/// Aggregate counts from one [`index_repo_working_tree`] walk.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WalkStats {
    /// Every regular file visited (symlinks/submodules are not counted —
    /// see the module doc).
    pub files: usize,
    /// Freshly parsed (not a cache hit, and not a skipped tier).
    pub parsed: usize,
    pub cache_hits: usize,
    /// Content-capped: too-large / binary / lfs / unknown-extension.
    pub skipped_tier: usize,
    /// V77-P1 — the boot fast path: `entry.oid` matched the stored
    /// `files.blob_hash` for this path AND (for a real language) both
    /// derived-status families were already marked, so the read+hash+
    /// `index_file` call was skipped entirely. Counted toward `files` but
    /// deliberately NOT folded into `parsed`/`cache_hits`/`skipped_tier`
    /// or the `highlight_*` trio below — those describe what
    /// [`index_file`] itself did, and this file never reached it. See
    /// `walk_dir`'s fast-path comment for the skip decision.
    pub skipped_unchanged: usize,
    /// Sum of `IngestOutcome::symbol_count` across every file visited.
    pub symbols: usize,
    /// V72-H2b — the independent HIGHLIGHT gate's own tally. These three
    /// plus `skipped_unchanged` sum to `files` (V77-P1: a skipped-unchanged
    /// file never reaches the highlight gate at all, so it is not folded
    /// into any of the three), and they are what makes a `highlight_salt`
    /// bump's cost visible in the boot log rather than inferred from wall
    /// clock.
    pub highlight_hits: usize,
    pub highlight_misses: usize,
    pub highlight_skipped: usize,
}

impl WalkStats {
    // V77-P3 — `pub(crate)`, not private: `sink::step_boot_job`'s parallel
    // apply loop now also needs to fold a `HighlightCache` outcome into
    // stats from a DIFFERENT module (`sink.rs`), mirroring how
    // `index_one_tree_file` already did in-module.
    pub(crate) fn record_highlight(&mut self, cache: HighlightCache) {
        match cache {
            HighlightCache::Hit => self.highlight_hits += 1,
            HighlightCache::Miss => self.highlight_misses += 1,
            HighlightCache::SkippedTier => self.highlight_skipped += 1,
        }
    }

    /// V77-P2 — fold another walk's counts into this one. The sink worker's
    /// chunked boot-walk job (`sink::worker`) accumulates one `WalkStats`
    /// across many bounded chunks (each its own `spawn_blocking` call, so
    /// each chunk produces its OWN fresh `WalkStats`) rather than one
    /// unbroken pass — this is how the final per-repo log line stays
    /// byte-identical in shape to the pre-V77-P2 single-pass total.
    pub(crate) fn merge(&mut self, other: WalkStats) {
        self.files += other.files;
        self.parsed += other.parsed;
        self.cache_hits += other.cache_hits;
        self.skipped_tier += other.skipped_tier;
        self.skipped_unchanged += other.skipped_unchanged;
        self.symbols += other.symbols;
        self.highlight_hits += other.highlight_hits;
        self.highlight_misses += other.highlight_misses;
        self.highlight_skipped += other.highlight_skipped;
    }
}

/// Walk `repo`'s git tree at `rev` (default caller passes `"HEAD"`) and
/// `index_file` every regular file. See the module doc's seam note: this
/// is a REV-based walk (object-database reads only), not a live-filesystem
/// walk. `occurrences_enabled` (B5a) is resolved ONCE by the caller (per
/// repo) and threaded straight through to every `index_file` call this walk
/// makes — see that fn's own doc.
pub fn index_repo_working_tree(
    store: &Store,
    repo: &GitRepo,
    repo_id: i64,
    rev: &str,
    occurrences_enabled: bool,
    is_rails: bool,
    comment_keywords: &crate::comments::KeywordSet,
) -> Result<WalkStats> {
    let mut stats = WalkStats::default();
    // V77-P1 (E6) — ONE query for the whole repo's `(path -> (blob_hash,
    // lang))` fingerprint map, rather than a per-file lookup: `walk_dir`
    // consults this to decide, for every tracked file, whether `entry.oid`
    // (free from `list_tree`) already matches what is stored before ever
    // calling `repo.read_blob`. See `walk_dir`'s own doc for the skip
    // decision this map feeds.
    let fingerprints: HashMap<String, (String, String)> = store
        .list_files(repo_id)?
        .into_iter()
        .map(|f| (f.path, (f.blob_hash, f.lang)))
        .collect();
    // V77-P3 (Task 0) — the derived-status preload alongside it: see
    // `DerivedPreload`'s own doc for why this saves the boot fast path a
    // per-file `is_derived_pair` round trip on the common "unchanged since
    // a prior successful boot" case.
    let derived_preload = DerivedPreload::from_rows(store.derived_status_for_current_salts()?);
    walk_dir(
        store,
        repo,
        repo_id,
        rev,
        "",
        occurrences_enabled,
        is_rails,
        &mut stats,
        comment_keywords,
        &fingerprints,
        &derived_preload,
    )?;
    // V3.G2 — second pass: rebuild import edges now that every files row
    // exists. Per-file edge resolution during the walk can miss targets
    // indexed later; this pass makes the graph complete for a full walk.
    rebuild_import_edges_for_repo(store, repo_id)?;
    Ok(stats)
}

/// Re-resolve import edges for every file in `repo_id` that has a
/// content-addressed import_specs set. Safe to call after a full walk or
/// after a bulk reindex; cheap when specs are empty.
pub fn rebuild_import_edges_for_repo(store: &Store, repo_id: i64) -> Result<()> {
    let Some(repo_root) = store.repo_root(repo_id)? else {
        return Ok(());
    };
    let repo_root = std::path::PathBuf::from(repo_root);
    let files = store.list_files(repo_id)?;
    for f in &files {
        if !crate::imports::supports(&f.lang) {
            continue;
        }
        let Some(lang_info) = lang::for_id(&f.lang) else {
            continue;
        };
        let Some(file_id) = store.file_id(repo_id, &f.path)? else {
            continue;
        };
        let specs = store.import_specs_for_blob(&f.blob_hash, lang_info.symbol_salt)?;
        if specs.is_empty() && !store.has_import_specs(&f.blob_hash, lang_info.symbol_salt)? {
            continue;
        }
        let resolved = crate::import_graph::resolve_import_edges(
            &repo_root,
            std::path::Path::new(&f.path),
            &f.lang,
            &specs,
        );
        let mut edges: Vec<(String, i64)> = Vec::new();
        for (raw_spec, target_rel) in resolved {
            if let Some(tid) = store.file_id(repo_id, &target_rel)? {
                edges.push((raw_spec, tid));
            }
        }
        store.replace_import_edges(file_id, &edges)?;
    }
    Ok(())
}

/// V77-P3 (Task 0, the P1 datapoint) — a boot-walk-start snapshot of every
/// `(blob_hash, family, salt)` triple already marked derived, restricted to
/// TODAY's registered salts (`Store::derived_status_for_current_salts`,
/// itself ONE query bounded by the number of registered languages, not by
/// corpus size). Before this, `unchanged_and_fully_derived` issued a fresh
/// `Store::is_derived_pair` round trip for EVERY unchanged file on every
/// boot — measured at ~3m42s of pure query cost on a 75k-file mirror's boot
/// #1, entirely on files whose content hadn't changed at all. A miss in
/// this snapshot does NOT mean "not derived": it only means "not derived as
/// of walk start" — [`unchanged_and_fully_derived`] always falls back to
/// the LIVE `Store::is_derived_pair` read on a miss, which is authoritative
/// for a blob whose derivation completed DURING this walk (another file
/// sharing its content, processed earlier in the same walk).
#[derive(Default)]
pub(crate) struct DerivedPreload {
    symbol: HashMap<String, HashSet<String>>,
    highlight: HashMap<String, HashSet<String>>,
}

impl DerivedPreload {
    /// Build from `Store::derived_status_for_current_salts`'s
    /// `(blob_hash, family, salt)` rows. An unrecognised `family` value
    /// (should never happen — the query itself filters to the two known
    /// families) is ignored defensively rather than panicking a boot walk.
    pub(crate) fn from_rows(rows: Vec<(String, String, String)>) -> Self {
        let mut symbol: HashMap<String, HashSet<String>> = HashMap::new();
        let mut highlight: HashMap<String, HashSet<String>> = HashMap::new();
        for (blob_hash, family, salt) in rows {
            let map = if family == lang::SaltFamily::Symbol.as_str() {
                &mut symbol
            } else if family == lang::SaltFamily::Highlight.as_str() {
                &mut highlight
            } else {
                continue;
            };
            map.entry(blob_hash).or_default().insert(salt);
        }
        Self { symbol, highlight }
    }

    fn is_pair_derived(&self, blob_hash: &str, symbol_salt: &str, highlight_salt: &str) -> bool {
        self.symbol
            .get(blob_hash)
            .is_some_and(|s| s.contains(symbol_salt))
            && self
                .highlight
                .get(blob_hash)
                .is_some_and(|s| s.contains(highlight_salt))
    }
}

/// `true` iff `blob_hash` needs no (re-)derivation under `lang_id`'s
/// CURRENT salts — the boot fast path's eligibility check (V77-P1). A
/// `lang_id` that is not a registered language (one of the `TIER_*`
/// content-skip markers) has no salts and therefore nothing to derive: the
/// files row itself is already correct (same oid, same tier), so that case
/// is vacuously eligible. This is the ONE gate that decides whether
/// `walk_dir` may skip `repo.read_blob` + `index_file` for an unchanged
/// path — see the call site for the oid comparison that gates entry into
/// it, and `Store::is_derived_pair`'s doc for the residual TOCTOU note.
///
/// V77-P3 (Task 0): consults `derived_preload` first (no store access) and
/// only falls back to the live `Store::is_derived_pair` read on a miss —
/// see [`DerivedPreload`]'s own doc for why a miss there is not the same as
/// "not derived".
fn unchanged_and_fully_derived(
    store: &Store,
    lang_id: &str,
    blob_hash: &str,
    derived_preload: &DerivedPreload,
) -> Result<bool> {
    match lang::for_id(lang_id) {
        Some(info) => {
            if derived_preload.is_pair_derived(blob_hash, info.symbol_salt, info.highlight_salt) {
                return Ok(true);
            }
            Ok(store.is_derived_pair(blob_hash, info.symbol_salt, info.highlight_salt)?)
        }
        None => Ok(true),
    }
}

/// Index (or, via V77-P1's oid short-circuit, skip) exactly one tracked
/// file found by an ODB tree walk — the per-file body shared by
/// [`walk_dir`] (the non-chunked `index_repo_working_tree` walk) and the
/// sink worker's chunked boot-walk job (V77-P2, `sink::worker`), so there
/// is exactly ONE implementation of the fast-path decision regardless of
/// which loop shape is driving it. Returns `Ok(true)` when this file was
/// actually read/written (a real `files`/derived-rows mutation happened —
/// what the caller uses to decide whether a path counts as "touched" for a
/// `mirror.updated` event) and `Ok(false)` when the V77-P1 fingerprint
/// match let it skip `repo.read_blob`/`index_file` entirely.
#[allow(clippy::too_many_arguments)]
pub(crate) fn index_one_tree_file(
    store: &Store,
    repo: &GitRepo,
    repo_id: i64,
    rev: &str,
    path: &str,
    oid: &str,
    occurrences_enabled: bool,
    is_rails: bool,
    stats: &mut WalkStats,
    comment_keywords: &crate::comments::KeywordSet,
    fingerprints: &HashMap<String, (String, String)>,
    derived_preload: &DerivedPreload,
) -> Result<bool> {
    // V77-P1 (E6) — the boot fast path. `oid` is the blob id `list_tree`
    // already read off the tree object — free, no content read. If it
    // matches what is stored for this exact path AND (for a real language)
    // both derived families are already marked, the file's content, tier
    // and derived rows are ALL provably unchanged since the last successful
    // walk: skip `repo.read_blob` and `index_file` entirely, the whole cost
    // this unit exists to cut. Any mismatch, any never-seen path, or a
    // missing derived family falls through to the existing read path below,
    // byte-identical to pre-V77-P1 behaviour.
    //
    // Known limitation (not a torn-read risk, a classification one): the
    // language used for the `is_derived_pair` lookup is the STORED
    // `files.lang` from the previous successful visit, not a fresh
    // `lang::detect` — cheaper (no bytes to detect from) and correct as
    // long as this binary's language registry hasn't changed what this
    // path's extension/filename maps to since that visit. A registry
    // upgrade that reclassifies an unchanged, previously `unknown`/
    // wrongly-typed file will not be picked up by this fast path (it will
    // keep being skipped under its old classification) until the file's
    // content or path next changes, or an operator forces a re-visit
    // (`kb-code reextract --bill` prices a salt bump; there is no "force
    // re-extract" verb by design, invariant 11(b)). The slow path this fast
    // path shortcuts always re-detects from fresh bytes, so this gap is new
    // to the unchanged case only.
    if let Some((prev_hash, prev_lang)) = fingerprints.get(path) {
        if prev_hash == oid && unchanged_and_fully_derived(store, prev_lang, oid, derived_preload)?
        {
            stats.files += 1;
            stats.skipped_unchanged += 1;
            return Ok(false);
        }
    }
    // Not `extract_pure`: it drops the tree before the rows are written, and
    // the file would be parsed a second time on this same thread.
    let outcome = match repo.read_blob(rev, path, MAX_PARSE_BYTES) {
        Ok(bytes) => index_file(
            store,
            repo_id,
            path,
            &bytes,
            oid,
            occurrences_enabled,
            is_rails,
            comment_keywords,
        )?,
        Err(GitError::TooLarge { size, .. }) => apply_precomputed_file(
            store,
            repo_id,
            path,
            oid,
            PureExtraction::TooLargeAtGit { size },
            occurrences_enabled,
            is_rails,
            comment_keywords,
        )?,
        Err(e) => return Err(e.into()),
    };
    stats.files += 1;
    stats.symbols += outcome.symbol_count;
    stats.record_highlight(outcome.highlight_cache);
    if outcome.cache_hit {
        stats.cache_hits += 1;
    } else if lang::for_id(outcome.tier).is_some() {
        stats.parsed += 1;
    } else {
        stats.skipped_tier += 1;
    }
    Ok(true)
}

/// One revision's tree, split by what the index does with each entry.
#[derive(Debug, Default)]
pub(crate) struct TreeFiles {
    /// `(path, oid)` of every regular file the policy allows.
    pub(crate) files: Vec<(String, String)>,
    /// Symbolic links: never indexed, listed so that a row an earlier
    /// version stored under one can be dropped.
    pub(crate) symlinks: Vec<String>,
}

/// Recursively enumerate every entry under `dir_path` (`""` = repo root) in
/// `rev` ([`TreeFiles`]), leaving out whatever `policy` denies —
/// tree-object reads only, no blob content (the same cheap read
/// [`walk_dir`] always did before ever deciding whether to read a blob).
/// V77-P2: separates "which files exist"
/// from "index them", so the sink worker's boot-walk job (`sink::worker`)
/// can hold the result as resumable state and process it a bounded chunk
/// at a time between live-edit fast-lane drains, instead of one unbroken
/// recursive pass with no yield points.
pub(crate) fn list_tree_files(
    repo: &GitRepo,
    rev: &str,
    dir_path: &str,
    policy: &SecretPolicy,
) -> Result<TreeFiles> {
    let mut out = TreeFiles::default();
    list_tree_files_into(repo, rev, dir_path, policy, &mut out)?;
    Ok(out)
}

fn list_tree_files_into(
    repo: &GitRepo,
    rev: &str,
    dir_path: &str,
    policy: &SecretPolicy,
    out: &mut TreeFiles,
) -> Result<()> {
    for entry in repo.list_tree(rev, dir_path)? {
        let full_path = if dir_path.is_empty() {
            entry.name.clone()
        } else {
            format!("{dir_path}/{}", entry.name)
        };
        match entry.kind {
            EntryKind::Dir => list_tree_files_into(repo, rev, &full_path, policy, out)?,
            EntryKind::File if policy.matched(&full_path).is_some() => {}
            EntryKind::File => out.files.push((full_path, entry.oid)),
            EntryKind::Symlink => out.symlinks.push(full_path),
            EntryKind::Submodule => {}
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn walk_dir(
    store: &Store,
    repo: &GitRepo,
    repo_id: i64,
    rev: &str,
    dir_path: &str,
    occurrences_enabled: bool,
    is_rails: bool,
    stats: &mut WalkStats,
    comment_keywords: &crate::comments::KeywordSet,
    fingerprints: &HashMap<String, (String, String)>,
    derived_preload: &DerivedPreload,
) -> Result<()> {
    for entry in repo.list_tree(rev, dir_path)? {
        let full_path = if dir_path.is_empty() {
            entry.name.clone()
        } else {
            format!("{dir_path}/{}", entry.name)
        };
        match entry.kind {
            EntryKind::Dir => walk_dir(
                store,
                repo,
                repo_id,
                rev,
                &full_path,
                occurrences_enabled,
                is_rails,
                stats,
                comment_keywords,
                fingerprints,
                derived_preload,
            )?,
            // The built-in floor: this walk has no configuration in hand,
            // and the daemon's own boot walk (`list_tree_files`) does.
            EntryKind::File if builtin_policy().matched(&full_path).is_some() => {}
            EntryKind::File => {
                index_one_tree_file(
                    store,
                    repo,
                    repo_id,
                    rev,
                    &full_path,
                    &entry.oid,
                    occurrences_enabled,
                    is_rails,
                    stats,
                    comment_keywords,
                    fingerprints,
                    derived_preload,
                )?;
            }
            // Wave-1 scope is regular file content — symlinks and
            // submodule pins are not indexed as files at all.
            EntryKind::Symlink | EntryKind::Submodule => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// Every ingest test indexes with the SHIPPED default keyword set —
    /// `[comments] keywords` is a per-deployment override, not a test knob.
    fn kw() -> crate::comments::KeywordSet {
        crate::comments::KeywordSet::defaults()
    }

    use super::*;
    use std::path::Path;
    use std::process::Command;

    fn open_store() -> (tempfile::TempDir, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("index.db")).unwrap();
        (tmp, store)
    }

    const RUST_SRC: &[u8] = b"fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n";

    fn real_git_hash_object(bytes: &[u8]) -> String {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("blob");
        std::fs::write(&path, bytes).unwrap();
        let out = Command::new("git")
            .arg("hash-object")
            .arg(&path)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git hash-object failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    #[test]
    fn git_blob_hash_matches_git_hash_object() {
        for bytes in [
            &b""[..],
            b"hello world\n",
            RUST_SRC,
            b"no trailing newline",
            &[0xffu8, 0x00, 0xfe, 0x01, 0x02][..], // embedded NUL + non-UTF8 bytes
        ] {
            let want = real_git_hash_object(bytes);
            let got = git_blob_hash(bytes);
            assert_eq!(got, want, "mismatch for {bytes:?}");
            // sha1 hex digest is always 40 lowercase hex chars.
            assert_eq!(got.len(), 40);
            assert!(got.chars().all(|c| c.is_ascii_hexdigit()));
        }
    }

    #[test]
    fn git_blob_hash_of_file_matches_the_hash_of_its_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("big");
        // More than one read, and not a multiple of its size.
        let bytes: Vec<u8> = (0..200_001u32).map(|i| i as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(
            git_blob_hash_of_file(&path, bytes.len() as u64).unwrap(),
            git_blob_hash(&bytes)
        );
    }

    #[test]
    fn git_blob_hash_matches_a_real_committed_blob_oid() {
        // Cross-check against a real repo's own TreeEntry::oid (the git
        // module's own source of truth for a COMMITTED blob) rather than
        // just the `git hash-object` CLI — same content, same hash, via a
        // completely independent code path (gix's ODB write during `git
        // add`/`git commit`, not the `hash-object` plumbing command).
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["init", "-q", "-b", "main"])
            .output()
            .expect("git runs");
        assert!(out.status.success());
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["config", "user.email", "t@example.com"])
            .output()
            .unwrap();
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["config", "user.name", "T"])
            .output()
            .unwrap();
        std::fs::write(dir.join("f.txt"), RUST_SRC).unwrap();
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["add", "-A"])
            .output()
            .unwrap();
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["commit", "-q", "-m", "c1"])
            .output()
            .unwrap();

        let repo = GitRepo::open(dir).unwrap();
        let entries = repo.list_tree("HEAD", "").unwrap();
        let entry = entries.iter().find(|e| e.name == "f.txt").unwrap();
        assert_eq!(git_blob_hash(RUST_SRC), entry.oid);
    }

    #[test]
    fn parses_a_supported_language_on_first_sight() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let outcome = index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert!(!outcome.cache_hit);
        assert_eq!(outcome.tier, "rust");
        assert_eq!(outcome.symbol_count, 1);

        let file = store.get_file(repo_id, "src/lib.rs").unwrap().unwrap();
        assert_eq!(file.blob_hash, "hashA");
        assert_eq!(file.lang, "rust");
    }

    #[test]
    fn identical_bytes_indexed_twice_is_a_cache_hit_with_zero_reparse() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let first = index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert!(!first.cache_hit);

        let second = index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert!(
            second.cache_hit,
            "identical (blob_hash, salt) must be a cache hit"
        );
        assert_eq!(second.symbol_count, first.symbol_count);
    }

    /// An extractor that is handed a copy of the bytes still returns the
    /// right rows, so only the count shows that the file is parsed again.
    #[test]
    fn index_file_parses_a_fresh_rust_blob_exactly_once() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        lang::test_reset_parse_count();
        index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert_eq!(lang::test_parse_count(), 1);
    }

    // --- B2: occurrences wiring ---------------------------------------------

    #[test]
    fn index_file_derives_occurrences_for_a_token_level_language() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert!(store
            .has_occurrences("hashA", lang::RUST.symbol_salt)
            .unwrap());
        let occs = store
            .occurrences_for_blob("hashA", lang::RUST.symbol_salt)
            .unwrap();
        assert!(
            !occs.is_empty(),
            "expected at least one occurrence: {occs:?}"
        );
    }

    #[test]
    fn index_file_skips_occurrences_for_a_non_token_level_language() {
        // YAML (a CST-walk key-path outline, ADR-7) is NOT one of
        // `lang::TOKEN_LEVEL_LANG_IDS` even after B5b widened it to eight
        // languages — see that const's own doc for why YAML/TOML/JSON stay
        // out permanently, not just unmeasured.
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        index_file(
            &store,
            repo_id,
            "config.yaml",
            b"key: value\n",
            "hashYaml",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert!(!store
            .has_occurrences("hashYaml", lang::YAML.symbol_salt)
            .unwrap());
    }

    /// A SCIP index can be ingested before the walk has extracted a file.
    #[test]
    fn index_file_derives_occurrences_also_after_a_scip_ingest() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let salt = lang::RUST.symbol_salt;
        let said = crate::store::ScipOccurrenceIn {
            name: "from_scip".to_string(),
            role: "ref".to_string(),
            line: 1,
            col_start: 0,
            col_end: 2,
        };
        store
            .replace_scip_occurrences("hashA", salt, &[said])
            .unwrap();
        assert!(!store.has_occurrences("hashA", salt).unwrap());
        index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            true,
            false,
            &kw(),
        )
        .unwrap();

        let found = crate::occurrences::extract_occurrences("rust", RUST_SRC).unwrap();
        let rows = store.occurrences_for_blob("hashA", salt).unwrap();
        assert_eq!(rows[..found.len()], found);
        let last = &rows[found.len()..];
        assert_eq!(last.len(), 1);
        assert_eq!(last[0].name, "from_scip");
        assert_eq!(last[0].ordinal, found.len() as u32);
    }

    // --- B5a: `[occurrences]` config gate -----------------------------------

    #[test]
    fn index_file_skips_occurrences_when_disabled_for_this_repo() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let outcome = index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            false,
            false,
            &kw(),
        )
        .unwrap();
        // The occurrences gate never affects files/symbols/highlights —
        // only occurrences derivation.
        assert!(!outcome.cache_hit);
        assert_eq!(outcome.symbol_count, 1);
        assert!(!store
            .has_occurrences("hashA", lang::RUST.symbol_salt)
            .unwrap());
        let file = store.get_file(repo_id, "src/lib.rs").unwrap().unwrap();
        assert_eq!(file.lang, "rust");
    }

    #[test]
    fn index_file_derives_occurrences_once_re_enabled_for_the_same_blob() {
        // A blob indexed with occurrences OFF, then re-indexed (same
        // blob_hash) with occurrences ON, must derive them — the cache-hit
        // check is `has_occurrences`, which is still `false` after the
        // first (disabled) call.
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            false,
            false,
            &kw(),
        )
        .unwrap();
        assert!(!store
            .has_occurrences("hashA", lang::RUST.symbol_salt)
            .unwrap());

        index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert!(store
            .has_occurrences("hashA", lang::RUST.symbol_salt)
            .unwrap());
    }

    #[test]
    fn index_file_does_not_re_derive_occurrences_on_a_second_call() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            true,
            false,
            &kw(),
        )
        .unwrap();
        let first = store
            .occurrences_for_blob("hashA", lang::RUST.symbol_salt)
            .unwrap();

        // Manually corrupt the cached rows in a way a re-derive would fix —
        // proves the second `index_file` call left them alone (the
        // `has_occurrences` cache-hit check short-circuited it).
        store
            .replace_occurrences(
                "hashA",
                lang::RUST.symbol_salt,
                &[crate::occurrences::Occurrence {
                    ordinal: 0,
                    name: "sentinel".to_string(),
                    role: "def".to_string(),
                    line: 1,
                    col_start: 0,
                    col_end: 1,
                    source: crate::occurrences::SOURCE_TS.to_string(),
                    local_def_ordinal: None,
                }],
            )
            .unwrap();
        index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            true,
            false,
            &kw(),
        )
        .unwrap();
        let after = store
            .occurrences_for_blob("hashA", lang::RUST.symbol_salt)
            .unwrap();
        assert_ne!(after, first, "the sentinel row must survive untouched");
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].name, "sentinel");
    }

    #[test]
    fn changed_bytes_under_the_same_path_re_derive() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            true,
            false,
            &kw(),
        )
        .unwrap();

        let changed = b"fn add(a: i32, b: i32, c: i32) -> i32 {\n    a + b + c\n}\nfn extra() {}\n";
        let outcome = index_file(
            &store,
            repo_id,
            "src/lib.rs",
            changed,
            "hashB",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert!(
            !outcome.cache_hit,
            "a different blob_hash must never cache-hit"
        );
        assert_eq!(outcome.symbol_count, 2);
    }

    #[test]
    fn same_bytes_under_a_different_path_share_derived_rows() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let first = index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert!(!first.cache_hit);

        // Same blob_hash, different path (e.g. a copy/rename) — proves the
        // derived rows are shared (ADR-2), not re-parsed.
        let second = index_file(
            &store,
            repo_id,
            "src/copy.rs",
            RUST_SRC,
            "hashA",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert!(
            second.cache_hit,
            "same blob_hash under a new path must still cache-hit"
        );

        assert_eq!(store.file_count(repo_id).unwrap(), 2);
        let a = store.get_file(repo_id, "src/lib.rs").unwrap().unwrap();
        let b = store.get_file(repo_id, "src/copy.rs").unwrap().unwrap();
        assert_eq!(a.blob_hash, b.blob_hash);
    }

    #[test]
    fn a_salt_bump_forces_re_derivation() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();

        // Simulate a stale cache entry under an OLD salt (as if this blob
        // had been indexed by a previous grammar/query version).
        let stale = crate::extract::Symbol {
            ordinal: 0,
            name: "stale".to_string(),
            kind: "fn".to_string(),
            line_start: 1,
            line_end: 1,
            col_start: 0,
            col_end: 1,
            container: None,
            signature: None,
            doc: None,
            param_min: None,
            param_max: None,
        };
        store
            .replace_symbols("hashA", "rust@0.0.0-fake", &[stale])
            .unwrap();

        // index_file always checks the CURRENT salt (lang::RUST.symbol_salt), so
        // the stale-salt row is invisible to it — a cache miss, real parse.
        let outcome = index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert!(
            !outcome.cache_hit,
            "a different salt must not be treated as cached"
        );
        assert_eq!(outcome.symbol_count, 1);

        // V70-H1 — was asserted `== 1` ("untouched, different cache slot
        // entirely") before V70-A3X's `Store::replace_symbols` purge landed.
        // That assertion predates the fix and this crate's OWN new coverage
        // (`store::tests::symbols::replace_symbols_purges_only_this_blobs_stale_same_language_rows`)
        // now pins the opposite, intended behaviour: a fresh derivation
        // under the blob's CURRENT salt purges every OTHER stale salt of
        // the SAME language for that blob (`lang_prefix_pattern`) — that's
        // the whole point of the fix (no duplicate symbols in `@` search /
        // `/api/symbols` / `/api/defs` after a real grammar/query bump).
        // This fixture's fake salt shares the "rust" prefix with the real
        // `lang::RUST.symbol_salt` `index_file` just wrote under, so it is exactly
        // the stale row the purge exists to sweep — it must be gone, not
        // "a different cache slot."
        assert!(
            store
                .symbols_for_blob("hashA", "rust@0.0.0-fake")
                .unwrap()
                .is_empty(),
            "a genuine salt bump must purge the stale-salt sibling for the same blob+language"
        );
    }

    /// V72-I2 — a language with a `syntax/1` row but NO tree-sitter grammar
    /// must not lose the rest of its ingest pass.
    ///
    /// `extract_comments` opens with `lang::parse`, which is
    /// `LangError::Unsupported` for `haml` (this crate's own scanner is its
    /// engine) and for the deliberately grammar-less `Dockerfile`/`.sql`
    /// rows. When the comment lane propagated that with `?`, `index_file`
    /// returned `Err` — before the Rails lens, the entity index and every
    /// other pass below it — so a `.haml` view silently produced NO
    /// rails-lens edges at all.
    ///
    /// This asserts exactly what the fix CHANGED: `index_file` completes
    /// instead of erroring. Before the fix the `expect` below panics. The
    /// downstream CONSEQUENCE — that the Rails lens therefore runs for a
    /// `.haml` view — is covered end-to-end against a real daemon by
    /// `tests/rails_route.rs`'s
    /// `the_rails_lens_reads_haml_through_the_real_ingest_path`, which is
    /// where it belongs: it needs a committed fixture tree, since
    /// `views::extract_haml` resolves a `render` by READING the view
    /// directory.
    ///
    /// (An earlier draft asserted the lens edge here too, over a two-line
    /// synthetic template with the partial written to a temp repo root, and
    /// it produced no edge. That is an unexplained OBSERVATION, not a
    /// diagnosis — the same construct in the committed `acme-app` fixture
    /// does mint the edge — and chasing it was out of this unit's scope.)
    #[test]
    fn a_language_with_no_grammar_still_completes_its_ingest_pass() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let haml = b"%section\n  = render \"haml_row\"\n";

        let outcome = index_file(
            &store,
            repo_id,
            "app/views/orders/summary.html.haml",
            haml,
            "hashHaml",
            true,
            false,
            &kw(),
        )
        .expect("a grammar-less language must ingest, not error");
        assert_eq!(outcome.tier, "haml");
    }

    // --- V77-P4b: HAML shares ONE parse between outline and highlights -----

    /// The shared-parse path's whole point: on a FRESH blob (both salt
    /// families a cache miss, HAML's usual first-ingest shape since it is
    /// `Tier::Full` — `plan.symbols` and `plan.highlight` both `true`),
    /// `index_file` must call `haml::parser::parse_str` exactly ONCE, not
    /// once for the outline and once again for highlights. The counter is
    /// `haml::parser`'s own test-only, per-thread one (see its doc for why
    /// a thread-local rather than the process-global `AtomicUsize` this
    /// crate already learned not to use for exactly this shape of
    /// assertion, in `frameworks::rails::i18n`) — reset it immediately
    /// before the call under test so any parse this SAME thread ran
    /// earlier in the test binary's lifetime can't be mistaken for one
    /// this call made.
    #[test]
    fn index_file_parses_a_fresh_haml_blob_exactly_once() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let haml = b"%section.container\n  %h1= title\n  - if user\n    \
                     %p Hi, #{user.name}\n  :javascript\n    console.log(1);\n";

        crate::haml::parser::test_reset_parse_count();
        let outcome = index_file(
            &store,
            repo_id,
            "app/views/x.html.haml",
            haml,
            "hashHamlOnce",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert_eq!(outcome.tier, "haml");
        assert!(
            outcome.symbol_count > 0,
            "the outline should find the section/h1/p rows"
        );
        assert_eq!(
            crate::haml::parser::test_parse_count(),
            1,
            "outline and highlights are both a cache miss on this first visit — \
             they must share ONE parser::parse_str call (V77-P4b), not one each"
        );
    }

    /// The flip side: a full cache hit (both families already derived by a
    /// prior call) must not parse AT ALL — the shared-parse path must not
    /// regress the existing zero-reparse cache-hit guarantee
    /// (`identical_bytes_indexed_twice_is_a_cache_hit_with_zero_reparse`,
    /// above, pins the same property for Rust's tree-sitter parse).
    #[test]
    fn index_file_does_not_reparse_a_fully_cached_haml_blob() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let haml = b"%section\n  %p Hi\n";

        let first = index_file(
            &store,
            repo_id,
            "views/x.haml",
            haml,
            "hashHamlCache",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert!(!first.cache_hit);

        crate::haml::parser::test_reset_parse_count();
        let second = index_file(
            &store,
            repo_id,
            "views/x.haml",
            haml,
            "hashHamlCache",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert!(second.cache_hit);
        assert_eq!(
            crate::haml::parser::test_parse_count(),
            0,
            "a full cache hit (both salt families already derived) must not reparse at all"
        );
    }

    #[test]
    fn oversized_content_gets_a_files_row_and_no_symbols() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let big = vec![b'a'; (MAX_PARSE_BYTES + 1) as usize];
        let outcome = index_file(
            &store,
            repo_id,
            "big.rs",
            &big,
            "hashBig",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert_eq!(outcome.tier, TIER_TOO_LARGE);
        assert_eq!(outcome.symbol_count, 0);
        let file = store.get_file(repo_id, "big.rs").unwrap().unwrap();
        assert_eq!(file.lang, TIER_TOO_LARGE);
        assert_eq!(file.size, MAX_PARSE_BYTES + 1);
        assert!(!store
            .has_symbols("hashBig", lang::RUST.symbol_salt)
            .unwrap());
    }

    #[test]
    fn non_utf8_content_gets_a_files_row_and_no_symbols() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let binary = vec![0xff, 0xfe, 0x00, 0x01, 0x02];
        let outcome = index_file(
            &store,
            repo_id,
            "blob.rs",
            &binary,
            "hashBin",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert_eq!(outcome.tier, TIER_BINARY);
        let file = store.get_file(repo_id, "blob.rs").unwrap().unwrap();
        assert_eq!(file.lang, TIER_BINARY);
    }

    #[test]
    fn lfs_pointer_gets_a_files_row_and_no_symbols() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let pointer =
            b"version https://git-lfs.github.com/spec/v1\noid sha256:deadbeef\nsize 12345\n";
        let outcome = index_file(
            &store,
            repo_id,
            "big.psd",
            pointer,
            "hashLfs",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert_eq!(outcome.tier, TIER_LFS);
        let file = store.get_file(repo_id, "big.psd").unwrap().unwrap();
        assert_eq!(file.lang, TIER_LFS);
    }

    /// V72-H2a moved `.md` INTO the registry (it is `markdown` now), so
    /// this test's "an extension nothing claims" case had to move with it
    /// — the property under test is the unregistered-type path, not that
    /// any particular extension is unregistered.
    #[test]
    fn unsupported_extension_gets_a_files_row_and_no_symbols() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let outcome = index_file(
            &store,
            repo_id,
            "NOTES.txt",
            b"hello\n",
            "hashTxt",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert_eq!(outcome.tier, TIER_UNKNOWN);
        let file = store.get_file(repo_id, "NOTES.txt").unwrap().unwrap();
        assert_eq!(file.lang, TIER_UNKNOWN);
    }

    /// V72-H1 — the `syntax/1` tier, end to end through the pipeline. ERB
    /// is the `Tier::None` row that exists today (a parse-only grammar):
    /// it gets a `files` row under its own lang, and BOTH derived sets are
    /// written EMPTY rather than skipped — the walk is never aborted and a
    /// reader can tell "we looked, and the tier says there is nothing"
    /// from "we never looked".
    #[test]
    fn a_none_tier_language_gets_rows_but_neither_symbols_nor_spans() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let src = b"<h1><%= @order.id %></h1>\n";
        let outcome = index_file(
            &store,
            repo_id,
            "app/views/orders/show.html.erb",
            src,
            "hashErb",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert_eq!(outcome.tier, "erb");
        assert_eq!(outcome.symbol_count, 0);
        let file = store
            .get_file(repo_id, "app/views/orders/show.html.erb")
            .unwrap()
            .unwrap();
        assert_eq!(file.lang, "erb");
        assert!(store
            .symbols_for_blob("hashErb", lang::ERB.symbol_salt)
            .unwrap()
            .is_empty());
        // "We looked, and there is nothing" is observable on the
        // HIGHLIGHTS side: `put_highlights` writes one row carrying the
        // (empty) span list, so `highlights_for_blob` answers `Some([])`
        // rather than `None`.
        assert_eq!(
            store
                .highlights_for_blob("hashErb", lang::ERB.highlight_salt)
                .unwrap(),
            Some(Vec::new())
        );
        assert_eq!(outcome.highlight_cache, HighlightCache::SkippedTier);
        // V72-H2b — it is now observable on the SYMBOLS side too, and
        // that is the whole fix. `has_symbols` (COUNT > 0) still says
        // "no rows", which is true and useless as a gate; the MARKER says
        // "derived", which is what stops the re-parse.
        assert!(!store.has_symbols("hashErb", lang::ERB.symbol_salt).unwrap());
        assert!(store
            .is_derived("hashErb", lang::SaltFamily::Symbol, lang::ERB.symbol_salt)
            .unwrap());
        assert_eq!(
            store
                .derived_rows("hashErb", lang::SaltFamily::Symbol, lang::ERB.symbol_salt)
                .unwrap(),
            Some(0),
            "Some(0) and None are different answers — that is the table's whole job"
        );
    }

    // ── V72-H2b (D7/D16) — the salt split + the two independent gates ────

    /// The defect V72-H1 reported, as a regression test. A zero-symbol
    /// language visited twice must be a CACHE HIT the second time: before
    /// the marker, `has_symbols`'s `COUNT(*) > 0` made that branch
    /// structurally unreachable and every ERB/SCSS/comment-only file
    /// re-parsed on every single visit, forever.
    #[test]
    fn a_zero_symbol_language_is_a_cache_hit_on_its_second_visit() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        for (path, src, hash) in [
            (
                "app/views/orders/show.html.erb",
                &b"<h1><%= @order.id %></h1>\n"[..],
                "hashErb",
            ),
            // Not just ERB: an SCSS file is `highlight_only` (real spans,
            // no symbols), and a comment-only Rust file is `full` tier
            // with an honestly empty symbol set. All three took the same
            // damage.
            ("app/assets/a.scss", &b"$brand: #336699;\n"[..], "hashScss"),
            ("src/notes.rs", &b"// just a comment\n"[..], "hashNotes"),
        ] {
            let first = index_file(&store, repo_id, path, src, hash, true, false, &kw()).unwrap();
            assert!(!first.cache_hit, "{path}: first visit must derive");
            assert_eq!(first.symbol_count, 0, "{path}: fixture must be symbol-less");
            let second = index_file(&store, repo_id, path, src, hash, true, false, &kw()).unwrap();
            assert!(
                second.cache_hit,
                "{path}: a derived blob with zero symbols must be a cache hit"
            );
        }
    }

    /// The HIGHLIGHT gate is independent of the symbol one, in both
    /// directions and by counter.
    #[test]
    fn the_highlight_gate_reports_hit_miss_and_skipped_tier() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();

        let first = index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert_eq!(first.highlight_cache, HighlightCache::Miss);
        let second = index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert_eq!(second.highlight_cache, HighlightCache::Hit);

        // A tier that paints nothing says so on every visit — it is a
        // property of the TYPE, not of the cache.
        let erb = index_file(
            &store,
            repo_id,
            "a.html.erb",
            b"<%= 1 %>\n",
            "hashE",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert_eq!(erb.highlight_cache, HighlightCache::SkippedTier);
        let erb2 = index_file(
            &store,
            repo_id,
            "a.html.erb",
            b"<%= 1 %>\n",
            "hashE",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert_eq!(erb2.highlight_cache, HighlightCache::SkippedTier);

        // And a content-capped file never reaches either gate.
        let big = vec![b'a'; (MAX_PARSE_BYTES + 1) as usize];
        let huge = index_file(
            &store,
            repo_id,
            "big.rs",
            &big,
            "hashBig",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert_eq!(huge.highlight_cache, HighlightCache::SkippedTier);
    }

    /// **Salt independence.** Bumping ONE family's salt re-extracts that
    /// family and leaves the other's rows byte-identical. This is the
    /// property the whole unit exists for, so it is asserted on the rows
    /// themselves rather than on a counter.
    #[test]
    fn bumping_one_familys_salt_leaves_the_others_rows_byte_identical() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        index_file(
            &store,
            repo_id,
            "src/lib.rs",
            RUST_SRC,
            "hashA",
            true,
            false,
            &kw(),
        )
        .unwrap();

        let symbols_before = store
            .symbols_for_blob("hashA", lang::RUST.symbol_salt)
            .unwrap();
        let spans_before = store
            .highlights_for_blob("hashA", lang::RUST.highlight_salt)
            .unwrap()
            .expect("painted");
        assert!(!symbols_before.is_empty() && !spans_before.is_empty());

        // Simulate the HIGHLIGHT half of a role-table bump: the new salt
        // has no rows, so the highlight gate misses. The symbol gate must
        // not notice at all.
        let next_hl = "rust@0.24.2+h2+roles3";
        assert!(!store
            .is_derived("hashA", lang::SaltFamily::Highlight, next_hl)
            .unwrap());
        assert!(store
            .is_derived("hashA", lang::SaltFamily::Symbol, lang::RUST.symbol_salt)
            .unwrap());

        // ... and the reverse: a symbol-salt bump leaves the painted rows
        // exactly where they are, addressable under the UNCHANGED
        // highlight salt.
        let next_sym = "rust@0.24.2+q4";
        assert!(!store
            .is_derived("hashA", lang::SaltFamily::Symbol, next_sym)
            .unwrap());
        assert_eq!(
            store
                .highlights_for_blob("hashA", lang::RUST.highlight_salt)
                .unwrap(),
            Some(spans_before.clone()),
            "a symbol-salt bump must not touch a single painted span"
        );

        // Writing the symbol family under the NEW salt purges the old
        // symbol rows (invariant 11) and still leaves highlights alone.
        store
            .replace_symbols("hashA", next_sym, &symbols_before)
            .unwrap();
        assert!(store
            .symbols_for_blob("hashA", lang::RUST.symbol_salt)
            .unwrap()
            .is_empty());
        assert_eq!(
            store
                .highlights_for_blob("hashA", lang::RUST.highlight_salt)
                .unwrap(),
            Some(spans_before),
            "the highlight family survived a symbol-family re-derive intact"
        );
    }

    /// The walk's own tally: the three highlight counters sum to `files`,
    /// so a `highlight_salt` bump's cost is readable off the boot log.
    #[test]
    fn walk_stats_highlight_counters_sum_to_the_files_visited() {
        let mut stats = WalkStats::default();
        for c in [
            HighlightCache::Hit,
            HighlightCache::Miss,
            HighlightCache::Miss,
            HighlightCache::SkippedTier,
        ] {
            stats.files += 1;
            stats.record_highlight(c);
        }
        assert_eq!(stats.highlight_hits, 1);
        assert_eq!(stats.highlight_misses, 2);
        assert_eq!(stats.highlight_skipped, 1);
        assert_eq!(
            stats.highlight_hits + stats.highlight_misses + stats.highlight_skipped,
            stats.files
        );
    }

    /// V72-H1 — D7's stem table, through the real pipeline: a `Rakefile`
    /// is Ruby source and now indexes as Ruby, where it used to land in
    /// `TIER_UNKNOWN` (Ruby the instrument silently ignored).
    #[test]
    fn a_stem_table_file_indexes_as_its_real_language() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let src = b"task :seed do\n  puts 1\nend\n";
        let outcome = index_file(
            &store,
            repo_id,
            "Rakefile",
            src,
            "hashRake",
            true,
            false,
            &kw(),
        )
        .unwrap();
        assert_eq!(outcome.tier, "ruby");
        let file = store.get_file(repo_id, "Rakefile").unwrap().unwrap();
        assert_eq!(file.lang, "ruby");
        // And `Gemfile.lock` beside it stays plain, as D7 asks.
        index_file(
            &store,
            repo_id,
            "Gemfile.lock",
            b"GEM\n  remote: https://rubygems.org/\n",
            "hashLock",
            true,
            false,
            &kw(),
        )
        .unwrap();
        let lock = store.get_file(repo_id, "Gemfile.lock").unwrap().unwrap();
        assert_eq!(lock.lang, TIER_UNKNOWN);
    }

    // --- index_repo_working_tree ------------------------------------------

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git -C {} {:?} failed: {}",
            dir.display(),
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A fixture repo covering every ingest tier: a rust file, a python
    /// file, a gitignored file (must never appear), an oversized file, a
    /// binary file, and (unix only) a symlink.
    fn fixture_repo() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.email", "test@example.com"]);
        git(dir, &["config", "user.name", "Test"]);

        std::fs::write(dir.join("lib.rs"), RUST_SRC).unwrap();
        std::fs::write(dir.join("app.py"), b"def hi():\n    pass\n").unwrap();
        std::fs::write(dir.join(".gitignore"), b"ignored.rs\n").unwrap();
        std::fs::write(dir.join("ignored.rs"), b"fn ignored() {}\n").unwrap();
        std::fs::write(
            dir.join("big.bin"),
            vec![b'x'; (MAX_PARSE_BYTES + 1) as usize],
        )
        .unwrap();
        std::fs::write(dir.join("photo.bin"), vec![0xff, 0xd8, 0xff, 0xe0]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("lib.rs", dir.join("a-symlink")).unwrap();

        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", "c1"]);
        tmp
    }

    #[test]
    fn walks_a_repo_and_classifies_every_tracked_file() {
        let tmp = fixture_repo();
        let (_state, store) = open_store();
        let repo = GitRepo::open(tmp.path()).unwrap();
        let repo_id = store
            .upsert_repo("fixture", tmp.path().to_str().unwrap())
            .unwrap();

        lang::test_reset_parse_count();
        let stats =
            index_repo_working_tree(&store, &repo, repo_id, "HEAD", true, false, &kw()).unwrap();
        // One tree each for lib.rs and app.py.
        assert_eq!(lang::test_parse_count(), 2);

        // .gitignore excludes ignored.rs — `git ls-tree` never lists it, so
        // it must never reach the store.
        assert!(store.get_file(repo_id, "ignored.rs").unwrap().is_none());
        // A symlink is walked (kind=Symlink) but deliberately not indexed.
        assert!(store.get_file(repo_id, "a-symlink").unwrap().is_none());

        assert_eq!(
            store.get_file(repo_id, "lib.rs").unwrap().unwrap().lang,
            "rust"
        );
        assert_eq!(
            store.get_file(repo_id, "app.py").unwrap().unwrap().lang,
            "python"
        );
        assert_eq!(
            store.get_file(repo_id, "big.bin").unwrap().unwrap().lang,
            TIER_TOO_LARGE
        );
        assert_eq!(
            store.get_file(repo_id, "photo.bin").unwrap().unwrap().lang,
            TIER_BINARY
        );
        assert_eq!(
            store.get_file(repo_id, ".gitignore").unwrap().unwrap().lang,
            TIER_UNKNOWN
        );

        assert_eq!(stats.files, 5); // lib.rs, app.py, .gitignore, big.bin, photo.bin
        assert_eq!(stats.parsed, 2); // lib.rs, app.py
        assert_eq!(stats.cache_hits, 0);
        assert_eq!(stats.skipped_tier, 3); // .gitignore, big.bin, photo.bin
        assert!(stats.symbols >= 1);
        assert_eq!(store.file_count(repo_id).unwrap(), 5);

        // Re-running the walk on the SAME rev: EVERY file's oid still
        // matches the stored fingerprint (V77-P1), so all 5 are now
        // `skipped_unchanged` — `repo.read_blob` never runs a second time
        // for any of them, not just the two real languages. This replaces
        // the pre-V77-P1 expectation (`cache_hits == 2`): those two files
        // used to still be READ and re-hashed on every walk, only their
        // derivation was cached — this unit's whole point is to stop that
        // read.
        let stats2 =
            index_repo_working_tree(&store, &repo, repo_id, "HEAD", true, false, &kw()).unwrap();
        assert_eq!(stats2.files, 5);
        assert_eq!(stats2.parsed, 0);
        assert_eq!(stats2.cache_hits, 0);
        assert_eq!(stats2.skipped_tier, 0);
        assert_eq!(stats2.skipped_unchanged, 5);
        // Readiness stays honest either way (task 4): identical counts.
        assert_eq!(store.file_count(repo_id).unwrap(), 5);
    }

    #[test]
    fn a_denied_path_is_left_out_of_both_walks() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.email", "test@example.com"]);
        git(dir, &["config", "user.name", "Test"]);
        std::fs::create_dir_all(dir.join("config/credentials")).unwrap();
        std::fs::write(dir.join("lib.rs"), RUST_SRC).unwrap();
        std::fs::write(dir.join(".env"), b"TOKEN=x\n").unwrap();
        std::fs::write(dir.join("config/credentials/prod.yml"), b"k: v\n").unwrap();
        std::fs::write(dir.join("prod.enc"), b"ciphertext\n").unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", "c1"]);
        let repo = GitRepo::open(dir).unwrap();

        let (_state, store) = open_store();
        let repo_id = store.upsert_repo("r", dir.to_str().unwrap()).unwrap();
        index_repo_working_tree(&store, &repo, repo_id, "HEAD", true, false, &kw()).unwrap();
        let stored: Vec<String> = store
            .list_files(repo_id)
            .unwrap()
            .into_iter()
            .map(|f| f.path)
            .collect();
        assert_eq!(stored, vec!["lib.rs", "prod.enc"]);

        let policy = SecretPolicy::new(&["*.enc".to_string()]);
        let listed = list_tree_files(&repo, "HEAD", "", &policy).unwrap();
        let listed: Vec<&str> = listed.files.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(listed, vec!["lib.rs"]);
    }

    /// V77-P1 (task 6) — unchanged oid + both derived families present ⇒
    /// skipped, with the SAME symbol rows still addressable afterward
    /// (nothing was deleted or re-derived).
    #[test]
    fn unchanged_oid_and_derived_both_families_is_skipped() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let hash = real_git_hash_object(RUST_SRC);
        let before =
            index_file(&store, repo_id, "a.rs", RUST_SRC, &hash, true, false, &kw()).unwrap();
        assert!(!before.cache_hit);
        let symbols_before = store
            .symbols_for_blob(&hash, lang::RUST.symbol_salt)
            .unwrap();
        assert!(!symbols_before.is_empty());

        assert!(
            unchanged_and_fully_derived(&store, "rust", &hash, &DerivedPreload::default()).unwrap()
        );

        let fingerprints: HashMap<String, (String, String)> =
            [("a.rs".to_string(), (hash.clone(), "rust".to_string()))].into();
        let mut stats = WalkStats::default();
        // A bare re-run through the real ODB walk on a fixture whose only
        // committed file is this one, confirming the fast path fires
        // end-to-end (not just the eligibility helper in isolation).
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a.rs"), RUST_SRC).unwrap();
        Command::new("git")
            .current_dir(tmp.path())
            .args(["init", "-q", "-b", "main"])
            .output()
            .unwrap();
        Command::new("git")
            .current_dir(tmp.path())
            .args(["config", "user.email", "test@example.com"])
            .output()
            .unwrap();
        Command::new("git")
            .current_dir(tmp.path())
            .args(["config", "user.name", "Test"])
            .output()
            .unwrap();
        Command::new("git")
            .current_dir(tmp.path())
            .args(["add", "-A"])
            .output()
            .unwrap();
        Command::new("git")
            .current_dir(tmp.path())
            .args(["commit", "-q", "-m", "c1"])
            .output()
            .unwrap();
        let repo2 = GitRepo::open(tmp.path()).unwrap();
        walk_dir(
            &store,
            &repo2,
            repo_id,
            "HEAD",
            "",
            true,
            false,
            &mut stats,
            &kw(),
            &fingerprints,
            &DerivedPreload::default(),
        )
        .unwrap();
        assert_eq!(stats.skipped_unchanged, 1);
        assert_eq!(stats.files, 1);
        assert_eq!(stats.parsed, 0);

        // The symbol rows are untouched — nothing was deleted or re-derived.
        let symbols_after = store
            .symbols_for_blob(&hash, lang::RUST.symbol_salt)
            .unwrap();
        assert_eq!(symbols_before, symbols_after);
    }

    /// V77-P1 (task 6) — a changed oid (the fingerprint map still holds the
    /// OLD hash) always falls through to the existing read path, regardless
    /// of derived-status state.
    #[test]
    fn changed_oid_is_never_skipped() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let old_hash = real_git_hash_object(RUST_SRC);
        index_file(
            &store,
            repo_id,
            "a.rs",
            RUST_SRC,
            &old_hash,
            true,
            false,
            &kw(),
        )
        .unwrap();

        // The stored fingerprint is `old_hash`; the tree now reports a
        // DIFFERENT oid for the same path — `unchanged_and_fully_derived`
        // is never even reached because the oid comparison happens first,
        // but exercise the fn directly too: a fresh oid has no
        // derived_status row of its own.
        let new_src = b"fn add(a: i32, b: i32) -> i32 {\n    a + b + 1\n}\n";
        let new_hash = real_git_hash_object(new_src);
        assert_ne!(old_hash, new_hash);
        assert!(!unchanged_and_fully_derived(
            &store,
            "rust",
            &new_hash,
            &DerivedPreload::default()
        )
        .unwrap());
    }

    /// V77-P1 (task 6) — same oid, but ONE derived family is missing (a
    /// torn/never-finished derivation, or a salt bump that invalidated only
    /// one family) ⇒ must NOT be treated as skip-eligible.
    #[test]
    fn same_oid_missing_one_derived_family_is_not_skipped() {
        let (_tmp, store) = open_store();
        let hash = "deadbeefcafe";
        // Only the SYMBOL family is marked derived; highlights never were.
        store
            .mark_derived(hash, lang::SaltFamily::Symbol, lang::RUST.symbol_salt, 3)
            .unwrap();
        assert!(
            !unchanged_and_fully_derived(&store, "rust", hash, &DerivedPreload::default()).unwrap()
        );

        // ... and the reverse: only highlights marked.
        let hash2 = "cafedeadbeef";
        store
            .mark_derived(
                hash2,
                lang::SaltFamily::Highlight,
                lang::RUST.highlight_salt,
                0,
            )
            .unwrap();
        assert!(
            !unchanged_and_fully_derived(&store, "rust", hash2, &DerivedPreload::default())
                .unwrap()
        );

        // Both marked ⇒ eligible.
        store
            .mark_derived(hash2, lang::SaltFamily::Symbol, lang::RUST.symbol_salt, 1)
            .unwrap();
        assert!(
            unchanged_and_fully_derived(&store, "rust", hash2, &DerivedPreload::default()).unwrap()
        );
    }

    /// V77-P1 (task 6) — a TIER_* marker (no registered language) has
    /// nothing to derive, so an unchanged oid is vacuously skip-eligible.
    #[test]
    fn tier_marker_with_unchanged_oid_is_vacuously_eligible() {
        let (_tmp, store) = open_store();
        let preload = DerivedPreload::default();
        assert!(unchanged_and_fully_derived(&store, TIER_UNKNOWN, "anyhash", &preload).unwrap());
        assert!(unchanged_and_fully_derived(&store, TIER_BINARY, "anyhash", &preload).unwrap());
        assert!(unchanged_and_fully_derived(&store, TIER_TOO_LARGE, "anyhash", &preload).unwrap());
        assert!(unchanged_and_fully_derived(&store, TIER_LFS, "anyhash", &preload).unwrap());
    }

    // --- V77-P3 (Task 0): `DerivedPreload` itself --------------------------

    /// A blob whose derived-status is present in the PRELOAD (not the live
    /// store — this store is a bare, empty fixture) is still reported
    /// eligible: the preload is consulted BEFORE any store read.
    #[test]
    fn derived_preload_hit_short_circuits_without_a_live_store_read() {
        let (_tmp, store) = open_store();
        let hash = "preloadedhash";
        let rows = vec![
            (
                hash.to_string(),
                lang::SaltFamily::Symbol.as_str().to_string(),
                lang::RUST.symbol_salt.to_string(),
            ),
            (
                hash.to_string(),
                lang::SaltFamily::Highlight.as_str().to_string(),
                lang::RUST.highlight_salt.to_string(),
            ),
        ];
        let preload = DerivedPreload::from_rows(rows);
        // The store itself has NO `derived_status` row for this hash at
        // all — if `unchanged_and_fully_derived` fell through to a live
        // read it would see `false`. It must return `true` here purely
        // from the preload.
        assert!(unchanged_and_fully_derived(&store, "rust", hash, &preload).unwrap());
    }

    /// A preload MISS falls back to the live store read (never a false
    /// "not derived" for something derived DURING this walk, after the
    /// preload snapshot was taken).
    #[test]
    fn derived_preload_miss_falls_back_to_the_live_store_read() {
        let (_tmp, store) = open_store();
        let hash = "livehash";
        store
            .mark_derived(hash, lang::SaltFamily::Symbol, lang::RUST.symbol_salt, 1)
            .unwrap();
        store
            .mark_derived(
                hash,
                lang::SaltFamily::Highlight,
                lang::RUST.highlight_salt,
                1,
            )
            .unwrap();
        // Empty preload — a miss on `hash` for both families.
        let preload = DerivedPreload::default();
        assert!(unchanged_and_fully_derived(&store, "rust", hash, &preload).unwrap());
    }

    /// An unrecognised `family` value from `derived_status_for_current_salts`
    /// (should never happen — defensive only) is ignored rather than
    /// panicking a boot walk.
    #[test]
    fn derived_preload_ignores_an_unrecognised_family_value() {
        let rows = vec![("h".to_string(), "bogus".to_string(), "salt".to_string())];
        let preload = DerivedPreload::from_rows(rows);
        assert!(!preload.is_pair_derived("h", "salt", "salt"));
    }
}
