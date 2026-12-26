//! Symbols lane (W2.1) — nucleo fuzzy match over symbol names, the "jump to
//! symbol" INSTANT search.
//!
//! # Haystack
//!
//! Each candidate's haystack is `"{container}::{name}"` when the symbol has
//! a container (e.g. `"GitRepo::open"`), or bare `name` otherwise — so a
//! query like `"gitrepo open"` (nucleo word-segments on whitespace) matches
//! a method by BOTH its enclosing type and its own name, not just the name
//! in isolation.
//!
//! # Current-files join
//!
//! Candidates come from [`crate::store::Store::symbols_for_repo`], which
//! joins `symbols` to `files` ON `blob_hash` — a symbol only surfaces here
//! if some path in the repo's CURRENT `files` rows still carries that blob
//! (ADR-2: symbols are blob-keyed, not path-keyed, so a since-deleted or
//! since-changed file's stale symbol rows are invisible to this join even
//! though the raw `symbols` table rows may still be on disk, uncollected).
//! Same in-memory cache shape as [`crate::search::files::FileIndex`] — see
//! that module's doc for the generation-counter rebuild rationale. The symbols
//! of a whole repo are too many to read again after every saved file: only
//! those of the files that changed are.
//!
//! # Ranking
//!
//! Primary key (V71-D1): the hard `matcher::MatchTier` — every EXACT symbol
//! name above every PREFIX above every FUZZY match, so no factor can
//! displace the symbol you actually named. Then: nucleo fuzzy score,
//! descending. Secondary key (ties only):
//! [`kind_priority`] — a definition kind like `fn`/`def` ranks above a
//! `method`, which ranks above a container type (`struct`/`class`/`trait`),
//! which ranks above everything else (see that fn's table) — the intuition
//! being that a bare-name query most often means "take me to the thing I'd
//! call", not the type it happens to live on. Final tie-break: name, then
//! path, for determinism.

use super::matcher::{HaystackKind, MatchTier, NameMatcher};
use super::{GenCached, LaneOpts};
use crate::extract::Symbol;
use crate::store::{Store, StoreError};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Results returned by one [`SymbolIndex::search`] call — a Wave-1
/// scan+rank, not a paginated surface (mirrors `routes::MAX_SYMBOL_MATCHES`,
/// the substring-scan cap this lane supersedes).
pub const MAX_RESULTS: usize = 200;

/// One ranked symbol hit.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SymbolHit {
    pub repo: String,
    pub path: String,
    #[serde(flatten)]
    pub symbol: Symbol,
    pub score: u32,
    /// V71-D1 — the hard ordering tier (`matcher::MatchTier`): an exact
    /// symbol name sorts above every prefix, which sorts above every fuzzy
    /// match, and `score` only orders WITHIN a tier.
    pub tier: MatchTier,
    /// V71-D1 — UTF-16 `[start, end)` offsets of the matched characters in
    /// the `Container::name` HAYSTACK (not in `path`) — see
    /// [`SymbolIndex::search`]'s doc for the haystack shape.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ranges: Vec<[u32; 2]>,
    /// V71-D1 — the stable hit id (`search::hit_id`), anchored on the
    /// symbol's qualified name.
    pub hit_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explain: Option<super::Explain>,
}

/// The symbols of one file, in the order they have in it.
#[derive(Debug, PartialEq)]
pub(crate) struct FileSymbols {
    pub(crate) path: String,
    pub(crate) symbols: Vec<Symbol>,
}

/// The files of one repo that have symbols, by path. Each is shared with the
/// copy it was carried over from.
pub(crate) type SymbolRows = Vec<Arc<FileSymbols>>;

/// `rows` have the ones of each file together, in the file's order.
pub(crate) fn by_file(rows: Vec<(String, Symbol)>) -> SymbolRows {
    let mut files: Vec<FileSymbols> = Vec::new();
    for (path, symbol) in rows {
        match files.last_mut() {
            Some(file) if file.path == path => file.symbols.push(symbol),
            _ => files.push(FileSymbols {
                path,
                symbols: vec![symbol],
            }),
        }
    }
    files.into_iter().map(Arc::new).collect()
}

