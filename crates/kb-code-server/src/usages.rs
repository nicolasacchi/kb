//! V3.G2 — `GET /api/usages?repo=&path=&line=&col=[&limit=]`: classified
//! usages of the symbol at a position.
//!
//! Groups:
//! - **exact** — same-file locals-bound references (G1 `local_def_ordinal`
//!   pointing at the symbol's def) + scip occurrences when the symbol is
//!   scip-indexed.
//! - **likely** — import-filtered cross-file name refs that pass kind+arity
//!   scoring (§2/§3 of the V3.G2 brief).
//! - **candidate** — remaining word-boundary name matches from the
//!   occurrences table EXCLUDING comment/string tokens when the capture
//!   kind is known; `access=null` when unsure (never mislabel).
//!
//! Caps: `limit` query param (default 500, max 500) per class; `truncated`
//! is true when any class was capped.
//!
//! # V71-E1 — one ladder, two projections
//!
//! The ladder below now returns [`CoreOut`] (rows PLUS the per-row
//! provenance the classifier already knew and v1 threw away: which tier
//! produced the row, and the occurrence role behind it). `usages/1`'s body
//! is a pure projection of it — [`project_v1`] — and `usages/2`
//! (`crate::usages2`) is a second, richer one. There is deliberately no
//! second ladder: a divergent copy is exactly how `usages_counts_*` came to
//! disagree with `usages_at` (recon `usages.md` §6.3), and one of those
//! numbers is always wrong.
//!
//! What a row shows of its file is worked out last: building the syntax trees
//! was four fifths of the time for a common name, and most of its rows are
//! only counted. [`Rows`] says which rows a wire version needs.
//!
//! `usages/1`'s wire is FROZEN. `UsageRow`/`UsagesOut` carry no new field;
//! `oracle::usages_route`'s shape test pins that byte-for-byte.

