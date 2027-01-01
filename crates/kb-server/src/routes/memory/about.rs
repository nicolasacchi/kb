//! What a row about a memory says of it, for a person: one sentence, who gets
//! it, what the owner said about it, an open report, and what replaces it.
//! Read for the rows in hand, after any ranking, and never by the scorer
//! (invariant #10).
//!
//! `GET /api/kb/{kb}/memories/{id}` answers the same with the whole text. A
//! look at a memory is no visit: nothing here writes a history row.

use super::{
    flag_tool, own_project, own_tags,
    pairs::{reach_of, Reach},
    verdicts::{not_memories, MemoryVerdict, Verdicts},
};
use crate::middleware::error_to_problem_json;
use crate::routes::context::{degraded_of, DegradedLane};
use crate::routes::search::{memory_rows, ReplacedBy, Replacements};
use crate::routes::{buffered_join, resolve_kb, CorpusFut};
use crate::state::KbHandles;
use axum::{
    body::Body,
    extract::{Path, State},
    http::Response,
    response::IntoResponse,
    Json,
};
use kb_core::memory::{first_sentence, says_every_project, DEFAULT_SALIENCE, STATUS_FORGOTTEN};
use kb_core::types::KbName;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// An open report on a memory: `kb memory flag`, or a comment of the same form.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemoryReport {
    pub comment_id: String,
    pub reason: String,
    /// The tool it was made in, `you` for the owner, or `unknown`.
    pub by: String,
    /// Unix seconds.
    pub at: i64,
}

/// What a row about a memory says of it.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemoryAbout {
    /// Its summary, else the first sentence of its text. Can be empty.
    pub sentence: String,
    /// When it was written, unix seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub created_unix: Option<i64>,
    pub reach: Reach,
    /// Shared with every project, but given to one only when its tags name the
    /// project or the question: no pin and no first tag says "for all".
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub only_when_named: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub pinned: bool,
    /// Its importance is so low that agents do not get it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub below_floor: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub forgotten: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub replaced_by: Option<ReplacedBy>,
    /// Open reports, the oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<Vec<MemoryReport>>", optional))]
    pub reports: Vec<MemoryReport>,
    /// What the owner said about it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<Vec<MemoryVerdict>>", optional))]
    pub verdicts: Vec<MemoryVerdict>,
}

/// One memory that was asked for.
#[derive(Debug, Clone)]
pub(in crate::routes) struct Known {
    pub(in crate::routes) title: String,
    pub(in crate::routes) source_relative: String,
    pub(in crate::routes) about: MemoryAbout,
}

/// The memories that were asked for, by (corpus, id). One that is not there is
/// gone, or its corpus is named in `degraded`.
#[derive(Debug, Default)]
pub(in crate::routes) struct KnownMemories {
    pub(in crate::routes) rows: HashMap<(String, String), Known>,
    pub(in crate::routes) degraded: Vec<DegradedLane>,
}

/// What one corpus keeps beside its rows.
struct Beside {
    pinned: Option<HashSet<String>>,
    links: HashMap<String, HashSet<String>>,
    verdicts: Verdicts,
}

