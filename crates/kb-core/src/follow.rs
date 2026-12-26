//! Follow renames and moves that were made outside the daemon (file manager,
//! `mv`, `git mv`, an editor, a checkout).
//!
//! The file is already at its new path, so this is the second half of
//! [`crate::relocate::relocate_doc`]: a durable `moves` row, the comment
//! sidecars, the storage rekey. Two things say that a file moved:
//!
//! - **The watcher saw both ends.** The kernel pairs them, so the content may
//!   have changed as well.
//! - **The content says so.** A stored document's file is gone, and exactly one
//!   file without a document has the same bytes ([`unseen_moves`]). This covers
//!   whatever arrives without a pair: a move while the daemon was stopped, a
//!   checkout, a copy to another file system, lost events.
//!
//! The indexer task runs all of it, in queue order and before it indexes the new
//! path or deletes the old one, so a delete cannot get ahead of the move.

use crate::cascade::{delete_artifact, CascadeMode};
use crate::events::EventBus;
use crate::exclusions::IngestGate;
use crate::ids::ArtifactId;
use crate::indexer::{walk_paths, IndexedMeta, WatchWork, INGEST_BATCH_MAX_BYTES};
use crate::paths::{canonical_in_root, doc_rel_path, doc_rel_path_from_canonical};
use crate::relocate::{
    emit_move_events, finish_moves, moves_lookup, review_state_exists, unix_now, RelocateCtx,
    RelocateOutcome,
};
use crate::storage::actor::{DocMove, ReconcileRow};
use crate::storage::StorageHandle;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Documents rekeyed per storage message. One message is a handful of index
/// commits whatever its size; between two of them searches and comment writes
/// get their turn. [`INGEST_BATCH_MAX_BYTES`] of files cut it short, because the
/// rows and chunks of a batch are in memory at once.
const MOVE_BATCH: usize = 100;

/// How long the delete of a document with comments waits for its file to show
/// up elsewhere. A checkout removes all old files before it writes the new ones,
/// and the watcher can report the first half alone.
const REAPPEAR_GRACE: Duration = Duration::from_secs(1);

/// A rename of which the watcher saw both ends, of a file or a whole folder.
#[derive(Debug, Clone)]
pub(crate) struct Rename {
    pub(crate) from: PathBuf,
    pub(crate) to: PathBuf,
    /// The old path was free when the rename was reported. A file that is there
    /// by the time the indexer gets here is a new one, not an editor's new
    /// version of this document.
    left: bool,
}

impl Rename {
    /// To be called when the rename is reported, see [`Self::left`].
    pub(crate) fn seen(from: PathBuf, to: PathBuf) -> Self {
        let left = is_gone(&from);
        Self { from, to, left }
    }
}

/// A path whose document has to leave the index after its rename was looked at.
#[derive(Debug)]
pub(crate) struct Leftover {
    pub(crate) path: PathBuf,
    /// Leave the comments, attachments and history on disk: the file still
    /// exists, or its new path belongs to a document with comments of its own.
    pub(crate) keep_user_data: bool,
}

/// What became of one `(from, to)` pair.
#[derive(Debug)]
enum Followed {
    Moved(RelocateOutcome),
    /// A real move, but the new path cannot take the state.
    Refused,
    /// `from` has no document or still has its file, or `to` is not there.
    NotAMove,
    /// The durable row or the rekey failed; a daemon restart tries again.
    Failed,
}

/// The indexer task's view of moves. Exists only for a kb with a `.review`
/// directory, which every daemon kb has.
pub(crate) struct MoveFollower {
    ctx: RelocateCtx,
    gate: IngestGate,
    bus: Arc<EventBus>,
    /// Start of the last [`Self::scan`]. It followed every move there was, so
    /// what was seen before it needs no other.
    last_scan: Option<Instant>,
    /// Renames whose target was already gone when their turn came, by target.
    /// It was renamed again or deleted, and the event that says which is still
    /// to come. The document stays under its old path until then.
    moved_on: HashMap<PathBuf, Rename>,
}

