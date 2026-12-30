//! The link between a session and the documents of the corpora, in both
//! directions, and the pass that recomputes it.
//!
//! * [`written_by`]: which session wrote a document (one line on the document
//!   and in `kb sessions of`).
//! * [`documents_of`]: which documents a session wrote or edited (the
//!   `documents` of the card's files lane).
//! * [`relink_files`]: `POST /api/sessions/relink-files`, after `[host_paths]`
//!   or a corpus folder changed.
//!
//! All of it is SHOWN, NEVER SCORED (#10, #11): no search, recall or sort
//! order reads it.

use super::sessions::{lookup_session, SessionOut};
use crate::state::{KbContext, KbHandles};
use axum::{
    extract::{Query, State},
    response::IntoResponse,
    Json,
};
use kb_core::sessions::card::DocumentItem;
use kb_core::sessions::{resolve_corpus_path, CorpusMount};
use kb_core::storage::sqlite::{FileLink, SessionFileRow, StoredFileLink};
use kb_core::types::KbName;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Document -> the session that wrote it
// ---------------------------------------------------------------------------

/// A session that wrote or edited more documents of a corpus than this is not
/// named as the writer of one of them: it renamed a tag, fixed links, moved a
/// folder. The number is a first guess, to be tuned on real documents.
const MASS_EDIT_DOCUMENTS: usize = 20;

/// Of a session with more changed files than that, this many are looked up to
/// tell documents from pictures and scripts.
const MASS_EDIT_LOOKUP: usize = 200;

/// At most this many such lookups for one document; past it, a session with
/// many changed files counts as a mass edit.
const MASS_EDIT_LOOKUPS: usize = 10;

/// How the named session changed the document.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WrittenHow {
    Wrote,
    Edited,
    // A copy kept from the folder of the session (KEEPPLANS). A plain comment:
    // the generated TypeScript type stays one line.
    Kept,
}

/// The one session that stands for a document. A helper session, or a later
/// part of a long one, is shown as the session the person started.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct WrittenBy {
    pub session_id: String,
    pub kb: String,
    pub display_name: String,
    pub harness: String,
    /// Start of the session that wrote or edited it, or when the copy was kept
    /// (unix seconds).
    pub at: i64,
    pub how: WrittenHow,
    /// How many other sessions wrote or edited it. Reads never count.
    pub others: u32,
}

/// One session that touched the document.
pub(super) struct Touch<'a> {
    pub session: &'a SessionOut,
    pub wrote: bool,
    pub edited: bool,
}

/// The parts of a segmented session are one session.
pub(super) fn logical_id(s: &SessionOut) -> &str {
    s.segment_of.as_deref().unwrap_or(&s.session_id)
}

/// The session the person started: the root of a helper, else the first part.
fn started_id(s: &SessionOut) -> &str {
    s.root_session_id
        .as_deref()
        .unwrap_or_else(|| logical_id(s))
}

/// Who wrote the document `(kb, …)`: the session its own `kb-session` tag names
/// (`origin`), else the earliest that wrote the file, else the earliest that
/// edited it. `touches` is every captured session that touched it, in any
/// order.
pub(super) async fn written_by(
    state: &Arc<KbHandles>,
    kb: &KbName,
    ctx: &KbContext,
    origin: Option<&str>,
    mut touches: Vec<Touch<'_>>,
) -> Option<WrittenBy> {
    touches.sort_by(|a, b| {
        (a.session.started_at, &a.session.session_id)
            .cmp(&(b.session.started_at, &b.session.session_id))
    });
    let tagged = origin.and_then(|sid| touches.iter().find(|t| t.session.session_id == sid));
    let (chosen, how) = match tagged {
        Some(t) => (t.session, WrittenHow::Wrote),
        None => first_writer(state, kb, ctx, &touches).await?,
    };
    let mut others: BTreeSet<&str> = touches
        .iter()
        .filter(|t| t.wrote || t.edited)
        .map(|t| started_id(t.session))
        .collect();
    others.remove(started_id(chosen));

    let mut named: Option<SessionOut> = None;
    // A later part leads to the first one, and that one to its root.
    for _ in 0..2 {
        let at = named.as_ref().unwrap_or(chosen);
        let mut up = None;
        for id in [at.root_session_id.as_deref(), at.segment_of.as_deref()]
            .into_iter()
            .flatten()
        {
            if id == at.session_id {
                continue;
            }
            up = lookup_session(state, id).await;
            if up.is_some() {
                break;
            }
        }
        match up {
            Some(session) => named = Some(session),
            None => break,
        }
    }
    let shown = named.as_ref().unwrap_or(chosen);
    Some(WrittenBy {
        session_id: shown.session_id.clone(),
        kb: shown.kb.clone(),
        display_name: shown.display_name.clone(),
        harness: shown.harness.clone(),
        at: chosen.started_at,
        how,
        others: others.len() as u32,
    })
}

