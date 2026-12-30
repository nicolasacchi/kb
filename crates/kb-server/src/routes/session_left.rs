//! The documents a session made and left in the folder it worked in
//! (KEEPPLANS): the second list under Documents on its page.
//!
//! * [`left_of`]: the list, from the record of the session's own capture. No
//!   folder is walked and no file outside kb is looked at, so an entry may be
//!   gone from the folder; the keep door says so when it is asked for it.
//! * [`left_file`]: the same list as the check of that door
//!   (`terminal::keep_left`): only what is listed can be asked for.
//! * [`kept_from`]: from which session a kept copy is, for the line on the
//!   document.
//!
//! SHOWN, NEVER SCORED (#10, #11).

use super::session_card::{capture_facts, CaptureFacts, CARD_LEFT_CAP};
use super::session_documents::{logical_id, WrittenBy, WrittenHow};
use super::sessions::{lookup_session, session_chain_parts, SessionOut};
use crate::state::{KbContext, KbHandles};
use kb_core::filestore::{document_rel, session_of_document};
use kb_core::sessions::card::{KeptCopy, LeftItem};
use kb_core::sessions::left::MadeDocument;
use kb_core::sessions::{corpus_mounts, resolve_corpus_path, CorpusMount};
use kb_core::types::KbName;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// The files corpus: its name and its folder, when one is configured and served.
pub(crate) async fn files_corpus(state: &KbHandles) -> Option<(String, PathBuf)> {
    let cfg = state.config.read().await;
    let name = cfg.terminal.files_kb()?;
    state
        .kbs
        .iter()
        .find(|(kb, _)| kb.as_str() == name)
        .map(|(kb, ctx)| (kb.as_str().to_string(), ctx.source_path.clone()))
}

/// `path` relative to `folder`; `None` when it is not below it. As text: the
/// folder is on the host, not here.
fn below(path: &str, folder: &str) -> Option<String> {
    let folder = Path::new(folder);
    let mut plain = PathBuf::new();
    for part in folder.join(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                plain.pop();
            }
            other => plain.push(other),
        }
    }
    let rel = plain.strip_prefix(folder).ok()?.to_str()?;
    (!rel.is_empty()).then(|| rel.to_string())
}

/// The folder of a session: the one it began in when most of its work was there
/// or below it (a `cd` into a part of the project moves the working folder),
/// else the one it mostly worked in.
fn folder_of(worked_in: &str, first: Option<&str>) -> String {
    first
        .filter(|f| f.bytes().any(|b| b != b'/') && Path::new(worked_in).starts_with(f))
        .unwrap_or(worked_in)
        .to_string()
}

/// What the session left below `folder` in no corpus, the newest first; what
/// only a helper made has no date and comes last. `worked_in` is what a
/// helper's relative path is relative to.
///
/// Blocking: looking for the corpus of a path touches the file system.
fn left_in(
    folder: &str,
    worked_in: &str,
    made: &[MadeDocument],
    by_helpers: &[String],
    mounts: &[CorpusMount],
) -> Vec<(String, Option<i64>)> {
    if !folder.starts_with('/') || folder.bytes().all(|b| b == b'/') {
        return Vec::new();
    }
    let mut found: BTreeMap<String, Option<i64>> = BTreeMap::new();
    for path in by_helpers {
        let path = Path::new(worked_in).join(path);
        if let Some(rel) = path.to_str().and_then(|p| below(p, folder)) {
            found.insert(rel, None);
        }
    }
    for doc in made {
        if let Some(rel) = below(&doc.path, folder) {
            found.insert(rel, doc.at);
        }
    }
    found.retain(|rel, _| !resolve_corpus_path(rel, Some(folder), mounts).0);
    let mut out: Vec<(String, Option<i64>)> = found.into_iter().collect();
    // Stable: the same time keeps the order of the names.
    out.sort_by_key(|o| std::cmp::Reverse(o.1));
    out
}

/// The folder of the session, and what it left there.
async fn left_paths(
    session: &SessionOut,
    facts: &Arc<CaptureFacts>,
) -> (String, Vec<(String, Option<i64>)>) {
    let Some(worked_in) = session.cwd.clone() else {
        return Default::default();
    };
    let facts = facts.clone();
    tokio::task::spawn_blocking(move || {
        let folder = folder_of(&worked_in, facts.first_folder.as_deref());
        let left = left_in(
            &folder,
            &worked_in,
            &facts.made,
            &facts.helpers_made,
            &corpus_mounts(),
        );
        (folder, left)
    })
    .await
    .unwrap_or_default()
}

/// The list for the card, and how many there are in all.
pub(super) async fn left_of(
    state: &Arc<KbHandles>,
    session: &SessionOut,
    facts: &Arc<CaptureFacts>,
) -> (Vec<LeftItem>, u32) {
    let (_, mut left) = left_paths(session, facts).await;
    let total = left.len() as u32;
    left.truncate(CARD_LEFT_CAP);
    let corpus = files_corpus(state).await;
    let owner = logical_id(session).to_string();
    let items = tokio::task::spawn_blocking(move || {
        left.into_iter()
            .map(|(path, at)| LeftItem {
                kept: corpus
                    .as_ref()
                    .and_then(|(kb, root)| kept_copy(kb, root, &owner, &path)),
                path,
                at,
            })
            .collect()
    })
    .await
    .unwrap_or_default();
    (items, total)
}