impl MoveFollower {
    pub(crate) fn new(ctx: RelocateCtx, gate: IngestGate, bus: Arc<EventBus>) -> Self {
        Self {
            ctx,
            gate,
            bus,
            last_scan: None,
            moved_on: HashMap::new(),
        }
    }

    /// Follow the renames of one watcher flush.
    pub(crate) async fn follow(&mut self, renames: &[Rename]) -> Vec<Leftover> {
        let mut landed = Vec::with_capacity(renames.len());
        for rename in renames {
            let mut rename = rename.clone();
            if let Some(first) = self.moved_on.remove(&rename.from) {
                rename.from = first.from;
                rename.left = first.left;
            }
            landed.extend(self.unless_moved_on(rename));
        }
        let (folders, files): (Vec<_>, Vec<_>) = landed.into_iter().partition(|r| r.to.is_dir());
        let mut left = Vec::new();
        for (path, followed) in self.apply(files).await {
            let keep_user_data = matches!(followed, Followed::Refused);
            if (keep_user_data || matches!(followed, Followed::NotAMove)) && is_gone(&path) {
                left.push(Leftover {
                    path,
                    keep_user_data,
                });
            }
        }
        if !folders.is_empty() {
            if let Ok(rows) = self.ctx.storage.list_reconcile_rows().await {
                let inside: Vec<Rename> = rows
                    .into_iter()
                    .filter_map(|(_, path, _)| {
                        let from = PathBuf::from(path);
                        let (to, left) = folders.iter().find_map(|folder| {
                            let inside = from.strip_prefix(&folder.from).ok()?;
                            Some((folder.to.join(inside), folder.left))
                        })?;
                        Some(Rename { from, to, left })
                    })
                    .collect();
                let inside = inside
                    .into_iter()
                    .filter_map(|r| self.unless_moved_on(r))
                    .collect();
                left.extend(refused(self.apply(inside).await));
            }
        }
        // The new path cannot hold the document. Its file may be elsewhere.
        if left
            .iter()
            .any(|l| !l.keep_user_data && self.lost_its_file(&l.path))
        {
            left.extend(self.scan().await);
        }
        left
    }

    /// `rename` if its target is there. If not, remember it for the event that
    /// tells where the file went. No event will name a target that is not
    /// indexed, so such a rename is given back too.
    fn unless_moved_on(&mut self, rename: Rename) -> Option<Rename> {
        let watched = self.ctx.extensions.is_indexable(&rename.to) || !self.is_stored(&rename.from);
        if watched && is_gone(&rename.to) {
            self.moved_on.insert(rename.to.clone(), rename);
            return None;
        }
        Some(rename)
    }

    /// A file without a document is about to be indexed. If a document with the
    /// same content exists, this may be where its file went.
    pub(crate) async fn before_index(&mut self, batch: &[WatchWork]) -> Vec<Leftover> {
        for work in batch {
            let scanned = work
                .seen_on
                .as_deref()
                .is_some_and(|seen| self.scanned_since(seen.at));
            if scanned || self.is_stored(&work.path) {
                continue;
            }
            let Ok(bytes) = tokio::fs::read(&work.path).await else {
                continue;
            };
            let hash = ArtifactId::from_html_bytes(&bytes);
            let known = cached(&self.ctx, |c| {
                c.values().any(|m| m.content_hash == hash.as_str())
            });
            if known {
                return self.scan().await;
            }
        }
        Vec::new()
    }

