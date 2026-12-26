//! `GET /api/map?repo=&path=&budget=` + `kb-code map` (W5.1) — a ranked,
//! token-budgeted outline of a directory/repo: aider-repomap-style, but
//! deliberately simplified — see "v1-rank" below.
//!
//! # Symbol collection
//!
//! Every CURRENT symbol reachable from `repo_id`'s `files` rows (for the
//! route, from the copy in memory: `search::SymbolIndex`), EXCLUDING key-path
//! outline rows
//! (`extract::is_repo_map_symbol` — YAML/TOML/JSON's `"key"` kind: a
//! key-path dump isn't the "here's what this file DOES" signal a repo map
//! wants), narrowed to files under `?path=` (a directory PREFIX, compared
//! component-wise — `"src/foo"` matches `"src/foo/bar.rs"` but never
//! `"src/foobar.rs"`) when given; an empty `path` (the default) matches
//! every file.
//!
//! # v1-rank (graph-rank deferred)
//!
//! ```text
//! rank = frecency_boost(path)
//!      + SYMBOL_COUNT_WEIGHT * qualifying_symbol_count(path)
//!      - DEPTH_PENALTY_PER_SEGMENT * path_depth(path)
//! ```
//!
//! - `frecency_boost` — the SAME exponential-decay open-history curve
//!   `search::files::FileIndex`'s own frecency blend uses
//!   (`search::files::recency_boost`, reused verbatim rather than
//!   re-derived — one frecency curve for the whole daemon; `store::Store::
//!   last_opened_map` is the underlying signal).
//! - `qualifying_symbol_count` — how many indexed, non-`"key"` symbols a
//!   file has (more indexed surface ⇒ a more central file worth
//!   summarizing).
//! - `path_depth` — `/`-separated segment count before the filename (a
//!   mild bias toward files nearer the repo root).
//!
//! The rank orders files of one kind. Code someone wrote comes first, then
//! tests, then what a tool wrote or someone else did ([`Origin`]): a minified
//! bundle has more symbols than any file of the repo, and an end-to-end test
//! has hundreds.
//!
//! This is **v1-rank, not graph-rank**: a real symbol-reference-count
//! signal (which files' symbol NAMES are actually mentioned by other
//! files' code — the design brief's original ask) is deliberately
//! DEFERRED. It needs either the semantic chunker's parse output threaded
//! through a second cross-file pass, or a dedicated xref index, neither of
//! which exists at this Wave (`xref::refs` is a per-query grep, not a
//! precomputed graph). Recorded here so a future pass knows exactly what
//! "graph-rank" would replace, and why v1 stops short of it.
//!
//! # Budget fill
//!
//! When the outlines of all files (a header line plus one line per symbol)
//! fit in `budget`, by the `chars/4` estimate of [`super::approx_tokens`],
//! they are all there, whole.
//!
//! Otherwise the files share it, in order: each gets [`FULL_SHARE`] tokens, or
//! less when what is left is not enough for [`SHARERS`] such shares, or more
//! when few files follow. What a file does not need stays for the next ones,
//! and what is left after the last one goes to the first that was shortened.
//! An outline longer than its share keeps the symbols that say most about the
//! file ([`worth`]) and ends with the number of the others (`… N more`).
//! A file with hundreds of symbols is the likely first one, and before this it
//! ended the map when it did not fit: the map of a large repo was empty.
//! `truncated` is `true` when a file or a symbol is missing; `files_total` and
//! each file's `symbols_total` say how many there are.