/// The copy of `path` in the files corpus, from the file itself. Blocking.
pub(crate) fn kept_copy(kb: &str, root: &Path, session_id: &str, path: &str) -> Option<KeptCopy> {
    let rel = document_rel(session_id, path)?;
    let at = changed_at(&root.join(&rel))?;
    Some(KeptCopy {
        kb: kb.to_string(),
        source_relative: rel,
        at,
    })
}

fn changed_at(file: &Path) -> Option<i64> {
    let meta = std::fs::metadata(file).ok().filter(|m| m.is_file())?;
    let since = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some(since.as_secs() as i64)
}

/// A file of the list of a session, as the keep door needs it.
pub(crate) struct LeftFile {
    /// The folder of the session on the host.
    pub folder: String,
    /// The id the copy is kept under: the first part of a long conversation.
    pub owner: String,
}

/// The file `path` of session `session_id`, when it is on that session's list.
pub(crate) async fn left_file(
    state: &Arc<KbHandles>,
    session_id: &str,
    path: &str,
) -> Option<LeftFile> {
    let session = lookup_session(state, session_id).await?;
    let parts = session_chain_parts(state, &session.session_id).await;
    let facts = capture_facts(state, &session, &parts).await.ok()?;
    let (folder, left) = left_paths(&session, &facts).await;
    if !left.iter().any(|(rel, _)| rel == path) {
        return None;
    }
    Some(LeftFile {
        owner: logical_id(&session).to_string(),
        folder,
    })
}

/// The session a kept document is from, and when it was kept. `None` for every
/// document that is not such a copy.
pub(super) async fn kept_from(
    state: &Arc<KbHandles>,
    kb: &KbName,
    ctx: &KbContext,
    path: &str,
) -> Option<WrittenBy> {
    let is_files = state.config.read().await.terminal.files_kb() == Some(kb.as_str());
    if !is_files {
        return None;
    }
    let rel = kb_core::paths::doc_rel_path(path, &ctx.source_path);
    let session = lookup_session(state, session_of_document(&rel)?).await?;
    let at = changed_at(&ctx.source_path.join(&rel))?;
    Some(WrittenBy {
        session_id: session.session_id,
        kb: session.kb,
        display_name: session.display_name,
        harness: session.harness,
        at,
        how: WrittenHow::Kept,
        others: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(path: &str, at: i64) -> MadeDocument {
        MadeDocument {
            path: path.to_string(),
            at: Some(at),
        }
    }

    #[test]
    fn only_what_is_below_the_folder_and_in_no_corpus_is_left_newest_first() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("work");
        std::fs::create_dir_all(folder.join("notes")).unwrap();
        let folder = folder.to_str().unwrap();
        let mounts = [CorpusMount {
            kb: "notes".to_string(),
            source_root: Path::new(folder).join("notes"),
            host_roots: Vec::new(),
        }];
        let at = |rel: &str| format!("{folder}/{rel}");
        let made = [
            made(&at("plan.md"), 10),
            made(&at("docs/report.html"), 30),
            made(&at("notes/in-kb.md"), 40),
            made(&format!("{folder}-old/other.md"), 50),
            made("/elsewhere/x.md", 60),
        ];
        let helpers = [
            "docs/by-helper.md".to_string(),
            // Changed by the session after its helper made it: it has a date.
            at("plan.md"),
            at("notes/helper-in-kb.md"),
            "/elsewhere/y.md".to_string(),
        ];
        let list = left_in(folder, folder, &made, &helpers, &mounts);
        assert_eq!(
            list,
            [
                ("docs/report.html".to_string(), Some(30)),
                ("plan.md".to_string(), Some(10)),
                ("docs/by-helper.md".to_string(), None),
            ]
        );
        assert!(left_in("/", folder, &made, &helpers, &mounts).is_empty());
        assert!(left_in("", folder, &made, &helpers, &mounts).is_empty());
        // A helper names its file from where the session was, not from the top.
        let sub = format!("{folder}/web");
        let list = left_in(folder, &sub, &[], &["a.md".to_string()], &mounts);
        assert_eq!(list, [("web/a.md".to_string(), None)]);
    }

    #[test]
    fn the_folder_is_where_the_session_began_unless_it_left_it() {
        assert_eq!(folder_of("/w/p/web", Some("/w/p")), "/w/p");
        assert_eq!(folder_of("/w/p", Some("/w/p")), "/w/p");
        assert_eq!(folder_of("/w/p", Some("/w/p/web")), "/w/p");
        assert_eq!(folder_of("/w/p2", Some("/w/p")), "/w/p2");
        assert_eq!(folder_of("/w/p", Some("/")), "/w/p");
        assert_eq!(folder_of("/w/p", None), "/w/p");
    }

    #[test]
    fn a_path_that_climbs_out_is_not_below() {
        assert_eq!(below("a/../b.md", "/w/p").as_deref(), Some("b.md"));
        assert_eq!(below("../p2/b.md", "/w/p"), None);
        assert_eq!(below("/w/p2/b.md", "/w/p"), None);
        assert_eq!(below("/w/p/b.md", "/w/p/").as_deref(), Some("b.md"));
        assert_eq!(below("/w/p", "/w/p"), None);
    }
}