    /// A document is about to be deleted because its file is gone.
    ///
    /// The wait for [`REAPPEAR_GRACE`] counts from the watcher flush or the
    /// reconcile pass that found the file missing, and one scan after it serves
    /// every delete of that flush or pass. Without comments there is nothing
    /// that is worth a wait.
    ///
    /// If the document is still stored under the path it had before a rename
    /// ([`Self::moved_on`]), it is deleted there.
    pub(crate) async fn before_delete(&mut self, work: &WatchWork) -> Vec<Leftover> {
        let first = if is_gone(&work.path) {
            self.moved_on.remove(&work.path)
        } else {
            None
        };
        // Nothing is left to follow under a path that is deleted itself.
        self.moved_on.retain(|_, r| !work.path.starts_with(&r.from));
        let lost: Vec<&Path> = first
            .iter()
            .map(|r| r.from.as_path())
            .chain([work.path.as_path()])
            .filter(|path| self.lost_its_file(path))
            .collect();
        if work.keep_user_data || lost.is_empty() {
            return Vec::new();
        }
        let mut scanned = false;
        if let Some(seen) = work.seen_on.as_deref() {
            let mut due = seen.at;
            if lost
                .iter()
                .any(|path| review_state_exists(&self.ctx.review_dir, self.id_of(path).as_str()))
            {
                due += REAPPEAR_GRACE;
            }
            scanned = self.scanned_since(due);
            if !scanned {
                tokio::time::sleep_until(due.into()).await;
            }
        }
        let mut left = if scanned {
            Vec::new()
        } else {
            self.scan().await
        };
        if let Some(first) = first {
            let decided = left.iter().any(|l| l.path == first.from);
            if !decided && self.lost_its_file(&first.from) {
                left.push(Leftover {
                    path: first.from,
                    keep_user_data: false,
                });
            }
        }
        left
    }

    /// Find and follow every move the content gives away.
    async fn scan(&mut self) -> Vec<Leftover> {
        let started = Instant::now();
        let Ok(rows) = self.ctx.storage.list_reconcile_rows().await else {
            return Vec::new();
        };
        let Ok(root) = self.ctx.source_root.canonicalize() else {
            return Vec::new();
        };
        let hashes: HashMap<String, String> = cached(&self.ctx, |c| {
            c.iter()
                .map(|(id, m)| (id.clone(), m.content_hash.clone()))
                .collect()
        });
        let (extensions, gate) = (self.ctx.extensions.clone(), self.gate.clone());
        let moves = tokio::task::spawn_blocking(move || {
            let seen = walk_paths(&root, &extensions, &gate);
            unseen_moves(&rows, &hashes, &root, &seen)
        })
        .await
        .unwrap_or_default();
        self.last_scan = Some(started);
        let moves = moves
            .into_iter()
            .map(|(from, to)| Rename::seen(from, to))
            .collect();
        refused(self.apply(moves).await)
    }

    async fn apply(&self, renames: Vec<Rename>) -> Vec<(PathBuf, Followed)> {
        if renames.is_empty() {
            return Vec::new();
        }
        let results = follow_renames(&self.ctx, &self.gate, &self.moved_on, renames).await;
        let mut moved = 0usize;
        for (_, followed) in &results {
            if let Followed::Moved(out) = followed {
                moved += 1;
                emit_move_events(
                    &self.bus,
                    &self.ctx.storage,
                    &self.ctx.kb,
                    &self.ctx.source_root,
                    out,
                )
                .await;
            }
        }
        if moved > 0 {
            tracing::info!(
                kb = %self.ctx.kb,
                moved,
                "followed files that were renamed or moved outside kb",
            );
        }
        results
    }

    fn scanned_since(&self, at: Instant) -> bool {
        self.last_scan.is_some_and(|scan| scan >= at)
    }

    fn id_of(&self, path: &Path) -> ArtifactId {
        let rel = doc_rel_path(&path.to_string_lossy(), &self.ctx.source_root);
        ArtifactId::from_path(&rel)
    }

    fn is_stored(&self, path: &Path) -> bool {
        is_cached(&self.ctx, self.id_of(path).as_str())
    }

    fn lost_its_file(&self, path: &Path) -> bool {
        is_gone(path) && self.is_stored(path)
    }
}

fn refused(results: Vec<(PathBuf, Followed)>) -> Vec<Leftover> {
    results
        .into_iter()
        .filter(|(path, followed)| matches!(followed, Followed::Refused) && is_gone(path))
        .map(|(path, _)| Leftover {
            path,
            keep_user_data: true,
        })
        .collect()
}

fn is_gone(path: &Path) -> bool {
    matches!(path.try_exists(), Ok(false))
}

/// Read the content hashes of the stored documents, by id.
fn cached<T: Default>(
    ctx: &RelocateCtx,
    read: impl FnOnce(&HashMap<String, IndexedMeta>) -> T,
) -> T {
    match &ctx.dedup {
        Some(cache) => read(&cache.lock().unwrap_or_else(|e| e.into_inner())),
        None => T::default(),
    }
}