#[derive(Default)]
pub struct SymbolIndex {
    cache: Mutex<HashMap<i64, GenCached<SymbolRows>>>,
}

impl SymbolIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every symbol of `repo_id` as the index has it now.
    pub(crate) fn snapshot(
        &self,
        store: &Store,
        repo_id: i64,
    ) -> Result<Arc<SymbolRows>, StoreError> {
        let path: fn(&Arc<FileSymbols>) -> &str = |file| &file.path;
        super::up_to_date(&self.cache, store, repo_id, path, |changed| {
            Ok(by_file(match changed {
                Some(paths) => store.symbols_of_files(repo_id, paths)?,
                None => store.symbols_for_repo(repo_id)?,
            }))
        })
    }

    /// Whether the symbols of `repo_id` are in memory, up to date or not.
    pub(crate) fn holds(&self, repo_id: i64) -> bool {
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.contains_key(&repo_id)
    }

    /// V71-D1b — populate `repo_id`'s cache entry NOW, paying
    /// `store::symbols_for_repo`'s full-table cost eagerly rather than on
    /// whichever request happens to arrive first. The daemon's boot walk
    /// (`lib.rs::bind_and_spawn`) calls this at the end of each repo's own
    /// walk entry, still inside that walk's `spawn_blocking` task — i.e.
    /// off the request path, since the daemon is already accepting
    /// connections by the time that task runs. A caller that only wants a
    /// best-effort HINT without paying a cold-cache cost inline must use
    /// [`Self::cached_snapshot_if_warm`] instead — never this method, and
    /// never `search`/`snapshot` — from anywhere on a request's hot path.
    pub fn warm(&self, store: &Store, repo_id: i64) -> Result<(), StoreError> {
        self.snapshot(store, repo_id).map(|_| ())
    }

    /// V71-D1b — a NON-REBUILDING peek: `Some` only if `repo_id`'s cache
    /// entry is already populated AND current (`store.repo_generation()` has
    /// not moved since it was built); `None` otherwise, INCLUDING "never warmed
    /// yet" and "stale" — this never falls back to
    /// `store::symbols_for_repo`. Only cheap work happens on the calling
    /// thread: two locks over small in-memory maps (this one and
    /// `Store::repo_generation`'s), never the sqlite connection. This is what
    /// lets `search::text`'s candidate-first reorder (a best-effort ranking
    /// HINT, not a correctness requirement) consult the symbol table
    /// without risking turning the text lane's ~300ms budget into the same
    /// dozens-of-seconds stall a cold `symbols_for_repo` call causes
    /// elsewhere — see `search::text`'s module doc.
    pub(crate) fn cached_snapshot_if_warm(
        &self,
        store: &Store,
        repo_id: i64,
    ) -> Option<Arc<SymbolRows>> {
        let current_gen = store.repo_generation(repo_id);
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.get(&repo_id).and_then(|entry| {
            if entry.generation == current_gen {
                Some(entry.value.clone())
            } else {
                None
            }
        })
    }

    /// Fuzzy search `query` (must be non-empty — enforced by the caller,
    /// `routes::search_symbols`, which 400s an empty query rather than
    /// returning every symbol unranked) over `repos`, best-first, capped at
    /// `min(limit, MAX_RESULTS)`. `path_filter` (V70-A3X, `search::
    /// unified`'s `path:`/`repo:` PRE-filter) restricts the candidate set to
    /// symbols whose FILE path matches (case-insensitive substring) BEFORE
    /// scoring/ranking/truncation — the same "narrow first, never
    /// post-filter a truncated page" contract [`super::files::FileIndex::
    /// search`] follows; `None` is the unfiltered, byte-identical-to-before
    /// path.
    pub fn search(
        &self,
        store: &Store,
        repos: &[(String, i64)],
        query: &str,
        limit: usize,
        opts: &LaneOpts,
    ) -> Result<Vec<SymbolHit>, StoreError> {
        // V71-D1 — ONE matcher (`search::matcher`); `HaystackKind::Symbol`
        // is what selects plain `Config::DEFAULT` (whose delimiter set
        // already includes `:`, exactly the boundary a `Container::name`
        // haystack wants a bonus after — `.match_paths()` would NARROW it to
        // the path separator and drop that bonus) and what teaches the tier
        // comparison to read BOTH the bare name and the qualified form.
        let mut matcher = NameMatcher::new(query, HaystackKind::Symbol);
        let mut haystack = String::new();
        let mut hits: Vec<SymbolHit> = Vec::new();
        let path_filter_lower = opts.path_filter.map(|s| s.to_lowercase());

        for (repo_name, repo_id) in repos {
            let rows = self.snapshot(store, *repo_id)?;
            let files = rows
                .iter()
                .filter(|f| super::path_prefilter_matches(&f.path, path_filter_lower.as_deref()));
            for (path, symbol) in files.flat_map(|f| f.symbols.iter().map(move |s| (&f.path, s))) {
                haystack.clear();
                if let Some(container) = &symbol.container {
                    haystack.push_str(container);
                    haystack.push_str("::");
                    haystack.push_str(&symbol.name);
                } else {
                    haystack.push_str(&symbol.name);
                }
                let Some(m) = matcher.score(&haystack, HaystackKind::Symbol) else {
                    continue;
                };
                let mut explain = opts
                    .explain
                    .then(|| super::Explain::new("symbols", m.tier, m.score as f64));
                let mut score = m.score as f64;
                // The symbols lane carries no learned signal of its own
                // today; `demote_generated` is the one factor that applies
                // (a symbol in `vendor/` is still a symbol, just not the one
                // you meant).
                if opts.factors.demote_generated && super::is_generated_path(path) {
                    score *= super::DEMOTE_GENERATED;
                    if let Some(e) = explain.as_mut() {
                        e.multiplier(
                            "demote_generated",
                            super::DEMOTE_GENERATED,
                            "vendored/generated path",
                        );
                    }
                }
                if let Some(e) = explain.as_mut() {
                    e.finish(score);
                }
                hits.push(SymbolHit {
                    repo: repo_name.clone(),
                    path: path.clone(),
                    symbol: symbol.clone(),
                    score: score.round().max(0.0) as u32,
                    tier: m.tier,
                    ranges: m.ranges,
                    hit_id: super::hit_id("symbols", repo_name, path, &haystack),
                    explain,
                });
            }
        }

        // Tier first — a hard key above the score, so an exact symbol name
        // can never be displaced by a longer fuzzy match that happened to
        // score higher (`matcher`'s module doc).
        hits.sort_by(|a, b| {
            a.tier
                .cmp(&b.tier)
                .then_with(|| b.score.cmp(&a.score))
                .then_with(|| kind_priority(&a.symbol.kind).cmp(&kind_priority(&b.symbol.kind)))
                .then_with(|| a.symbol.name.cmp(&b.symbol.name))
                .then_with(|| a.path.cmp(&b.path))
        });
        hits.truncate(limit.min(MAX_RESULTS));
        for (i, h) in hits.iter_mut().enumerate() {
            if let Some(e) = h.explain.as_mut() {
                e.rank = i + 1;
            }
        }
        Ok(hits)
    }
}