async fn first_writer<'a>(
    state: &Arc<KbHandles>,
    kb: &KbName,
    ctx: &KbContext,
    touches: &[Touch<'a>],
) -> Option<(&'a SessionOut, WrittenHow)> {
    let ids: BTreeSet<String> = touches
        .iter()
        .filter(|t| t.wrote || t.edited)
        .map(|t| logical_id(t.session).to_string())
        .collect();
    if ids.is_empty() {
        return None;
    }
    let changed = changed_files(state, kb, ids.into_iter().collect()).await;
    let mut mass: HashMap<&str, bool> = HashMap::new();
    let mut lookups = 0;
    for how in [WrittenHow::Wrote, WrittenHow::Edited] {
        for t in touches {
            let did = match how {
                WrittenHow::Wrote => t.wrote,
                WrittenHow::Edited => t.edited,
                WrittenHow::Kept => false,
            };
            if !did {
                continue;
            }
            let id = logical_id(t.session);
            let is_mass = match mass.get(id) {
                Some(known) => *known,
                None => {
                    let files = changed.get(id);
                    let answer = match files {
                        Some(files) if files.len() > MASS_EDIT_DOCUMENTS => {
                            lookups += 1;
                            lookups > MASS_EDIT_LOOKUPS || many_documents(ctx, files).await
                        }
                        _ => false,
                    };
                    mass.insert(id, answer);
                    answer
                }
            };
            if !is_mass {
                return Some((t.session, how));
            }
        }
    }
    None
}

/// The files of `kb` each session wrote or edited, by logical session id.
async fn changed_files(
    state: &Arc<KbHandles>,
    kb: &KbName,
    ids: Vec<String>,
) -> HashMap<String, BTreeSet<String>> {
    let ids = &ids;
    let mut futs: Vec<super::CorpusFut<'_, Vec<(String, String)>>> = Vec::new();
    for (session_kb, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            ctx.storage
                .session_files_changed_in_kb(kb.as_str().to_string(), ids.clone())
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(kb = %session_kb, error = %e, "session_files_changed_in_kb failed");
                    Vec::new()
                })
        }));
    }
    let mut out: HashMap<String, BTreeSet<String>> = HashMap::new();
    for (sid, artifact_id) in super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
    {
        out.entry(sid).or_default().insert(artifact_id);
    }
    out
}

/// A path under a corpus folder need not be a document.
async fn many_documents(ctx: &KbContext, files: &BTreeSet<String>) -> bool {
    let ids = files.iter().take(MASS_EDIT_LOOKUP).cloned().collect();
    match ctx.storage.get_by_ids(ids).await {
        Ok(docs) => docs.len() > MASS_EDIT_DOCUMENTS,
        Err(_) => true,
    }
}

// ---------------------------------------------------------------------------
// Session -> the documents it wrote or edited
// ---------------------------------------------------------------------------

/// How many documents the card lists; the count is always the full one.
pub(super) const CARD_DOCUMENTS_CAP: usize = 20;

