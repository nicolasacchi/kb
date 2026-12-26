//! F3a — relocate engine: move/rename an artifact WITHOUT losing
//! identity-keyed state (comments, history, lists, edges, sessions, …).
//!
//! Artifact ids are path-derived ([`crate::ids::ArtifactId::from_path`]),
//! so a rename is a *new* id. This module:
//!
//! 1. writes a durable `moves` intent row,
//! 2. renames the source file + `.review` / `.attachments` sidecars under
//!    the per-kb `review_lock` (invariant #6),
//! 3. re-keys lance (preserve embedding) + sqlite dependents in ONE
//!    storage-actor write-lane message (invariant #17 — actor-direct, not
//!    IngestSink),
//! 4. guards the watcher race (in-memory pending set + durable moves table)
//!    so a Debounced `Deleted` for the old path never cascades the just-
//!    migrated state away.
//!
//! Folder batching is [`relocate_folder`]: deterministic source-rel order,
//! stop-on-first-error, best-effort empty-dir prune.
//!
//! Startup replay ([`replay_incomplete_moves`]) **converges**: the lance step
//! is already idempotent (stored `new_id` + matching `content_hash`
//! skips the copy; UPDATEs are idempotent), transient sqlite errors retry
//! on the next boot, and the list-entry tombstone collision (F3c T1) was
//! the only known deterministic abort — removed via `UPDATE OR REPLACE`.
//!
//! A file renamed outside the daemon goes through the same steps without the
//! file rename: see `crate::follow`.

use crate::events::EventBus;
use crate::extmap::ExtensionMap;
use crate::ids::ArtifactId;
use crate::indexer::DedupCache;
use crate::paths::{canonical_abs, doc_rel_path, doc_rel_path_from_canonical, resolve_in_root};
use crate::review::{self, ReviewFile};
use crate::storage::actor::DocMove;
use crate::storage::StorageHandle;
use crate::types::KbName;
use crate::watcher::is_skipped;
use crate::{Error, Result};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex as AsyncMutex;

/// Grace / TTL for the in-memory pending-moves set and for durable
/// "recently completed" delete suppression. Must exceed the watcher's
/// 400 ms debounce so a post-rename `Deleted` still sees the guard.
pub const PENDING_MOVES_TTL: Duration = Duration::from_secs(10);

/// Same window expressed in whole seconds for the sqlite grace check.
pub const MOVES_DELETE_GRACE_SECS: i64 = 10;

/// `completed_at` of a move that never took place. It lies outside the delete
/// grace, or a real delete of the old path would be ignored, and
/// [`moves_lookup`] skips it, or the old path would lead to a document that has
/// nothing to do with it.
pub(crate) const MOVE_ABANDONED_AT: i64 = 0;

/// Outcome of a successful single-file relocate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelocateOutcome {
    pub old_id: String,
    pub new_id: String,
    pub old_rel: String,
    pub new_rel: String,
    /// DISTINCT list_ids whose `list_entries` rows were rekeyed (for
    /// `list.updated` SSE). Empty when the doc was on no reading list.
    pub affected_list_ids: Vec<String>,
}

/// Per-item result for [`relocate_folder`].
#[derive(Debug, Clone)]
pub struct FolderRelocateItem {
    pub outcome: RelocateOutcome,
}

/// What [`relocate_folder`] did with everything under the folder.
#[derive(Debug, Clone, Default)]
pub struct FolderRelocate {
    pub items: Vec<FolderRelocateItem>,
    /// Files without a document (images, data, not indexed yet) that moved
    /// along, as `(old, new)` source-relative paths.
    pub files_moved: Vec<(String, String)>,
    /// Files that are still in the old folder, with the reason.
    pub left_behind: Vec<(String, String)>,
}

/// Context the daemon (or tests) pass into relocate ops.
pub struct RelocateCtx {
    pub storage: StorageHandle,
    /// Absolute (or canonicalisable) corpus root.
    pub source_root: PathBuf,
    /// Per-kb `.review` directory (`<state>/<kb>/.review`).
    pub review_dir: PathBuf,
    /// Per-kb comment lock (invariant #6). `None` only in pure unit tests
    /// that never race a comment route.
    pub review_lock: Option<Arc<AsyncMutex<()>>>,
    /// In-memory race guard (shared with the indexer delete path).
    pub pending: Arc<PendingMoves>,
    /// Shared indexer [`DedupCache`] (id → [`crate::indexer::IndexedMeta`]).
    /// Rekeyed after a successful move so the post-rename `Created` event
    /// hits the content-hash pre-gate (no re-embed). `None` only in pure
    /// unit tests that do not exercise the cache.
    pub dedup: Option<DedupCache>,
    /// The kb's resolved extension map. A move target must be a name this
    /// map indexes, like every other file the daemon creates in a corpus.
    pub extensions: ExtensionMap,
    /// The kb's configured `skip_patterns`: a folder move must not bring a file
    /// into the index that they keep out.
    pub skip_patterns: Vec<String>,
    /// Kb name (for review-file rewrite / logging only).
    pub kb: KbName,
}

/// In-memory pending-move set: absolute paths (old + new) registered
/// before the FS rename, consulted by [`should_suppress_delete`]. Entries
/// expire after [`PENDING_MOVES_TTL`] so a crashed relocate can't suppress
/// a real delete forever.
#[derive(Debug, Default)]
pub struct PendingMoves {
    /// path (lossy string of absolute path) → registered_at
    inner: Mutex<HashMap<String, Instant>>,
}

/// Process-wide pending-moves guard shared by relocate + the indexer's
/// `process_delete`. One set per process is correct for kb's single-operator
/// multi-kb-in-one-daemon model (paths are absolute, so kb roots don't collide).
pub fn shared_pending() -> Arc<PendingMoves> {
    static P: OnceLock<Arc<PendingMoves>> = OnceLock::new();
    P.get_or_init(|| Arc::new(PendingMoves::new())).clone()
}

impl PendingMoves {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    /// Register both endpoints of a pending relocate.
    pub fn register(&self, old_abs: &Path, new_abs: &Path) {
        let now = Instant::now();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.insert(path_key(old_abs), now);
        g.insert(path_key(new_abs), now);
    }

    /// Drop both endpoints (called after the grace sleep, or immediately
    /// when the caller prefers explicit cleanup).
    pub fn unregister(&self, old_abs: &Path, new_abs: &Path) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.remove(&path_key(old_abs));
        g.remove(&path_key(new_abs));
    }

    /// True when `path` is still within the TTL window.
    pub fn is_pending(&self, path: &Path) -> bool {
        self.expire_and_check(&path_key(path))
    }

    fn expire_and_check(&self, key: &str) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        g.retain(|_, t| now.duration_since(*t) < PENDING_MOVES_TTL);
        g.contains_key(key)
    }
}

fn path_key(p: &Path) -> String {
    // Prefer canonical form so watcher events and relocate register match.
    // When the file is already gone (post-rename Deleted), canonicalize the
    // parent and re-join the file name so the key still matches what
    // `register` wrote while the source existed.
    if let Ok(c) = p.canonicalize() {
        return c.to_string_lossy().into_owned();
    }
    if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
        if let Ok(pc) = parent.canonicalize() {
            return pc.join(name).to_string_lossy().into_owned();
        }
    }
    p.to_string_lossy().into_owned()
}

pub(crate) fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Normalise a source-relative path to the form the indexer hashes into an
/// artifact id: forward slashes, no empty and no `.` components. Refuses an
/// absolute path and a `..` component.
fn normalize_rel(rel: &str) -> Result<String> {
    let clean = rel.trim().replace('\\', "/");
    if clean.starts_with('/') {
        return Err(Error::BadRequest(format!(
            "path must be relative to the corpus folder: {rel}"
        )));
    }
    let mut parts = Vec::new();
    for part in clean.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                return Err(Error::BadRequest(format!("path escapes the corpus: {rel}")));
            }
            p => parts.push(p),
        }
    }
    if parts.is_empty() {
        return Err(Error::BadRequest("empty source-relative path".into()));
    }
    Ok(parts.join("/"))
}

/// May a move create a file called `rel` (already normalised)? Other tools
/// obey files by name (`.git/config`, `.envrc`, `.claude/settings.json`), so
/// a target must have no component that starts with a dot and must carry an
/// extension this kb indexes.
fn check_target_name(rel: &str, extensions: &ExtensionMap) -> Result<()> {
    if rel.chars().any(char::is_control) {
        return Err(Error::BadRequest(
            "move target must not contain control characters".into(),
        ));
    }
    if rel.split('/').any(|c| c.starts_with('.')) {
        return Err(Error::BadRequest(format!(
            "move target must not have a part that starts with a dot: {rel}"
        )));
    }
    if !extensions.is_indexable(Path::new(rel)) {
        return Err(Error::BadRequest(format!(
            "move target has no extension this kb indexes: {rel}"
        )));
    }
    Ok(())
}

/// Check a normalised move target and resolve it to `(absolute, source-rel)`
/// with every link followed. The source-rel form is derived from where the
/// file lands, so the id hashed from it is the one the indexer derives. The
/// name is checked twice: a link may lead to a folder its own name does not
/// show.
fn resolve_target(
    root_canon: &Path,
    rel: &str,
    extensions: &ExtensionMap,
) -> Result<(PathBuf, String)> {
    check_target_name(rel, extensions)?;
    let (abs, landed) = landing(root_canon, rel)?;
    check_target_name(&landed, extensions)?;
    Ok((abs, landed))
}

/// Where a file written to `rel` ends up, as `(absolute, source-rel)`, with
/// every link followed.
fn landing(root_canon: &Path, rel: &str) -> Result<(PathBuf, String)> {
    let abs = resolve_in_root(root_canon, &root_canon.join(rel))?;
    let landed = doc_rel_path_from_canonical(&abs.to_string_lossy(), root_canon);
    Ok((abs, landed))
}

/// Does another document's comment state already sit under `id`? A sidecar
/// outlives its document when the document is excluded, and comment routes
/// accept an id no document has. A review file that cannot be read counts:
/// nothing here may assume it is empty.
pub(crate) fn review_state_exists(review_dir: &Path, id: &str) -> bool {
    review_file_in_use(&review_dir.join(format!("{id}.json")))
        || attachments_dir(review_dir, id).is_some_and(|d| attachments_in_use(&d))
}

fn review_file_in_use(path: &Path) -> bool {
    match review::load(path) {
        Ok(None) => false,
        Ok(Some(f)) => !f.comments.is_empty() || f.verdict.is_some(),
        Err(_) => true,
    }
}

fn attachments_dir(review_dir: &Path, id: &str) -> Option<PathBuf> {
    Some(review_dir.parent()?.join(".attachments").join(id))
}

/// True when the directory holds anything beside its manifest (an emptied
/// manifest is all that is left once every attachment was collected).
fn attachments_in_use(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|rd| rd.flatten().any(|e| e.file_name() != "_manifest.json"))
}

/// Public redirect helper for the later HTTP task: resolve `old_id` or
/// `old_rel` through the moves log (newest row wins; chains A→B→C resolve
/// to C).
pub async fn moves_lookup(
    storage: &StorageHandle,
    old_id_or_rel: &str,
) -> Result<Option<(String, String)>> {
    storage.moves_lookup(old_id_or_rel.to_string()).await
}

/// Re-key an artifact_id→T map (the indexer's DedupCache is one such map).
pub fn rekey_id_map<T>(map: &mut HashMap<String, T>, old_id: &str, new_id: &str) {
    if let Some(v) = map.remove(old_id) {
        map.insert(new_id.to_string(), v);
    }
}