/// Reads the memories `keys` names. The rows come from the gallery snapshots
/// the daemon holds in memory, so the price is one small read per corpus and
/// one review file per memory.
pub(in crate::routes) async fn of(state: &KbHandles, keys: &[(String, String)]) -> KnownMemories {
    let mut out = KnownMemories::default();
    let mut wanted: HashMap<&str, HashSet<&str>> = HashMap::new();
    for (kb, id) in keys {
        wanted.entry(kb).or_default().insert(id);
    }
    if wanted.is_empty() {
        return out;
    }
    let mut futs: Vec<CorpusFut<'_, (&str, Beside)>> = Vec::new();
    for (name, ctx) in &state.kbs {
        if !wanted.contains_key(name.as_str()) {
            continue;
        }
        futs.push(Box::pin(async move {
            let (pinned, links, verdicts) = tokio::join!(
                ctx.storage.pinned_memories_set(),
                ctx.storage.memory_links_all(),
                ctx.storage.memory_verdicts_all(),
            );
            let beside = Beside {
                pinned: pinned.ok(),
                links: links.unwrap_or_default(),
                verdicts: Verdicts::of(verdicts.unwrap_or_default()),
            };
            (name.as_str(), beside)
        }));
    }
    let reports = {
        let paths = Arc::clone(&state.paths);
        let keys = keys.to_vec();
        tokio::task::spawn_blocking(move || open_reports(&paths, &keys))
    };
    let (corpora, beside, reports) = tokio::join!(
        memory_rows(state, true, None),
        buffered_join(futs, state.fanout_cap),
        reports,
    );
    let beside: HashMap<&str, Beside> = beside.into_iter().collect();
    let mut reports = reports.unwrap_or_default();
    let daemon_policy = *state.memory_policy.read().await;
    let replacements = Replacements::of(&corpora);
    for c in &corpora {
        let (Some(ids), Some(beside)) = (wanted.get(c.kb), beside.get(c.kb)) else {
            continue;
        };
        let rows = match &c.rows {
            Ok(rows) => rows,
            Err(class) => {
                out.degraded.push(degraded_of(c.kb, "memory.about", *class));
                continue;
            }
        };
        let Some((name, ctx)) = state.kbs.iter().find(|(name, _)| name.as_str() == c.kb) else {
            continue;
        };
        let project = own_project(name, ctx);
        let floor = ctx
            .memory_decay_policy
            .unwrap_or(daemon_policy)
            .drop_threshold();
        for doc in rows.iter().map(|r| &r.doc) {
            if !ids.contains(doc.id.as_str()) {
                continue;
            }
            let key = (c.kb.to_string(), doc.id.clone());
            let pinned = beside.pinned.as_ref().map(|set| set.contains(&doc.id));
            let reach = reach_of(project, beside.links.get(&doc.id));
            let about = MemoryAbout {
                sentence: match doc.kb_summary.as_deref().map(str::trim) {
                    Some(summary) if !summary.is_empty() => summary.to_string(),
                    _ => first_sentence(&doc.title, doc.summary.as_deref().unwrap_or_default()),
                },
                created_unix: doc.created_unix.or(doc.mtime_unix),
                only_when_named: reach.every_project
                    && pinned == Some(false)
                    && !says_every_project(own_tags(doc)),
                reach,
                pinned: pinned == Some(true),
                below_floor: pinned == Some(false)
                    && doc.kb_salience.unwrap_or(DEFAULT_SALIENCE) <= floor,
                forgotten: doc.kb_status.as_deref() == Some(STATUS_FORGOTTEN),
                replaced_by: replacements.replaced_by(&corpora, c.kb, &doc.id),
                reports: reports.remove(&key).unwrap_or_default(),
                verdicts: beside.verdicts.on(&doc.id).to_vec(),
            };
            let known = Known {
                title: doc.title.clone(),
                source_relative: kb_core::paths::doc_rel_path(&doc.path, &ctx.source_path),
                about,
            };
            out.rows.insert(key, known);
        }
    }
    out
}

/// The open reports on each memory. Public comments only: a private note is
/// never said to anybody (invariant #6). Blocking file reads.
fn open_reports(
    paths: &kb_core::paths::KbPaths,
    keys: &[(String, String)],
) -> HashMap<(String, String), Vec<MemoryReport>> {
    let mut out = HashMap::new();
    for key in keys {
        let Ok(kb) = KbName::new(&key.0) else {
            continue;
        };
        if out.contains_key(key) {
            continue;
        }
        let Ok(Some(file)) = kb_core::review::load(&paths.kb_review_file(&kb, &key.1)) else {
            continue;
        };
        let mut open: Vec<MemoryReport> = file
            .visible(kb_core::review::Visibility::Public)
            .into_iter()
            .filter(|c| c.status == kb_core::review::CommentStatus::Open)
            .filter_map(|c| {
                Some(MemoryReport {
                    comment_id: c.id.clone(),
                    reason: kb_core::memory::flag_reason(&c.body)?.to_string(),
                    by: flag_tool(c),
                    at: c.created_at.timestamp(),
                })
            })
            .collect();
        open.sort_by(|a, b| (a.at, &a.comment_id).cmp(&(b.at, &b.comment_id)));
        if !open.is_empty() {
            out.insert(key.clone(), open);
        }
    }
    out
}

/// One memory, whole.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct MemoryRead {
    pub kb: String,
    pub id: String,
    pub title: String,
    pub source_relative: String,
    /// Its text without markup and without the title, one line per paragraph.
    pub text: String,
    pub about: MemoryAbout,
}