fn is_cached(ctx: &RelocateCtx, id: &str) -> bool {
    cached(ctx, |c| c.contains_key(id))
}

/// One pair that may be followed.
struct Candidate {
    from: PathBuf,
    to: PathBuf,
    /// See [`Rename::left`].
    left: bool,
    /// The old path belongs to another document by now: a link of a
    /// renumbering, not a single rename.
    renumbered: bool,
    old_id: String,
    new_id: String,
    old_rel: String,
    new_rel: String,
}

/// Carry the state of each `from` to its `to`. `moved_on`: see
/// [`MoveFollower::moved_on`].
async fn follow_renames(
    ctx: &RelocateCtx,
    gate: &IngestGate,
    moved_on: &HashMap<PathBuf, Rename>,
    renames: Vec<Rename>,
) -> Vec<(PathBuf, Followed)> {
    let mut done = Vec::with_capacity(renames.len());
    let Ok(root) = ctx.source_root.canonicalize() else {
        done.extend(renames.into_iter().map(|r| (r.from, Followed::Failed)));
        return done;
    };
    let mut named = Vec::with_capacity(renames.len());
    for rename in renames {
        match candidate(ctx, &root, &rename) {
            Some(c) => named.push(c),
            None => done.push((rename.from, Followed::NotAMove)),
        }
    }

    // The old path normally has to be free. A file that is there again is an
    // editor's new version of the same document, unless it is another document
    // that moved there (`mv b c; mv a b`). That one's rename may be in the next
    // flush, so the content at the old path decides, not this flush alone.
    let arriving: HashSet<String> = named
        .iter()
        .filter(|c| is_cached(ctx, &c.old_id))
        .map(|c| c.new_id.clone())
        .collect();
    let mut open = Vec::with_capacity(named.len());
    for mut c in named {
        c.renumbered = (arriving.contains(&c.old_id) || holds_another_document(ctx, &c))
            && content_moved(ctx, &c);
        if !(c.left || c.renumbered || is_gone(&c.from)) {
            done.push((c.from, Followed::NotAMove));
        } else if !ctx.extensions.is_indexable(&c.to)
            || gate.is_skipped(&c.to, &root)
            || gate.is_excluded(&c.to, &root)
        {
            done.push((c.from, Followed::Refused));
        } else {
            open.push(c);
        }
    }

    // A path has to be left before another document can take it. What remains
    // when nothing is free is a cycle (two names swapped): it stays as it is.
    let mut failed: HashSet<String> = HashSet::new();
    while !open.is_empty() {
        // A document that could not move still has its state under the path, and
        // the next one must not take that over.
        while let Some(i) = open.iter().position(|c| failed.contains(&c.new_id)) {
            let c = open.swap_remove(i);
            tracing::warn!(
                kb = %ctx.kb,
                from = %c.old_rel,
                to = %c.new_rel,
                "not followed: the document that had the new path could not move away",
            );
            failed.insert(c.old_id);
            done.push((c.from, Followed::Failed));
        }
        if open.is_empty() {
            break;
        }
        let leaving: HashSet<String> = open.iter().map(|c| c.old_id.clone()).collect();
        let (blocked, mut ready): (Vec<_>, Vec<_>) =
            open.into_iter().partition(|c| leaving.contains(&c.new_id));
        if ready.is_empty() {
            let names: Vec<String> = blocked
                .iter()
                .map(|c| format!("{} -> {}", c.old_rel, c.new_rel))
                .collect();
            tracing::warn!(
                kb = %ctx.kb,
                renames = %names.join(", "),
                "documents exchanged their names; comments, history and pins stay with each name \
                 and now belong to the other content",
            );
            done.extend(blocked.into_iter().map(|c| (c.from, Followed::NotAMove)));
            break;
        }
        while !ready.is_empty() {
            let rest = ready.split_off(batch_len(&ready));
            done.extend(follow_batch(ctx, moved_on, ready, &mut failed).await);
            ready = rest;
        }
        open = blocked;
    }
    done
}