/// Two-layer delete suppression: in-memory pending set OR durable moves
/// table (incomplete / recent). Used by the indexer's `process_delete`.
pub async fn should_suppress_delete(
    storage: &StorageHandle,
    pending: Option<&PendingMoves>,
    path: &Path,
    source_root: &Path,
) -> bool {
    if let Some(p) = pending {
        if p.is_pending(path) {
            return true;
        }
    }
    let rel = doc_rel_path(&path.to_string_lossy(), source_root);
    if rel.is_empty() {
        return false;
    }
    match storage
        .moves_suppresses_delete(rel, unix_now(), MOVES_DELETE_GRACE_SECS)
        .await
    {
        Ok(true) => true,
        Ok(false) => false,
        Err(e) => {
            tracing::warn!(
                path = %path.display(),
                error = %e,
                "moves_suppresses_delete failed; not suppressing",
            );
            false
        }
    }
}

/// Move one indexed artifact to a new source-relative path, migrating all
/// identity-keyed state. Validate-first: a failed validate never writes an
/// intent row.
///
/// The target is refused (`BadRequest`) when it leaves the corpus, has a part
/// that starts with a dot, or carries an extension the kb does not index; and
/// (`Conflict`) when a file, or another document's comments, are already
/// there.
///
/// Holds the per-kb `review_lock` for the whole validate → intent → rename →
/// sidecar window so concurrent relocates of the same source cannot both
/// pass validation and leave a dangling intent (the storage actor already
/// serializes the DB phase).
pub async fn relocate_doc(
    ctx: &RelocateCtx,
    old_source_rel: &str,
    new_source_rel: &str,
) -> Result<RelocateOutcome> {
    let old_rel = normalize_rel(old_source_rel)?;
    if new_source_rel.trim().ends_with(['/', '\\']) {
        return Err(Error::BadRequest(format!(
            "move target must name a file, not a folder: {new_source_rel}"
        )));
    }
    let new_rel = normalize_rel(new_source_rel)?;
    // HTML in an `.md` file, or the reverse, would be read by the wrong parser.
    let pipelines = [&old_rel, &new_rel].map(|r| ctx.extensions.pipeline(Path::new(r)));
    if let [Some(old), Some(new)] = pipelines {
        if old != new {
            return Err(Error::BadRequest(format!(
                "a move cannot change the file type: {old_rel} is {}, {new_rel} would be {}",
                old.as_str(),
                new.as_str()
            )));
        }
    }

    // No-op same path (no lock needed).
    if old_rel == new_rel {
        let id = ArtifactId::from_path(&old_rel).as_str().to_string();
        return Ok(RelocateOutcome {
            old_id: id.clone(),
            new_id: id,
            old_rel,
            new_rel,
            affected_list_ids: Vec::new(),
        });
    }

    // Serialize relocates per kb (validate through sidecar rekey). Comment
    // routes share this lock (#6); concurrent move+comment is also ordered.
    let _guard = match &ctx.review_lock {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };

    let root_canon = ctx.source_root.canonicalize().map_err(Error::Io)?;
    let old_abs = root_canon.join(&old_rel);
    resolve_in_root(&root_canon, &old_abs)?;
    let (new_abs, new_rel) = resolve_target(&root_canon, &new_rel, &ctx.extensions)?;

    if !old_abs.is_file() {
        return Err(Error::NotFound(format!(
            "relocate source not found: {old_rel}"
        )));
    }
    if new_abs.exists() {
        return Err(Error::Conflict(format!(
            "relocate target already exists: {new_rel}"
        )));
    }

    // Source must be indexed. Stored path is canonical absolute (invariant #27).
    let old_canon = canonical_abs(&old_abs);
    let old_stored = old_canon.to_string_lossy().to_string();
    let summary = ctx
        .storage
        .get_by_source_path(old_stored.clone())
        .await?
        .ok_or_else(|| Error::NotFound(format!("source not indexed: {old_rel}")))?;

    let old_id = summary.id.clone();
    let new_id = ArtifactId::from_path(&new_rel).as_str().to_string();
    if old_id == new_id {
        // Path-hash collision (vanishingly rare) — refuse rather than no-op
        // a real path change under a shared id.
        return Err(Error::Conflict(format!(
            "old and new paths hash to the same artifact id ({old_id})"
        )));
    }
    if review_state_exists(&ctx.review_dir, &new_id) {
        return Err(Error::Conflict(format!(
            "comments or attachments from another document are stored for {new_rel}; \
             choose another target"
        )));
    }

    let moved_at = unix_now();
    let moves_row_id = ctx
        .storage
        .moves_insert_intent(
            old_id.clone(),
            new_id.clone(),
            old_rel.clone(),
            new_rel.clone(),
            moved_at,
        )
        .await?;

    // Register pending BEFORE the rename so a racing watcher Deleted can't
    // cascade between rename and the actor rekey.
    ctx.pending.register(&old_abs, &new_abs);

    // Post-intent FS prep + rename: on failure the FS never changed, so
    // abandon the intent (set completed_at) — otherwise
    // moves_suppresses_delete would block real deletes of old_rel until
    // the next daemon boot's replay.
    // Parent of target — folder creation is implicit (no mkdir op).
    if let Some(parent) = new_abs.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            abandon_intent(&ctx.storage, &ctx.pending, moves_row_id, &old_abs, &new_abs).await;
            return Err(Error::Io(e));
        }
    }

    if let Err(e) = std::fs::rename(&old_abs, &new_abs) {
        abandon_intent(&ctx.storage, &ctx.pending, moves_row_id, &old_abs, &new_abs).await;
        return Err(Error::Io(e));
    }

    let new_canon = canonical_abs(&new_abs);
    // If the target parent was just created, canonicalize may still work.
    let new_stored = if new_canon.exists() {
        new_canon.to_string_lossy().to_string()
    } else {
        // Fall back to root_canon/join for a stable absolute form.
        root_canon.join(&new_rel).to_string_lossy().to_string()
    };

    let mv = DocMove {
        moves_row_id,
        old_id,
        new_id,
        old_rel,
        new_rel,
        new_path: new_stored,
    };
    let Some((_, result)) = finish_moves(ctx, vec![mv]).await.pop() else {
        return Err(Error::Storage("the move returned no result".into()));
    };
    if result.is_ok() {
        // Keep the pending entries for TTL so late Debounced deletes still
        // skip. Best-effort unregister after the grace window, not awaited.
        let pending = ctx.pending.clone();
        tokio::spawn(async move {
            tokio::time::sleep(PENDING_MOVES_TTL).await;
            pending.unregister(&old_abs, &new_abs);
        });
    }
    result
}

/// The part of a move that follows the file rename: sidecars, storage rekey,
/// dedup cache. The caller holds the `review_lock` and has written the intent
/// rows. No move's new id may be another one's old id. Returns one
/// `(old_id, result)` per move, in no particular order.
///
/// A failed move leaves its intent row incomplete for the startup replay (new
/// path exists → rekey), and until then no delete of the old path runs.
pub(crate) async fn finish_moves(
    ctx: &RelocateCtx,
    moves: Vec<DocMove>,
) -> Vec<(String, Result<RelocateOutcome>)> {
    let mut done = Vec::with_capacity(moves.len());
    let mut rekey = Vec::with_capacity(moves.len());
    for m in moves {
        let sidecars = rekey_review_sidecar(&ctx.review_dir, &m.old_id, &m.new_id, &ctx.kb)
            .and_then(|()| rekey_attachments_dir(&ctx.review_dir, &m.old_id, &m.new_id));
        match sidecars {
            Ok(()) => rekey.push(m),
            Err(e) => done.push((m.old_id, Err(e))),
        }
    }
    if rekey.is_empty() {
        return done;
    }
    let stored = match ctx
        .storage
        .relocate_docs_storage(rekey.clone(), unix_now())
        .await
    {
        Ok(results) => results,
        Err(e) => {
            let message = e.to_string();
            done.extend(
                rekey
                    .into_iter()
                    .map(|m| (m.old_id, Err(Error::Storage(message.clone())))),
            );
            return done;
        }
    };
    for (m, result) in rekey.into_iter().zip(stored) {
        let affected_list_ids = match result {
            Ok(ids) => ids,
            Err(e) => {
                done.push((m.old_id, Err(e)));
                continue;
            }
        };
        // Same content hash under the new id.
        if let Some(dedup) = &ctx.dedup {
            let mut g = dedup.lock().unwrap_or_else(|e| e.into_inner());
            rekey_id_map(&mut *g, &m.old_id, &m.new_id);
        }
        done.push((
            m.old_id.clone(),
            Ok(RelocateOutcome {
                old_id: m.old_id,
                new_id: m.new_id,
                old_rel: m.old_rel,
                new_rel: m.new_rel,
                affected_list_ids,
            }),
        ));
    }
    done
}

/// Emit what a client needs after one successful move: the
/// `artifact.removed` + `artifact.indexed` pair, plus one `list.updated` per
/// reading list whose entries were rekeyed (SPA lists cache keys on
/// `list.updated {kb,id}`). `moved_to` (source-relative) tells a page that shows
/// the old id where the document went.
pub async fn emit_move_events(
    bus: &EventBus,
    storage: &StorageHandle,
    kb: &KbName,
    source_root: &Path,
    out: &RelocateOutcome,
) {
    bus.emit(
        "artifact.removed",
        json!({
            "artifact_id": out.old_id,
            "kb": kb.as_str(),
            "path": source_root.join(&out.old_rel).to_string_lossy(),
            "moved_to": out.new_rel,
        }),
    );
    bus.emit(
        "artifact.indexed",
        json!({
            "artifact_id": out.new_id,
            "kb": kb.as_str(),
            "path": source_root.join(&out.new_rel).to_string_lossy(),
            "change_kind": "moved",
        }),
    );
    // Match lists.rs payload shape: {kb, id, title}.
    for list_id in &out.affected_list_ids {
        let title = match storage.list_get(list_id.clone()).await {
            Ok(Some(row)) => row.title,
            _ => String::new(),
        };
        bus.emit(
            "list.updated",
            json!({
                "kb": kb.as_str(),
                "id": list_id,
                "title": title,
            }),
        );
    }
}

/// Mark a post-intent pre-FS-success failure as abandoned
/// ([`MOVE_ABANDONED_AT`]) so durable delete-suppression does not stick until
/// the next boot.
async fn abandon_intent(
    storage: &StorageHandle,
    pending: &PendingMoves,
    row_id: i64,
    old_abs: &Path,
    new_abs: &Path,
) {
    let _ = storage
        .moves_mark_completed(row_id, MOVE_ABANDONED_AT)
        .await;
    pending.unregister(old_abs, new_abs);
}

/// Rename `.review/<old>.json` → `<new>.json` and rewrite the internal
/// `artifact.id` (and comment `file` fields that still equal the old id).
/// Never destroys comments: when both ids hold some (only a startup replay
/// can meet that, a live move refuses first), both files stay.
fn rekey_review_sidecar(review_dir: &Path, old_id: &str, new_id: &str, _kb: &KbName) -> Result<()> {
    let old_path = review_dir.join(format!("{old_id}.json"));
    let new_path = review_dir.join(format!("{new_id}.json"));
    if !old_path.exists() {
        return Ok(());
    }
    if review_file_in_use(&new_path) {
        tracing::warn!(
            old_id,
            new_id,
            "relocate: the new id already has comments; the old review file is kept",
        );
        return Ok(());
    }
    std::fs::rename(&old_path, &new_path)?;
    // Rewrite internal artifact id (migrate_legacy_id only renames the file).
    if let Some(mut file) = review::load(&new_path)? {
        file.artifact.id = new_id.to_string();
        for c in &mut file.comments {
            if c.file == old_id {
                c.file = new_id.to_string();
            }
        }
        // save_atomic without if-match (we hold the review_lock).
        let _ = review::save_atomic(&new_path, &file, None)?;
    }
    // The stale marks belong to the comments. Losing them is no reason to stop
    // a move: the next reindex finds them again.
    let sidecar = crate::anchors::sidecar_path(review_dir);
    if let Err(e) = crate::anchors::rekey(&sidecar, old_id, new_id) {
        tracing::warn!(old_id, new_id, error = %e, "relocate: failed to rekey the stale anchors");
    }
    Ok(())
}