/// `GET /api/kb/{kb}/memories/{id}`: a memory with its whole text.
pub async fn get(
    State(state): State<Arc<KbHandles>>,
    Path((kb, id)): Path<(String, String)>,
) -> Response<Body> {
    let (kb_name, ctx) = match resolve_kb(&state, &kb) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if ctx.memory_scope.is_none() {
        return error_to_problem_json(&not_memories(kb_name.as_str()));
    }
    let gone = || kb_core::Error::NotFound(format!("artifact {id} in kb {kb_name}"));
    let doc = match ctx.storage.get_by_id(id.clone()).await {
        Ok(Some(doc)) => doc,
        Ok(None) => return error_to_problem_json(&gone()),
        Err(e) => return error_to_problem_json(&e),
    };
    if let Err(e) = crate::routes::boundary::confine_source(&ctx.source_path, &doc) {
        return error_to_problem_json(&e);
    }
    let key = (kb_name.as_str().to_string(), id.clone());
    let mut known = of(&state, std::slice::from_ref(&key)).await;
    let Some(row) = known.rows.remove(&key) else {
        return error_to_problem_json(&match known.degraded.first() {
            Some(_) => kb_core::Error::Storage(format!("kb {kb_name} does not answer")),
            None => gone(),
        });
    };
    let src = match tokio::fs::read_to_string(&doc.path).await {
        Ok(src) => src,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return error_to_problem_json(&gone()),
        Err(e) => {
            return error_to_problem_json(&kb_core::Error::Storage(format!("read {id}: {e}")))
        }
    };
    let is_md = ctx.ext_map.is_markdown(std::path::Path::new(&doc.path));
    Json(MemoryRead {
        kb: key.0,
        id: key.1,
        text: whole_text(&row.title, &src, is_md),
        title: row.title,
        source_relative: row.source_relative,
        about: row.about,
    })
    .into_response()
}

fn whole_text(title: &str, src: &str, is_md: bool) -> String {
    let text = if is_md {
        kb_core::parser::text_blocks(&kb_core::parser::extract_markdown(src).1)
    } else {
        kb_core::parser::text_blocks(src)
    };
    match text.split_once('\n') {
        Some((first, rest)) if first.trim() == title.trim() => rest.to_string(),
        None if text.trim() == title.trim() => String::new(),
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_text_has_no_title_and_no_markup() {
        let html = "<html><body><main><h1>The port</h1>\n<p>It is <b>2222</b> now.</p>\
                    <p>Not 22.</p></main></body></html>";
        assert_eq!(
            whole_text("The port", html, false),
            "It is 2222 now.\nNot 22."
        );
        assert_eq!(
            whole_text("The port", "# The port\n\nIt is **2222** now.\n", true),
            "It is 2222 now."
        );
        assert_eq!(whole_text("Other", html, false).lines().count(), 3);
    }

    /// A private note is not a report, and a closed report is none any more.
    #[test]
    fn only_open_public_reports_are_said() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = super::super::tests::test_paths(tmp.path());
        let kb = KbName::new("facts").unwrap();
        let path = paths.kb_review_file(&kb, "aaaaaaaaaaaa");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = kb_core::review::ReviewFile::empty_skeleton(&kb, "aaaaaaaaaaaa", "t");
        for (body, private, closed) in [
            ("[kb-flag] the port moved", false, false),
            ("[kb-flag] my own doubt", true, false),
            ("[kb-flag] settled", false, true),
            ("a plain comment", false, false),
        ] {
            let id = file
                .add_comment(kb_core::review::NewComment {
                    file: "aaaaaaaaaaaa".to_string(),
                    file_label: "main".to_string(),
                    anchor: kb_core::review::Anchor::File,
                    author: kb_core::review::Author::Claude,
                    body: body.to_string(),
                    choices: Vec::new(),
                    attachments: Vec::new(),
                    user: None,
                    tags: vec!["tool-omp".to_string()],
                    private,
                })
                .id
                .clone();
            if closed {
                file.set_comment_status(&id, kb_core::review::CommentStatus::Resolved)
                    .unwrap();
            }
        }
        kb_core::review::save_atomic(&path, &file, None).unwrap();
        let key = ("facts".to_string(), "aaaaaaaaaaaa".to_string());
        let said = open_reports(&paths, &[key.clone(), key.clone()]);
        let rows: Vec<_> = said[&key].iter().map(|r| (&*r.reason, &*r.by)).collect();
        assert_eq!(rows, [("the port moved", "omp")]);
    }
}