/// The documents among `rows` that the session wrote or edited, one entry
/// each, written ones first, plus how many there are in all. Only what is
/// indexed now is a document, so every entry can be opened. A document that
/// was moved is found at its new place, and a new one at its old name is not
/// taken for it.
///
/// Memories and sessions have their own sections, and uploads to a terminal
/// are not documents, so those corpora are left out. So is a document it has only
/// because it copied the message in which an older session wrote it: the document
/// names that one.
pub(super) async fn documents_of(
    state: &Arc<KbHandles>,
    session: &SessionOut,
    rows: &[SessionFileRow],
) -> (Vec<DocumentItem>, u32) {
    let links = crate::session_links::known(state).await;
    let mut by_kb: BTreeMap<&str, BTreeMap<&str, bool>> = BTreeMap::new();
    for r in rows {
        let shares = &links.shares;
        if shares.repeats_change(&r.session_id, &r.path, &r.action) {
            continue;
        }
        let (true, Some(kb), Some(id)) = (r.in_corpus, &r.target_kb, &r.target_artifact_id) else {
            continue;
        };
        let wrote = match r.action.as_str() {
            "write" => true,
            "edit" => false,
            _ => continue,
        };
        *by_kb.entry(kb).or_default().entry(id).or_default() |= wrote;
    }
    if by_kb.is_empty() {
        return (Vec::new(), 0);
    }
    let span = (session.started_at, session.ended_at.max(session.started_at));
    let files_kb = {
        let config = state.config.read().await;
        config.terminal.files_kb().map(str::to_string)
    };
    let mut futs: Vec<super::CorpusFut<'_, Vec<DocumentItem>>> = Vec::new();
    for (kb_name, ctx) in state.kbs.iter() {
        let holds_documents = ctx.memory_scope.is_none()
            && files_kb.as_deref() != Some(kb_name.as_str())
            && !super::search::is_sessions_corpus(kb_name, ctx.default_search_category.as_deref());
        if !holds_documents {
            continue;
        }
        let Some(ids) = by_kb.remove(kb_name.as_str()) else {
            continue;
        };
        futs.push(Box::pin(documents_in(kb_name, ctx, ids, span)));
    }
    let mut out: Vec<DocumentItem> = super::buffered_join(futs, state.fanout_cap)
        .await
        .into_iter()
        .flatten()
        .collect();
    out.sort_by(|a, b| {
        (b.action == "write")
            .cmp(&(a.action == "write"))
            .then_with(|| a.kb.cmp(&b.kb))
            .then_with(|| a.source_relative.cmp(&b.source_relative))
    });
    let total = out.len() as u32;
    out.truncate(CARD_DOCUMENTS_CAP);
    (out, total)
}