/// Rename `.attachments/<old>/` → `<new>/` (sibling of `.review/`). Like
/// [`rekey_review_sidecar`], keeps both when both hold attachments.
fn rekey_attachments_dir(review_dir: &Path, old_id: &str, new_id: &str) -> Result<()> {
    let (Some(old_dir), Some(new_dir)) = (
        attachments_dir(review_dir, old_id),
        attachments_dir(review_dir, new_id),
    ) else {
        return Ok(());
    };
    if !old_dir.exists() {
        return Ok(());
    }
    if attachments_in_use(&new_dir) {
        tracing::warn!(
            old_id,
            new_id,
            "relocate: the new id already has attachments; the old directory is kept",
        );
        return Ok(());
    }
    if new_dir.exists() {
        std::fs::remove_dir_all(&new_dir)?;
    }
    if let Some(parent) = new_dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(&old_dir, &new_dir)?;
    Ok(())
}

/// Relocate every indexed doc under `old_folder_rel` into `new_folder_rel`
/// (prefix rewrite), and then the other files, so that a page keeps the images
/// next to it. Deterministic order (sorted source-rel). Every target is checked
/// before the first file moves, so a refused name or a taken path leaves the
/// folder as it was. After that it stops on the first document that fails;
/// completed items are fully consistent. A file that cannot move is reported
/// ([`FolderRelocate::left_behind`]). Best-effort prune of now-empty old
/// directories. A folder without a document is not touched.
pub async fn relocate_folder(
    ctx: &RelocateCtx,
    old_folder_rel: &str,
    new_folder_rel: &str,
) -> Result<FolderRelocate> {
    let old_folder = normalize_rel(old_folder_rel)?;
    let new_folder = normalize_rel(new_folder_rel)?;
    let root = ctx.source_root.canonicalize().map_err(Error::Io)?;

    let docs = ctx.storage.list_docs(u32::MAX).await?;
    let mut matches: Vec<(String, String)> = Vec::new(); // (stored_path, old_rel)
    for d in docs {
        let rel = doc_rel_path(&d.path, &root);
        if rel == old_folder || rel.starts_with(&format!("{old_folder}/")) {
            matches.push((d.path, rel));
        }
    }
    matches.sort_by(|a, b| a.1.cmp(&b.1));

    let mut plan = Vec::with_capacity(matches.len());
    for (_path, old_rel) in matches {
        // A doc whose own path IS the folder argument takes the new name.
        let new_rel = match old_rel.strip_prefix(&format!("{old_folder}/")) {
            Some(suffix) => format!("{new_folder}/{suffix}"),
            None => new_folder.clone(),
        };
        if new_rel != old_rel {
            resolve_target(&root, &new_rel, &ctx.extensions)?;
        }
        plan.push((old_rel, new_rel));
    }

    let mut out = FolderRelocate::default();
    if plan.is_empty() {
        return Ok(out);
    }
    let stays = old_folder == new_folder;
    let docs: HashSet<String> = plan.iter().map(|(old, _)| old.clone()).collect();
    let (files, left_behind) = if stays {
        Default::default()
    } else {
        other_files(ctx, &root, &old_folder, &new_folder, &docs).await?
    };
    out.left_behind = left_behind;
    let files: Vec<(String, String)> = files
        .into_iter()
        .map(|old| {
            let new = under_new_folder(&old, &old_folder, &new_folder);
            (old, new)
        })
        .collect();
    for (old_rel, new_rel) in &plan {
        // A folder can move into itself: a path that is free by then is fine.
        let freed = stays || (docs.contains(new_rel) && new_rel < old_rel);
        refuse_taken(&root, new_rel, freed)?;
    }
    let file_set: HashSet<&str> = files.iter().map(|(old, _)| old.as_str()).collect();
    for (old_rel, new_rel) in &files {
        let freed =
            docs.contains(new_rel) || (file_set.contains(new_rel.as_str()) && new_rel < old_rel);
        refuse_taken(&root, new_rel, freed)?;
        let (_, landed) = landing(&root, new_rel)?;
        let new_id = ArtifactId::from_path(&landed);
        if ctx.extensions.is_indexable(Path::new(new_rel))
            && review_state_exists(&ctx.review_dir, new_id.as_str())
        {
            return Err(Error::Conflict(format!(
                "comments or attachments from another document are stored for {new_rel}; \
                 choose another target"
            )));
        }
    }

    for (old_rel, new_rel) in plan {
        let outcome = relocate_doc(ctx, &old_rel, &new_rel).await?;
        out.items.push(FolderRelocateItem { outcome });
    }
    for (old_rel, new_rel) in files {
        match move_file(&root.join(&old_rel), &root.join(&new_rel)) {
            Ok(()) => out.files_moved.push((old_rel, new_rel)),
            Err(e) => {
                tracing::warn!(kb = %ctx.kb, %old_rel, error = %e, "folder move: a file stayed behind");
                out.left_behind.push((old_rel, e.to_string()));
            }
        }
    }
    out.left_behind.sort();

    // Best-effort prune empty directories under the old folder.
    let old_abs = root.join(&old_folder);
    prune_empty_dirs(&old_abs);

    Ok(out)
}

/// The files under `folder` that are no document of the move, as
/// `(to move, (left behind, reason))`, each sorted.
///
/// Names that start with a dot stay: other tools obey them where they are (see
/// [`check_target_name`]). A temporary file of [`crate::fsx::write_atomic`]
/// stays for the writer that is about to rename it. So does a file whose state
/// is stored under its path: an excluded one would come back into the index
/// under a new name, and comments kept without a document would lose their
/// file. A file that a skip pattern keeps out of the index stays when no
/// pattern covers the place it would land in. A file that a link in the new
/// folder would put into a dot directory (`.git/hooks`) stays too, and so does a
/// directory that cannot be read, unless it holds a document of the move: that
/// one could not move either, and the folder is left as it was.
async fn other_files(
    ctx: &RelocateCtx,
    root: &Path,
    folder: &str,
    new_folder: &str,
    docs: &HashSet<String>,
) -> Result<(Vec<String>, Vec<(String, String)>)> {
    let excluded: HashSet<String> = ctx
        .storage
        .list_exclusions()
        .await?
        .into_iter()
        .map(|row| row.path)
        .collect();
    let (root, docs) = (root.to_path_buf(), docs.clone());
    let (old_folder, new_folder) = (folder.to_string(), new_folder.to_string());
    let skips = ctx.skip_patterns.clone();
    let review_dir = ctx.review_dir.clone();
    let walk = move || {
        let skipped = |rel: &str| is_skipped(&root.join(rel), &root, &skips);
        let (mut files, mut left) = (Vec::new(), Vec::new());
        let mut entries = walkdir::WalkDir::new(root.join(&old_folder))
            .min_depth(1)
            .sort_by_file_name()
            .into_iter();
        while let Some(entry) = entries.next() {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    let unread = e
                        .path()
                        .map(|p| doc_rel_path_from_canonical(&p.to_string_lossy(), &root))
                        .filter(|rel| {
                            let inside = format!("{rel}/");
                            *rel != old_folder && !docs.iter().any(|d| d.starts_with(&inside))
                        });
                    let Some(rel) = unread else {
                        return Err(Error::Io(e.into()));
                    };
                    left.push((rel, format!("cannot be read: {}", std::io::Error::from(e))));
                    continue;
                }
            };
            let rel = doc_rel_path_from_canonical(&entry.path().to_string_lossy(), &root);
            let is_dir = entry.file_type().is_dir();
            if entry.file_name().to_string_lossy().starts_with('.') {
                if is_dir {
                    entries.skip_current_dir();
                }
                left.push((rel, "its name starts with a dot".to_string()));
            } else if is_dir || docs.contains(&rel) {
            } else if entry.file_name().to_string_lossy().contains(".tmp.") {
                left.push((rel, "a temporary file".to_string()));
            } else if !entry.file_type().is_file() {
                left.push((rel, "not a regular file".to_string()));
            } else if excluded.contains(&rel) {
                left.push((rel, "excluded from the index".to_string()));
            } else if review_state_exists(&review_dir, ArtifactId::from_path(&rel).as_str()) {
                left.push((rel, "has comments but no document".to_string()));
            } else {
                let new_rel = under_new_folder(&rel, &old_folder, &new_folder);
                let (_, landed) = landing(&root, &new_rel)?;
                if landed.split('/').any(|part| part.starts_with('.')) {
                    left.push((
                        rel,
                        "a link in the new folder leads into a dot directory".to_string(),
                    ));
                } else if skipped(&rel) && !skipped(&landed) {
                    left.push((
                        rel,
                        "skip_patterns keep it out of the index here, but not in the new folder"
                            .to_string(),
                    ));
                } else {
                    files.push(rel);
                }
            }
        }
        files.sort();
        Ok((files, left))
    };
    tokio::task::spawn_blocking(walk)
        .await
        .map_err(|e| Error::Storage(format!("walk of the folder failed: {e}")))?
}

/// `rel` is a path under `old_folder`.
fn under_new_folder(rel: &str, old_folder: &str, new_folder: &str) -> String {
    format!("{new_folder}{}", &rel[old_folder.len()..])
}

/// `freed`: what is there now moves away first. A file where a folder is needed
/// is refused in any case: the folders are made before that file could go.
fn refuse_taken(root: &Path, rel: &str, freed: bool) -> Result<()> {
    if !freed && root.join(rel).symlink_metadata().is_ok() {
        return Err(Error::Conflict(format!(
            "relocate target already exists: {rel}"
        )));
    }
    let parents = rel.match_indices('/').map(|(end, _)| &rel[..end]);
    for parent in parents {
        if root.join(parent).metadata().is_ok_and(|m| !m.is_dir()) {
            return Err(Error::Conflict(format!(
                "relocate target {rel} needs a folder where there is a file: {parent}"
            )));
        }
    }
    Ok(())
}

/// Rename that never replaces a file: a link fails when the name is taken.
/// Where the file system has no hard links, look first.
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::hard_link(from, to) {
        Ok(()) => std::fs::remove_file(from),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
        Err(_) if to.symlink_metadata().is_ok() => Err(std::io::ErrorKind::AlreadyExists.into()),
        Err(_) => std::fs::rename(from, to),
    }
}

/// Stays out of what [`other_files`] leaves behind: a link (its target may be
/// outside the corpus) and a directory whose name starts with a dot (git needs
/// its empty ones).
fn prune_empty_dirs(dir: &Path) {
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return;
    }
    // Depth-first: prune children first.
    if let Ok(rd) = std::fs::read_dir(dir) {
        for ent in rd.flatten() {
            if !ent.file_name().to_string_lossy().starts_with('.') {
                prune_empty_dirs(&ent.path());
            }
        }
    }
    if let Ok(mut rd) = std::fs::read_dir(dir) {
        if rd.next().is_none() {
            let _ = std::fs::remove_dir(dir);
        }
    }
}