use super::{approx_tokens, path_depth};
use crate::extract::{is_repo_map_symbol, Symbol, TYPE_KINDS};
use crate::routes::{find_repo, safe_rel_path, ApiError};
use crate::search::files::recency_boost;
use crate::search::symbols::{by_file, FileSymbols};
use crate::state::SharedState;
use crate::store::{Store, StoreBlocking};
use axum::extract::{Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

pub const SCHEMA: &str = "map/1";
/// Default `?budget=` (approx tokens) when omitted — generous enough for a
/// medium-sized directory's outline in one call.
pub const DEFAULT_BUDGET: usize = 2_000;
/// Defensive ceiling on an operator-supplied `?budget=` — mirrors
/// `provenance::report::MAX_ALLOWED_MAX_COUNT`'s "a runaway request can't
/// make this call unbounded" precedent.
pub const MAX_BUDGET: usize = 200_000;

/// Additive rank contribution per qualifying symbol — see the module doc's
/// formula. Comparable in magnitude to a single fresh open's frecency
/// boost (`search::files::FRECENCY_BOOST_MAX` = 60): a file with ~30
/// symbols outranks a just-opened, symbol-sparse file, without a handful
/// of symbols alone ever swamping a strong frecency signal.
const SYMBOL_COUNT_WEIGHT: f64 = 2.0;
/// Rank penalty per `/`-separated path segment — see the module doc.
const DEPTH_PENALTY_PER_SEGMENT: f64 = 3.0;

/// What one file gets of a budget that is not enough for all: about 25
/// symbols. Who wants more of a file asks for that file.
const FULL_SHARE: usize = 250;
/// The files that what is left has to last for, at least. The default budget
/// shows some twenty in all.
const SHARERS: usize = 8;
/// The share no file goes below: a path and two or three symbols.
const MIN_SHARE: usize = 40;

#[derive(Debug, Deserialize)]
pub struct MapParams {
    pub repo: String,
    #[serde(default)]
    pub path: String,
    pub budget: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MapSymbolOut {
    pub name: String,
    pub kind: String,
    pub line_start: u32,
    pub line_end: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
}

impl From<&Symbol> for MapSymbolOut {
    fn from(s: &Symbol) -> Self {
        Self {
            name: s.name.clone(),
            kind: s.kind.clone(),
            line_start: s.line_start,
            line_end: s.line_end,
            container: s.container.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MapFileOut {
    pub path: String,
    pub rank: f64,
    /// Those that fit in the file's share of the budget, by line.
    pub symbols: Vec<MapSymbolOut>,
    pub symbols_total: usize,
}

/// Who wrote a file, in the order the map shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Origin {
    Authored,
    Test,
    /// Vendored, built or generated.
    Foreign,
}

impl Origin {
    fn of(path: &str, foreign: &[String]) -> Self {
        if crate::search::is_generated_path(path) || crate::scopes::path_matches_any(path, foreign)
        {
            Self::Foreign
        } else if crate::review_map::is_test_path(path) {
            Self::Test
        } else {
            Self::Authored
        }
    }
}

/// A file with something to show, its symbols by line.
struct Candidate<'a> {
    path: &'a str,
    origin: Origin,
    rank: f64,
    symbols: Vec<&'a Symbol>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MapOut {
    pub schema: &'static str,
    pub repo: String,
    pub path: String,
    pub budget: usize,
    pub used_tokens: usize,
    pub truncated: bool,
    pub files: Vec<MapFileOut>,
    /// The files below `path` that have symbols, shown or not.
    pub files_total: usize,
    /// The fully rendered outline text — `files` in JSON form, plus this
    /// pre-rendered string so a caller (agent or human) never has to
    /// re-derive the exact same layout `kb-code map`'s human-mode print
    /// already committed to.
    pub outline: String,
}

/// `GET /api/map?repo=&path=&budget=`.
pub async fn map_route(
    State(state): State<SharedState>,
    Query(params): Query<MapParams>,
) -> Result<impl IntoResponse, ApiError> {
    let (repo, repo_id) = find_repo(&state, &params.repo)?;
    let scope = safe_rel_path(&params.path)?.to_string();
    let budget = params.budget.unwrap_or(DEFAULT_BUDGET).clamp(1, MAX_BUDGET);
    let now_ms = chrono::Utc::now().timestamp_millis();
    let repo_name = repo.name.clone();
    let symbol_index = state.symbol_index.clone();
    let foreign = crate::usages2::foreign_globs(&state.scopes);

    // One blocking-pool round trip (store.rs's 2026-08-31 incident note).
    let out = state
        .store
        .run_blocking(move |store| {
            let files = symbol_index.snapshot(store, repo_id)?;
            let recency = store.last_opened_map(repo_id)?;
            let ranked = rank(&files, &scope, &recency, &foreign, now_ms);
            Ok::<_, ApiError>(fill(&ranked, &repo_name, &scope, budget))
        })
        .await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(out)))
}

/// `pub(crate)` — [`super::pack`] reuses this to render ONE file's own
/// outline entry (`scope` = that exact path, `budget = usize::MAX` so a
/// single-file entry is never itself truncated — pack's own budget gate is
/// about FILE CONTENT, never a file's outline; see that module's doc).
/// Takes a narrow `&Store` (not `SharedState`) so it's directly
/// unit-testable against a fixture store with no daemon boot.
pub(crate) fn build_map(
    store: &Store,
    repo_id: i64,
    repo_name: &str,
    scope: &str,
    budget: usize,
    now_ms: i64,
) -> Result<MapOut, ApiError> {
    let all = if scope.is_empty() {
        store.symbols_for_repo(repo_id)?
    } else {
        store.symbols_for_repo_under(repo_id, scope)?
    };
    let recency = store.last_opened_map(repo_id)?;
    let files = by_file(all);
    let ranked = rank(&files, scope, &recency, &[], now_ms);
    Ok(fill(&ranked, repo_name, scope, budget))
}

/// The files below `scope` that have something to show, the first ones first.
/// `foreign` are the globs of what the repo did not write itself.
fn rank<'a>(
    files: &'a [Arc<FileSymbols>],
    scope: &str,
    recency: &HashMap<String, i64>,
    foreign: &[String],
    now_ms: i64,
) -> Vec<Candidate<'a>> {
    let below = format!("{scope}/");
    let mut ranked: Vec<Candidate<'a>> = files
        .iter()
        .filter(|f| scope.is_empty() || f.path == scope || f.path.starts_with(&below))
        .filter_map(|file| {
            let mut symbols: Vec<&Symbol> = file
                .symbols
                .iter()
                .filter(|s| is_repo_map_symbol(&s.kind))
                .collect();
            if symbols.is_empty() {
                return None;
            }
            symbols.sort_by_key(|s| s.line_start);
            let boost = recency
                .get(&file.path)
                .map(|&opened_at| recency_boost(now_ms, opened_at))
                .unwrap_or(0.0);
            Some(Candidate {
                path: &file.path,
                origin: Origin::of(&file.path, foreign),
                rank: boost + SYMBOL_COUNT_WEIGHT * symbols.len() as f64
                    - DEPTH_PENALTY_PER_SEGMENT * path_depth(&file.path) as f64,
                symbols,
            })
        })
        .collect();
    ranked.sort_by(|a, b| {
        a.origin
            .cmp(&b.origin)
            .then_with(|| b.rank.total_cmp(&a.rank))
            .then_with(|| a.path.cmp(b.path))
    });
    ranked
}