/// How many of `ready` (not empty) go into one storage message.
fn batch_len(ready: &[Candidate]) -> usize {
    let mut bytes = 0u64;
    let fit = ready.iter().take(MOVE_BATCH).take_while(|c| {
        bytes += std::fs::metadata(&c.to).map_or(0, |m| m.len());
        bytes <= INGEST_BATCH_MAX_BYTES as u64
    });
    fit.count().max(1)
}

/// `None` unless `to` is a regular file in the corpus at another path.
fn candidate(ctx: &RelocateCtx, root: &Path, rename: &Rename) -> Option<Candidate> {
    let Rename { from, to, left } = rename;
    if !to.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return None;
    }
    let landed = canonical_in_root(to, root).ok()??;
    let new_rel = doc_rel_path_from_canonical(&landed.to_string_lossy(), root);
    // `from` is usually gone and cannot be resolved, so its text has to match
    // the root as given or as resolved.
    let from_text = from.to_string_lossy();
    let mut old_rel = doc_rel_path(&from_text, &ctx.source_root);
    if old_rel.is_empty() {
        old_rel = doc_rel_path_from_canonical(&from_text, root);
    }
    if old_rel.is_empty() || new_rel.is_empty() || old_rel == new_rel {
        return None;
    }
    let old_id = ArtifactId::from_path(&old_rel).as_str().to_string();
    let new_id = ArtifactId::from_path(&new_rel).as_str().to_string();
    (old_id != new_id).then(|| Candidate {
        from: from.clone(),
        to: landed,
        left: *left,
        renumbered: false,
        old_id,
        new_id,
        old_rel,
        new_rel,
    })
}

/// Does the file at the new path have exactly the stored content?
fn content_moved(ctx: &RelocateCtx, c: &Candidate) -> bool {
    let stored = cached(ctx, |cache| {
        cache.get(&c.old_id).map(|m| m.content_hash.clone())
    });
    stored.is_some_and(|hash| {
        std::fs::read(&c.to).is_ok_and(|b| ArtifactId::from_html_bytes(&b).as_str() == hash)
    })
}

/// Does the file at the old path have the stored content of another document?
fn holds_another_document(ctx: &RelocateCtx, c: &Candidate) -> bool {
    let Ok(bytes) = std::fs::read(&c.from) else {
        return false;
    };
    let hash = ArtifactId::from_html_bytes(&bytes);
    cached(ctx, |cache| {
        cache
            .iter()
            .any(|(id, m)| *id != c.old_id && m.content_hash == hash.as_str())
    })
}

/// Is the document at the new path of a renumbering really gone, so that its
/// comments can make room? Only the content can tell: its file may have been
/// renamed too, to a name that is not indexed or in a rename that is reported
/// later. Unknown counts as "still there".
async fn is_replaced_for_good(ctx: &RelocateCtx, c: &Candidate) -> bool {
    let (had, arriving) = cached(ctx, |cache| {
        (
            cache.get(&c.new_id).cloned(),
            cache.get(&c.old_id).map(|m| m.content_hash.clone()),
        )
    });
    let (Some(had), Some(arriving)) = (had, arriving) else {
        return false;
    };
    // Equal: a reconcile pass has already indexed the arriving content there.
    if had.content_hash == arriving {
        return false;
    }
    let root = ctx.source_root.clone();
    tokio::task::spawn_blocking(move || !may_still_exist(&root, &had))
        .await
        .unwrap_or(false)
}

/// Whether a file under `root`, of any name, may be the stored document. Only
/// files with the stored mtime are read, because a rename keeps it.
fn may_still_exist(root: &Path, stored: &IndexedMeta) -> bool {
    let Some(mtime) = stored.mtime_unix else {
        return true;
    };
    walkdir::WalkDir::new(root).into_iter().any(|entry| {
        let Ok(entry) = entry else {
            return true;
        };
        if !entry.file_type().is_file() {
            return false;
        }
        let on_disk = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        match on_disk {
            Some(t) if t.as_secs() as i64 != mtime => false,
            Some(_) => match std::fs::read(entry.path()) {
                Ok(bytes) => ArtifactId::from_html_bytes(&bytes).as_str() == stored.content_hash,
                Err(_) => true,
            },
            None => true,
        }
    })
}