/// Startup replay: for every incomplete moves row, if the new path exists
/// re-run the actor migration (idempotent); if the rename never happened,
/// mark the row completed (abandoned) so it never suppresses a real delete.
/// Also abandoned: a move whose old id belongs to a new document by now, or
/// that one's state would move instead.
pub async fn replay_incomplete_moves(ctx: &RelocateCtx) -> Result<usize> {
    let rows = ctx.storage.moves_list_incomplete().await?;
    let root = match ctx.source_root.canonicalize() {
        Ok(r) => r,
        Err(_) => return Ok(0),
    };
    let stored: HashMap<String, String> = if rows.iter().any(|r| root.join(&r.old_rel).exists()) {
        let hashes = ctx.storage.list_content_hashes().await?;
        hashes.into_iter().map(|(id, hash, _)| (id, hash)).collect()
    } else {
        HashMap::new()
    };
    let mut fixed = 0usize;
    for row in rows {
        let new_abs = root.join(&row.new_rel);
        let now = unix_now();
        // With a file at the old path, the row stored under the old id is the
        // moved document's only if it has the moved file's content. Without a
        // row nobody has taken the id.
        let taken = root.join(&row.old_rel).exists()
            && stored.get(&row.old_id).is_some_and(|hash| {
                std::fs::read(&new_abs)
                    .is_ok_and(|b| ArtifactId::from_html_bytes(&b).as_str() != hash.as_str())
            });
        if new_abs.is_file() && !taken {
            let new_stored = canonical_abs(&new_abs).to_string_lossy().to_string();
            // Re-run actor steps; UPDATEs + the stored-new-id guard make this
            // idempotent.
            let mv = DocMove {
                moves_row_id: row.id,
                old_id: row.old_id.clone(),
                new_id: row.new_id.clone(),
                old_rel: row.old_rel.clone(),
                new_rel: row.new_rel.clone(),
                new_path: new_stored,
            };
            let rekeyed = ctx.storage.relocate_docs_storage(vec![mv], now).await;
            if let Err(e) = rekeyed.and_then(|r| r.into_iter().collect::<Result<Vec<_>>>()) {
                tracing::warn!(
                    moves_id = row.id,
                    old_rel = %row.old_rel,
                    error = %e,
                    "moves startup replay: actor rekey failed",
                );
                continue;
            }
            // Sidecars: best-effort rekey if still under old id.
            let _ = rekey_review_sidecar(&ctx.review_dir, &row.old_id, &row.new_id, &ctx.kb);
            let _ = rekey_attachments_dir(&ctx.review_dir, &row.old_id, &row.new_id);
            // Dedup rekey if the old source is gone.
            if let Some(dedup) = &ctx.dedup {
                let mut g = dedup.lock().unwrap_or_else(|e| e.into_inner());
                rekey_id_map(&mut *g, &row.old_id, &row.new_id);
            }
            fixed += 1;
            tracing::info!(
                moves_id = row.id,
                old_rel = %row.old_rel,
                new_rel = %row.new_rel,
                "moves startup replay: completed incomplete relocate",
            );
        } else {
            // Rename never happened (or both gone, or the old id is taken) —
            // abandon the intent.
            ctx.storage
                .moves_mark_completed(row.id, MOVE_ABANDONED_AT)
                .await?;
            tracing::warn!(
                moves_id = row.id,
                old_rel = %row.old_rel,
                new_rel = %row.new_rel,
                old_id_taken = taken,
                "moves startup replay: abandoned incomplete intent (new path missing, or a new \
                 document under the old one)",
            );
            fixed += 1;
        }
    }
    Ok(fixed)
}

/// List indexed docs under a folder (test / folder-batch helper).
pub async fn list_indexed_under_folder(
    storage: &StorageHandle,
    source_root: &Path,
    folder_rel: &str,
) -> Result<Vec<String>> {
    let folder = normalize_rel(folder_rel)?;
    let root = source_root.canonicalize().map_err(Error::Io)?;
    let docs = storage.list_docs(u32::MAX).await?;
    let mut rels: Vec<String> = docs
        .into_iter()
        .filter_map(|d| {
            let rel = doc_rel_path(&d.path, &root);
            if rel == folder || rel.starts_with(&format!("{folder}/")) {
                Some(rel)
            } else {
                None
            }
        })
        .collect();
    rels.sort();
    // Dedup.
    let mut seen = HashSet::new();
    rels.retain(|r| seen.insert(r.clone()));
    Ok(rels)
}