/// The map of `ranked` within `budget` — see the module doc.
fn fill(ranked: &[Candidate<'_>], repo_name: &str, scope: &str, budget: usize) -> MapOut {
    let mut needed = 0usize;
    let all_fit = ranked.iter().all(|file| {
        let entry = render_file_entry(file.path, &file.symbols, 0);
        needed = needed.saturating_add(approx_tokens(&entry));
        needed <= budget
    });

    let mut entries: Vec<Entry<'_>> = Vec::new();
    let mut used_tokens = 0usize;
    for (i, file) in ranked.iter().enumerate() {
        let left = budget - used_tokens;
        let share = if all_fit {
            left
        } else {
            let sharers = (left / FULL_SHARE).max(SHARERS).min(ranked.len() - i);
            (left / sharers).max(MIN_SHARE).min(left)
        };
        let Some(entry) = Entry::within(file, share) else {
            if left < MIN_SHARE {
                break;
            }
            // A path too long for its share. The next one may not be.
            continue;
        };
        used_tokens += entry.tokens;
        entries.push(entry);
    }
    for entry in entries.iter_mut().filter(|e| e.is_shortened()) {
        let left = budget - used_tokens;
        if left < MIN_SHARE {
            break;
        }
        if let Some(longer) = Entry::within(entry.file, entry.tokens + left) {
            used_tokens += longer.tokens - entry.tokens;
            *entry = longer;
        }
    }

    let outline = entries.iter().map(|e| e.text.as_str()).collect();
    let truncated = entries.len() < ranked.len() || entries.iter().any(Entry::is_shortened);
    let files = entries.iter().map(|entry| MapFileOut {
        path: entry.file.path.to_string(),
        rank: entry.file.rank,
        symbols: entry.shown.iter().map(|s| MapSymbolOut::from(*s)).collect(),
        symbols_total: entry.file.symbols.len(),
    });
    MapOut {
        schema: SCHEMA,
        repo: repo_name.to_string(),
        path: scope.to_string(),
        budget,
        used_tokens,
        truncated,
        files: files.collect(),
        files_total: ranked.len(),
        outline,
    }
}

/// What the map says about one file.
struct Entry<'a> {
    file: &'a Candidate<'a>,
    text: String,
    tokens: usize,
    shown: Vec<&'a Symbol>,
}