/// Which of `ids` have a row. `None` when storage cannot say.
async fn stored_ids(storage: &StorageHandle, ids: Vec<String>) -> Option<HashSet<String>> {
    let rows = storage.get_by_ids(ids).await.ok()?;
    Some(rows.into_iter().map(|d| d.id).collect())
}

/// Follow moves whose targets do not depend on each other. The old ids of those
/// that fail are added to `failed`.
async fn follow_batch(
    ctx: &RelocateCtx,
    moved_on: &HashMap<PathBuf, Rename>,
    batch: Vec<Candidate>,
    failed: &mut HashSet<String>,
) -> Vec<(PathBuf, Followed)> {
    // The lock `kb mv` holds for a whole move. If it moved one of these files,
    // the old row is gone by the time it lets go.
    let _guard = match &ctx.review_lock {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };
    let ids = batch
        .iter()
        .flat_map(|c| [c.old_id.clone(), c.new_id.clone()])
        .collect();
    let Some(stored) = stored_ids(&ctx.storage, ids).await else {
        return batch
            .into_iter()
            .map(|c| {
                failed.insert(c.old_id);
                (c.from, Followed::Failed)
            })
            .collect();
    };

    let mut done = Vec::with_capacity(batch.len());
    let mut from_of: HashMap<String, PathBuf> = HashMap::with_capacity(batch.len());
    let mut moves = Vec::with_capacity(batch.len());
    for c in batch {
        if !stored.contains(&c.old_id) {
            done.push((c.from, Followed::NotAMove));
            continue;
        }
        // The rule of `kb mv`: comments of another document are never mixed
        // with these. Its other state (history, pins, lists) can be joined.
        let mut in_use = review_state_exists(&ctx.review_dir, &c.new_id);
        // If a renumbering really replaced that document (its file was
        // overwritten or deleted), refusing would leave the comments of every
        // following document one place behind. Comments without a row were kept
        // on purpose, and a document that moved on still needs its own.
        let replaced = in_use
            && c.renumbered
            && stored.contains(&c.new_id)
            && !moved_on.values().any(|r| c.to.starts_with(&r.from))
            && is_replaced_for_good(ctx, &c).await;
        if replaced {
            let deleted = delete_artifact(
                &ctx.storage,
                &ArtifactId::from_path(&c.new_rel),
                &c.to,
                CascadeMode::Full,
                Some(&ctx.review_dir),
                // Held above.
                None,
            )
            .await;
            if let Err(e) = deleted {
                tracing::error!(kb = %ctx.kb, path = %c.new_rel, error = %e, "could not delete a replaced document");
                failed.insert(c.old_id);
                done.push((c.from, Followed::Failed));
                continue;
            }
            tracing::info!(
                kb = %ctx.kb,
                from = %c.old_rel,
                to = %c.new_rel,
                "a renumbered document replaced another one, whose comments are deleted",
            );
            in_use = false;
        }
        if in_use {
            tracing::warn!(
                kb = %ctx.kb,
                from = %c.old_rel,
                to = %c.new_rel,
                "renamed over a document with comments of its own; it keeps them, and the comments \
                 of the renamed document stay stored under its old path",
            );
            done.push((c.from, Followed::Refused));
            continue;
        }
        let row = ctx
            .storage
            .moves_insert_intent(
                c.old_id.clone(),
                c.new_id.clone(),
                c.old_rel.clone(),
                c.new_rel.clone(),
                unix_now(),
            )
            .await;
        let moves_row_id = match row {
            Ok(id) => id,
            Err(e) => {
                tracing::error!(kb = %ctx.kb, from = %c.old_rel, error = %e, "could not record a move");
                failed.insert(c.old_id);
                done.push((c.from, Followed::Failed));
                continue;
            }
        };
        from_of.insert(c.old_id.clone(), c.from);
        moves.push(DocMove {
            moves_row_id,
            old_id: c.old_id,
            new_id: c.new_id,
            old_rel: c.old_rel,
            new_rel: c.new_rel,
            new_path: c.to.to_string_lossy().into_owned(),
        });
    }

    for (old_id, result) in finish_moves(ctx, moves).await {
        let Some(from) = from_of.remove(&old_id) else {
            continue;
        };
        match result {
            Ok(out) => {
                // The overwritten document's links and code references are
                // still under this id. Without the cache entry the file is
                // parsed again and replaces them; its vector is reused.
                if stored.contains(&out.new_id) {
                    if let Some(dedup) = &ctx.dedup {
                        let mut cache = dedup.lock().unwrap_or_else(|e| e.into_inner());
                        cache.remove(&out.new_id);
                    }
                }
                done.push((from, Followed::Moved(out)));
            }
            Err(e) => {
                tracing::error!(kb = %ctx.kb, from = %from.display(), error = %e, "could not follow a move");
                failed.insert(old_id);
                done.push((from, Followed::Failed));
            }
        }
    }
    done
}