async fn documents_in(
    kb: &KbName,
    ctx: &KbContext,
    ids: BTreeMap<&str, bool>,
    span: (i64, i64),
) -> Vec<DocumentItem> {
    let asked: Vec<String> = ids.keys().map(|id| id.to_string()).collect();
    let (from, until) = span;
    let named = match ctx
        .storage
        .moves_named_between(asked.clone(), from, until)
        .await
    {
        Ok(named) => named,
        Err(e) => {
            tracing::warn!(kb = %kb, error = %e, "moves_named_between failed");
            asked.into_iter().map(|id| (id.clone(), id)).collect()
        }
    };
    let mut wrote: HashMap<String, bool> = HashMap::new();
    for (then, now) in named {
        let w = ids.get(then.as_str()).copied().unwrap_or_default();
        *wrote.entry(now).or_default() |= w;
    }
    let docs = ctx
        .storage
        .get_by_ids(wrote.keys().cloned().collect())
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(kb = %kb, error = %e, "get_by_ids failed for a session's documents");
            Vec::new()
        });
    docs.into_iter()
        .filter_map(|d| {
            let source_relative = kb_core::paths::doc_rel_path(&d.path, &ctx.source_path);
            // Without it there is nothing to open.
            (!source_relative.is_empty()).then(|| DocumentItem {
                kb: kb.as_str().to_string(),
                source_relative,
                title: d.title,
                action: if wrote.get(&d.id).copied().unwrap_or_default() {
                    "write"
                } else {
                    "edit"
                }
                .to_string(),
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Recompute the stored links
// ---------------------------------------------------------------------------

/// Rows per page: one read, one short write transaction.
const RELINK_PAGE: u32 = 500;
/// Distinct paths remembered during a pass before the memory starts over.
const RELINK_MEMO: usize = 50_000;

#[derive(Debug, Deserialize, Default)]
pub struct RelinkFilesParams {
    #[serde(default)]
    pub apply: bool,
}

#[derive(Debug, Serialize)]
pub struct RelinkFilesKb {
    pub kb: String,
    pub would_change: u64,
    pub changed: u64,
}

/// What the pass means for one corpus that files lead to. Counts are rows: one
/// file that three captures edited is three.
#[derive(Debug, Default, Serialize)]
pub struct RelinkFilesTarget {
    pub kb: String,
    /// Rows that newly lead here.
    pub linked: u64,
    /// Of those, how many name a file that exists now. A wrong line in
    /// `[host_paths]` shows up as a low number.
    pub on_disk: u64,
    /// Rows that led here and no longer do.
    pub unlinked: u64,
    /// All rows that lead here after the pass.
    pub rows: u64,
}

#[derive(Debug, Serialize)]
pub struct RelinkFilesResponse {
    pub apply: bool,
    pub scanned: u64,
    pub would_change: u64,
    pub changed: u64,
    /// By the corpus the sessions are stored in.
    pub kbs: Vec<RelinkFilesKb>,
    /// By the corpus the files lie in.
    pub targets: Vec<RelinkFilesTarget>,
    /// Corpora no session file leads to: a missing `[host_paths]` line, or a
    /// corpus no session has touched.
    pub without_files: Vec<String>,
    /// kbs whose pass stopped early (closed error class, never the raw text).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub degraded: Vec<crate::routes::context::DegradedLane>,
}

#[derive(Default)]
struct Pass {
    scanned: u64,
    would_change: u64,
    changed: u64,
    targets: BTreeMap<String, RelinkFilesTarget>,
}

impl Pass {
    fn target(&mut self, kb: &str) -> &mut RelinkFilesTarget {
        self.targets.entry(kb.to_string()).or_default()
    }

    /// Count one row; `Some` is the row as it should be stored.
    fn take(&mut self, mut row: StoredFileLink, now: &Resolved) -> Option<StoredFileLink> {
        self.scanned += 1;
        let changes = row.link != now.link;
        let (was, is) = (&row.link.target_kb, &now.link.target_kb);
        if let Some(kb) = is {
            let t = self.target(kb);
            t.rows += 1;
            if changes {
                t.linked += 1;
                t.on_disk += u64::from(now.on_disk);
            }
        }
        if let Some(kb) = was.as_ref().filter(|_| was != is) {
            self.target(kb).unlinked += 1;
        }
        if !changes {
            return None;
        }
        self.would_change += 1;
        row.link = now.link.clone();
        Some(row)
    }
}

#[derive(Clone)]
struct Resolved {
    link: FileLink,
    on_disk: bool,
}

fn resolve(path: &str, cwd: Option<&str>, mounts: &[CorpusMount]) -> Resolved {
    let (in_corpus, target_kb, target_artifact_id) = resolve_corpus_path(path, cwd, mounts);
    let on_disk = in_corpus
        && kb_core::sessions::locate(path, cwd, mounts).is_some_and(|(kb, rel)| {
            mounts
                .iter()
                .any(|m| m.kb == kb && m.source_root.join(&rel).is_file())
        });
    Resolved {
        link: FileLink {
            in_corpus,
            target_kb,
            target_artifact_id,
        },
        on_disk,
    }
}

/// `POST /api/sessions/relink-files[?apply=true]` — recompute where every
/// stored session file leads, from its recorded path and its session's folder,
/// with the mounts and `[host_paths]` of this daemon.
///
/// Dry-run unless `apply=true`. Paths are resolved here, off the storage
/// actor, because that touches the file system; the actor only reads a page
/// and writes the rows that changed, one short transaction each. The index
/// generation moves at most once per corpus, at the end. Safe to repeat: a
/// second run changes nothing. The answer carries counts and corpus names,
/// never a path.
pub async fn relink_files(
    State(state): State<Arc<KbHandles>>,
    Query(params): Query<RelinkFilesParams>,
) -> impl IntoResponse {
    let apply = params.apply;
    let mounts = kb_core::sessions::corpus_mounts();
    type KbPass<'a> = (&'a KbName, Pass, Option<kb_core::Error>);
    let mut futs: Vec<super::CorpusFut<'_, KbPass<'_>>> = Vec::new();
    for (kb_name, ctx) in state.kbs.iter() {
        let mounts = mounts.clone();
        futs.push(Box::pin(async move {
            let mut pass = Pass::default();
            let mut error = relink_kb(ctx, &mounts, apply, &mut pass).await.err();
            if pass.changed > 0 {
                let ended = ctx.storage.session_files_relink(Vec::new(), true).await;
                error = error.or(ended.err());
            }
            (kb_name, pass, error)
        }));
    }
    let mut resp = RelinkFilesResponse {
        apply,
        scanned: 0,
        would_change: 0,
        changed: 0,
        kbs: Vec::new(),
        targets: Vec::new(),
        without_files: Vec::new(),
        degraded: Vec::new(),
    };
    let mut targets: BTreeMap<String, RelinkFilesTarget> = BTreeMap::new();
    for (kb_name, pass, error) in super::buffered_join(futs, state.fanout_cap).await {
        if let Some(e) = error {
            tracing::warn!(kb = %kb_name, error = %e, "relink-files failed");
            resp.degraded.push(crate::routes::context::degraded_of(
                kb_name.as_str(),
                "relink-files",
                crate::routes::context::classify_query_error(&e.to_string()),
            ));
        }
        resp.scanned += pass.scanned;
        resp.would_change += pass.would_change;
        resp.changed += pass.changed;
        if pass.scanned > 0 {
            resp.kbs.push(RelinkFilesKb {
                kb: kb_name.as_str().to_string(),
                would_change: pass.would_change,
                changed: pass.changed,
            });
        }
        for (kb, t) in pass.targets {
            let sum = targets.entry(kb).or_default();
            sum.linked += t.linked;
            sum.on_disk += t.on_disk;
            sum.unlinked += t.unlinked;
            sum.rows += t.rows;
        }
    }
    resp.without_files = state
        .kbs
        .keys()
        .map(|kb| kb.as_str().to_string())
        .filter(|kb| targets.get(kb).is_none_or(|t| t.rows == 0))
        .collect();
    resp.targets = targets
        .into_iter()
        .map(|(kb, t)| RelinkFilesTarget { kb, ..t })
        .collect();
    Json(resp)
}

async fn relink_kb(
    ctx: &KbContext,
    mounts: &Arc<Vec<CorpusMount>>,
    apply: bool,
    pass: &mut Pass,
) -> Result<(), kb_core::Error> {
    type Memo = HashMap<(String, Option<String>), Resolved>;
    let mut memo: Memo = HashMap::new();
    let mut after = None;
    loop {
        let page = ctx.storage.session_files_page(after, RELINK_PAGE).await?;
        let Some(last) = page.last() else {
            return Ok(());
        };
        after = Some(last.key.clone());
        let mounts = mounts.clone();
        let (resolved, kept) = tokio::task::spawn_blocking(move || {
            if memo.len() > RELINK_MEMO {
                memo.clear();
            }
            let resolved: Vec<(StoredFileLink, Resolved)> = page
                .into_iter()
                .map(|row| {
                    let now = memo
                        .entry((row.key.path.clone(), row.cwd.clone()))
                        .or_insert_with(|| resolve(&row.key.path, row.cwd.as_deref(), &mounts))
                        .clone();
                    (row, now)
                })
                .collect();
            (resolved, memo)
        })
        .await
        .map_err(|e| kb_core::Error::Storage(format!("relink-files: {e}")))?;
        memo = kept;
        let rows: Vec<StoredFileLink> = resolved
            .into_iter()
            .filter_map(|(row, now)| pass.take(row, &now))
            .collect();
        if apply && !rows.is_empty() {
            pass.changed += ctx.storage.session_files_relink(rows, false).await?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::storage::sqlite::SessionFileKey;

    fn link(kb: Option<&str>) -> FileLink {
        FileLink {
            in_corpus: kb.is_some(),
            target_kb: kb.map(str::to_string),
            target_artifact_id: kb.map(|_| "id".to_string()),
        }
    }

    fn row(kb: Option<&str>) -> StoredFileLink {
        StoredFileLink {
            key: SessionFileKey::default(),
            cwd: None,
            link: link(kb),
        }
    }

    #[test]
    fn a_pass_counts_what_it_links_what_it_unlinks_and_what_stays() {
        let mut pass = Pass::default();
        let to = |kb: Option<&str>, on_disk: bool| Resolved {
            link: link(kb),
            on_disk,
        };
        let stored = pass.take(row(None), &to(Some("notes"), true)).unwrap();
        assert_eq!(stored.link, link(Some("notes")));
        assert!(pass.take(row(None), &to(Some("notes"), false)).is_some());
        assert!(pass
            .take(row(Some("notes")), &to(Some("notes"), true))
            .is_none());
        assert!(pass
            .take(row(Some("old")), &to(Some("notes"), true))
            .is_some());
        assert!(pass.take(row(Some("old")), &to(None, false)).is_some());
        assert!(pass.take(row(None), &to(None, false)).is_none());
        assert_eq!((pass.scanned, pass.would_change), (6, 4));
        let notes = &pass.targets["notes"];
        assert_eq!(
            (notes.linked, notes.on_disk, notes.unlinked, notes.rows),
            (3, 2, 0, 4)
        );
        let old = &pass.targets["old"];
        assert_eq!((old.linked, old.unlinked, old.rows), (0, 2, 0));
    }

    #[test]
    fn resolve_says_whether_the_file_is_there() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        std::fs::write(root.join("a.html"), b"x").unwrap();
        let mounts = [CorpusMount {
            kb: "notes".into(),
            host_roots: vec![("/home/me/notes".into(), root.clone())],
            source_root: root,
        }];
        let there = resolve("/home/me/notes/a.html", None, &mounts);
        assert!(there.link.in_corpus && there.on_disk);
        let gone = resolve("/home/me/notes/b.html", None, &mounts);
        assert!(gone.link.in_corpus && !gone.on_disk);
        let outside = resolve("/etc/hosts", None, &mounts);
        assert_eq!(outside.link, FileLink::default());
        assert!(!outside.on_disk);
    }
}