impl<'a> Entry<'a> {
    /// The entry of `file` in at most `share` tokens, with all its symbols or
    /// those worth most. `None` when not even one fits.
    fn within(file: &'a Candidate<'a>, share: usize) -> Option<Self> {
        let whole = Self::of(file, file.symbols.clone());
        if whole.tokens <= share {
            return Some(whole);
        }
        let around = render_file_entry(file.path, &[], file.symbols.len());
        let mut room = (share * 4).checked_sub(around.chars().count())?;
        let mut shown = whole.shown;
        shown.sort_by_key(|symbol| worth(symbol));
        let fits = |symbol: &&&Symbol| {
            let rest = room.checked_sub(symbol_line(symbol).chars().count());
            room = rest.unwrap_or(0);
            rest.is_some()
        };
        let fitting = shown.iter().take_while(fits).count();
        shown.truncate(fitting);
        shown.sort_by_key(|symbol| symbol.line_start);
        (fitting > 0).then(|| Self::of(file, shown))
    }

    fn of(file: &'a Candidate<'a>, shown: Vec<&'a Symbol>) -> Self {
        let text = render_file_entry(file.path, &shown, file.symbols.len() - shown.len());
        Self {
            file,
            tokens: approx_tokens(&text),
            text,
            shown,
        }
    }

    fn is_shortened(&self) -> bool {
        self.shown.len() < self.file.symbols.len()
    }
}

/// The order in which the symbols of a file are kept, lowest first: public
/// ones that nothing contains, the other types, public methods, then what is
/// private, and what is inside a test module last. A language that does not
/// say what is public has no public symbols here. Types come before the rest
/// of their group, and each group goes by line.
fn worth(symbol: &Symbol) -> (u8, bool, u32) {
    let container = symbol.container.as_deref();
    let in_tests = container.is_some_and(|c| c == "test" || c.ends_with("tests"));
    let signature = symbol.signature.as_deref().unwrap_or_default();
    let public = signature.starts_with("pub ") || signature.starts_with("pub(");
    let is_type = TYPE_KINDS.contains(&symbol.kind.as_str());
    let group = match (public, container.is_some()) {
        _ if in_tests => 5,
        (true, false) => 0,
        (false, false) if is_type => 1,
        (true, true) => 2,
        (false, false) => 3,
        (false, true) => 4,
    };
    (group, !is_type, symbol.line_start)
}

/// One file's rendered outline entry: a bare path header line, then one
/// [`symbol_line`] per symbol, in line-ascending order, then the number of
/// those left out, if any.
fn render_file_entry(path: &str, symbols: &[&Symbol], omitted: usize) -> String {
    let mut s = String::new();
    s.push_str(path);
    s.push('\n');
    for sym in symbols {
        s.push_str(&symbol_line(sym));
    }
    if omitted > 0 {
        s.push_str(&format!("  … {omitted} more\n"));
    }
    s
}