/// Moves that only the content shows. Blocking: it reads every file that has no
/// document.
///
/// A pair needs a document whose file is gone and exactly one file without a
/// document that has the same bytes. The content must also belong to no other
/// document, or the new file may just as well be a copy of that one. Blank files
/// never match.
///
/// `hashes` maps a document id to its content hash, `seen` holds the indexable
/// files on disk under `root`.
///
/// `rows` and `hashes` are two reads, and the indexer stores documents between
/// them. The file of a document without a hash still counts as one more place
/// with the same content, or the other of two copies would look like the only
/// one.
pub(crate) fn unseen_moves(
    rows: &[ReconcileRow],
    hashes: &HashMap<String, String>,
    root: &Path,
    seen: &HashSet<PathBuf>,
) -> Vec<(PathBuf, PathBuf)> {
    let mut documents: HashMap<&str, usize> = HashMap::with_capacity(hashes.len());
    for hash in hashes.values() {
        *documents.entry(hash).or_default() += 1;
    }
    // Whether the document at this path has a hash to compare.
    let mut known: HashMap<&Path, bool> = HashMap::with_capacity(rows.len());
    let mut gone: HashMap<&str, &Path> = HashMap::new();
    for (id, path, _) in rows {
        let path = Path::new(path);
        known.insert(path, hashes.contains_key(id));
        if seen.contains(path) || !path.starts_with(root) {
            continue;
        }
        if let Some(hash) = hashes.get(id) {
            if documents.get(hash.as_str()) == Some(&1) && is_gone(path) {
                gone.insert(hash, path);
            }
        }
    }
    if gone.is_empty() {
        return Vec::new();
    }
    // `None` once a second file has the same content.
    let mut found: HashMap<&str, Option<&Path>> = HashMap::new();
    for file in seen {
        let has_document = match known.get(file.as_path()) {
            Some(true) => continue,
            Some(false) => true,
            None => false,
        };
        let Ok(bytes) = std::fs::read(file) else {
            continue;
        };
        if bytes.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let hash = ArtifactId::from_html_bytes(&bytes);
        if let Some((hash, _)) = gone.get_key_value(hash.as_str()) {
            found
                .entry(*hash)
                .and_modify(|to| *to = None)
                .or_insert((!has_document).then_some(file.as_path()));
        }
    }
    found
        .into_iter()
        .filter_map(|(hash, to)| Some((gone.get(hash)?.to_path_buf(), to?.to_path_buf())))
        .collect()
}