use crate::intel::{access, arity, cross_file, usekind};
use crate::resolve::{word_at, CLASS_CANDIDATE, CLASS_EXACT, CLASS_LIKELY};
use crate::routes::{find_repo, read_repo_file, ApiError};
use crate::state::SharedState;
use crate::store::{FileRow, Store, StoreBlocking};
use crate::usages2::UsageKind;
use axum::extract::{Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

pub const USAGES_SCHEMA: &str = "usages/1";
pub const DEFAULT_LIMIT: usize = 500;
pub const MAX_LIMIT: usize = 500;

#[derive(Debug, Deserialize)]
pub struct UsagesParams {
    pub repo: String,
    pub path: String,
    pub line: u32,
    pub col: u32,
    #[serde(rename = "ref")]
    pub rev: Option<String>,
    /// Per-class cap (default 500, max 500). Exposed for tests.
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UsageSymbol {
    pub name: String,
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UsageRow {
    pub path: String,
    pub line: u32,
    pub col: u32,
    /// `"def"` | `"ref"`.
    pub kind: String,
    /// `"read"` | `"write"` | null when unsure.
    pub access: Option<&'static str>,
    /// Line text (trimmed, capped).
    pub context: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UsagesOut {
    pub schema: &'static str,
    pub symbol: UsageSymbol,
    /// Trust class of the definition we anchored on (exact/likely/candidate).
    pub class_of_definition: &'static str,
    pub exact: Vec<UsageRow>,
    pub likely: Vec<UsageRow>,
    pub candidate: Vec<UsageRow>,
    pub truncated: bool,
    /// Totals before per-class cap (for the truncated flag).
    pub total_exact: usize,
    pub total_likely: usize,
    pub total_candidate: usize,
}

/// V71-E1 — the per-row provenance the ladder knows while classifying and
/// `usages/1` cannot carry. Never persisted (root CLAUDE.md #2), never a
/// class of its own: `precision` is the EXISTING `resolve::PRECISION_*`
/// vocabulary, so `resolve::class_for_precision` maps it back to the group
/// the row is already in.
#[derive(Debug, Clone)]
pub(crate) struct RowDetail {
    pub precision: &'static str,
    /// `occurrences.role` behind this row (`"def"`/`"ref"`/`"import"`), or
    /// `None` for a row that came from something other than an occurrence
    /// (a Rails convention edge, an lsp-live location).
    pub occ_role: Option<String>,
    /// `Some` when the row came from the Rails lens's reverse lookup.
    pub rails_kind: Option<crate::frameworks::EdgeKind>,
    /// End column (0-based, exclusive) of the identifier — `usages/1`
    /// carries only the start, so a consumer cannot highlight the span.
    pub col_end: Option<u32>,
    /// What `usekind` says of this position, `None` in it when it proves
    /// nothing. The whole is `None` when the ladder did not ask.
    pub cst_kind: Option<Option<UsageKind>>,
}

#[derive(Debug, Clone)]
pub(crate) struct CoreRow {
    pub row: UsageRow,
    pub detail: RowDetail,
    /// `row.access` and `row.context` still have to be read from the file.
    unread: bool,
}

impl CoreRow {
    pub(crate) fn new(row: UsageRow, detail: RowDetail) -> Self {
        Self {
            row,
            detail,
            unread: false,
        }
    }

    /// The row of an occurrence whose file is not open.
    fn unread(
        path: &str,
        occ: &crate::occurrences::Occurrence,
        kind: &str,
        precision: &'static str,
    ) -> Self {
        Self {
            row: make_row(path, occ, "", kind, None),
            detail: RowDetail {
                precision,
                occ_role: Some(occ.role.clone()),
                rails_kind: None,
                col_end: Some(occ.col_end),
                cst_kind: None,
            },
            unread: true,
        }
    }

    /// Fill in what the text says. The caller holds a `lang::share_tree` on
    /// `source`, so only the first reference in a file costs a parse.
    fn read(&mut self, lang: Option<&str>, source: &str, lines: &[&str]) {
        let (line, col) = (self.row.line, self.row.col);
        if self.row.kind == "ref" {
            self.row.access = lang.and_then(|l| access::access_at(l, source.as_bytes(), line, col));
        }
        let shown = lines.get(line.saturating_sub(1) as usize);
        self.row.context = context_of(shown.copied().unwrap_or(""));
        self.unread = false;
    }
}

/// Which rows a caller of [`usages_core`] looks at. The classes, the order
/// and the number of rows are the same for all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rows {
    /// The first so many of each class. Behind them, `access` and `context`
    /// stay empty: a common name has thousands of rows that are only counted,
    /// and reading them means parsing every file that has the name.
    First(usize),
    /// All of them, with [`RowDetail::cst_kind`] from the same parse.
    All,
}

/// The ladder's own output: sorted, NOT truncated. Both wire versions
/// project from this.
#[derive(Debug, Clone)]
pub(crate) struct CoreOut {
    pub symbol: UsageSymbol,
    pub class_of_definition: &'static str,
    pub exact: Vec<CoreRow>,
    pub likely: Vec<CoreRow>,
    pub candidate: Vec<CoreRow>,
}

/// `usages/1`'s projection of [`CoreOut`] — the pre-V71 body, field for
/// field, including the per-class truncate and the `truncated` flag.
pub(crate) fn project_v1(core: CoreOut, limit: usize) -> UsagesOut {
    let mut exact: Vec<UsageRow> = core.exact.into_iter().map(|r| r.row).collect();
    let mut likely: Vec<UsageRow> = core.likely.into_iter().map(|r| r.row).collect();
    let mut candidate: Vec<UsageRow> = core.candidate.into_iter().map(|r| r.row).collect();
    let total_exact = exact.len();
    let total_likely = likely.len();
    let total_candidate = candidate.len();
    let truncated = total_exact > limit || total_likely > limit || total_candidate > limit;
    exact.truncate(limit);
    likely.truncate(limit);
    candidate.truncate(limit);
    UsagesOut {
        schema: USAGES_SCHEMA,
        symbol: core.symbol,
        class_of_definition: core.class_of_definition,
        exact,
        likely,
        candidate,
        truncated,
        total_exact,
        total_likely,
        total_candidate,
    }
}

/// `GET /api/usages?repo=&path=&line=&col=[&limit=]`.
///
/// PRR-L2: after the synchronous ladder (`usages_at`, unchanged) resolves
/// its own classes, this handler ALSO consults `crate::lip`'s provider
/// references for the SAME position and merges them into the `exact` class
/// (capped at `limit`, deduped against what's already there —
/// `crate::lip::overlay_usages`). On refusal/timeout/absence/
/// no-configured-provider the existing response is returned byte-for-byte
/// unchanged.
pub async fn usages_route(
    State(state): State<SharedState>,
    Query(params): Query<UsagesParams>,
) -> Result<impl IntoResponse, ApiError> {
    let (repo, repo_id) = find_repo(&state, &params.repo)?;
    let repo = repo.clone();
    let limit = params.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let path = params.path.clone();
    let line = params.line;
    let col = params.col;
    let rev = params.rev.clone();
    // 2026-08-31 incident (store/mod.rs module doc): the sync usages ladder
    // runs on the blocking pool; the lip overlay below is the async leg.
    let repo_bg = repo.clone();
    let mut out = state
        .store
        .run_blocking(move |store| {
            usages_at(
                store,
                &repo_bg,
                repo_id,
                &path,
                line,
                col,
                rev.as_deref(),
                limit,
            )
        })
        .await?;
    crate::lip::overlay_usages(
        &state,
        &repo,
        &params.path,
        params.rev.as_deref(),
        params.line,
        params.col,
        limit,
        &mut out,
    )
    .await;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(out)))
}

#[allow(clippy::too_many_arguments)]
pub fn usages_at(
    store: &Store,
    repo: &crate::config::RepoEntry,
    repo_id: i64,
    path: &str,
    line: u32,
    col: u32,
    rev: Option<&str>,
    limit: usize,
) -> Result<UsagesOut, ApiError> {
    let shown = Rows::First(limit);
    let core = usages_core(store, repo, repo_id, path, line, col, rev, shown)?;
    Ok(project_v1(core, limit))
}

/// The classified ladder itself (V3.G2, unchanged in behaviour; V71-E1
/// widened its RETURN to carry per-row provenance — see [`CoreOut`]).
/// Sorted, never truncated: capping is each wire version's own job. `wanted`
/// says how many rows of each class have their `access` and `context`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn usages_core(
    store: &Store,
    repo: &crate::config::RepoEntry,
    repo_id: i64,
    path: &str,
    line: u32,
    col: u32,
    rev: Option<&str>,
    wanted: Rows,
) -> Result<CoreOut, ApiError> {
    if line < 1 {
        return Err(ApiError::bad_request("line must be >= 1 (1-based)"));
    }
    let read = read_repo_file(repo, path, crate::routes::RevResolver::lookup(store, rev))?;
    let content = std::str::from_utf8(&read.bytes).map_err(|_| {
        ApiError::bad_request(format!(
            "{path}: not valid UTF-8 — usages needs text content"
        ))
    })?;
    let lines: Vec<&str> = content.split('\n').collect();
    let line_idx = (line - 1) as usize;
    let Some(line_text) = lines.get(line_idx) else {
        return Err(ApiError::bad_request(format!(
            "line {line} is out of range — {path} has {} line(s)",
            lines.len()
        )));
    };
    let line_bytes = line_text.strip_suffix('\r').unwrap_or(line_text).as_bytes();
    if col as usize > line_bytes.len() {
        return Err(ApiError::bad_request(format!(
            "col {col} is out of range for line {line} ({} bytes)",
            line_bytes.len()
        )));
    }

    let lang_info = crate::lang::detect(path, Some(&read.bytes));
    let salt = lang_info.map(|l| l.symbol_salt);

    let hit = match salt {
        Some(s) => store.occurrence_at(&read.blob_hash, s, line, col)?,
        None => None,
    };
    let ident = if let Some(ref o) = hit {
        o.name.clone()
    } else {
        word_at(line_bytes, col as usize)
            .ok_or_else(|| ApiError::bad_request(format!("no identifier at {path}:{line}:{col}")))?
    };

    // Resolve the definition class via the same ladder as /api/resolve
    // (reuse) — take the top candidate.
    let resolved = crate::resolve::resolve_position(
        store,
        // single-repo view for class_of_definition
        std::slice::from_ref(repo),
        &std::collections::HashMap::from([(repo.name.clone(), repo_id)]),
        repo,
        repo_id,
        path,
        line,
        col,
        rev,
    )?;
    let class_of_definition = resolved
        .candidates
        .first()
        .map(|c| c.class)
        .unwrap_or(CLASS_CANDIDATE);
    let def_kind = resolved.candidates.first().and_then(|c| c.kind.clone());
    let def_container = resolved
        .candidates
        .first()
        .and_then(|c| c.container.clone());
    // Primary def location (for locals binding checks).
    let primary_def = resolved
        .candidates
        .first()
        .map(|c| (c.path.clone(), c.line));

    let import_targets = import_targets_of(store, repo_id, path)?;

    let mut exact: Vec<CoreRow> = Vec::new();
    let mut likely: Vec<CoreRow> = Vec::new();
    let mut candidate: Vec<CoreRow> = Vec::new();
    let mut seen: HashSet<(String, u32, u32)> = HashSet::new();

    // --- exact: scip refs + locals-bound same-file refs ------------------
    // Locals: every ref in THIS blob whose local_def_ordinal points at the
    // def occurrence for `ident` (if we have one).
    if let Some(s) = salt {
        let _tree = lang_info.map(|l| crate::lang::share_tree(l.id, &read.bytes));
        if let Some(ref hit_occ) = hit {
            // If the position itself is a def, use its ordinal as the def.
            let def_ord = if hit_occ.role == "def" && hit_occ.name == ident {
                Some(hit_occ.ordinal)
            } else {
                hit_occ.local_def_ordinal
            };
            if let Some(dord) = def_ord {
                for occ in store.occurrences_for_blob(&read.blob_hash, s)?.iter() {
                    if occ.role == "ref" && occ.name == ident && occ.local_def_ordinal == Some(dord)
                    {
                        push_usage(
                            &mut exact,
                            &mut seen,
                            path,
                            occ,
                            content,
                            lang_info.map(|l| l.id),
                            &read.bytes,
                            "ref",
                            crate::resolve::PRECISION_LOCALS,
                        );
                    }
                    if occ.role == "def" && occ.ordinal == dord && occ.name == ident {
                        push_usage(
                            &mut exact,
                            &mut seen,
                            path,
                            occ,
                            content,
                            lang_info.map(|l| l.id),
                            &read.bytes,
                            "def",
                            crate::resolve::PRECISION_LOCALS,
                        );
                    }
                }
            }
        }
        // SCIP occurrences named ident (any file with scip rows for this
        // name in-repo) — only when at least one scip def exists.
        let scip_defs = store.scip_def_occurrences_by_name(&read.blob_hash, s, &ident)?;
        if !scip_defs.is_empty() {
            for occ in store.occurrences_for_blob(&read.blob_hash, s)?.iter() {
                if occ.source == crate::occurrences::SOURCE_SCIP && occ.name == ident {
                    let k = if occ.role == "def" { "def" } else { "ref" };
                    push_usage(
                        &mut exact,
                        &mut seen,
                        path,
                        occ,
                        content,
                        lang_info.map(|l| l.id),
                        &read.bytes,
                        k,
                        crate::resolve::PRECISION_SCIP_EXACT,
                    );
                }
            }
        }
    }

    // --- repo-wide name matches from occurrences -------------------------
    let names = std::slice::from_ref(&ident);
    let files = files_naming(store, repo_id, names)?;
    let mut defs = Vec::new();
    let mut refs = Vec::new();
    for hit in store.occurrences_by_names(&files, names)? {
        match hit.1.role.as_str() {
            crate::occurrences::ROLE_DEF => defs.push(hit),
            crate::occurrences::ROLE_REF => refs.push(hit),
            _ => {}
        }
    }

    // Load file texts lazily for context/access.
    let mut file_text_cache: HashMap<String, Arc<str>> = HashMap::new();
    file_text_cache.insert(path.to_string(), content.into());

    let read_text = |p: &str| -> Option<Arc<str>> {
        // The caller is shown a line of this file, so it passes the
        // same gate as a direct read.
        let abs = crate::security::paths::contained_abs_path(&repo.path, p).ok()?;
        Some(std::fs::read_to_string(abs).ok()?.into())
    };
    let text_of = |p: &str| -> Option<Arc<str>> {
        if p == path {
            Some(content.into())
        } else {
            read_text(p)
        }
    };
    let get_text = |p: &str, cache: &mut HashMap<String, Arc<str>>| -> Option<Arc<str>> {
        if let Some(t) = cache.get(p) {
            return Some(t.clone());
        }
        let t = read_text(p)?;
        cache.insert(p.to_string(), t.clone());
        Some(t)
    };

    // Defs first as likely/candidate based on import filter.
    let def_paths: Vec<String> = defs.iter().map(|(p, _)| p.clone()).collect();
    let (def_tagged, _) = cross_file::filter_and_tag(path, &def_paths, &import_targets);
    for (idx, _reach, class, prec) in &def_tagged {
        let (p, occ) = &defs[*idx];
        if seen.contains(&(p.clone(), occ.line, occ.col_start)) {
            continue;
        }
        let row = CoreRow::unread(p, occ, "def", prec);
        match *class {
            CLASS_LIKELY => likely.push(row),
            CLASS_EXACT => exact.push(row),
            _ => candidate.push(row),
        }
        seen.insert((p.clone(), occ.line, occ.col_start));
    }

    // Refs: classify by import reach of the REF's file relative to the
    // definition's file (primary def path). A ref in a file that imports
    // the def file is likely; others candidate. Same-file locals already
    // covered in exact.
    let def_path = primary_def
        .as_ref()
        .map(|(p, _)| p.as_str())
        .unwrap_or(path);
    let def_targets = import_targets_of(store, repo_id, def_path)?;
    // The definition itself, for the number of arguments it takes.
    let def_symbol = match &primary_def {
        Some((def_path, def_line)) => store
            .symbols_named_in_repo(repo_id, &ident)?
            .into_iter()
            .find(|(p, s)| p == def_path && s.line_start == *def_line)
            .map(|(_, s)| s),
        None => None,
    };

    // File by file, several at once. The class of a reference comes from the
    // imports, and from the number of arguments only where the imports say
    // `likely` and the definition has a number to compare with. Only those
    // files are read here, unless the caller wants every row.
    let by_file: Vec<&[_]> = refs.chunk_by(|a, b| a.0 == b.0).collect();
    let classified = crate::fanout::map_in_parallel(&by_file, |in_file| {
        let p = in_file[0].0.as_str();
        // Import filter: is the ref's file import-related to the def file?
        // Check both directions + same-dir.
        let targets = import_targets_of(store, repo_id, p)?;
        let reach = cross_file::classify_reach(p, def_path, &targets);
        let reverse_reach = cross_file::classify_reach(def_path, p, &def_targets);
        let is_likely = matches!(
            reach,
            cross_file::Reach::SameFile
                | cross_file::Reach::SameDir
                | cross_file::Reach::ImportReachable
        ) || matches!(
            reverse_reach,
            cross_file::Reach::SameDir | cross_file::Reach::ImportReachable
        );
        // Without a bound `arity_rejects` rejects no number.
        let takes = def_symbol
            .as_ref()
            .filter(|def| is_likely && (def.param_min.is_some() || def.param_max.is_some()));

        let open = wanted == Rows::All || takes.is_some();
        let text = if open { text_of(p) } else { None };
        let source = text.as_deref().unwrap_or_default();
        let lines: Vec<&str> = source.lines().collect();
        let lang = crate::lang::detect(p, Some(source.as_bytes())).map(|l| l.id);
        let _tree = lang.map(|id| crate::lang::share_tree(id, source.as_bytes()));

        // A same-file locals-bound ref is already in exact.
        let is_new = |occ: &&crate::occurrences::Occurrence| {
            !seen.contains(&(p.to_string(), occ.line, occ.col_start))
        };
        let fresh: Vec<_> = in_file.iter().map(|(_, occ)| occ).filter(is_new).collect();
        let mut kinds = vec![None; fresh.len()];
        if let (Rows::All, Some(_), Some(id)) = (wanted, &text, lang) {
            let positions: Vec<_> = fresh.iter().map(|o| (o.line, o.col_start)).collect();
            let found = usekind::classify_file(id, source.as_bytes(), &positions);
            kinds = found.into_iter().map(Some).collect();
        }

        let mut rows: Vec<(&'static str, CoreRow)> = Vec::with_capacity(fresh.len());
        for (occ, cst_kind) in fresh.into_iter().zip(kinds) {
            // Arity: if this ref is a call site, demote when arity rejects
            // the primary def's param range.
            let args = || {
                lang.and_then(|l| {
                    arity::call_arg_count_at(l, source.as_bytes(), occ.line, occ.col_start)
                })
            };
            let rejected = takes.is_some_and(|def| {
                args().is_some_and(|n| arity::arity_rejects(n, def.param_min, def.param_max))
            });
            // V71-E1 — the tier that produced this row, named with the SAME
            // vocabulary `resolve.rs` already uses (`class_for_precision`
            // maps it back to the class). A rejected arity makes it
            // `tags-approx`, exactly as `resolve.rs` does for its own
            // candidates.
            let (class, precision) = if is_likely && !rejected {
                (CLASS_LIKELY, cross_file::PRECISION_IMPORT_FILTERED)
            } else {
                (CLASS_CANDIDATE, cross_file::PRECISION_TAGS_APPROX)
            };
            let mut row = CoreRow::unread(p, occ, "ref", precision);
            row.detail.cst_kind = cst_kind;
            if open {
                row.read(lang, source, &lines);
            }
            rows.push((class, row));
        }
        Ok::<_, ApiError>(rows)
    });
    for rows in classified {
        for (class, row) in rows? {
            if !seen.insert((row.row.path.clone(), row.row.line, row.row.col)) {
                continue;
            }
            match class {
                CLASS_LIKELY => likely.push(row),
                _ => candidate.push(row),
            }
        }
    }

    // PRR-N5 — reverse framework lookup: usages of a view/partial/
    // component/controller PATH also include every `rails_edges` row
    // pointing AT it (dst_path == this path) — independent of whichever
    // `ident` the click resolved to (a whole-FILE "who references this"
    // signal, not a name-scoped one; mirrors `resolve.rs`'s own
    // framework-convention tier's sibling POSITION-gated convention). The
    // row's own `Trust` maps straight onto likely/candidate — never exact
    // (see `frameworks`'s module doc's oracle-bar posture).
    //
    // *R3 fix (v70-a1, recon rails-lens.md §6):* NO `rails_lens_relevant_path`
    // gate here any more. That predicate is a SOURCE-path predicate
    // (`frameworks::mod`'s own doc: it names the extraction dispatch's
    // source shapes) — reusing it to gate this REVERSE (dst-keyed) query
    // meant every destination-only file (`config/locales/*.yml`,
    // `app/javascript/controllers/*.js`, `app/helpers/**_helper.rb`, a
    // `.haml`/non-`.erb` partial…) got NO reverse usages here even though
    // `rails_edges_by_dst_path` demonstrably holds rows pointing at it
    // (`GET /api/framework/edges` has no such gate and DOES show them —
    // the SPA rail and this "find usages" verb used to disagree about the
    // same file). The `(repo_id, dst_path)` index (`rails_edges_dst`,
    // migration V0026) makes this query cheap regardless of path shape,
    // and it is naturally a no-op for a non-Rails repo or a path with no
    // inbound edges (`rails_edges` only ever has rows a Rails repo's
    // ingest wrote) — no extra `is_rails` re-check needed at read time.
    for edge in store.rails_edges_by_dst_path(repo_id, path)? {
        let Some(src_line) = edge.src_line else {
            continue; // no source position — nothing to point at.
        };
        if !seen.insert((edge.src_path.clone(), src_line, 0)) {
            continue;
        }
        let text = get_text(&edge.src_path, &mut file_text_cache).unwrap_or_default();
        let context = context_of(line_at(&text, src_line));
        let row = CoreRow::new(
            UsageRow {
                path: edge.src_path.clone(),
                line: src_line,
                col: 0,
                kind: "ref".to_string(),
                access: None,
                context,
            },
            RowDetail {
                precision: crate::resolve::PRECISION_FRAMEWORK,
                occ_role: None,
                rails_kind: Some(edge.kind),
                col_end: None,
                cst_kind: None,
            },
        );
        match edge.trust {
            crate::frameworks::Trust::Likely => likely.push(row),
            crate::frameworks::Trust::Candidate => candidate.push(row),
        }
    }

    // Sort each group for stable output.
    for group in [&mut exact, &mut likely, &mut candidate] {
        group.sort_by(|a, b| {
            a.row
                .path
                .cmp(&b.row.path)
                .then_with(|| a.row.line.cmp(&b.row.line))
                .then_with(|| a.row.col.cmp(&b.row.col))
        });
    }

    // The order is known, so now it is known which rows are shown. Each file
    // is read and parsed once for all of its rows.
    let shown = match wanted {
        Rows::First(limit) => limit,
        Rows::All => usize::MAX,
    };
    let mut unread: BTreeMap<String, Vec<&mut CoreRow>> = BTreeMap::new();
    for group in [&mut exact, &mut likely, &mut candidate] {
        for row in group.iter_mut().take(shown).filter(|r| r.unread) {
            unread.entry(row.row.path.clone()).or_default().push(row);
        }
    }
    // One thread takes one file, so no lock is ever waited for.
    let unread: Vec<_> = unread
        .into_iter()
        .map(|(p, rows)| (p, parking_lot::Mutex::new(rows)))
        .collect();
    crate::fanout::map_in_parallel(&unread, |(p, rows)| {
        let text = text_of(p);
        let source = text.as_deref().unwrap_or_default();
        let lines: Vec<&str> = source.lines().collect();
        let lang = crate::lang::detect(p, Some(source.as_bytes())).map(|l| l.id);
        let _tree = lang.map(|id| crate::lang::share_tree(id, source.as_bytes()));
        for row in rows.lock().iter_mut() {
            row.read(lang, source, &lines);
        }
    });
    drop(unread);

    Ok(CoreOut {
        symbol: UsageSymbol {
            name: ident,
            kind: def_kind,
            container: def_container,
        },
        class_of_definition,
        exact,
        likely,
        candidate,
    })
}

#[allow(clippy::too_many_arguments)]
fn push_usage(
    out: &mut Vec<CoreRow>,
    seen: &mut HashSet<(String, u32, u32)>,
    path: &str,
    occ: &crate::occurrences::Occurrence,
    content: &str,
    lang_id: Option<&str>,
    bytes: &[u8],
    kind: &str,
    precision: &'static str,
) {
    if !seen.insert((path.to_string(), occ.line, occ.col_start)) {
        return;
    }
    let acc = lang_id.and_then(|lid| access::access_at(lid, bytes, occ.line, occ.col_start));
    out.push(CoreRow::new(
        make_row(path, occ, line_at(content, occ.line), kind, acc),
        RowDetail {
            precision,
            occ_role: Some(occ.role.clone()),
            rails_kind: None,
            col_end: Some(occ.col_end),
            cst_kind: None,
        },
    ));
}

/// The files of a repo that may hold an occurrence of one of `names`: those
/// whose text has it.
///
/// The index stores a name as it stands in the text, and it is ordered by
/// file. Asking it for a name in every file of a repo is a read in thousands
/// of places of the disk, minutes when they are not in memory; most files of
/// a work tree are. A file that cannot be read stays in, and so does every
/// file of a repo with a SCIP index, whose names come from symbols.
fn files_naming(store: &Store, repo_id: i64, names: &[String]) -> Result<Vec<FileRow>, ApiError> {
    let mut files = store.list_files(repo_id)?;
    files.retain(|f| crate::lang::for_id(&f.lang).is_some());
    match store.repo_root(repo_id)? {
        Some(root) if store.latest_scip_run(repo_id)?.is_none() => Ok(
            crate::search::text::files_containing(std::path::Path::new(&root), files, names),
        ),
        _ => Ok(files),
    }
}

/// The files `path` imports.
fn import_targets_of(store: &Store, repo_id: i64, path: &str) -> Result<HashSet<String>, ApiError> {
    Ok(match store.file_id(repo_id, path)? {
        Some(fid) => store.import_target_paths(fid)?.into_iter().collect(),
        None => HashSet::new(),
    })
}

/// Line `line` of `text`, counted from 1; empty when there is none.
fn line_at(text: &str, line: u32) -> &str {
    text.lines()
        .nth(line.saturating_sub(1) as usize)
        .unwrap_or("")
}

/// What a row shows of its line.
fn context_of(line: &str) -> String {
    line.trim().chars().take(200).collect()
}

fn make_row(
    path: &str,
    occ: &crate::occurrences::Occurrence,
    line: &str,
    kind: &str,
    access: Option<&'static str>,
) -> UsageRow {
    UsageRow {
        path: path.to_string(),
        line: occ.line,
        col: occ.col_start,
        kind: kind.to_string(),
        access,
        context: context_of(line),
    }
}

/// Count-only path for Code Vision lenses — same class ladder as
/// [`usages_at`] but never materializes row context/access strings.
#[derive(Debug, Clone, Copy, Default)]
pub struct UsagesCounts {
    pub exact: usize,
    pub likely: usize,
    pub candidate: usize,
}

/// Position-based entry (resolves name via word/occurrence, then counts).
#[allow(clippy::too_many_arguments)]
pub fn usages_counts_at(
    store: &Store,
    repo: &crate::config::RepoEntry,
    repo_id: i64,
    path: &str,
    line: u32,
    col: u32,
    rev: Option<&str>,
) -> Result<UsagesCounts, ApiError> {
    let read = read_repo_file(repo, path, crate::routes::RevResolver::lookup(store, rev))?;
    let content = std::str::from_utf8(&read.bytes).unwrap_or("");
    let line_text = content
        .lines()
        .nth((line as usize).saturating_sub(1))
        .unwrap_or("");
    let line_bytes = line_text.strip_suffix('\r').unwrap_or(line_text).as_bytes();
    let lang_info = crate::lang::detect(path, Some(&read.bytes));
    let salt = lang_info.map(|l| l.symbol_salt);
    let hit = match salt {
        Some(s) => store.occurrence_at(&read.blob_hash, s, line, col)?,
        None => None,
    };
    let name = if let Some(ref o) = hit {
        o.name.clone()
    } else {
        word_at(line_bytes, col as usize)
            .ok_or_else(|| ApiError::bad_request(format!("no identifier at {path}:{line}:{col}")))?
    };
    usages_counts_for_name(
        store,
        repo_id,
        path,
        &name,
        Some(line),
        salt,
        &read.blob_hash,
    )
}

/// Name-based count path used by lenses (declaration already known).
/// No resolve_position, no file text loads for context.
pub fn usages_counts_for_name(
    store: &Store,
    repo_id: i64,
    def_path: &str,
    name: &str,
    def_line: Option<u32>,
    salt: Option<&str>,
    blob_hash: &str,
) -> Result<UsagesCounts, ApiError> {
    let map = usages_counts_for_names(
        store,
        repo_id,
        def_path,
        &[(name.to_string(), def_line)],
        salt,
        blob_hash,
    )?;
    Ok(map.into_iter().next().map(|(_, c)| c).unwrap_or_default())
}

/// Batch count path for Code Vision lenses — one occurrences scan for all
/// declaration names in a file (avoids N full-repo name scans).
pub fn usages_counts_for_names(
    store: &Store,
    repo_id: i64,
    def_path: &str,
    names: &[(String, Option<u32>)], // (name, def_line)
    salt: Option<&str>,
    blob_hash: &str,
) -> Result<std::collections::HashMap<String, UsagesCounts>, ApiError> {
    let mut out: HashMap<String, UsagesCounts> = HashMap::new();
    if names.is_empty() {
        return Ok(out);
    }
    for (n, _) in names {
        out.insert(n.clone(), UsagesCounts::default());
    }
    let name_set: HashSet<String> = names.iter().map(|(n, _)| n.clone()).collect();
    let name_list: Vec<String> = name_set.iter().cloned().collect();

    // exact: same-file locals-bound + scip for each name
    if let Some(s) = salt {
        let blob_occs = store.occurrences_for_blob(blob_hash, s)?;
        for (name, def_line) in names {
            let def_ord = def_line.and_then(|dl| {
                blob_occs
                    .iter()
                    .find(|o| o.role == "def" && o.name == *name && o.line == dl)
                    .map(|o| o.ordinal)
            });
            let c = out.get_mut(name).unwrap();
            let mut seen: HashSet<(u32, u32)> = HashSet::new();
            if let Some(dord) = def_ord {
                for occ in blob_occs.iter() {
                    if occ.name != *name {
                        continue;
                    }
                    if ((occ.role == "ref" && occ.local_def_ordinal == Some(dord))
                        || (occ.role == "def" && occ.ordinal == dord))
                        && seen.insert((occ.line, occ.col_start))
                    {
                        c.exact += 1;
                    }
                }
            }
            let has_scip = blob_occs.iter().any(|o| {
                o.source == crate::occurrences::SOURCE_SCIP && o.name == *name && o.role == "def"
            });
            if has_scip {
                for occ in blob_occs.iter() {
                    if occ.source == crate::occurrences::SOURCE_SCIP
                        && occ.name == *name
                        && seen.insert((occ.line, occ.col_start))
                    {
                        c.exact += 1;
                    }
                }
            }
        }
    }

    // One cross-file scan for all names.
    let files = files_naming(store, repo_id, &name_list)?;
    let all = store.occurrences_by_names(&files, &name_list)?;

    // Per-file import targets cache.
    let mut import_cache: HashMap<String, HashSet<String>> = HashMap::new();
    let mut get_targets = |store: &Store, path: &str| -> HashSet<String> {
        if let Some(t) = import_cache.get(path) {
            return t.clone();
        }
        let t = match store.file_id(repo_id, path).ok().flatten() {
            Some(fid) => store
                .import_target_paths(fid)
                .unwrap_or_default()
                .into_iter()
                .collect(),
            None => HashSet::new(),
        };
        import_cache.insert(path.to_string(), t.clone());
        t
    };
    let def_targets = get_targets(store, def_path);

    // Track positions already counted as exact per name.
    let mut seen: HashSet<(String, String, u32, u32)> = HashSet::new(); // name,path,line,col

    for (p, occ) in &all {
        if !name_set.contains(&occ.name) {
            continue;
        }
        // Skip same-file exact already counted via locals path: still
        // classify remaining same-file as likely/candidate below unless
        // already exact. We don't know which were exact without the set —
        // re-classify: same-file refs that aren't already in exact stay
        // likely (same-file reach).
        let key = (occ.name.clone(), p.clone(), occ.line, occ.col_start);
        if !seen.insert(key) {
            continue;
        }
        let c = out.get_mut(&occ.name).unwrap();
        // Same-file: count as likely (exact already handled above for
        // locals-bound; remaining same-file name hits are at least likely).
        if p == def_path {
            // Avoid double-counting defs/refs already in exact: the
            // exact counter already includes them. Use a soft skip by
            // only adding if this isn't a pure re-count of the def line.
            // Simpler: same-file non-def refs go to likely.
            if occ.role == "ref" {
                c.likely += 1;
            }
            continue;
        }
        let targets = get_targets(store, p);
        let reach = cross_file::classify_reach(p, def_path, &targets);
        let reverse = cross_file::classify_reach(def_path, p, &def_targets);
        let is_likely = matches!(
            reach,
            cross_file::Reach::SameFile
                | cross_file::Reach::SameDir
                | cross_file::Reach::ImportReachable
        ) || matches!(
            reverse,
            cross_file::Reach::SameDir | cross_file::Reach::ImportReachable
        );
        if is_likely {
            c.likely += 1;
        } else {
            c.candidate += 1;
        }
    }

    Ok(out)
}

#[cfg(test)]
#[path = "usages_answers_tests.rs"]
mod answers;

// PRR-N5 — this crate had no `usages.rs` unit tests before this unit; the
// two below cover ONLY the new reverse-framework-lookup addition (see the
// module-level PRR-N5 comment above `// Sort each group for stable
// output.`). Fixture-repo helpers mirror `resolve.rs`'s own test module.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RepoEntry;

    fn write_file(root: &std::path::Path, path: &str, content: &str) {
        let abs = root.join(path);
        if let Some(parent) = abs.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(abs, content).unwrap();
    }

    fn fixture_repo(store: &Store, name: &str) -> (tempfile::TempDir, RepoEntry, i64) {
        let root = tempfile::tempdir().unwrap();
        let entry = RepoEntry {
            name: name.to_string(),
            path: root.path().to_path_buf(),
            projects: Vec::new(),
        };
        let repo_id = store
            .upsert_repo(name, root.path().to_str().unwrap())
            .unwrap();
        (root, entry, repo_id)
    }

    /// Write `src` to the work tree and index it, as ingest does.
    fn indexed(store: &Store, root: &std::path::Path, repo_id: i64, path: &str, src: &str) {
        write_file(root, path, src);
        let bytes = src.as_bytes();
        let blob = crate::ingest::git_blob_hash(bytes);
        let salt = crate::lang::RUST.symbol_salt;
        let symbols = crate::extract::extract_symbols("rust", bytes).unwrap();
        let occurrences = crate::occurrences::extract_occurrences("rust", bytes).unwrap();
        store
            .upsert_file(repo_id, path, &blob, "rust", bytes.len() as u64)
            .unwrap();
        store.replace_symbols(&blob, salt, &symbols).unwrap();
        store
            .replace_occurrences(&blob, salt, &occurrences)
            .unwrap();
    }

    #[test]
    fn a_file_is_parsed_once_whatever_the_number_of_its_references() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("index.db")).unwrap();
        let (root, repo, repo_id) = fixture_repo(&store, "fixture");
        let def = "pub fn widget(size: i32) -> i32 {\n    size\n}\n";
        indexed(&store, root.path(), repo_id, "a.rs", def);

        let parses_with = |calls: usize| {
            let calls_src = "    widget(1);\n".repeat(calls);
            let src = format!("fn user() {{\n{calls_src}    widget(1, 2, 3);\n}}\n");
            indexed(&store, root.path(), repo_id, "b.rs", &src);
            crate::lang::test_reset_parse_count();
            let out = usages_at(&store, &repo, repo_id, "a.rs", 1, 7, None, 500).unwrap();
            let lines = |rows: &[UsageRow]| -> Vec<u32> {
                let refs = rows.iter().filter(|r| r.path == "b.rs");
                refs.map(|r| r.line).collect()
            };
            // Too many arguments: this call is of something else.
            let odd = calls as u32 + 2;
            assert_eq!(lines(&out.likely), (2..odd).collect::<Vec<_>>());
            assert_eq!(lines(&out.candidate), [odd]);
            assert!(out.likely.iter().any(|r| r.context == "widget(1);"));
            crate::lang::test_parse_count()
        };
        assert_eq!(parses_with(1), parses_with(20));
    }

    /// Both sources can name the same position. It counts once, as what
    /// tree-sitter takes it for, whichever was written first.
    #[test]
    fn a_position_of_both_sources_counts_as_what_tree_sitter_found() {
        let src = "fn widget() {}\nfn user() { widget(); }\n";
        let blob = crate::ingest::git_blob_hash(src.as_bytes());
        let salt = crate::lang::RUST.symbol_salt;
        let said = crate::store::ScipOccurrenceIn {
            name: "widget".to_string(),
            role: "def".to_string(),
            line: 2,
            col_start: 12,
            col_end: 18,
        };
        for scip_first in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let store = Store::open(&tmp.path().join("index.db")).unwrap();
            let (root, _, repo_id) = fixture_repo(&store, "fixture");
            let ingest = || {
                let said = std::slice::from_ref(&said);
                store.replace_scip_occurrences(&blob, salt, said).unwrap();
            };
            if scip_first {
                ingest();
            }
            indexed(&store, root.path(), repo_id, "a.rs", src);
            if !scip_first {
                ingest();
            }
            let names = ["widget".to_string()];
            let files = store.list_files(repo_id).unwrap();
            let rows = store.occurrences_by_names(&files, &names).unwrap();
            let sources: Vec<(u32, &str)> = rows
                .iter()
                .map(|(_, o)| (o.line, o.source.as_str()))
                .collect();
            assert_eq!(sources, [(1, "ts"), (2, "ts"), (2, "scip")]);
            let names = [("widget".to_string(), None)];
            let counts =
                usages_counts_for_names(&store, repo_id, "a.rs", &names, None, &blob).unwrap();
            assert_eq!(counts["widget"].likely, 1);
        }
    }

    #[test]
    fn files_naming_leaves_out_only_files_known_not_to_have_the_name() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("index.db")).unwrap();
        let (root, _, repo_id) = fixture_repo(&store, "fixture");
        for (path, src) in [
            ("has.rs", "fn widget() {}\n"),
            ("lacks.rs", "fn gadget() {}\n"),
            ("gone.rs", "fn gone() {}\n"),
        ] {
            indexed(&store, root.path(), repo_id, path, src);
        }
        std::fs::remove_file(root.path().join("gone.rs")).unwrap();
        let naming = |name: &str| -> Vec<String> {
            let files = files_naming(&store, repo_id, &[name.to_string()]).unwrap();
            files.into_iter().map(|f| f.path).collect()
        };
        assert_eq!(naming("widget"), ["gone.rs", "has.rs"]);

        // A SCIP index names symbols, and those need not be in the text.
        store.record_scip_run(repo_id, "head", 1, 3).unwrap();
        assert_eq!(naming("widget"), ["gone.rs", "has.rs", "lacks.rs"]);
    }

    #[test]
    fn reverse_framework_lookup_merges_rails_edges_pointing_at_this_partial() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("index.db")).unwrap();
        let (root, repo, repo_id) = fixture_repo(&store, "fixture");

        let partial_path = "app/views/x/_row.html.erb";
        write_file(root.path(), partial_path, "<p>row</p>\n");

        // Two render call sites, one Likely one Candidate — both must
        // surface, in their matching trust bucket, merged alongside
        // whatever the (empty, here) occurrences-derived groups produced.
        // Two SEPARATE `replace_rails_edges` calls (one per producing
        // path), mirroring the real per-file dispatch contract — every
        // real extractor sets `src_path` to the SAME path it was called
        // with (frameworks/mod.rs), so a single call never mixes edges
        // from two different source files the way one shared call would.
        store
            .replace_rails_edges(
                repo_id,
                "app/controllers/x_controller.rb",
                "blobhash-partial-1",
                crate::frameworks::RAILS_LENS_GRAMMAR_VERSION,
                &[crate::frameworks::FrameworkEdge {
                    kind: crate::frameworks::EdgeKind::RenderPartial,
                    src_path: "app/controllers/x_controller.rb".to_string(),
                    src_line: Some(5),
                    src_symbol: None,
                    dst_kind: Some("partial".to_string()),
                    dst_path: Some(partial_path.to_string()),
                    dst_symbol: None,
                    trust: crate::frameworks::Trust::Likely,
                    extra_json: None,
                }],
            )
            .unwrap();
        store
            .replace_rails_edges(
                repo_id,
                "app/views/x/other.html.erb",
                "blobhash-partial-2",
                crate::frameworks::RAILS_LENS_GRAMMAR_VERSION,
                &[crate::frameworks::FrameworkEdge {
                    kind: crate::frameworks::EdgeKind::RenderPartial,
                    src_path: "app/views/x/other.html.erb".to_string(),
                    src_line: Some(2),
                    src_symbol: None,
                    dst_kind: Some("partial".to_string()),
                    dst_path: Some(partial_path.to_string()),
                    dst_symbol: None,
                    trust: crate::frameworks::Trust::Candidate,
                    extra_json: None,
                }],
            )
            .unwrap();

        // Click somewhere in the partial itself — the reverse lookup is
        // whole-file, independent of what this click resolves `ident` to.
        let out = usages_at(&store, &repo, repo_id, partial_path, 1, 4, None, 500).unwrap();

        assert!(
            out.likely
                .iter()
                .any(|r| r.path == "app/controllers/x_controller.rb" && r.line == 5),
            "{:#?}",
            out.likely
        );
        assert!(
            out.candidate
                .iter()
                .any(|r| r.path == "app/views/x/other.html.erb" && r.line == 2),
            "{:#?}",
            out.candidate
        );
    }

    // R3 (v70-a1, recon rails-lens.md §6) — the reverse lookup used to be
    // gated on `rails_lens_relevant_path`, a SOURCE-path predicate, so any
    // DESTINATION-only path (locale yml, Stimulus JS controller, …) got no
    // reverse usages here even though `rails_edges` held rows pointing at
    // it. The gate is gone; the new contract is: a path with no inbound
    // `rails_edges` rows surfaces nothing (a genuine absence, not a
    // gate — the old test's name is retired), and ANY path with inbound
    // rows surfaces them, regardless of its own shape.

    #[test]
    fn reverse_framework_lookup_returns_nothing_for_a_path_with_no_inbound_edges() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("index.db")).unwrap();
        let (root, repo, repo_id) = fixture_repo(&store, "fixture");

        let src = "fn widget() -> i32 {\n    1\n}\n";
        write_file(root.path(), "a.rs", src);
        let blob_hash = crate::ingest::git_blob_hash(src.as_bytes());
        store
            .upsert_file(repo_id, "a.rs", &blob_hash, "rust", src.len() as u64)
            .unwrap();
        store
            .replace_symbols(
                &blob_hash,
                crate::lang::RUST.symbol_salt,
                &crate::extract::extract_symbols("rust", src.as_bytes()).unwrap(),
            )
            .unwrap();

        // NO rails_edges row targets "a.rs" at all — nothing to find.
        let out = usages_at(&store, &repo, repo_id, "a.rs", 1, 3, None, 500).unwrap();
        assert!(
            !out.likely
                .iter()
                .any(|r| r.path == "app/controllers/x_controller.rb"),
            "{:#?}",
            out.likely
        );
        assert!(
            !out.candidate
                .iter()
                .any(|r| r.path == "app/controllers/x_controller.rb"),
            "{:#?}",
            out.candidate
        );
    }

    #[test]
    fn reverse_framework_lookup_surfaces_inbound_edges_on_a_destination_only_locale_yml() {
        // `config/locales/*.yml` is a pure DESTINATION — never a rails-lens
        // extraction SOURCE (`rails_lens_relevant_path`'s own doc) — but it
        // demonstrably holds inbound `i18n_key` rows.
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("index.db")).unwrap();
        let (root, repo, repo_id) = fixture_repo(&store, "fixture");

        let yml_path = "config/locales/en.yml";
        write_file(root.path(), yml_path, "en:\n  hello: \"Hi\"\n");

        store
            .replace_rails_edges(
                repo_id,
                "app/models/x.rb",
                "blobhash-i18n",
                crate::frameworks::RAILS_LENS_GRAMMAR_VERSION,
                &[crate::frameworks::FrameworkEdge {
                    kind: crate::frameworks::EdgeKind::I18nKey,
                    src_path: "app/models/x.rb".to_string(),
                    src_line: Some(4),
                    src_symbol: None,
                    dst_kind: Some("locale_file".to_string()),
                    dst_path: Some(yml_path.to_string()),
                    dst_symbol: Some("hello".to_string()),
                    trust: crate::frameworks::Trust::Likely,
                    extra_json: None,
                }],
            )
            .unwrap();

        let out = usages_at(&store, &repo, repo_id, yml_path, 1, 1, None, 500).unwrap();
        assert!(
            out.likely
                .iter()
                .any(|r| r.path == "app/models/x.rb" && r.line == 4),
            "{:#?}",
            out.likely
        );
    }

    #[test]
    fn reverse_framework_lookup_surfaces_inbound_edges_on_a_destination_only_stimulus_js() {
        // `app/javascript/**/controllers/*_controller.js` is likewise a
        // pure DESTINATION for `stimulus_binding` edges.
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("index.db")).unwrap();
        let (root, repo, repo_id) = fixture_repo(&store, "fixture");

        let js_path = "app/javascript/controllers/widget_controller.js";
        write_file(root.path(), js_path, "export default class {}\n");

        store
            .replace_rails_edges(
                repo_id,
                "app/views/x/show.html.erb",
                "blobhash-stimulus",
                crate::frameworks::RAILS_LENS_GRAMMAR_VERSION,
                &[crate::frameworks::FrameworkEdge {
                    kind: crate::frameworks::EdgeKind::StimulusBinding,
                    src_path: "app/views/x/show.html.erb".to_string(),
                    src_line: Some(2),
                    src_symbol: Some("widget".to_string()),
                    dst_kind: Some("js_controller".to_string()),
                    dst_path: Some(js_path.to_string()),
                    dst_symbol: None,
                    trust: crate::frameworks::Trust::Likely,
                    extra_json: None,
                }],
            )
            .unwrap();

        let out = usages_at(&store, &repo, repo_id, js_path, 1, 1, None, 500).unwrap();
        assert!(
            out.likely
                .iter()
                .any(|r| r.path == "app/views/x/show.html.erb" && r.line == 2),
            "{:#?}",
            out.likely
        );
    }
}
