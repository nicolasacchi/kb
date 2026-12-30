//! `GET /api/project-corpora[?project=<name>]`: the corpora that belong to a
//! project, and which corpora somebody outside can see.
//!
//! The corpus menu fills "This project" with it, a session and a terminal lead
//! to the documents of their project with it, and a "save in" list offers a
//! corpus of the project first and says which ones are seen outside. It offers;
//! it chooses nothing, and no search, recall or access rule reads it.
//!
//! The rule is [`kb_core::sessions::project_corpora`]. The answer has names only:
//! no folder of the host, whoever asks.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use kb_core::sessions::project_corpora::{
    corpora_of, in_public_repositories, places, project_named, CorpusPlace,
};
use kb_core::sessions::starts::{main_folders, StartRow};
use kb_core::sessions::{corpus_mounts, CorpusMount, ProjectRule};
use serde::{Deserialize, Serialize};

use crate::middleware::error_to_problem_json;
use crate::state::KbHandles;

#[derive(Debug, Deserialize, Default)]
pub struct Params {
    /// What a page knows the project by: its id, the slug of its sessions, its
    /// label, or the name of its folder. Absent: only `outside`.
    pub project: Option<String>,
}

/// One corpus of a project.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ProjectCorpus {
    pub kb: String,
    /// `"named"` in `[projects.<id>]`, or `"folder"`: it lies in the project.
    pub why: &'static str,
}

/// A corpus that somebody outside can see. One that is not listed is not known
/// to be seen, which is not a promise that it is private.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct CorpusOutside {
    pub kb: String,
    /// `[reader] corpora`: a reader link can be made for it.
    pub readers: bool,
    /// `[guest] corpora`: a guest key can be made for it.
    pub guests: bool,
    /// Its folder lies in a project with `public = true`. kb knows no other
    /// sign that a repository is public.
    pub public_repo: bool,
}

#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ProjectCorporaResponse {
    /// The project's name. Absent when none was asked for or kb knows none by
    /// that name.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub label: Option<String>,
    /// The ones the configuration names first, then those in its folder.
    pub corpora: Vec<ProjectCorpus>,
    pub outside: Vec<CorpusOutside>,
}

/// `GET /api/project-corpora`.
pub async fn get(State(state): State<Arc<KbHandles>>, Query(p): Query<Params>) -> Response {
    let mut futs: Vec<super::CorpusFut<'_, Option<Arc<Vec<StartRow>>>>> = Vec::new();
    for (kb, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            // Without its sessions a project has what the configuration says.
            ctx.storage
                .session_starts()
                .await
                .inspect_err(|e| {
                    tracing::warn!(kb = %kb, error = %e, "project-corpora: a corpus was not read");
                })
                .ok()
        }));
    }
    let rows = super::buffered_join(futs, state.fanout_cap).await;
    let rows: Vec<Arc<Vec<StartRow>>> = rows.into_iter().flatten().collect();
    let rule = super::sessions::project_rule(&state).await;
    let asked = p.project.unwrap_or_default();
    let ceiling = |names: Option<&BTreeSet<String>>| names.cloned().unwrap_or_default();
    let readers = ceiling(state.reader.as_ref().map(|r| &r.allowed));
    let guests = ceiling(state.guest.runtime().map(|g| &g.allowed));
    // Some thousand rows to group, and folders to resolve on the disk.
    let made = tokio::task::spawn_blocking(move || {
        let rows: Vec<&StartRow> = rows.iter().flat_map(|corpus| corpus.iter()).collect();
        answer(&asked, &rows, &rule, &corpus_places(), &readers, &guests)
    });
    match made.await {
        Ok(reply) => Json(reply).into_response(),
        Err(_) => error_to_problem_json(&kb_core::Error::Internal(anyhow::anyhow!(
            "the corpora of a project could not be read"
        ))),
    }
}

/// Every corpus of this daemon and where its files are on the host.
fn corpus_places() -> Vec<CorpusPlace> {
    let mounts = corpus_mounts();
    let place = |m: &CorpusMount| {
        let folders = m.host_folders().into_iter();
        CorpusPlace {
            kb: m.kb.clone(),
            folders: folders.map(|f| f.to_string_lossy().into_owned()).collect(),
        }
    };
    mounts.iter().map(place).collect()
}

fn answer(
    asked: &str,
    rows: &[&StartRow],
    rule: &ProjectRule,
    corpora: &[CorpusPlace],
    readers: &BTreeSet<String>,
    guests: &BTreeSet<String>,
) -> ProjectCorporaResponse {
    let places = places(rule, &main_folders(rows.iter().copied(), rule));
    let public = in_public_repositories(&places, corpora);
    let project = project_named(asked, &places, rule, rows);
    let its = project.map(|p| corpora_of(p, &places, corpora));
    let mut outside: Vec<CorpusOutside> = corpora
        .iter()
        .map(|c| CorpusOutside {
            readers: readers.contains(&c.kb),
            guests: guests.contains(&c.kb),
            public_repo: public.contains(&c.kb),
            kb: c.kb.clone(),
        })
        .filter(|c| c.readers || c.guests || c.public_repo)
        .collect();
    outside.sort_by(|a, b| a.kb.cmp(&b.kb));
    ProjectCorporaResponse {
        label: project.map(|p| p.label.clone()),
        corpora: its
            .unwrap_or_default()
            .into_iter()
            .map(|(kb, why)| ProjectCorpus {
                kb,
                why: why.as_str(),
            })
            .collect(),
        outside,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::sessions::ProjectDef;

    fn world() -> (ProjectRule, Vec<CorpusPlace>) {
        let garden = ProjectDef {
            id: "garden".into(),
            label: "The garden".into(),
            roots: vec!["/hidden/host/garden".into()],
            corpora: vec!["research".into()],
            public: true,
            ..ProjectDef::default()
        };
        let place = |kb: &str, folder: &str| CorpusPlace {
            kb: kb.into(),
            folders: vec![folder.into()],
        };
        let corpora = vec![
            place("research", "/hidden/other"),
            place("plans", "/hidden/host/garden/plans"),
            place("recipes", "/hidden/kitchen"),
        ];
        (ProjectRule::new(vec![garden], vec![]), corpora)
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn names_the_corpora_and_who_sees_them_and_never_a_folder() {
        let (rule, corpora) = world();
        let got = answer(
            "garden",
            &[],
            &rule,
            &corpora,
            &set(&["recipes"]),
            &set(&["recipes", "plans"]),
        );
        let wire = serde_json::to_value(&got).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "label": "The garden",
                "corpora": [
                    {"kb": "research", "why": "named"},
                    {"kb": "plans", "why": "folder"},
                ],
                "outside": [
                    {"kb": "plans", "readers": false, "guests": true, "public_repo": true},
                    {"kb": "recipes", "readers": true, "guests": true, "public_repo": false},
                ],
            })
        );
        assert!(!wire.to_string().contains("hidden"));
    }

    #[test]
    fn no_project_still_says_who_sees_what() {
        let (rule, corpora) = world();
        for asked in ["", "greenhouse"] {
            let got = answer(asked, &[], &rule, &corpora, &set(&[]), &set(&[]));
            assert_eq!((got.label, got.corpora.len()), (None, 0), "{asked:?}");
            assert_eq!(got.outside.len(), 1);
        }
    }
}