/// Take out of `vanished` what is not missing: files the indexer is about to
/// follow to their new path, and documents that are gone from storage since the
/// reconcile pass listed them (it followed or deleted them meanwhile). Returns
/// whether one of them has its file at a new path.
///
/// A row that is new since then says nothing about the documents of the pass:
/// its walk has just sent the files without one to the indexer.
pub(crate) async fn drop_followed(
    storage: &StorageHandle,
    root: &Path,
    vanished: &mut Vec<PathBuf>,
    seen: Arc<HashSet<PathBuf>>,
) -> bool {
    // Hashes first: a document followed between the two reads is then missing
    // from the rows, not from the hashes only.
    let Ok(hashes) = storage.list_content_hashes().await else {
        return false;
    };
    let Ok(rows) = storage.list_reconcile_rows().await else {
        return false;
    };
    let (walk_root, walked) = (root.to_path_buf(), Arc::clone(&seen));
    let compared = tokio::task::spawn_blocking(move || {
        let hashes = hashes.into_iter().map(|(id, hash, _)| (id, hash)).collect();
        let moves = unseen_moves(&rows, &hashes, &walk_root, &walked);
        let mut stored: HashSet<PathBuf> = rows
            .into_iter()
            .map(|(_, path, _)| PathBuf::from(path))
            .collect();
        for (from, _) in &moves {
            stored.remove(from);
        }
        (stored, !moves.is_empty())
    })
    .await;
    let Ok((stored, mut any_file)) = compared else {
        return false;
    };
    let (missing, settled): (Vec<_>, Vec<_>) = std::mem::take(vanished)
        .into_iter()
        .partition(|p| stored.contains(p));
    *vanished = missing;
    for path in settled {
        if any_file {
            break;
        }
        let old_rel = doc_rel_path_from_canonical(&path.to_string_lossy(), root);
        if let Ok(Some((_, new_rel))) = moves_lookup(storage, &old_rel).await {
            any_file = seen.contains(&root.join(new_rel));
        }
    }
    any_file
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One document `doc.html` whose file is gone, `stored` documents that are
    /// still there, and `fresh` files without a document.
    fn moves(content: &str, stored: &[(&str, &str)], fresh: &[(&str, &str)]) -> Vec<String> {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut rows = Vec::new();
        let mut hashes = HashMap::new();
        let mut seen = HashSet::new();
        for (name, content) in [("doc.html", content)].iter().chain(stored) {
            let path = root.join(name);
            rows.push((name.to_string(), path.to_string_lossy().into_owned(), None));
            let hash = ArtifactId::from_html_bytes(content.as_bytes());
            hashes.insert(name.to_string(), hash.as_str().to_string());
        }
        for (name, content) in stored.iter().chain(fresh) {
            std::fs::write(root.join(name), content).unwrap();
            seen.insert(root.join(name));
        }
        unseen_moves(&rows, &hashes, root, &seen)
            .into_iter()
            .map(|(from, to)| {
                assert_eq!(from, root.join("doc.html"));
                to.file_name().unwrap().to_string_lossy().into_owned()
            })
            .collect()
    }

    #[test]
    fn only_an_unambiguous_content_match_is_a_move() {
        let other = [("other.html", "other")];
        assert_eq!(moves("a", &other, &[("new.html", "a")]), ["new.html"]);
        let none: [&str; 0] = [];
        assert_eq!(moves("a", &other, &[("new.html", "b")]), none, "edited");
        let copies = [("x.html", "a"), ("y.html", "a")];
        assert_eq!(moves("a", &other, &copies), none, "two candidates");
        let template = [("other.html", "a")];
        let new = [("new.html", "a")];
        assert_eq!(moves("a", &template, &new), none, "may copy the other");
        assert_eq!(moves(" \n", &other, &[("new.html", " \n")]), none, "blank");
    }

    /// The indexer stored `x.html` after the hashes were read and before the
    /// rows were. That must not make `y.html` the only candidate.
    #[test]
    fn a_copy_that_was_stored_between_the_two_reads_still_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let row = |name: &str| {
            let path = root.join(name).to_string_lossy().into_owned();
            (name.to_string(), path, None)
        };
        let hash = ArtifactId::from_html_bytes(b"a").as_str().to_string();
        let hashes = HashMap::from([("doc.html".to_string(), hash)]);
        for name in ["x.html", "y.html"] {
            std::fs::write(root.join(name), "a").unwrap();
        }
        let seen = HashSet::from([root.join("x.html"), root.join("y.html")]);
        let before = [row("doc.html")];
        assert_eq!(unseen_moves(&before, &hashes, root, &seen), []);
        let between = [row("doc.html"), row("x.html")];
        assert_eq!(unseen_moves(&between, &hashes, root, &seen), []);
        // Nor is a document of its own a place where another one went.
        let only_x = HashSet::from([root.join("x.html")]);
        assert_eq!(unseen_moves(&between, &hashes, root, &only_x), []);
    }
}