// Silence unused import if ReviewFile is only used via load/save.
#[allow(dead_code)]
fn _review_file_type_anchor(_: &ReviewFile) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lists::{NewListEntry, PositionSpec};
    use crate::storage::schema::{ChunkDoc, Doc};
    use crate::storage::StorageActor;
    use crate::types::KbName;

    struct Fixture {
        _tmp: tempfile::TempDir,
        ctx: RelocateCtx,
        source_root: PathBuf,
        review_dir: PathBuf,
        state_root: PathBuf,
    }

    async fn setup() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let source_root = tmp.path().join("corpus");
        let state_root = tmp.path().join("state");
        let review_dir = state_root.join(".review");
        std::fs::create_dir_all(&source_root).unwrap();
        std::fs::create_dir_all(&review_dir).unwrap();
        std::fs::create_dir_all(state_root.join(".attachments")).unwrap();

        let lance = tmp.path().join("lance");
        let sqlite = tmp.path().join("index.db");
        // Embedding dim 4 for small test vectors.
        let storage = StorageActor::spawn(lance, sqlite, Some(4)).await.unwrap();

        let kb = KbName::new("testkb").unwrap();
        // Use the process-wide pending set so process_delete_for_test sees
        // the same registrations relocate_doc writes.
        let pending = shared_pending();
        let dedup = crate::indexer::empty_dedup_cache();
        let ctx = RelocateCtx {
            storage,
            source_root: source_root.clone(),
            review_dir: review_dir.clone(),
            review_lock: Some(Arc::new(AsyncMutex::new(()))),
            pending,
            dedup: Some(dedup),
            extensions: ExtensionMap::default(),
            skip_patterns: Vec::new(),
            kb,
        };
        Fixture {
            _tmp: tmp,
            ctx,
            source_root,
            review_dir,
            state_root,
        }
    }

    fn write_html(root: &Path, rel: &str, body: &str) -> PathBuf {
        let abs = root.join(rel);
        if let Some(p) = abs.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        let html = format!(
            "<!doctype html><html><head><title>{rel}</title></head>\
             <body><h1 id=\"top\">{body}</h1></body></html>"
        );
        std::fs::write(&abs, html).unwrap();
        abs
    }

    async fn index_file(fx: &Fixture, rel: &str, emb: Option<Vec<f32>>) -> (String, PathBuf) {
        let abs = write_html(&fx.source_root, rel, rel);
        let canon = canonical_abs(&abs);
        let id = ArtifactId::from_path(rel).as_str().to_string();
        let mut doc = Doc::placeholder(id.clone(), canon.to_string_lossy().to_string());
        doc.title = rel.to_string();
        doc.body = format!("body of {rel}");
        doc.embedding = emb;
        doc.content_hash = Some("hashhashhash".into());
        fx.ctx.storage.upsert_doc(doc).await.unwrap();
        // One chunk with embedding so rekey is observable.
        let chunks = vec![ChunkDoc {
            chunk_id: format!("{id}#0"),
            doc_id: id.clone(),
            chunk_idx: 0,
            text: format!("chunk for {rel}"),
            embedding: Some(vec![0.1, 0.2, 0.3, 0.4]),
        }];
        fx.ctx
            .storage
            .upsert_chunks(id.clone(), chunks)
            .await
            .unwrap();
        if let Some(dedup) = &fx.ctx.dedup {
            dedup.lock().unwrap().insert(
                id.clone(),
                crate::indexer::IndexedMeta {
                    content_hash: "hashhashhash".into(),
                    mtime_unix: Some(1_700_000_000),
                },
            );
        }
        (id, abs)
    }

    #[tokio::test]
    async fn relocate_moves_file_review_and_attachments() {
        let fx = setup().await;
        let (old_id, _) = index_file(&fx, "notes/a.html", Some(vec![1.0, 0.0, 0.0, 0.0])).await;

        // Seed review sidecar + attachment.
        let mut review = ReviewFile::empty_skeleton(&fx.ctx.kb, &old_id, "a");
        review.comments.push(crate::review::Comment {
            id: "c_test".into(),
            status: crate::review::CommentStatus::Open,
            file: old_id.clone(),
            file_label: "a".into(),
            anchor: crate::review::Anchor::Section {
                id: "top".into(),
                tag: None,
                snippet: None,
            },
            author: crate::review::Author::You,
            body: "hello".into(),
            created_at: chrono::Utc::now(),
            edited_at: None,
            replies: vec![],
            choices: vec![],
            attachments: vec![],
            user: None,
            tags: Vec::new(),
            private: false,
        });
        let old_review = fx.review_dir.join(format!("{old_id}.json"));
        review::save_atomic(&old_review, &review, None).unwrap();
        let att_dir = fx.state_root.join(".attachments").join(&old_id);
        std::fs::create_dir_all(&att_dir).unwrap();
        std::fs::write(att_dir.join("blob"), b"x").unwrap();

        let out = relocate_doc(&fx.ctx, "notes/a.html", "archive/a.html")
            .await
            .unwrap();
        assert_eq!(out.old_id, old_id);
        assert_ne!(out.new_id, old_id);
        assert_eq!(out.new_rel, "archive/a.html");

        assert!(!fx.source_root.join("notes/a.html").exists());
        assert!(fx.source_root.join("archive/a.html").is_file());
        assert!(!old_review.exists());
        let new_review = fx.review_dir.join(format!("{}.json", out.new_id));
        assert!(new_review.exists());
        let loaded = review::load(&new_review).unwrap().unwrap();
        assert_eq!(loaded.artifact.id, out.new_id);
        assert_eq!(loaded.comments[0].file, out.new_id);
        assert!(!att_dir.exists());
        assert!(fx
            .state_root
            .join(".attachments")
            .join(&out.new_id)
            .join("blob")
            .exists());
    }

    /// `(artifact, comment)` pairs as [`crate::anchors::stale_keys`] gives them.
    fn pairs(keys: &[(&str, &str)]) -> Vec<(String, String)> {
        keys.iter()
            .map(|(a, c)| (a.to_string(), c.to_string()))
            .collect()
    }

    #[tokio::test]
    async fn relocate_takes_the_stale_marks_along() {
        use crate::anchors::{mark_stale, stale_keys, write_review};
        let fx = setup().await;
        let (old_id, _) = index_file(&fx, "a.html", None).await;
        write_review(&fx.review_dir, &old_id, &[("c_1", "open"), ("c_2", "open")]);
        mark_stale(&fx.review_dir, &[(&old_id, "c_1"), ("other", "c_1")]);

        let out = relocate_doc(&fx.ctx, "a.html", "b.html").await.unwrap();
        let mut want = pairs(&[(&out.new_id, "c_1"), ("other", "c_1")]);
        want.sort();
        assert_eq!(stale_keys(&fx.review_dir), want);
    }

    #[tokio::test]
    async fn startup_cleans_the_stale_marks_an_older_daemon_left() {
        use crate::anchors::{mark_stale, reconcile, stale_keys, write_review};
        let fx = setup().await;
        let (old_id, _) = index_file(&fx, "a.html", None).await;
        write_review(
            &fx.review_dir,
            &old_id,
            &[("c_moved", "open"), ("c_done", "resolved")],
        );
        let new_id = relocate_doc(&fx.ctx, "a.html", "b.html")
            .await
            .unwrap()
            .new_id;
        write_review(&fx.review_dir, "stays", &[("c_open", "open")]);
        std::fs::write(fx.review_dir.join("broken.json"), "{").unwrap();
        mark_stale(
            &fx.review_dir,
            &[
                (&old_id, "c_moved"),
                (&old_id, "c_done"),
                (&old_id, "c_deleted"),
                ("stays", "c_open"),
                ("stays", "c_deleted"),
                ("broken", "c_unknown"),
                ("gone", "c_1"),
            ],
        );

        assert!(reconcile(&fx.ctx.storage, &fx.review_dir).await.unwrap());
        let mut want = pairs(&[
            (&new_id, "c_moved"),
            ("stays", "c_open"),
            ("broken", "c_unknown"),
        ]);
        want.sort();
        assert_eq!(stale_keys(&fx.review_dir), want);
        assert!(!reconcile(&fx.ctx.storage, &fx.review_dir).await.unwrap());
    }

    #[tokio::test]
    async fn relocate_rekeys_sqlite_dependents() {
        let fx = setup().await;
        let (old_id, _) = index_file(&fx, "x.html", None).await;
        let other = ArtifactId::from_path("other.html").as_str().to_string();

        fx.ctx
            .storage
            .history_record_open(old_id.clone(), 1_700_000_000, None, "operator".into())
            .await
            .unwrap();
        fx.ctx
            .storage
            .record_edges(old_id.clone(), vec![(other.clone(), "link".into())])
            .await
            .unwrap();
        // Backlink into old_id.
        fx.ctx
            .storage
            .record_edges(other.clone(), vec![(old_id.clone(), "link".into())])
            .await
            .unwrap();

        let list = fx
            .ctx
            .storage
            .list_create("l_aaaaaaaaaaaa".into(), "L".into(), None, false, 1)
            .await
            .unwrap();
        let entry = fx
            .ctx
            .storage
            .list_entry_add(
                NewListEntry {
                    id: "le_bbbbbbbbbbbb".into(),
                    list_id: list.id.clone(),
                    kb: "testkb".into(),
                    artifact_id: old_id.clone(),
                    anchor_json: None,
                    note: Some("keep-me".into()),
                    words: None,
                    read_override: None,
                },
                PositionSpec::Last,
                "operator".to_string(),
                1,
            )
            .await
            .unwrap();
        assert_eq!(entry.note.as_deref(), Some("keep-me"));
        let pos_before = entry.position;

        // reading_sections need a visit_id — seed via history then upsert.
        let open = fx
            .ctx
            .storage
            .history_record_open(old_id.clone(), 1_700_000_100, None, "operator".into())
            .await
            .unwrap();
        fx.ctx
            .storage
            .reading_upsert_sections(
                open.id,
                old_id.clone(),
                vec![crate::storage::sqlite::SectionDwell {
                    section_id: "top".into(),
                    section_idx: 0,
                    section_text: "Top".into(),
                    level: 1,
                    words: 10,
                    content_px: 100,
                    dwell_ms: 100,
                    enters: 1,
                }],
                1_700_000_100,
            )
            .await
            .unwrap();

        let out = relocate_doc(&fx.ctx, "x.html", "y.html").await.unwrap();

        // history
        let hist = fx
            .ctx
            .storage
            .history_list(50, None, None, None)
            .await
            .unwrap();
        assert!(
            hist.iter()
                .any(|h| h.artifact_id.as_deref() == Some(out.new_id.as_str())),
            "history rekeyed: {hist:?}"
        );
        assert!(
            hist.iter()
                .all(|h| h.artifact_id.as_deref() != Some(old_id.as_str())),
            "no history on old id"
        );

        // edges both directions (EdgeRow uses from_id/to_id)
        let out_e = fx
            .ctx
            .storage
            .edges_from(out.new_id.clone(), 1)
            .await
            .unwrap();
        assert!(out_e.iter().any(|e| e.to_id == other), "outbound rekeyed");
        let back = fx
            .ctx
            .storage
            .backlinks_of(out.new_id.clone())
            .await
            .unwrap();
        assert!(back.iter().any(|e| e.from_id == other), "inbound rekeyed");

        // list_entries: position + note preserved
        let entries = fx
            .ctx
            .storage
            .list_entries_for_list(list.id.clone())
            .await
            .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].artifact_id, out.new_id);
        assert_eq!(entries[0].note.as_deref(), Some("keep-me"));
        assert_eq!(entries[0].position, pos_before);

        // reading_sections rekeyed (tuple: sections, visits)
        let (sections, _visits) = fx
            .ctx
            .storage
            .reading_inputs_for_artifact(out.new_id.clone(), None)
            .await
            .unwrap();
        assert!(
            !sections.is_empty(),
            "reading_sections should rekey to new id"
        );
    }

    #[tokio::test]
    async fn relocate_preserves_embedding_and_rekeys_chunks() {
        let emb = vec![0.5, 0.25, 0.125, 0.0625];
        let fx = setup().await;
        let (old_id, _) = index_file(&fx, "emb.html", Some(emb.clone())).await;

        let out = relocate_doc(&fx.ctx, "emb.html", "emb2.html")
            .await
            .unwrap();

        assert!(fx
            .ctx
            .storage
            .get_by_id(old_id.clone())
            .await
            .unwrap()
            .is_none());
        let new_emb = fx
            .ctx
            .storage
            .embedding_by_id(out.new_id.clone())
            .await
            .unwrap()
            .expect("new id has embedding");
        assert_eq!(new_emb, emb);

        // Old chunks gone; new chunks present with rewritten chunk_id and
        // preserved per-chunk embeddings (no re-embed).
        let old_chunks = fx.ctx.storage.list_chunks_for_doc(old_id).await.unwrap();
        assert!(old_chunks.is_empty(), "old-id chunks must be gone");
        let new_chunks = fx
            .ctx
            .storage
            .list_chunks_for_doc(out.new_id.clone())
            .await
            .unwrap();
        assert_eq!(new_chunks.len(), 1);
        assert_eq!(new_chunks[0].chunk_id, format!("{}#0", out.new_id));
        assert_eq!(new_chunks[0].doc_id, out.new_id);
        assert_eq!(
            new_chunks[0].embedding.as_ref(),
            Some(&vec![0.1, 0.2, 0.3, 0.4])
        );
        assert_eq!(fx.ctx.storage.count_rows().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn moves_lookup_and_completed_intent() {
        let fx = setup().await;
        let _ = index_file(&fx, "a.html", None).await;
        let out = relocate_doc(&fx.ctx, "a.html", "b.html").await.unwrap();

        let mapped = moves_lookup(&fx.ctx.storage, &out.old_id)
            .await
            .unwrap()
            .expect("lookup by old_id");
        assert_eq!(mapped.0, out.new_id);
        assert_eq!(mapped.1, out.new_rel);

        let mapped2 = moves_lookup(&fx.ctx.storage, "a.html")
            .await
            .unwrap()
            .expect("lookup by old_rel");
        assert_eq!(mapped2.0, out.new_id);
    }

    #[tokio::test]
    async fn moves_lookup_follows_chain() {
        let fx = setup().await;
        let _ = index_file(&fx, "a.html", None).await;
        let ab = relocate_doc(&fx.ctx, "a.html", "b.html").await.unwrap();
        let bc = relocate_doc(&fx.ctx, "b.html", "c.html").await.unwrap();
        assert_eq!(ab.new_id, bc.old_id);

        let mapped = moves_lookup(&fx.ctx.storage, &ab.old_id)
            .await
            .unwrap()
            .expect("A resolves through chain");
        assert_eq!(mapped.0, bc.new_id);
        assert_eq!(mapped.1, "c.html");
    }

    #[tokio::test]
    async fn process_delete_suppressed_after_relocate() {
        let fx = setup().await;
        let (old_id, old_abs) = index_file(&fx, "z.html", None).await;
        // Seed a review file that must survive a spurious Deleted.
        let review_path = fx.review_dir.join(format!("{old_id}.json"));
        let review = ReviewFile::empty_skeleton(&fx.ctx.kb, &old_id, "z");
        review::save_atomic(&review_path, &review, None).unwrap();

        let out = relocate_doc(&fx.ctx, "z.html", "z2.html").await.unwrap();
        let new_review = fx.review_dir.join(format!("{}.json", out.new_id));
        assert!(new_review.exists());

        // Simulate watcher Deleted for the OLD path.
        assert!(
            should_suppress_delete(
                &fx.ctx.storage,
                Some(&fx.ctx.pending),
                &old_abs,
                &fx.source_root,
            )
            .await,
            "delete of old path must be suppressed"
        );

        // Drive the real process_delete; review must remain.
        crate::indexer::process_delete_for_test(
            &fx.ctx.kb,
            &crate::ids::SourceSlug::from_path(&fx.source_root),
            &fx.source_root,
            &fx.ctx.storage,
            &Arc::new(crate::events::EventBus::new(16, 16)),
            &old_abs,
            Arc::new(Mutex::new(HashMap::new())),
            Some(&fx.review_dir),
            fx.ctx.review_lock.as_deref(),
            false,
            Some(fx.ctx.pending.clone()),
        )
        .await;
        assert!(
            new_review.exists(),
            "review must survive suppressed process_delete"
        );
        assert!(
            fx.ctx
                .storage
                .get_by_id(out.new_id.clone())
                .await
                .unwrap()
                .is_some(),
            "new lance row intact"
        );
    }

    #[tokio::test]
    async fn startup_replay_completes_partial_relocate() {
        let fx = setup().await;
        let (old_id, old_abs) = index_file(&fx, "p.html", Some(vec![1.0, 1.0, 0.0, 0.0])).await;
        let new_rel = "p2.html";
        let new_id = ArtifactId::from_path(new_rel).as_str().to_string();
        let new_abs = fx.source_root.join(new_rel);

        // Intent only + FS rename (no actor rekey) — crash mid-flight.
        let row_id = fx
            .ctx
            .storage
            .moves_insert_intent(
                old_id.clone(),
                new_id.clone(),
                "p.html".into(),
                new_rel.into(),
                unix_now(),
            )
            .await
            .unwrap();
        std::fs::rename(&old_abs, &new_abs).unwrap();
        assert!(fx
            .ctx
            .storage
            .get_by_id(old_id.clone())
            .await
            .unwrap()
            .is_some());

        let n = replay_incomplete_moves(&fx.ctx).await.unwrap();
        assert_eq!(n, 1);
        assert!(fx.ctx.storage.get_by_id(old_id).await.unwrap().is_none());
        assert!(fx
            .ctx
            .storage
            .get_by_id(new_id.clone())
            .await
            .unwrap()
            .is_some());
        let emb = fx
            .ctx
            .storage
            .embedding_by_id(new_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(emb, vec![1.0, 1.0, 0.0, 0.0]);
        // Intent completed — no longer incomplete.
        assert!(fx
            .ctx
            .storage
            .moves_list_incomplete()
            .await
            .unwrap()
            .is_empty());
        let _ = row_id;
    }

    /// The move failed half way, and before the restart a new document took the
    /// old name. The replay must not carry that one's state to the new path.
    #[tokio::test]
    async fn startup_replay_leaves_a_new_document_at_the_old_path_alone() {
        let fx = setup().await;
        let (old_id, old_abs) = index_file(&fx, "p.html", None).await;
        let new_id = ArtifactId::from_path("p2.html").as_str().to_string();
        fx.ctx
            .storage
            .moves_insert_intent(
                old_id.clone(),
                new_id.clone(),
                "p.html".into(),
                "p2.html".into(),
                unix_now(),
            )
            .await
            .unwrap();
        std::fs::rename(&old_abs, fx.source_root.join("p2.html")).unwrap();
        // `index_file` stores a hash that no file has, so the row stands for
        // the new document.
        write_html(&fx.source_root, "p.html", "another document");

        assert_eq!(replay_incomplete_moves(&fx.ctx).await.unwrap(), 1);
        let storage = &fx.ctx.storage;
        assert!(storage.get_by_id(old_id).await.unwrap().is_some());
        assert!(storage.get_by_id(new_id).await.unwrap().is_none());
        assert!(storage.moves_list_incomplete().await.unwrap().is_empty());
    }

    /// [`index_file`] with the tags the indexer would have stored: `declared`,
    /// or without any those of the folders.
    async fn index_tagged(fx: &Fixture, rel: &str, declared: &[String]) -> String {
        let (id, abs) = index_file(fx, rel, None).await;
        let path = canonical_abs(&abs).to_string_lossy().to_string();
        let mut doc = Doc::placeholder(id.clone(), path.clone());
        doc.content_hash = Some("hashhashhash".into());
        doc.tags_csv = if declared.is_empty() {
            crate::parser::path_derived_tags(&path).join(",")
        } else {
            declared.join(",")
        };
        fx.ctx.storage.upsert_doc(doc).await.unwrap();
        id
    }

    async fn tags_of(fx: &Fixture, id: &str) -> Vec<String> {
        let doc = fx.ctx.storage.get_by_id(id.into()).await.unwrap();
        doc.unwrap().tags
    }

    /// A document's folder names are its tags only while it declares none.
    #[tokio::test]
    async fn tags_taken_from_the_folders_follow_a_move_and_declared_ones_stay() {
        let fx = setup().await;
        let declared = vec!["alpha".to_string(), "old-name".to_string()];
        let a_id = index_tagged(&fx, "old-name/a.html", &[]).await;
        index_tagged(&fx, "old-name/b.html", &[]).await;
        let c_old_id = index_tagged(&fx, "old-name/c.html", &[]).await;
        let own = index_tagged(&fx, "old-name/own.html", &declared).await;
        assert_eq!(tags_of(&fx, &a_id).await[0], "old-name");

        // One file.
        let a = relocate_doc(&fx.ctx, "old-name/a.html", "elsewhere/a.html")
            .await
            .unwrap();
        let tags = tags_of(&fx, &a.new_id).await;
        assert_eq!(tags[0], "elsewhere");
        assert!(!tags.contains(&"old-name".to_string()), "{tags:?}");

        // A move cut short after the rename, completed at the next start.
        let c_id = ArtifactId::from_path("later/c.html").as_str().to_string();
        fx.ctx
            .storage
            .moves_insert_intent(
                c_old_id,
                c_id.clone(),
                "old-name/c.html".into(),
                "later/c.html".into(),
                unix_now(),
            )
            .await
            .unwrap();
        std::fs::create_dir_all(fx.source_root.join("later")).unwrap();
        std::fs::rename(
            fx.source_root.join("old-name/c.html"),
            fx.source_root.join("later/c.html"),
        )
        .unwrap();
        assert_eq!(replay_incomplete_moves(&fx.ctx).await.unwrap(), 1);
        let tags = tags_of(&fx, &c_id).await;
        assert_eq!(tags[0], "later");
        assert!(!tags.contains(&"old-name".to_string()), "{tags:?}");

        // The rest of the folder, renamed.
        let items = relocate_folder(&fx.ctx, "old-name", "new-name")
            .await
            .unwrap()
            .items;
        assert_eq!(items.len(), 2);
        for it in &items {
            let tags = tags_of(&fx, &it.outcome.new_id).await;
            if it.outcome.old_id == own {
                assert_eq!(tags, declared);
            } else {
                assert_eq!(tags[0], "new-name");
                assert!(!tags.contains(&"old-name".to_string()), "{tags:?}");
            }
        }
    }

    #[tokio::test]
    async fn folder_batch_moves_nested_files() {
        let fx = setup().await;
        let _ = index_file(&fx, "proj/a.html", None).await;
        let _ = index_file(&fx, "proj/b.html", None).await;
        let _ = index_file(&fx, "proj/sub/c.html", None).await;

        let items = relocate_folder(&fx.ctx, "proj", "proj2")
            .await
            .unwrap()
            .items;
        assert_eq!(items.len(), 3);
        for it in &items {
            assert!(it.outcome.new_rel.starts_with("proj2/"));
            assert!(fx.source_root.join(&it.outcome.new_rel).is_file());
            assert!(!fx.source_root.join(&it.outcome.old_rel).exists());
        }
        // Old dirs pruned best-effort.
        assert!(
            !fx.source_root.join("proj/sub").exists() || fx.source_root.join("proj").exists(),
            "nested empty dirs ideally pruned"
        );
    }

    #[tokio::test]
    async fn validate_rejects_existing_target_and_unindexed() {
        let fx = setup().await;
        let _ = index_file(&fx, "ok.html", None).await;
        write_html(&fx.source_root, "taken.html", "taken");

        let err = relocate_doc(&fx.ctx, "ok.html", "taken.html")
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Conflict(_)), "{err:?}");

        write_html(&fx.source_root, "not-indexed.html", "x");
        let err = relocate_doc(&fx.ctx, "not-indexed.html", "elsewhere.html")
            .await
            .unwrap_err();
        assert!(matches!(err, Error::NotFound(_)), "{err:?}");

        // No intent rows from failed validates.
        assert!(fx
            .ctx
            .storage
            .moves_list_incomplete()
            .await
            .unwrap()
            .is_empty());
        // And no completed rows either for the failed attempts.
        assert!(moves_lookup(&fx.ctx.storage, "ok.html")
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn validate_rejects_path_escape() {
        let fx = setup().await;
        let _ = index_file(&fx, "ok.html", None).await;
        let err = relocate_doc(&fx.ctx, "ok.html", "../outside.html")
            .await
            .unwrap_err();
        assert!(matches!(err, Error::BadRequest(_)), "{err:?}");
    }

    /// A move must not be able to create a file other tools obey by name, or
    /// one the kb would not index.
    #[tokio::test]
    async fn validate_rejects_hidden_unindexed_absolute_and_folder_targets() {
        let fx = setup().await;
        let _ = index_file(&fx, "ok.html", None).await;
        let abs = fx.source_root.join("abs.html");
        for bad in [
            ".git/config",
            ".git/config.html",
            "a/.hidden/x.html",
            ".envrc",
            ".x.html",
            "x.sh",
            "x",
            "x.html.",
            "../x.html",
            "a/../x.html",
            "/abs/x.html",
            abs.to_str().unwrap(),
            "folder/",
            "x.html/",
            "a\nb.html",
            "",
            ".",
            "./",
        ] {
            let err = relocate_doc(&fx.ctx, "ok.html", bad).await.unwrap_err();
            assert!(matches!(err, Error::BadRequest(_)), "{bad:?}: {err:?}");
        }
        assert!(fx.source_root.join("ok.html").is_file());
        assert!(!fx.source_root.join(".git").exists());
        assert!(
            moves_lookup(&fx.ctx.storage, "ok.html")
                .await
                .unwrap()
                .is_none(),
            "a refused target writes no intent row"
        );
    }

    /// The new id is the one the indexer derives for the file that was
    /// written, however the target was spelled.
    #[cfg(unix)]
    #[tokio::test]
    async fn target_is_normalised_before_it_is_hashed() {
        let fx = setup().await;
        std::fs::create_dir_all(fx.source_root.join("real")).unwrap();
        std::os::unix::fs::symlink(fx.source_root.join("real"), fx.source_root.join("alias"))
            .unwrap();
        for (i, (to, want)) in [
            ("archive//a.html", "archive/a.html"),
            ("./archive/./b.html", "archive/b.html"),
            ("archive\\c.html", "archive/c.html"),
            ("alias/d.html", "real/d.html"),
        ]
        .into_iter()
        .enumerate()
        {
            let src = format!("s{i}.html");
            let _ = index_file(&fx, &src, None).await;
            let out = relocate_doc(&fx.ctx, &src, to).await.unwrap();
            assert_eq!(out.new_rel, want, "{to}");
            let landed = fx.source_root.join(want);
            assert!(landed.is_file(), "{to}");
            let indexer_rel = doc_rel_path(&landed.to_string_lossy(), &fx.source_root);
            assert_eq!(out.new_id, ArtifactId::from_path(&indexer_rel).as_str());
        }
    }

    /// A link cannot smuggle a file out of the corpus or into a hidden folder.
    #[cfg(unix)]
    #[tokio::test]
    async fn target_through_a_link_is_judged_by_where_it_lands() {
        use std::os::unix::fs::symlink;
        let fx = setup().await;
        let _ = index_file(&fx, "ok.html", None).await;
        let outside = fx.state_root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(fx.source_root.join(".git")).unwrap();
        symlink(&outside, fx.source_root.join("out")).unwrap();
        symlink(fx.source_root.join(".git"), fx.source_root.join("pub")).unwrap();
        for bad in ["out/x.html", "pub/x.html"] {
            let err = relocate_doc(&fx.ctx, "ok.html", bad).await.unwrap_err();
            assert!(matches!(err, Error::BadRequest(_)), "{bad}: {err:?}");
        }
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    }

    /// A folder rename whose target is refused moves nothing at all.
    #[tokio::test]
    async fn folder_rename_checks_every_target_before_moving() {
        let fx = setup().await;
        let _ = index_file(&fx, "proj/a.html", None).await;
        let _ = index_file(&fx, "proj/sub/.keep/b.html", None).await;
        for to in [".git", "ok/.hidden", "../proj2", "/proj2", "proj2"] {
            // `proj2` itself is a fine name; the hidden folder below it is not.
            let err = relocate_folder(&fx.ctx, "proj", to).await.unwrap_err();
            assert!(matches!(err, Error::BadRequest(_)), "{to}: {err:?}");
            assert!(fx.source_root.join("proj/a.html").is_file(), "{to}");
        }
    }

    fn review_with_comment(kb: &KbName, id: &str, body: &str) -> ReviewFile {
        let mut review = ReviewFile::empty_skeleton(kb, id, "t");
        review.comments.push(crate::review::Comment {
            id: "c_test".into(),
            status: crate::review::CommentStatus::Open,
            file: id.into(),
            file_label: "t".into(),
            anchor: crate::review::Anchor::File,
            author: crate::review::Author::You,
            body: body.into(),
            created_at: chrono::Utc::now(),
            edited_at: None,
            replies: vec![],
            choices: vec![],
            attachments: vec![],
            user: None,
            tags: Vec::new(),
            private: false,
        });
        review
    }

    /// Comments already stored under the target id belong to some other
    /// document. The move is refused and neither side loses anything.
    #[tokio::test]
    async fn move_onto_an_id_that_holds_comments_is_refused() {
        let fx = setup().await;
        let (old_id, _) = index_file(&fx, "mine.html", None).await;
        let target_id = ArtifactId::from_path("taken.html").as_str().to_string();
        let old_review = fx.review_dir.join(format!("{old_id}.json"));
        let target_review = fx.review_dir.join(format!("{target_id}.json"));
        review::save_atomic(
            &old_review,
            &review_with_comment(&fx.ctx.kb, &old_id, "mine"),
            None,
        )
        .unwrap();
        review::save_atomic(
            &target_review,
            &review_with_comment(&fx.ctx.kb, &target_id, "theirs"),
            None,
        )
        .unwrap();

        let err = relocate_doc(&fx.ctx, "mine.html", "taken.html")
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Conflict(_)), "{err:?}");
        assert!(fx.source_root.join("mine.html").is_file());
        for (path, body) in [(&old_review, "mine"), (&target_review, "theirs")] {
            assert_eq!(review::load(path).unwrap().unwrap().comments[0].body, body);
        }

        // Orphaned attachments alone block it too.
        std::fs::remove_file(&target_review).unwrap();
        let blobs = fx.state_root.join(".attachments").join(&target_id);
        std::fs::create_dir_all(&blobs).unwrap();
        std::fs::write(blobs.join("a_1"), b"x").unwrap();
        let err = relocate_doc(&fx.ctx, "mine.html", "taken.html")
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Conflict(_)), "{err:?}");
        assert!(blobs.join("a_1").exists());

        // Leftovers that hold nothing do not: an emptied review file and an
        // emptied manifest give way, and the comments follow the document.
        std::fs::remove_file(blobs.join("a_1")).unwrap();
        std::fs::write(blobs.join("_manifest.json"), b"{}").unwrap();
        review::save_atomic(
            &target_review,
            &ReviewFile::empty_skeleton(&fx.ctx.kb, &target_id, "t"),
            None,
        )
        .unwrap();
        let out = relocate_doc(&fx.ctx, "mine.html", "taken.html")
            .await
            .unwrap();
        assert_eq!(out.new_id, target_id);
        assert!(!old_review.exists());
        let moved = review::load(&target_review).unwrap().unwrap();
        assert_eq!(moved.comments[0].body, "mine");
        assert_eq!(moved.artifact.id, target_id);
    }

    /// Startup replay cannot refuse (the file already moved), so it must keep
    /// both sets of comments instead.
    #[test]
    fn rekey_never_deletes_comments_or_attachments() {
        let tmp = tempfile::tempdir().unwrap();
        let review_dir = tmp.path().join(".review");
        let kb = KbName::new("testkb").unwrap();
        std::fs::create_dir_all(&review_dir).unwrap();
        for id in ["old", "new"] {
            review::save_atomic(
                &review_dir.join(format!("{id}.json")),
                &review_with_comment(&kb, id, id),
                None,
            )
            .unwrap();
            let blobs = attachments_dir(&review_dir, id).unwrap();
            std::fs::create_dir_all(&blobs).unwrap();
            std::fs::write(blobs.join("a_1"), id).unwrap();
        }
        rekey_review_sidecar(&review_dir, "old", "new", &kb).unwrap();
        rekey_attachments_dir(&review_dir, "old", "new").unwrap();
        for id in ["old", "new"] {
            let f = review::load(&review_dir.join(format!("{id}.json")))
                .unwrap()
                .unwrap();
            assert_eq!(f.comments[0].body, id);
            let blob = attachments_dir(&review_dir, id).unwrap().join("a_1");
            assert_eq!(std::fs::read_to_string(blob).unwrap(), id);
        }
    }

    #[tokio::test]
    async fn dedup_map_is_rekeyed() {
        let fx = setup().await;
        let (old_id, _) = index_file(&fx, "d.html", None).await;
        let out = relocate_doc(&fx.ctx, "d.html", "d2.html").await.unwrap();
        let g = fx.ctx.dedup.as_ref().unwrap().lock().unwrap();
        assert!(
            !g.contains_key(&old_id),
            "old id must be removed from dedup"
        );
        let meta = g
            .get(&out.new_id)
            .expect("new id must carry the same IndexedMeta");
        assert_eq!(meta.content_hash, "hashhashhash");
        assert_eq!(meta.mtime_unix, Some(1_700_000_000));
    }

    /// T1 — tombstone already at new_id must not abort the cascade;
    /// SOURCE (live entry) wins via UPDATE OR REPLACE; note/position kept.
    #[tokio::test]
    async fn list_tombstone_collision_source_wins() {
        let fx = setup().await;
        let target_rel = "path/p.html";
        let target_id = ArtifactId::from_path(target_rel).as_str().to_string();
        let (q_id, _) = index_file(&fx, "q.html", None).await;

        let list = fx
            .ctx
            .storage
            .list_create("l_tombstoneaaaa".into(), "Tomb".into(), None, false, 1)
            .await
            .unwrap();

        // Stale tombstone at id(P) — doc long deleted; entry survives.
        let tomb = fx
            .ctx
            .storage
            .list_entry_add(
                NewListEntry {
                    id: "le_tombstoneaaa".into(),
                    list_id: list.id.clone(),
                    kb: "testkb".into(),
                    artifact_id: target_id.clone(),
                    anchor_json: None,
                    note: Some("stale-tombstone".into()),
                    words: None,
                    read_override: None,
                },
                PositionSpec::Last,
                "operator".to_string(),
                1,
            )
            .await
            .unwrap();
        assert_eq!(tomb.note.as_deref(), Some("stale-tombstone"));

        // Live entry for Q with the note/position that must survive.
        let live = fx
            .ctx
            .storage
            .list_entry_add(
                NewListEntry {
                    id: "le_liveeeeeeeee".into(),
                    list_id: list.id.clone(),
                    kb: "testkb".into(),
                    artifact_id: q_id.clone(),
                    anchor_json: None,
                    note: Some("keep-live-note".into()),
                    words: None,
                    read_override: None,
                },
                PositionSpec::Last,
                "operator".to_string(),
                2,
            )
            .await
            .unwrap();
        let live_pos = live.position;
        assert_eq!(live.note.as_deref(), Some("keep-live-note"));

        let out = relocate_doc(&fx.ctx, "q.html", target_rel)
            .await
            .expect("cascade must succeed despite tombstone at new_id");
        assert_eq!(out.new_id, target_id);
        assert_eq!(out.affected_list_ids, vec![list.id.clone()]);

        // Intent completed (not stuck incomplete).
        assert!(fx
            .ctx
            .storage
            .moves_list_incomplete()
            .await
            .unwrap()
            .is_empty());
        let mapped = moves_lookup(&fx.ctx.storage, &out.old_id)
            .await
            .unwrap()
            .expect("completed move");
        assert_eq!(mapped.0, target_id);

        let entries = fx
            .ctx
            .storage
            .list_entries_for_list(list.id.clone())
            .await
            .unwrap();
        // Source wins: one row at new_id with Q's note/position (tombstone gone).
        let survivors: Vec<_> = entries
            .iter()
            .filter(|e| e.artifact_id == target_id)
            .collect();
        assert_eq!(
            survivors.len(),
            1,
            "exactly one entry at new_id: {entries:?}"
        );
        assert_eq!(survivors[0].note.as_deref(), Some("keep-live-note"));
        assert_eq!(survivors[0].position, live_pos);
        assert_eq!(survivors[0].id, "le_liveeeeeeeee");
        // No leftover old_id row.
        assert!(entries.iter().all(|e| e.artifact_id != q_id));
    }

    /// T3 — rename failure after intent abandons the row (completed_at set)
    /// so should_suppress_delete no longer blocks real deletes of old_rel.
    #[tokio::test]
    async fn rename_failure_abandons_intent() {
        let fx = setup().await;
        let _ = index_file(&fx, "ok.html", None).await;
        // Parent of target is a FILE → create_dir_all (post-intent) fails.
        std::fs::write(fx.source_root.join("block"), b"not-a-dir").unwrap();

        let err = relocate_doc(&fx.ctx, "ok.html", "block/nested.html")
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Io(_)), "{err:?}");

        // No incomplete intents; source file untouched.
        assert!(fx
            .ctx
            .storage
            .moves_list_incomplete()
            .await
            .unwrap()
            .is_empty());
        assert!(fx.source_root.join("ok.html").is_file());

        // Durable suppress must NOT fire for the abandoned old_rel.
        assert!(
            !should_suppress_delete(
                &fx.ctx.storage,
                None, // ignore in-memory pending
                &fx.source_root.join("ok.html"),
                &fx.source_root,
            )
            .await,
            "abandoned intent must not suppress deletes"
        );
        assert!(
            moves_lookup(&fx.ctx.storage, "ok.html")
                .await
                .unwrap()
                .is_none(),
            "nothing moved, so the old path leads nowhere else"
        );
    }

    /// T4 — stale orphan lance row under new_id with different content_hash
    /// is overwritten (moved doc's content + embedding preserved).
    #[tokio::test]
    async fn orphan_new_id_different_hash_is_overwritten() {
        let fx = setup().await;
        let target_rel = "orphan-target.html";
        let target_id = ArtifactId::from_path(target_rel).as_str().to_string();
        let q_emb = vec![0.1, 0.2, 0.3, 0.4];
        let (q_id, _) = index_file(&fx, "q-src.html", Some(q_emb.clone())).await;

        // Seed orphan under id(P) with different content_hash + embedding.
        let mut orphan = Doc::placeholder(
            target_id.clone(),
            fx.source_root
                .join("ghost.html")
                .to_string_lossy()
                .into_owned(),
        );
        orphan.title = "orphan".into();
        orphan.body = "stale orphan body".into();
        orphan.content_hash = Some("orphan-hash-XXXX".into());
        orphan.embedding = Some(vec![9.0, 9.0, 9.0, 9.0]);
        fx.ctx.storage.upsert_doc(orphan).await.unwrap();

        let out = relocate_doc(&fx.ctx, "q-src.html", target_rel)
            .await
            .unwrap();
        assert_eq!(out.new_id, target_id);
        assert!(fx
            .ctx
            .storage
            .get_by_id(q_id.clone())
            .await
            .unwrap()
            .is_none());

        let hashes = fx.ctx.storage.list_content_hashes().await.unwrap();
        let hash = hashes
            .iter()
            .find(|(id, _, _)| id == &target_id)
            .map(|(_, h, _)| h.as_str());
        assert_eq!(
            hash,
            Some("hashhashhash"),
            "Q's content_hash must win over orphan: {hashes:?}"
        );
        let bodies = fx
            .ctx
            .storage
            .get_bodies_by_ids(vec![target_id.clone()])
            .await
            .unwrap();
        assert_eq!(
            bodies.first().map(|(_, b)| b.as_str()),
            Some("body of q-src.html")
        );
        let emb = fx
            .ctx
            .storage
            .embedding_by_id(target_id)
            .await
            .unwrap()
            .expect("embedding");
        assert_eq!(emb, q_emb);
    }

    /// T5 — A→B then B→A must not ping-pong; lookup("B") resolves to live A.
    #[tokio::test]
    async fn moves_lookup_cycle_stops_at_live_end() {
        let fx = setup().await;
        let _ = index_file(&fx, "a.html", None).await;
        let ab = relocate_doc(&fx.ctx, "a.html", "b.html").await.unwrap();
        let ba = relocate_doc(&fx.ctx, "b.html", "a.html").await.unwrap();
        assert_eq!(ab.new_id, ba.old_id);
        assert_eq!(ba.new_id, ab.old_id);

        let mapped = moves_lookup(&fx.ctx.storage, "b.html")
            .await
            .unwrap()
            .expect("B resolves");
        assert_eq!(mapped.0, ba.new_id, "B → A (live end), not ping-pong");
        assert_eq!(mapped.1, "a.html");

        // Same by id of the intermediate B.
        let mapped_id = moves_lookup(&fx.ctx.storage, &ab.new_id)
            .await
            .unwrap()
            .expect("B id resolves");
        assert_eq!(mapped_id.0, ba.new_id);

        // A→B→C chain still resolves to C (existing contract).
        let fx2 = setup().await;
        let _ = index_file(&fx2, "a.html", None).await;
        let ab2 = relocate_doc(&fx2.ctx, "a.html", "b.html").await.unwrap();
        let bc2 = relocate_doc(&fx2.ctx, "b.html", "c.html").await.unwrap();
        let chain = moves_lookup(&fx2.ctx.storage, &ab2.old_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(chain.0, bc2.new_id);
        assert_eq!(chain.1, "c.html");
    }

    /// T6 unit — affected_list_ids returned on relocate when entries rekeyed.
    #[tokio::test]
    async fn affected_list_ids_returned_on_rekey() {
        let fx = setup().await;
        let (old_id, _) = index_file(&fx, "listed.html", None).await;
        let list = fx
            .ctx
            .storage
            .list_create("l_affectedaaaa".into(), "Aff".into(), None, false, 1)
            .await
            .unwrap();
        fx.ctx
            .storage
            .list_entry_add(
                NewListEntry {
                    id: "le_affectedaaaa".into(),
                    list_id: list.id.clone(),
                    kb: "testkb".into(),
                    artifact_id: old_id,
                    anchor_json: None,
                    note: None,
                    words: None,
                    read_override: None,
                },
                PositionSpec::Last,
                "operator".to_string(),
                1,
            )
            .await
            .unwrap();

        let out = relocate_doc(&fx.ctx, "listed.html", "listed2.html")
            .await
            .unwrap();
        assert_eq!(out.affected_list_ids, vec![list.id]);
    }

    #[tokio::test]
    async fn folder_move_takes_the_other_files_along() {
        let fx = setup().await;
        index_file(&fx, "a/one.html", None).await;
        index_file(&fx, "a/sub/two.html", None).await;
        let put = |rel: &str| {
            let path = fx.source_root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, rel).unwrap();
        };
        let others = ["assets/x.png", "fresh.html", "sub/data.csv"];
        let stay = [
            ".envrc",
            ".git/config",
            "excluded.html",
            "noted.html",
            "one.html.tmp.1.2",
        ];
        for name in others.iter().chain(&stay) {
            put(&format!("a/{name}"));
        }
        fx.ctx
            .storage
            .add_exclusion("a/excluded.html".into(), 1, None)
            .await
            .unwrap();
        let noted = ArtifactId::from_path("a/noted.html");
        let review = review_with_comment(&fx.ctx.kb, noted.as_str(), "kept");
        let sidecar = fx.review_dir.join(format!("{}.json", noted.as_str()));
        review::save_atomic(&sidecar, &review, None).unwrap();

        let out = relocate_folder(&fx.ctx, "a", "b/c").await.unwrap();
        assert_eq!(out.items.len(), 2);
        let moved: Vec<_> = others
            .iter()
            .map(|n| (format!("a/{n}"), format!("b/c/{n}")))
            .collect();
        assert_eq!(out.files_moved, moved);
        for (old, new) in &moved {
            let text = std::fs::read_to_string(fx.source_root.join(new)).unwrap();
            assert_eq!(&text, old);
            assert!(!fx.source_root.join(old).exists(), "{old}");
        }
        let left: Vec<_> = out.left_behind.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            left,
            [
                "a/.envrc",
                "a/.git",
                "a/excluded.html",
                "a/noted.html",
                "a/one.html.tmp.1.2"
            ]
        );
        for name in stay {
            assert!(fx.source_root.join("a").join(name).exists(), "{name}");
        }
        assert!(!fx.source_root.join("a/assets").exists());
    }

    #[tokio::test]
    async fn folder_move_does_not_uncover_a_skipped_file() {
        let mut fx = setup().await;
        fx.ctx.skip_patterns = ["projects/a/private/**", "**/drafts/**", "*.tmp"]
            .map(String::from)
            .to_vec();
        index_file(&fx, "projects/a/one.html", None).await;
        for name in ["private/x.html", "drafts/y.html", "z.tmp", "x.png"] {
            write_html(&fx.source_root, &format!("projects/a/{name}"), name);
        }
        let out = relocate_folder(&fx.ctx, "projects/a", "projects/b")
            .await
            .unwrap();
        // A pattern without the folder's path covers the new place too.
        let moved: Vec<_> = out.files_moved.iter().map(|(_, n)| n.as_str()).collect();
        assert_eq!(
            moved,
            [
                "projects/b/drafts/y.html",
                "projects/b/x.png",
                "projects/b/z.tmp"
            ]
        );
        assert_eq!(out.left_behind.len(), 1, "{:?}", out.left_behind);
        let (path, reason) = &out.left_behind[0];
        assert_eq!(path, "projects/a/private/x.html");
        assert!(reason.contains("skip_patterns"), "{reason}");
        assert!(fx.source_root.join(path).is_file());
        assert!(!fx.source_root.join("projects/b/private").exists());
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn folder_move_leaves_a_directory_it_cannot_read() {
        use std::os::unix::fs::PermissionsExt;
        let fx = setup().await;
        index_file(&fx, "a/one.html", None).await;
        index_file(&fx, "a/docs/two.html", None).await;
        write_html(&fx.source_root, "a/locked/x.png", "x");
        write_html(&fx.source_root, "a/z.png", "z");
        let chmod = |rel: &str, mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(fx.source_root.join(rel), mode).unwrap();
        };
        chmod("a/locked", 0o000);
        if std::fs::read_dir(fx.source_root.join("a/locked")).is_ok() {
            return; // root reads everything
        }

        // With a document inside, nothing moves.
        chmod("a/docs", 0o000);
        let refused = relocate_folder(&fx.ctx, "a", "b").await;
        chmod("a/docs", 0o755);
        assert!(refused.is_err());
        assert!(fx.source_root.join("a/one.html").is_file());

        let moved = relocate_folder(&fx.ctx, "a", "b").await;
        chmod("a/locked", 0o755);
        let out = moved.unwrap();
        assert!(fx.source_root.join("b/one.html").is_file());
        assert!(fx.source_root.join("b/docs/two.html").is_file());
        assert!(fx.source_root.join("b/z.png").is_file());
        assert!(fx.source_root.join("a/locked/x.png").is_file());
        assert_eq!(out.left_behind.len(), 1, "{:?}", out.left_behind);
        let (path, reason) = &out.left_behind[0];
        assert_eq!(path, "a/locked");
        assert!(reason.contains("cannot be read"), "{reason}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn folder_move_does_not_call_a_document_a_temporary_file() {
        let fx = setup().await;
        index_file(&fx, "a/notes.tmp.html", None).await;
        write_html(&fx.source_root, "a/x.png.tmp.1", "half written");
        let out = relocate_folder(&fx.ctx, "a", "b").await.unwrap();
        assert!(fx.source_root.join("b/notes.tmp.html").is_file());
        let left: Vec<_> = out.left_behind.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(left, ["a/x.png.tmp.1"]);
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn folder_move_puts_nothing_into_a_linked_dot_directory() {
        let fx = setup().await;
        index_file(&fx, "a/one.html", None).await;
        write_html(&fx.source_root, "a/hooks/post-commit", "x");
        std::fs::create_dir_all(fx.source_root.join(".git/hooks")).unwrap();
        std::fs::create_dir(fx.source_root.join("b")).unwrap();
        std::os::unix::fs::symlink("../.git/hooks", fx.source_root.join("b/hooks")).unwrap();
        let out = relocate_folder(&fx.ctx, "a", "b").await.unwrap();
        assert!(!fx.source_root.join(".git/hooks/post-commit").exists());
        assert!(fx.source_root.join("a/hooks/post-commit").is_file());
        let left: Vec<_> = out.left_behind.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(left, ["a/hooks/post-commit"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn folder_move_is_refused_when_a_file_stands_where_a_folder_is_needed() {
        let fx = setup().await;
        index_file(&fx, "a/one.html", None).await;
        write_html(&fx.source_root, "a/assets/x.png", "x");
        write_html(&fx.source_root, "b/assets", "a file");
        let err = relocate_folder(&fx.ctx, "a", "b").await.unwrap_err();
        assert!(matches!(err, Error::Conflict(_)), "{err}");
        assert!(fx.source_root.join("a/one.html").is_file());
        assert!(fx.source_root.join("a/assets/x.png").is_file());
    }

    /// The indexer sees the real path, not the link in the new folder's name.
    #[cfg(unix)]
    #[tokio::test]
    async fn folder_move_through_a_link_goes_by_where_the_files_land() {
        let mut fx = setup().await;
        fx.ctx.skip_patterns = ["a/private/**", "link/private/**"]
            .map(String::from)
            .to_vec();
        index_file(&fx, "a/one.html", None).await;
        for rel in ["a/private/x.html", "a/noted.html"] {
            write_html(&fx.source_root, rel, rel);
        }
        std::fs::create_dir(fx.source_root.join("real")).unwrap();
        std::os::unix::fs::symlink("real", fx.source_root.join("link")).unwrap();

        let noted = ArtifactId::from_path("real/noted.html");
        let review = review_with_comment(&fx.ctx.kb, noted.as_str(), "another file's");
        let sidecar = fx.review_dir.join(format!("{}.json", noted.as_str()));
        review::save_atomic(&sidecar, &review, None).unwrap();
        let err = relocate_folder(&fx.ctx, "a", "link").await.unwrap_err();
        assert!(matches!(err, Error::Conflict(_)), "{err}");
        assert!(fx.source_root.join("a/one.html").is_file());

        std::fs::remove_file(sidecar).unwrap();
        let out = relocate_folder(&fx.ctx, "a", "link").await.unwrap();
        let left: Vec<_> = out.left_behind.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(left, ["a/private/x.html"]);
        assert!(!fx.source_root.join("real/private").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn folder_move_leaves_dot_directories_and_link_targets_whole() {
        let fx = setup().await;
        index_file(&fx, "a/sub/one.html", None).await;
        let a = fx.source_root.join("a");
        let outside = tempfile::tempdir().unwrap();
        let kept = [
            a.join(".git/refs/heads"),
            a.join("sub/.empty"),
            outside.path().join("empty"),
        ];
        for dir in kept.iter().chain([&a.join("plain/empty")]) {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::os::unix::fs::symlink(outside.path(), a.join("link")).unwrap();

        let out = relocate_folder(&fx.ctx, "a", "b").await.unwrap();
        let left: Vec<_> = out.left_behind.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(left, ["a/.git", "a/link", "a/sub/.empty"]);
        for dir in kept {
            assert!(dir.is_dir(), "{}", dir.display());
        }
        assert!(a.join("link").is_symlink());
        assert!(!a.join("plain").exists());
    }

    #[tokio::test]
    async fn folder_move_onto_an_existing_file_moves_nothing() {
        let fx = setup().await;
        index_file(&fx, "a/one.html", None).await;
        index_file(&fx, "a/two.html", None).await;
        std::fs::write(fx.source_root.join("a/x.png"), "mine").unwrap();
        std::fs::create_dir(fx.source_root.join("b")).unwrap();
        for taken in ["b/x.png", "b/two.html"] {
            let path = fx.source_root.join(taken);
            std::fs::write(&path, "theirs").unwrap();
            let err = relocate_folder(&fx.ctx, "a", "b").await.unwrap_err();
            assert!(
                matches!(&err, Error::Conflict(m) if m.contains(taken)),
                "{err}"
            );
            for name in ["one.html", "two.html", "x.png"] {
                assert!(fx.source_root.join("a").join(name).exists(), "{name}");
            }
            assert!(!fx.source_root.join("b/one.html").exists());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "theirs");
            std::fs::remove_file(path).unwrap();
        }
    }

    #[tokio::test]
    async fn folder_can_move_into_itself() {
        let fx = setup().await;
        for rel in ["a/b/one.html", "a/one.html"] {
            index_file(&fx, rel, None).await;
        }
        for rel in ["a/b/x.png", "a/x.png"] {
            std::fs::write(fx.source_root.join(rel), rel).unwrap();
        }
        let out = relocate_folder(&fx.ctx, "a", "a/b").await.unwrap();
        assert_eq!((out.items.len(), out.files_moved.len()), (2, 2));
        let read = |rel: &str| std::fs::read_to_string(fx.source_root.join(rel)).unwrap();
        assert_eq!(read("a/b/b/x.png"), "a/b/x.png");
        assert_eq!(read("a/b/x.png"), "a/x.png");
    }
}