/// `"  {kind} {name}{ (container)} L{start}-{end}\n"`
fn symbol_line(sym: &Symbol) -> String {
    let container = sym
        .container
        .as_deref()
        .map(|c| format!(" ({c})"))
        .unwrap_or_default();
    format!(
        "  {} {}{} L{}-{}\n",
        sym.kind, sym.name, container, sym.line_start, sym.line_end
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_store() -> (tempfile::TempDir, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("index.db")).unwrap();
        (tmp, store)
    }

    fn sym(name: &str, kind: &str, ordinal: u32, line_start: u32, line_end: u32) -> Symbol {
        Symbol {
            ordinal,
            name: name.to_string(),
            kind: kind.to_string(),
            line_start,
            line_end,
            col_start: 0,
            col_end: 1,
            container: None,
            signature: None,
            doc: None,
            param_min: None,
            param_max: None,
        }
    }

    #[test]
    fn ranking_prefers_more_symbols_then_shallower_paths() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        store
            .upsert_file(repo_id, "many.rs", "hashA", "rust", 10)
            .unwrap();
        store
            .replace_symbols(
                "hashA",
                "rust@1",
                &[
                    sym("a", "fn", 0, 1, 2),
                    sym("b", "fn", 1, 3, 4),
                    sym("c", "fn", 2, 5, 6),
                ],
            )
            .unwrap();
        store
            .upsert_file(repo_id, "few.rs", "hashB", "rust", 10)
            .unwrap();
        store
            .replace_symbols("hashB", "rust@1", &[sym("d", "fn", 0, 1, 2)])
            .unwrap();
        store
            .upsert_file(repo_id, "deep/nested/dir/few.rs", "hashC", "rust", 10)
            .unwrap();
        store
            .replace_symbols("hashC", "rust@1", &[sym("e", "fn", 0, 1, 2)])
            .unwrap();

        let out = build_map(&store, repo_id, "r", "", usize::MAX, 0).unwrap();
        let paths: Vec<&str> = out.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            vec!["many.rs", "few.rs", "deep/nested/dir/few.rs"],
            "more symbols first, then a shallower path beats a deeper one at equal symbol count: {paths:?}"
        );
        assert!(out.files[0].rank > out.files[1].rank);
        assert!(out.files[1].rank > out.files[2].rank);
    }

    #[test]
    fn frecency_can_promote_a_recently_opened_file() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        store
            .upsert_file(repo_id, "cold.rs", "hashA", "rust", 10)
            .unwrap();
        store
            .replace_symbols(
                "hashA",
                "rust@1",
                &[sym("a", "fn", 0, 1, 2), sym("b", "fn", 1, 3, 4)],
            )
            .unwrap();
        store
            .upsert_file(repo_id, "hot.rs", "hashB", "rust", 10)
            .unwrap();
        store
            .replace_symbols("hashB", "rust@1", &[sym("c", "fn", 0, 1, 2)])
            .unwrap();

        let before = build_map(&store, repo_id, "r", "", usize::MAX, 0).unwrap();
        assert_eq!(before.files[0].path, "cold.rs", "2 symbols beats 1 alone");

        store.bump_file_open(repo_id, "hot.rs", 0).unwrap();
        let after = build_map(&store, repo_id, "r", "", usize::MAX, 0).unwrap();
        assert_eq!(
            after.files[0].path, "hot.rs",
            "a just-opened file's frecency boost must be able to overcome a small symbol-count deficit: {after:#?}"
        );
    }

    #[test]
    fn entries_stay_whole_while_they_fit_and_a_missing_file_is_flagged() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        // Three files, each with one symbol whose name is long enough that
        // its rendered entry has a known, non-trivial token cost.
        for (path, name) in [("a.rs", "aaaa"), ("b.rs", "bbbb"), ("c.rs", "cccc")] {
            let hash = format!("hash_{path}");
            store.upsert_file(repo_id, path, &hash, "rust", 10).unwrap();
            store
                .replace_symbols(&hash, "rust@1", &[sym(name, "fn", 0, 1, 2)])
                .unwrap();
        }

        let unlimited = build_map(&store, repo_id, "r", "", usize::MAX, 0).unwrap();
        assert_eq!(unlimited.files.len(), 3);
        assert!(!unlimited.truncated);
        assert_eq!(unlimited.used_tokens, approx_tokens(&unlimited.outline));

        // Every entry has the SAME token cost (the three symbol names are
        // equal length) — a budget of exactly one entry's worth must admit
        // precisely the first-ranked file (`a.rs`, path-ascending tie-break)
        // and nothing more.
        let first_symbol = sym("aaaa", "fn", 0, 1, 2);
        let one_entry_tokens = approx_tokens(&render_file_entry("a.rs", &[&first_symbol], 0));
        let small = build_map(&store, repo_id, "r", "", one_entry_tokens, 0).unwrap();
        assert_eq!(
            small.files.len(),
            1,
            "exactly one entry should fit: {small:#?}"
        );
        assert_eq!(small.files[0].path, "a.rs");
        assert!(small.truncated);
        assert!(small.used_tokens <= small.budget);

        // The smallest possible budget still yields no panic and an honest
        // truncated flag when nothing fits at all.
        let tiny = build_map(&store, repo_id, "r", "", 1, 0).unwrap();
        assert!(tiny.files.is_empty());
        assert!(tiny.truncated);
        assert_eq!(tiny.used_tokens, 0);
    }

    /// `path` with `count` functions, one per line, that nothing contains.
    fn put_file(store: &Store, repo_id: i64, path: &str, count: u32) {
        let symbols: Vec<Symbol> = (0..count)
            .map(|i| sym(&format!("function_{i:04}"), "fn", i, i + 1, i + 1))
            .collect();
        put_symbols(store, repo_id, path, &symbols);
    }

    fn put_symbols(store: &Store, repo_id: i64, path: &str, symbols: &[Symbol]) {
        let hash = format!("hash_{path}");
        store.upsert_file(repo_id, path, &hash, "rust", 10).unwrap();
        store.replace_symbols(&hash, "rust@1", symbols).unwrap();
    }

    #[test]
    fn a_file_larger_than_the_budget_leaves_room_for_the_others() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        put_file(&store, repo_id, "large.rs", 3000);
        for i in 0..40 {
            put_file(&store, repo_id, &format!("src/f{i:02}.rs"), 12);
        }

        let out = build_map(&store, repo_id, "r", "", DEFAULT_BUDGET, 0).unwrap();
        assert!(out.truncated);
        assert!(out.used_tokens <= DEFAULT_BUDGET);
        assert!(out.used_tokens >= DEFAULT_BUDGET - 2 * MIN_SHARE);
        assert!(out.files.len() >= SHARERS, "only {}", out.files.len());
        let large = &out.files[0];
        assert_eq!(large.path, "large.rs");
        assert_eq!((out.files_total, large.symbols_total), (41, 3000));
        let missing = 3000 - large.symbols.len();
        assert!(out
            .outline
            .contains(&format!("\n  … {missing} more\nsrc/f00.rs\n")));

        // Alone it gets the whole budget.
        let alone = build_map(&store, repo_id, "r", "large.rs", DEFAULT_BUDGET, 0).unwrap();
        assert!(alone.files[0].symbols.len() > 4 * large.symbols.len());
        assert!(alone.used_tokens <= DEFAULT_BUDGET);

        // With a few small files beside it, it gets what they do not need.
        put_file(&store, repo_id, "few/large.rs", 3000);
        for i in 0..3 {
            put_file(&store, repo_id, &format!("few/f{i}.rs"), 3);
        }
        let few = build_map(&store, repo_id, "r", "few", DEFAULT_BUDGET, 0).unwrap();
        assert_eq!(few.files.len(), 4);
        assert!(few.used_tokens >= DEFAULT_BUDGET - MIN_SHARE);
        assert!(few.used_tokens <= DEFAULT_BUDGET);

        // More budget shows more files, not more of the first one.
        for i in 0..40 {
            put_file(&store, repo_id, &format!("src/g{i:02}.rs"), 200);
        }
        let shown = |budget| {
            let out = build_map(&store, repo_id, "r", "", budget, 0).unwrap();
            (out.files.len(), out.files[0].symbols.len())
        };
        let (few, first) = shown(DEFAULT_BUDGET);
        assert_eq!(shown(4 * DEFAULT_BUDGET).1, first);
        assert!(shown(4 * DEFAULT_BUDGET).0 > few);
    }

    #[test]
    fn code_comes_before_tests_and_tests_before_what_a_tool_wrote() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        put_file(&store, repo_id, "src/small.rs", 1);
        put_file(&store, repo_id, "tests/end_to_end.rs", 50);
        put_file(&store, repo_id, "web/dist/bundle.js", 500);
        put_file(&store, repo_id, "themes/themes.gen.css", 400);

        let files = by_file(store.symbols_for_repo(repo_id).unwrap());
        let foreign = crate::usages2::foreign_globs(&Default::default());
        let ranked = rank(&files, "", &HashMap::new(), &foreign, 0);
        let paths: Vec<&str> = ranked.iter().map(|f| f.path).collect();
        assert_eq!(
            paths,
            [
                "src/small.rs",
                "tests/end_to_end.rs",
                "web/dist/bundle.js",
                "themes/themes.gen.css"
            ]
        );
    }

    #[test]
    fn a_shortened_file_shows_its_public_symbols_and_no_unit_tests() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let signed = |mut symbol: Symbol, signature: &str, container: Option<&str>| {
            symbol.signature = Some(signature.to_string());
            symbol.container = container.map(str::to_string);
            symbol
        };
        let mut symbols = vec![
            signed(sym("helper", "fn", 0, 1, 1), "fn helper()", None),
            signed(sym("Db", "struct", 1, 2, 2), "pub struct Db", None),
            signed(sym("open", "method", 2, 3, 3), "pub fn open()", Some("Db")),
            signed(sym("Row", "struct", 3, 4, 4), "struct Row", None),
        ];
        for i in 4..60 {
            let name = format!("a_case_{i:02}");
            let test = signed(sym(&name, "method", i, i + 1, i + 1), "fn", Some("tests"));
            symbols.push(test);
        }
        put_symbols(&store, repo_id, "db.rs", &symbols);

        let names = |budget| -> Vec<String> {
            let out = build_map(&store, repo_id, "r", "", budget, 0).unwrap();
            let symbols = out.files.into_iter().flat_map(|f| f.symbols);
            symbols.map(|s| s.name).collect()
        };
        assert_eq!(names(15), ["Db", "Row"]);
        assert_eq!(names(20), ["Db", "open", "Row"]);
        assert_eq!(names(30), ["helper", "Db", "open", "Row"]);
    }

    #[test]
    fn path_scope_filters_to_the_given_directory_prefix() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        for path in ["src/foo/a.rs", "src/foo/b.rs", "src/foobar.rs", "other.rs"] {
            let hash = format!("hash_{path}");
            store.upsert_file(repo_id, path, &hash, "rust", 10).unwrap();
            store
                .replace_symbols(&hash, "rust@1", &[sym("x", "fn", 0, 1, 2)])
                .unwrap();
        }

        let out = build_map(&store, repo_id, "r", "src/foo", usize::MAX, 0).unwrap();
        let mut paths: Vec<&str> = out.files.iter().map(|f| f.path.as_str()).collect();
        paths.sort();
        assert_eq!(
            paths,
            vec!["src/foo/a.rs", "src/foo/b.rs"],
            "must not match src/foobar.rs (component boundary, not a raw string prefix): {paths:?}"
        );
    }

    #[test]
    fn key_kind_symbols_are_excluded_from_the_map() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        store
            .upsert_file(repo_id, "config.yaml", "hashA", "yaml", 10)
            .unwrap();
        store
            .replace_symbols("hashA", "yaml@1", &[sym("top.nested", "key", 0, 1, 1)])
            .unwrap();

        let out = build_map(&store, repo_id, "r", "", usize::MAX, 0).unwrap();
        assert!(
            out.files.is_empty(),
            "a file whose only symbols are kind=key must not appear: {out:#?}"
        );
    }

    #[test]
    fn outline_text_matches_the_structured_files_list() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        store
            .upsert_file(repo_id, "a.rs", "hashA", "rust", 10)
            .unwrap();
        store
            .replace_symbols("hashA", "rust@1", &[sym("origin", "method", 0, 5, 7)])
            .unwrap();

        let out = build_map(&store, repo_id, "r", "", usize::MAX, 0).unwrap();
        assert!(out.outline.starts_with("a.rs\n"));
        assert!(out.outline.contains("method origin L5-7"));
    }
}