/// Lower = ranked first among equal-score hits. Covers every kind
/// `extract.rs::map_kind` currently produces, plus a defensive default
/// (`5`) for anything it doesn't — e.g. a hypothetical future `"field"`
/// kind, forward-compatible without a code change here.
///
/// | priority | kinds |
/// |---|---|
/// | 0 | `fn`, `def` |
/// | 1 | `method`, `singleton_method` |
/// | 2 | `struct`, `class`, `enum`, `trait`, `singleton_class` |
/// | 3 | `type_alias`, `mod`, `module`, `macro`, `alias`, `union` |
/// | 4 | `const` |
/// | 5 | everything else |
fn kind_priority(kind: &str) -> u8 {
    match kind {
        "fn" | "def" => 0,
        "method" | "singleton_method" => 1,
        "struct" | "class" | "enum" | "trait" | "singleton_class" => 2,
        "type_alias" | "mod" | "module" | "macro" | "alias" | "union" => 3,
        "const" => 4,
        _ => 5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `LaneOpts` carrying just the `path:`/`repo:` PRE-filter — the
    /// shape every pre-filter test wants.
    fn opts_path(filter: &str) -> LaneOpts<'_> {
        LaneOpts {
            path_filter: Some(filter),
            ..Default::default()
        }
    }

    fn open_store() -> (tempfile::TempDir, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("index.db")).unwrap();
        (tmp, store)
    }

    /// Builds `Symbol`s with DISTINCT, sequential ordinals — the `symbols`
    /// table's primary key is `(blob_hash, salt, ordinal)`, so a test
    /// seeding more than one symbol per blob under the same ordinal (e.g.
    /// every symbol hard-coded to `ordinal: 0`) would violate that
    /// constraint on the second `INSERT` and panic. `sym1` covers the
    /// (common) single-symbol-per-blob case without the array-literal
    /// ceremony.
    fn syms(specs: &[(&str, &str, Option<&str>)]) -> Vec<Symbol> {
        specs
            .iter()
            .enumerate()
            .map(|(ordinal, (name, kind, container))| Symbol {
                ordinal: ordinal as u32,
                name: name.to_string(),
                kind: kind.to_string(),
                line_start: 1,
                line_end: 1,
                col_start: 0,
                col_end: 1,
                container: container.map(|c| c.to_string()),
                signature: None,
                doc: None,
                param_min: None,
                param_max: None,
            })
            .collect()
    }

    fn sym1(name: &str, kind: &str, container: Option<&str>) -> Vec<Symbol> {
        syms(&[(name, kind, container)])
    }

    #[test]
    fn fuzzy_matches_bare_name_and_container_qualified_name() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        store
            .upsert_file(repo_id, "git/mod.rs", "hashA", "rust", 10)
            .unwrap();
        store
            .replace_symbols(
                "hashA",
                "rust@1",
                &syms(&[("open", "method", Some("GitRepo")), ("close", "fn", None)]),
            )
            .unwrap();

        let index = SymbolIndex::new();
        let hits = index
            .search(
                &store,
                &[("r".into(), repo_id)],
                "GitRepo::open",
                10,
                &LaneOpts::default(),
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].symbol.name, "open");

        // Bare "open" also matches (container is optional context, not a
        // required prefix).
        let bare = index
            .search(
                &store,
                &[("r".into(), repo_id)],
                "open",
                10,
                &LaneOpts::default(),
            )
            .unwrap();
        assert!(bare.iter().any(|h| h.symbol.name == "open"));
    }

    #[test]
    fn ranking_sanity_exact_beats_prefix_beats_scattered() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        store
            .upsert_file(repo_id, "a.rs", "hashA", "rust", 10)
            .unwrap();
        store
            .replace_symbols(
                "hashA",
                "rust@1",
                &syms(&[
                    ("run", "fn", None),
                    ("runner", "fn", None),
                    ("re_use_naming", "fn", None), // "r-u-n" scattered
                ]),
            )
            .unwrap();
        let index = SymbolIndex::new();
        let hits = index
            .search(
                &store,
                &[("r".into(), repo_id)],
                "run",
                10,
                &LaneOpts::default(),
            )
            .unwrap();
        let names: Vec<&str> = hits.iter().map(|h| h.symbol.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["run", "runner", "re_use_naming"],
            "got {names:?}"
        );
    }

    #[test]
    fn kind_priority_breaks_ties_fn_over_struct() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        store
            .upsert_file(repo_id, "a.rs", "hashA", "rust", 10)
            .unwrap();
        // Two symbols with the IDENTICAL name (so nucleo assigns them the
        // identical score for the same query) but different kinds — the
        // kind-priority tie-break is the only thing that can order them.
        store
            .replace_symbols(
                "hashA",
                "rust@1",
                &syms(&[("Widget", "struct", None), ("Widget", "fn", None)]),
            )
            .unwrap();
        let index = SymbolIndex::new();
        let hits = index
            .search(
                &store,
                &[("r".into(), repo_id)],
                "Widget",
                10,
                &LaneOpts::default(),
            )
            .unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].score, hits[1].score, "must be a genuine score tie");
        assert_eq!(
            hits[0].symbol.kind, "fn",
            "fn must rank before struct on a tie"
        );
        assert_eq!(hits[1].symbol.kind, "struct");
    }

    #[test]
    fn symbol_join_drops_stale_blobs() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        store
            .upsert_file(repo_id, "a.rs", "hashOld", "rust", 10)
            .unwrap();
        store
            .replace_symbols("hashOld", "rust@1", &sym1("gone_symbol", "fn", None))
            .unwrap();

        let index = SymbolIndex::new();
        let before = index
            .search(
                &store,
                &[("r".into(), repo_id)],
                "gone_symbol",
                10,
                &LaneOpts::default(),
            )
            .unwrap();
        assert_eq!(before.len(), 1);

        // The file is edited: same path, new blob_hash, no symbols indexed
        // for it yet. The OLD blob's symbol row is still physically present
        // in `symbols` (ADR-2 never prunes it), but no CURRENT `files` row
        // points at `hashOld` any more, so it must vanish from the join.
        store
            .upsert_file(repo_id, "a.rs", "hashNew", "rust", 12)
            .unwrap();
        let after = index
            .search(
                &store,
                &[("r".into(), repo_id)],
                "gone_symbol",
                10,
                &LaneOpts::default(),
            )
            .unwrap();
        assert!(
            after.is_empty(),
            "stale-blob symbol must not surface: {after:?}"
        );
    }

    #[test]
    fn results_are_capped_at_max_results() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        store
            .upsert_file(repo_id, "a.rs", "hashA", "rust", 10)
            .unwrap();
        let names: Vec<String> = (0..(MAX_RESULTS + 50))
            .map(|i| format!("item_{i}"))
            .collect();
        let specs: Vec<(&str, &str, Option<&str>)> =
            names.iter().map(|n| (n.as_str(), "fn", None)).collect();
        let many = syms(&specs);
        store.replace_symbols("hashA", "rust@1", &many).unwrap();

        let index = SymbolIndex::new();
        let hits = index
            .search(
                &store,
                &[("r".into(), repo_id)],
                "item",
                10_000,
                &LaneOpts::default(),
            )
            .unwrap();
        assert_eq!(hits.len(), MAX_RESULTS);
    }

    #[test]
    fn no_match_yields_no_hits() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        store
            .upsert_file(repo_id, "a.rs", "hashA", "rust", 10)
            .unwrap();
        store
            .replace_symbols("hashA", "rust@1", &sym1("run", "fn", None))
            .unwrap();
        let index = SymbolIndex::new();
        let hits = index
            .search(
                &store,
                &[("r".into(), repo_id)],
                "zzzz-nope",
                10,
                &LaneOpts::default(),
            )
            .unwrap();
        assert!(hits.is_empty());
    }

    #[test]
    fn path_filter_is_applied_before_truncation_so_a_lower_scoring_match_survives() {
        // V70-A3X — every decoy AND the target declare a symbol with the
        // IDENTICAL bare name "run" (no container), so every candidate's
        // haystack is the literal string "run" and every score is
        // GUARANTEED identical (same pure function, same input) — no
        // dependency on nucleo's path-scoring internals. With a genuine
        // score/kind/name three-way tie, the only remaining tie-break is
        // `path` ascending, so the alphabetically-first decoys fill a tight
        // `limit` and push "keep/target.rs" out — UNLESS `path_filter`
        // pruned the decoys before they ever entered the ranking.
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        for i in 0..10 {
            let path = format!("aaa{i}.rs");
            let hash = format!("hashDecoy{i}");
            store
                .upsert_file(repo_id, &path, &hash, "rust", 10)
                .unwrap();
            store
                .replace_symbols(&hash, "rust@1", &sym1("run", "fn", None))
                .unwrap();
        }
        store
            .upsert_file(repo_id, "keep/target.rs", "hashK", "rust", 10)
            .unwrap();
        store
            .replace_symbols("hashK", "rust@1", &sym1("run", "fn", None))
            .unwrap();

        let index = SymbolIndex::new();
        let unfiltered = index
            .search(
                &store,
                &[("r".into(), repo_id)],
                "run",
                3,
                &LaneOpts::default(),
            )
            .unwrap();
        assert_eq!(unfiltered.len(), 3);
        assert!(
            !unfiltered.iter().any(|h| h.path == "keep/target.rs"),
            "sanity check failed — decoys must fill the limit pre-filter: {unfiltered:?}"
        );

        let filtered = index
            .search(
                &store,
                &[("r".into(), repo_id)],
                "run",
                3,
                &opts_path("keep/"),
            )
            .unwrap();
        assert_eq!(filtered.len(), 1, "got {filtered:?}");
        assert_eq!(filtered[0].path, "keep/target.rs");
    }

    // --- V71-D1b: boot-time warm + the non-rebuilding peek -----------------

    #[test]
    fn cached_snapshot_if_warm_is_none_until_warm_is_called() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        store
            .upsert_file(repo_id, "a.rs", "hashA", "rust", 10)
            .unwrap();
        store
            .replace_symbols("hashA", "rust@1", &sym1("run", "fn", None))
            .unwrap();

        let index = SymbolIndex::new();
        assert!(
            index.cached_snapshot_if_warm(&store, repo_id).is_none(),
            "a fresh SymbolIndex must never claim to be warm"
        );

        index.warm(&store, repo_id).unwrap();
        let rows = index
            .cached_snapshot_if_warm(&store, repo_id)
            .expect("warm() must populate the cache");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].path, "a.rs");
        assert_eq!(rows[0].symbols[0].name, "run");
    }

    /// After every kind of change the copy that was brought up to date is the
    /// one a new index reads from scratch, and only the repo that changed was
    /// looked at.
    #[test]
    fn a_copy_brought_up_to_date_is_the_one_read_from_scratch() {
        let (_tmp, store) = open_store();
        let repo = store.upsert_repo("r", "/tmp/r").unwrap();
        let other = store.upsert_repo("other", "/tmp/other").unwrap();
        let file = |id, path: &str, blob: &str| {
            store.upsert_file(id, path, blob, "rust", 1).unwrap();
        };
        let symbols = |blob: &str, names: &[&str]| {
            let specs: Vec<_> = names.iter().map(|n| (*n, "fn", None)).collect();
            store
                .replace_symbols(blob, "rust@1", &syms(&specs))
                .unwrap();
        };
        for (path, blob, name) in [("b.rs", "h1", "one"), ("d.rs", "h2", "two")] {
            file(repo, path, blob);
            symbols(blob, &[name]);
        }
        file(other, "o.rs", "h9");
        symbols("h9", &["elsewhere"]);

        let index = SymbolIndex::new();
        let mut before = index.snapshot(&store, repo).unwrap();
        let elsewhere = index.snapshot(&store, other).unwrap();
        let changes: [(&str, &dyn Fn()); 7] = [
            ("a new file, first in the order", &|| {
                symbols("h3", &["three", "drei"]);
                file(repo, "a.rs", "h3");
            }),
            ("a file with other content", &|| {
                file(repo, "b.rs", "h4");
                symbols("h4", &["four"]);
            }),
            ("a second file with the same content", &|| {
                file(repo, "c.rs", "h4")
            }),
            ("other symbols for content two files have", &|| {
                symbols("h4", &["vier", "quattro"])
            }),
            ("a file without symbols now", &|| {
                file(repo, "a.rs", "h5");
                symbols("h5", &[]);
            }),
            ("a file deleted", &|| {
                store.delete_file(repo, "d.rs").unwrap()
            }),
            ("more files than are remembered", &|| {
                for i in 0..1500 {
                    file(repo, &format!("m/{i:04}.rs"), "h1");
                }
            }),
        ];
        for (what, change) in changes {
            change();
            let after = index.snapshot(&store, repo).unwrap();
            assert_ne!(after, before, "{what}: nothing changed");
            let fresh = SymbolIndex::new().snapshot(&store, repo).unwrap();
            assert_eq!(after, fresh, "{what}");
            before = after;
        }
        let still = index.snapshot(&store, other).unwrap();
        assert!(Arc::ptr_eq(&still, &elsewhere));
    }

    #[test]
    fn cached_snapshot_if_warm_goes_stale_after_a_store_mutation() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        store
            .upsert_file(repo_id, "a.rs", "hashA", "rust", 10)
            .unwrap();
        store
            .replace_symbols("hashA", "rust@1", &sym1("run", "fn", None))
            .unwrap();
        let index = SymbolIndex::new();
        index.warm(&store, repo_id).unwrap();
        assert!(index.cached_snapshot_if_warm(&store, repo_id).is_some());

        // A change to the repo bumps `Store::repo_generation()` — the warm entry is
        // now stale, and the peek must say so rather than serving it (or
        // silently rebuilding).
        store
            .upsert_file(repo_id, "b.rs", "hashB", "rust", 5)
            .unwrap();
        assert!(
            index.cached_snapshot_if_warm(&store, repo_id).is_none(),
            "a stale entry must read as not-warm, not as a rebuild trigger"
        );
    }

    #[test]
    fn symbol_candidate_paths_is_none_when_the_cache_is_cold() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        store
            .upsert_file(repo_id, "app/models/night_sky.rb", "hashA", "ruby", 10)
            .unwrap();
        store
            .replace_symbols("hashA", "ruby@1", &sym1("brightest_object", "method", None))
            .unwrap();
        let index = SymbolIndex::new();
        // Never warmed — must be None, and (per `cached_snapshot_if_warm`'s
        // own doc) must NOT have paid `symbols_for_repo`'s cost to find out.
        let atoms = super::super::matcher::identifier_atoms("def brightest_object");
        assert!(super::super::symbol_candidate_paths(&index, &store, repo_id, &atoms).is_none());
    }

    #[test]
    fn symbol_candidate_paths_finds_the_owning_file_by_symbol_name_once_warm() {
        let (_tmp, store) = open_store();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        store
            .upsert_file(repo_id, "app/models/night_sky.rb", "hashA", "ruby", 10)
            .unwrap();
        // `brightest_object`'s PATH carries no "brightest"/"object" substring at
        // all — the only way to find it from the query text is the SYMBOL
        // name, which is exactly the real defect's shape (bench query
        // `/def brightest_object/`, expected hit `app/models/night_sky.rb`).
        store
            .replace_symbols("hashA", "ruby@1", &sym1("brightest_object", "method", None))
            .unwrap();
        store
            .upsert_file(repo_id, "app/models/unrelated.rb", "hashB", "ruby", 10)
            .unwrap();
        store
            .replace_symbols("hashB", "ruby@1", &sym1("noop", "method", None))
            .unwrap();

        let index = SymbolIndex::new();
        index.warm(&store, repo_id).unwrap();
        let atoms = super::super::matcher::identifier_atoms("def brightest_object");
        let set = super::super::symbol_candidate_paths(&index, &store, repo_id, &atoms)
            .expect("a warm cache with a matching symbol must return Some");
        assert_eq!(set.len(), 1, "got {set:?}");
        assert!(set.contains("app/models/night_sky.rb"));
    }
}
