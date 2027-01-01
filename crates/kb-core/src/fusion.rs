//! SQ2 — Rust-side hybrid fusion.
//!
//! The search path historically delegated hybrid ranking to lance's
//! internal Reciprocal Rank Fusion (`Storage::hybrid_query` runs both
//! searches and lancedb's reranker merges them). That couples
//! two limits we want to break apart:
//!
//! 1. lance fetches each arm at only the final `limit`, so a document
//!    ranked just past `limit` in one arm but top in the other can be
//!    dropped before fusion ever sees it.
//! 2. There is no hook for field weighting, filtering, or boosts.
//!
//! Pulling fusion into Rust lets the route over-fetch each arm into a
//! larger candidate pool and fuse here. Crucially this leaves
//! `Storage::hybrid_query` **untouched** — it is still the backbone of
//! agent-memory recall (`routes/memory.rs`), whose ranking must not move
//! (root invariant #10/#11).
//!
//! The algorithm mirrors lance's hybrid reranker so a pool equal to the
//! limit reproduces the previous ranking: score = Σ 1/(K + rank) over
//! every arm a hit appears in (0-based rank, K = 60), then a stable sort
//! by score descending. Ties resolve by first appearance across the arms
//! in the order passed — lance concatenates `[vector, fts]` and keeps the
//! first occurrence before its stable sort, so callers pass the vector
//! arm first to match.
//!
//! ONERANK (2026-12): [`one_list`] is what a search uses by default, over one
//! corpus or over all of them. [`rrf_fuse`], [`apply_title_boost`] and
//! [`rrf_fuse_keyed_scored`] are the order of `[server] search_ranking =
//! "per-corpus"`.

use crate::storage::lance::DocSummary;
use std::collections::{BTreeMap, HashMap};

/// RRF rank constant. Matches lance's hybrid default and
/// `memory::rerank` (`1/(K + rank)`, 0-based). Keeping the same constant
/// is what makes the Rust path reproduce the lance baseline.
pub const RRF_K: f32 = 60.0;

/// Reciprocal-rank-fuse N ranked arms into a single ranking.
///
/// Each arm is an owned vec of hits in descending relevance (index 0 =
/// best); the arms are consumed so the surviving hit is moved, not cloned.
/// A hit's fused score is `Σ 1/(k + rank)` across every arm it appears
/// in; dedup is by [`DocSummary::id`] (globally unique per artifact).
/// Ties break by first appearance across `arms` in order (so earlier
/// arms win ties — pass the vector arm first to match lance). The
/// returned hits carry their fused score in [`DocSummary::score`], and
/// the list is truncated to `limit`.
pub fn rrf_fuse(arms: Vec<Vec<DocSummary>>, k: f32, limit: usize) -> Vec<DocSummary> {
    // id -> (accumulated score, first-appearance ordinal, the hit).
    // Consumes the owned arms and MOVES each hit into the accumulator on
    // first appearance (only its score is mutated on repeats) — no
    // per-row DocSummary deep clone. Callers own the arms and drop them
    // right after fusion, so taking ownership here is behaviour-identical.
    let mut acc: HashMap<String, (f32, usize, DocSummary)> = HashMap::new();
    let mut order = 0usize;
    for arm in arms {
        for (rank, doc) in arm.into_iter().enumerate() {
            let contrib = 1.0 / (k + rank as f32);
            if let Some(entry) = acc.get_mut(&doc.id) {
                entry.0 += contrib;
            } else {
                acc.insert(doc.id.clone(), (contrib, order, doc));
                order += 1;
            }
        }
    }
    let mut scored: Vec<(f32, usize, DocSummary)> = acc.into_values().collect();
    // Stable order: score desc, then first-appearance asc. A total
    // comparator (NaN treated equal) keeps it deterministic.
    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.cmp(&b.1))
    });
    scored
        .into_iter()
        .take(limit)
        .map(|(score, _, mut doc)| {
            doc.score = Some(score);
            doc
        })
        .collect()
}

/// Reciprocal-rank-fuse N *tagged* arms into a single ranking — the
/// federated (`scope=all`) counterpart of [`rrf_fuse`].
///
/// [`rrf_fuse`] dedups purely on [`DocSummary::id`], which assumes every
/// id is globally unique. That assumption is FALSE across corpora:
/// [`kb_core::ids::ArtifactId::from_path`] hashes only the source-relative
/// path, so two kbs sharing a rel path (a shared root `index.html`
/// template is the common case) hash to the SAME id. Each arm here
/// carries an explicit `key` (the caller's choice — the owning kb name is
/// the federated-search use case); the accumulator dedups on `(key,
/// doc.id)`, so two arms with the SAME key still merge their score
/// contributions exactly like `rrf_fuse` (e.g. a corpus's own bm25 +
/// vector arms, already fused into one arm per corpus by the caller
/// before reaching here), while two arms with DIFFERENT keys never merge
/// even when `doc.id` collides — each keeps its own row in the output.
///
/// Otherwise identical to `rrf_fuse`: `Σ 1/(k + rank)` per arm, stable
/// sort by score desc then first-appearance asc, truncated to `limit`.
/// The returned tuple's key is the arm's tag; ties break by first
/// appearance across `arms` in submission order (same contract as
/// `rrf_fuse` — pass arms in a deterministic order, e.g. `state.kbs`'s
/// `BTreeMap` order, per invariant #28).
pub fn rrf_fuse_keyed<K: Clone + Eq + std::hash::Hash>(
    arms: Vec<(K, Vec<DocSummary>)>,
    k: f32,
    limit: usize,
) -> Vec<(K, DocSummary)> {
    rrf_fuse_keyed_scored(arms, k, limit, 0.0)
}

/// RANK1 — weight of the raw-score relevance factor in the federated
/// (cross-corpus) merge. `factor = (1 - w) + w * rel`, so a rank-0 hit with
/// no relevance (`rel = 0`) still keeps 75% of a full rank contribution.
pub const FED_SCORE_WEIGHT: f32 = 0.25;

/// [`rrf_fuse_keyed`] with a bounded, deterministic score modulation.
///
/// Plain RRF is rank-only: every corpus's rank-0 hit contributes `1/k`, so
/// across corpora the tie falls to submission order (kb name). With
/// `score_weight > 0` each hit's contribution is scaled by
/// `factor = (1 - w) + w * rel`, `rel = clamp(score / m, 0, 1)` where `m` is
/// the largest finite positive score across all arms. A missing, NaN or
/// non-positive score is `rel = 0`. Within an arm a contribution is clamped
/// to at most the previous one, so an arm's own order is never inverted.
///
/// `score_weight == 0`, no usable `m`, or fewer than two non-empty arms
/// skips the modulation entirely (factor 1.0, no multiplication) and the
/// output is byte-identical to the pre-RANK1 rank-only fuse. Only `+ - * /`
/// and comparisons are used. The final order is `total_cmp` on the fused
/// score descending (NaN last), then first-appearance ordinal ascending.
pub fn rrf_fuse_keyed_scored<K: Clone + Eq + std::hash::Hash>(
    arms: Vec<(K, Vec<DocSummary>)>,
    k: f32,
    limit: usize,
    score_weight: f32,
) -> Vec<(K, DocSummary)> {
    let non_empty = arms.iter().filter(|(_, a)| !a.is_empty()).count();
    let mut m = 0.0f32;
    for (_, arm) in &arms {
        for d in arm {
            if let Some(s) = d.score {
                if s.is_finite() && s > m {
                    m = s;
                }
            }
        }
    }
    let modulate = score_weight > 0.0 && m > 0.0 && non_empty >= 2;
    // (key, id) -> (accumulated score, first-appearance ordinal, key, hit).
    let mut acc: HashMap<(K, String), (f32, usize, K, DocSummary)> = HashMap::new();
    let mut order = 0usize;
    for (key, arm) in arms {
        let mut prev = f32::INFINITY;
        for (rank, doc) in arm.into_iter().enumerate() {
            let mut contrib = 1.0 / (k + rank as f32);
            if modulate {
                let rel = match doc.score {
                    Some(s) if s.is_finite() && s > 0.0 => (s / m).clamp(0.0, 1.0),
                    _ => 0.0,
                };
                contrib *= (1.0 - score_weight) + score_weight * rel;
                if contrib > prev {
                    contrib = prev;
                }
                prev = contrib;
            }
            let acc_key = (key.clone(), doc.id.clone());
            if let Some(entry) = acc.get_mut(&acc_key) {
                entry.0 += contrib;
            } else {
                acc.insert(acc_key, (contrib, order, key.clone(), doc));
                order += 1;
            }
        }
    }
    let mut scored: Vec<(f32, usize, K, DocSummary)> = acc.into_values().collect();
    scored.sort_by(|a, b| {
        // NaN sorts lowest: map it below every finite score.
        let (x, y) = (nan_low(a.0), nan_low(b.0));
        y.total_cmp(&x).then(a.1.cmp(&b.1))
    });
    scored
        .into_iter()
        .take(limit)
        .map(|(score, _, key, mut doc)| {
            doc.score = Some(score);
            (key, doc)
        })
        .collect()
}

/// How much each of the two searches counts in [`one_list`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LaneWeights {
    pub meaning: f32,
    pub words: f32,
}

impl LaneWeights {
    /// For a question or a sentence: meaning counts three times as much as
    /// words. The two add up to 2, as with [`rrf_fuse`], so `graph_boost` keeps
    /// its size.
    pub const MEANING_FIRST: Self = Self {
        meaning: 1.5,
        words: 0.5,
    };
    /// For a few words, or a sentence with an identifier in it: meaning knows
    /// nothing of a name, an error or an identifier. With
    /// [`Self::MEANING_FIRST`] the one document that has the word stands behind
    /// a hundred that are somehow near. At equal scores the words win here, so
    /// that document is the first and not the second.
    pub const EVEN: Self = Self {
        meaning: 1.0,
        words: 1.0,
    };
    pub const MEANING_ONLY: Self = Self {
        meaning: 1.0,
        words: 0.0,
    };
    pub const WORDS_ONLY: Self = Self {
        meaning: 0.0,
        words: 1.0,
    };

    /// The weights of a search that uses both.
    pub fn for_search(query: &str) -> Self {
        if query.split_whitespace().count() <= FEW_WORDS || names_an_identifier(query) {
            Self::EVEN
        } else {
            Self::MEANING_FIRST
        }
    }
}

/// Up to this many words are a lookup rather than a question.
const FEW_WORDS: usize = 3;

/// Whether a word of the search is written like an identifier: `retry_limit`,
/// `ERR42`, `parseQuery`. A quantity (`64gb`), a brand (`GitHub`, `iPhone`) and
/// a number are not: a question may well be about those.
fn names_an_identifier(query: &str) -> bool {
    query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|word| {
            let word = word.trim_matches('_');
            let long = word.chars().count();
            let pair = |of: fn(char) -> bool, then: fn(char) -> bool| {
                let mut pairs = word.chars().zip(word.chars().skip(1));
                pairs.any(|(a, b)| of(a) && then(b))
            };
            let hump = pair(char::is_lowercase, char::is_uppercase);
            word.contains('_')
                || (long > 3 && pair(char::is_alphabetic, char::is_numeric))
                || (long > 6 && hump && word.starts_with(char::is_lowercase))
        })
}

/// What the two searches found in one corpus, filters already applied.
#[derive(Debug, Clone)]
pub struct CorpusLanes<K> {
    pub kb: K,
    /// The hits by meaning, `score` = similarity (higher is nearer).
    pub meaning: Vec<DocSummary>,
    /// The hits by words, `score` = BM25.
    pub words: Vec<DocSummary>,
    /// How many documents the corpus has ([`one_list`] weighs `words` by it).
    /// 0 when there is no other corpus to compare with.
    pub docs: u64,
    /// Similarities can be compared between corpora that say the same here: one
    /// model, and one way to cut a document. `None` when the search by meaning
    /// did not run or this corpus has no vectors yet.
    pub space: Option<(String, bool)>,
    /// Added to the score of a document at the end ([`graph_bonuses`]).
    pub bonus: HashMap<String, f32>,
}

/// One row of [`one_list`]. The ranks are the places (from 0) in the two lists
/// the score was made of.
#[derive(Debug, Clone)]
pub struct Listed<K> {
    pub kb: K,
    pub doc: DocSummary,
    pub meaning_rank: Option<u32>,
    pub words_rank: Option<u32>,
}

/// The hits of all corpora as if they were one corpus, best first.
///
/// All hits by words go into one list by score, all hits by meaning into one by
/// similarity, and the two are joined once: `weight / (RRF_K + place)`, summed.
/// So the best hit of a corpus that has nothing to say does not stand beside
/// the best hit of the corpus that has the answer.
///
/// * **Small corpora**: BM25 calls a word rare by the number of documents of its
///   own corpus. A word that one document has is worth 7 in a corpus of 2,000
///   and 1.4 in one of 5, so a small corpus stood behind every large one
///   ([`across_corpora`]).
/// * **More than one space** (models are mixed): similarities do not compare,
///   so each space has a list of its own. Its hits are spread over the places of
///   all `N` hits by meaning: of `n` hits the r-th (from 0) stands at
///   `(r + 1) * (N + 1) / (n + 1) - 1`, where it would be on average if every
///   space were equally good. So a few notes on another model do not lead
///   every answer.
/// * **A corpus without a space**: its hits by words stand for the missing half
///   too, or they would all come after those of the corpora with vectors.
/// * `title_of` is the text of the search when titles count ([`title_words`]).
///   Without any space the answer is that of a search by words: no title boost.
///
/// A document is `(kb, id)`: ids are not unique across corpora. `kb` must be
/// different in each element. Ties: the list that weighs more first (with
/// [`LaneWeights::EVEN`] the words), then the order of `corpora`, then the order
/// within a corpus. Equal input gives equal output.
pub fn one_list<K: Clone>(
    corpora: Vec<CorpusLanes<K>>,
    weights: LaneWeights,
    title_of: Option<&str>,
) -> Vec<Listed<K>> {
    struct Row {
        corpus: usize,
        doc: DocSummary,
        score: f32,
        meaning_rank: Option<u32>,
        words_rank: Option<u32>,
    }
    fn best_first(hits: &mut [(usize, DocSummary)]) {
        // Stable, so equal scores keep the order they came in.
        let score = |d: &DocSummary| nan_low(d.score.unwrap_or(f32::NAN));
        hits.sort_by(|(_, a), (_, b)| score(b).total_cmp(&score(a)));
    }

    let mut words: Vec<(usize, DocSummary)> = Vec::new();
    let mut spaces: BTreeMap<(String, bool), Vec<(usize, DocSummary)>> = BTreeMap::new();
    let mut kbs = Vec::with_capacity(corpora.len());
    for (at, corpus) in corpora.into_iter().enumerate() {
        let hits = corpus.words.into_iter().enumerate();
        words.extend(hits.map(|(place, mut d)| {
            d.score = d.score.map(|s| across_corpora(s, corpus.docs, place));
            (at, d)
        }));
        let blind = corpus.space.is_none();
        if let Some(space) = corpus.space {
            let list = spaces.entry(space).or_default();
            list.extend(corpus.meaning.into_iter().map(|d| (at, d)));
        }
        kbs.push((corpus.kb, blind, corpus.bonus));
    }
    best_first(&mut words);
    let any_meaning = !spaces.is_empty();
    let all: usize = spaces.values().map(Vec::len).sum();

    let mut rows: Vec<Row> = Vec::new();
    let mut at_row: HashMap<(usize, String), usize> = HashMap::new();
    for mut list in spaces.into_values() {
        best_first(&mut list);
        // Exactly 1 with a single space.
        let spread = (all + 1) as f32 / (list.len() + 1) as f32;
        for (rank, (corpus, doc)) in list.into_iter().enumerate() {
            let place = (rank + 1) as f32 * spread - 1.0;
            at_row.insert((corpus, doc.id.clone()), rows.len());
            rows.push(Row {
                corpus,
                doc,
                score: weights.meaning / (RRF_K + place),
                meaning_rank: Some(rank as u32),
                words_rank: None,
            });
        }
    }
    for (rank, (corpus, doc)) in words.into_iter().enumerate() {
        let weight = if kbs[corpus].1 {
            weights.words + weights.meaning
        } else {
            weights.words
        };
        let score = weight / (RRF_K + rank as f32);
        match at_row.get(&(corpus, doc.id.clone())) {
            Some(&row) => {
                rows[row].score += score;
                rows[row].words_rank = Some(rank as u32);
            }
            None => rows.push(Row {
                corpus,
                doc,
                score,
                meaning_rank: None,
                words_rank: Some(rank as u32),
            }),
        }
    }

    let titles = match title_of {
        Some(q) if any_meaning => title_words(q),
        _ => Vec::new(),
    };
    for row in &mut rows {
        if !titles.is_empty() {
            let title = row.doc.title.to_lowercase();
            if titles.iter().any(|w| title.contains(w.as_str())) {
                row.score *= 1.0 + TITLE_BOOST;
            }
        }
        if let Some(bonus) = kbs[row.corpus].2.get(&row.doc.id) {
            row.score += bonus;
        }
    }
    let words_win = weights.words >= weights.meaning;
    // `rows` holds the hits by meaning first, so without this they win a tie.
    let by_words = |row: &Row| row.words_rank.filter(|_| words_win).unwrap_or(u32::MAX);
    rows.sort_by(|a, b| {
        let by_score = nan_low(b.score).total_cmp(&nan_low(a.score));
        by_score.then_with(|| by_words(a).cmp(&by_words(b)))
    });
    rows.into_iter()
        .map(|mut row| {
            row.doc.score = Some(row.score);
            Listed {
                kb: kbs[row.corpus].0.clone(),
                doc: row.doc,
                meaning_rank: row.meaning_rank,
                words_rank: row.words_rank,
            }
        })
        .collect()
}

/// The BM25 `score` of the hit at `place` (from 0) in a corpus of `docs`
/// documents, for a list with the hits of other corpora.
///
/// The most a word can weigh in a corpus is its IDF when one document has it.
/// Dividing by all of that would be too much: a word that is common everywhere
/// weighs the same in every corpus. How common a word is in all of them nobody
/// counts, so the root of it is the middle. For the same reason each further hit
/// of one corpus counts a little less: if its scores are too high, they are so
/// for all its hits. The order within a corpus stays. In a very small corpus
/// every word is rare, so below five documents the size does not matter.
fn across_corpora(score: f32, docs: u64, place: usize) -> f32 {
    let docs = docs.max(5) as f32;
    let most = (1.0 + (docs - 0.5) / 1.5).ln();
    score / most.sqrt() / (1.0 + place as f32 / 5.0)
}

/// Words that say nothing about a document: a sentence typed as a question is
/// full of them, and nearly every text has them. The index's analyzer drops the
/// commonest English ones by itself, so they are not here but in
/// [`SMALL_WORDS`].
pub const COMMON_WORDS: &str = "\
    a ad agli ai al all alla alle allo anche ancora c che chi ci col come con cosa così cui d da \
    dagli dai dal dall dalla dalle dallo degli dei del dell della delle dello di dove e è ed era \
    erano essere fra gli ha hai hanno ho i il in io l la le lei li lo loro lui ma mi mio mia ne \
    negli nei nel nell nella nelle nello noi non o ogni oppure per perché perciò più poi può qual \
    quale quali quando quanto quella quelle quelli quello questa queste questi questo qui se sei \
    si sia siamo sono sta su sua sue sugli sui sul sull sulla sulle sullo suo suoi tra tu tua tuo \
    tutti tutto un una uno v vi voi \
    about am any been being can could did do does each from had has have he her his how i its may \
    me my our she should so some than them those us we were what when where which while who whom \
    whose why would you your m re s t ve ll";

/// More words that a title must not be lifted for: those the analyzer drops,
/// and small ones that are part of a sentence rather than its subject.
const SMALL_WORDS: &str = "\
    into such that their then there these they this will with \
    about after again also before here just like more most much need only other over same \
    very want \
    ancora cosa dopo essere fare fatto molto nostra nostre nostri nostro prima quindi senza solo";

/// The words of a search that lift a title they stand in: longer than three
/// letters and not a common one. "per", "che" or "the" stand in half of all
/// titles, and lifted them all.
pub fn title_words(query: &str) -> Vec<String> {
    fn common(word: &str) -> bool {
        let mut all = [COMMON_WORDS, SMALL_WORDS]
            .into_iter()
            .flat_map(str::split_whitespace);
        all.any(|c| c == word)
    }
    query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 3)
        .map(str::to_lowercase)
        .filter(|w| !common(w))
        .collect()
}

fn nan_low(x: f32) -> f32 {
    if x.is_nan() {
        f32::NEG_INFINITY
    } else {
        x
    }
}

/// Default title-match boost. A flat BM25 over `[title, body, headings,
/// code, prompt]` weights a title hit no higher than a body hit, but a
/// query term appearing in the *title* is a strong relevance signal.
/// This lifts such hits after fusion. Tunable; `0.0` disables.
pub const TITLE_BOOST: f32 = 0.5;

/// Boost fused hits whose title matches a query term, then re-sort.
///
/// A hit whose lowercased `title` contains any query token of length ≥ 3
/// has its [`DocSummary::score`] multiplied by `1.0 + factor`. Pure and
/// deterministic; the re-sort is stable, so equal-scored hits keep their
/// fused order. Applied to the full candidate pool *before* the route
/// truncates to `limit`, so a title match buried just past `limit` can
/// still be lifted into the returned page.
pub fn apply_title_boost(hits: &mut [DocSummary], query: &str, factor: f32) {
    if factor == 0.0 {
        return;
    }
    let terms: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() >= 3)
        .map(|t| t.to_ascii_lowercase())
        .collect();
    if terms.is_empty() {
        return;
    }
    for h in hits.iter_mut() {
        // Substring (not word-boundary) match — deliberate: it catches
        // morphological variants (query "embedding" → title "Embeddings")
        // that lift relevance here. A word-boundary variant bench-measured
        // WORSE on kb-docs (base/large −0.10 R@1, 2026-06-06) because it
        // misses those. Revisit only if a larger corpus shows over-boosting
        // from incidental substrings (re-bench before changing).
        let title = h.title.to_ascii_lowercase();
        if terms.iter().any(|t| title.contains(t.as_str())) {
            if let Some(s) = h.score.as_mut() {
                *s *= 1.0 + factor;
            }
        }
    }
    // Stable sort by score desc — preserves the fused tie-break order for
    // hits that end up equal.
    hits.sort_by(|a, b| {
        b.score
            .unwrap_or(0.0)
            .partial_cmp(&a.score.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

/// GS-track — graph-degree ranking signal (opt-in via `[kb.*] graph_boost`).
///
/// In-degree (backlinks) is the endorsement axis of the edge graph: being
/// *linked to* is a curation signal the corpus already computes
/// (`Storage::edge_counts`, the same map behind the gallery's
/// backlinks/outlinks chips). Out-degree is deliberately ignored — an index
/// note that links everything must not rank itself up by fan-out.
///
/// The boost is **additive and scaled to the RRF regime**: the most-linked
/// artifact in the corpus gains `weight / RRF_K` (i.e. `weight` extra
/// top-rank arm contributions); everything else scales by
/// `sqrt(in) / sqrt(in_max)` for diminishing returns. `sqrt` and not `ln`
/// on purpose: IEEE-754 sqrt is correctly-rounded (bit-identical across
/// platforms, the atlas-determinism op set — kb-core invariant #3), while
/// `ln` is libm-implementation-defined and can flip equal-score ties
/// across glibc/musl.
///
/// Pure and deterministic; the re-sort is stable (equal scores keep their
/// fused order), mirroring [`apply_title_boost`]. Applied to the full
/// candidate pool before truncation, so a well-linked hit just past
/// `limit` can still surface. When the SQ4 reranker is enabled it
/// overwrites scores afterwards — the boost then only shapes which
/// candidates enter the rerank window.
pub fn apply_graph_boost(
    hits: &mut [DocSummary],
    degrees: &std::collections::HashMap<String, (u32, u32)>,
    weight: f32,
) {
    let bonuses = graph_bonuses(hits.iter().map(|h| h.id.as_str()), degrees, weight);
    if bonuses.is_empty() {
        return;
    }
    for h in hits.iter_mut() {
        if let (Some(s), Some(bonus)) = (h.score.as_mut(), bonuses.get(&h.id)) {
            *s += bonus;
        }
    }
    // Stable sort by score desc — same discipline as `apply_title_boost`:
    // equal-scored hits keep the deterministic fused order.
    hits.sort_by(|a, b| {
        b.score
            .unwrap_or(0.0)
            .partial_cmp(&a.score.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

/// What [`apply_graph_boost`] adds to each of `ids`; a document nothing links
/// to is not in the answer.
pub fn graph_bonuses<'a>(
    ids: impl IntoIterator<Item = &'a str>,
    degrees: &HashMap<String, (u32, u32)>,
    weight: f32,
) -> HashMap<String, f32> {
    let mut bonuses = HashMap::new();
    if weight == 0.0 {
        return bonuses;
    }
    // Corpus-wide max in-degree (the map covers the whole kb) keeps the
    // normalisation independent of the query's candidate pool.
    let in_max = degrees.values().map(|&(_, inb)| inb).max().unwrap_or(0);
    if in_max == 0 {
        return bonuses;
    }
    let denom = (in_max as f32).sqrt();
    for id in ids {
        let inb = degrees.get(id).map(|&(_, i)| i).unwrap_or(0);
        if inb > 0 {
            let bonus = weight * (1.0 / RRF_K) * ((inb as f32).sqrt() / denom);
            bonuses.insert(id.to_string(), bonus);
        }
    }
    bonuses
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(id: &str) -> DocSummary {
        DocSummary {
            id: id.to_string(),
            ..Default::default()
        }
    }

    fn doc_titled(id: &str, title: &str) -> DocSummary {
        DocSummary {
            id: id.to_string(),
            title: title.to_string(),
            ..Default::default()
        }
    }

    fn ids(hits: &[DocSummary]) -> Vec<&str> {
        hits.iter().map(|h| h.id.as_str()).collect()
    }

    #[test]
    fn single_arm_preserves_order() {
        let arm = vec![doc("a"), doc("b"), doc("c")];
        let out = rrf_fuse(vec![arm], RRF_K, 10);
        assert_eq!(ids(&out), vec!["a", "b", "c"]);
    }

    #[test]
    fn doc_in_both_arms_outranks_doc_in_one() {
        // `b` is rank 1 in both arms; `a` is rank 0 in only the first.
        // a: 1/60 = 0.01667. b: 1/61 + 1/61 = 0.03279. b wins.
        let v = vec![doc("a"), doc("b")];
        let f = vec![doc("x"), doc("b")];
        let out = rrf_fuse(vec![v, f], RRF_K, 10);
        assert_eq!(out[0].id, "b", "doc in both arms should rank first");
    }

    #[test]
    fn fused_score_is_set_on_hits() {
        let out = rrf_fuse(vec![vec![doc("a")]], RRF_K, 10);
        assert!((out[0].score.unwrap() - 1.0 / 60.0).abs() < 1e-6);
    }

    #[test]
    fn tie_breaks_by_first_appearance_across_arms_vector_first() {
        // `a` (vector rank 0) and `b` (fts rank 0) both score 1/60.
        // lance concatenates [vector, fts] and keeps first occurrence,
        // so the vector-arm hit wins the tie.
        let vector = vec![doc("a")];
        let fts = vec![doc("b")];
        let out = rrf_fuse(vec![vector, fts], RRF_K, 10);
        assert_eq!(ids(&out), vec!["a", "b"], "vector arm wins equal-score tie");
    }

    #[test]
    fn dedup_keeps_one_row_per_id() {
        let v = vec![doc("a"), doc("b")];
        let f = vec![doc("a"), doc("b")];
        let out = rrf_fuse(vec![v, f], RRF_K, 10);
        assert_eq!(out.len(), 2, "ids must be deduplicated across arms");
    }

    #[test]
    fn limit_truncates_after_fusion() {
        let arm = vec![doc("a"), doc("b"), doc("c"), doc("d")];
        let out = rrf_fuse(vec![arm], RRF_K, 2);
        assert_eq!(ids(&out), vec!["a", "b"]);
    }

    #[test]
    fn empty_arms_yield_empty() {
        let out = rrf_fuse(vec![], RRF_K, 10);
        assert!(out.is_empty());
        let out = rrf_fuse(vec![vec![], vec![]], RRF_K, 10);
        assert!(out.is_empty());
    }

    #[test]
    fn over_fetch_surfaces_a_doc_lance_would_have_dropped() {
        // Simulates the over-fetch win: with a final limit of 1, lance
        // would fetch only the rank-0 of each arm (`a` from vector, `x`
        // from fts) and never see `b`. With a pool of 3, `b` appears at
        // rank 1 in BOTH arms and its summed score beats the singletons.
        // a: 1/60=.01667  x: 1/60=.01667  b: 1/61+1/61=.03279
        let vector = vec![doc("a"), doc("b"), doc("c")];
        let fts = vec![doc("x"), doc("b"), doc("y")];
        let out = rrf_fuse(vec![vector, fts], RRF_K, 1);
        assert_eq!(out[0].id, "b", "doc strong in both arms should win");
    }

    // ---- rrf_fuse_keyed — federated cross-corpus dedup -----------------

    #[test]
    fn keyed_fuse_matches_plain_fuse_when_every_arm_shares_one_key() {
        // Golden — with a single key for every arm, rrf_fuse_keyed must
        // reproduce plain rrf_fuse's ranking + score byte-for-byte (it's
        // strictly the same accumulator, just with an always-equal extra
        // key component).
        let v = vec![doc("a"), doc("b")];
        let f = vec![doc("x"), doc("b")];
        let plain = rrf_fuse(vec![v.clone(), f.clone()], RRF_K, 10);
        let keyed = rrf_fuse_keyed(vec![("k", v), ("k", f)], RRF_K, 10);
        assert_eq!(
            keyed
                .iter()
                .map(|entry| entry.1.id.clone())
                .collect::<Vec<_>>(),
            plain.iter().map(|d| d.id.clone()).collect::<Vec<_>>(),
        );
        for (kentry, pd) in keyed.iter().zip(plain.iter()) {
            assert_eq!(kentry.0, "k");
            assert!((kentry.1.score.unwrap() - pd.score.unwrap()).abs() < 1e-6);
        }
    }

    #[test]
    fn keyed_fuse_keeps_same_id_distinct_across_different_keys() {
        // The federated-search bug this exists to fix: two corpora ("alpha",
        // "beta") each contributing a rank-0 hit with the SAME `doc.id`
        // (a path-hash collision — invariant DCB/host-grammar-v2) must
        // surface as TWO rows, each keeping its own arm's full score —
        // never merged into one, never one silently dropped.
        let alpha = vec![doc("0eb547304658")];
        let beta = vec![doc("0eb547304658")];
        let out = rrf_fuse_keyed(vec![("alpha", alpha), ("beta", beta)], RRF_K, 10);
        assert_eq!(out.len(), 2, "both corpora's hits must survive: {out:?}");
        let keys: Vec<&str> = out.iter().map(|entry| entry.0).collect();
        assert_eq!(keys, vec!["alpha", "beta"], "submission-order tie-break");
        for entry in &out {
            assert_eq!(entry.1.id, "0eb547304658");
            assert!(
                (entry.1.score.unwrap() - 1.0 / RRF_K).abs() < 1e-6,
                "each keeps its own rank-0 score, not a merged sum"
            );
        }
    }

    #[test]
    fn keyed_fuse_still_merges_same_key_arms() {
        // Two arms sharing a key (e.g. a corpus's own bm25 + vector arms)
        // merge exactly like plain rrf_fuse's within-corpus behaviour.
        let vector = vec![doc("a"), doc("b")];
        let bm25 = vec![doc("x"), doc("b")];
        let out = rrf_fuse_keyed(vec![("alpha", vector), ("alpha", bm25)], RRF_K, 10);
        let b_score = out
            .iter()
            .find(|entry| entry.0 == "alpha" && entry.1.id == "b")
            .map(|entry| entry.1.score.unwrap())
            .expect("b present");
        assert!(
            (b_score - (1.0 / 61.0 + 1.0 / 61.0)).abs() < 1e-6,
            "same-key arms must sum contributions like rrf_fuse"
        );
    }

    #[test]
    fn keyed_fuse_limit_and_empty() {
        let out = rrf_fuse_keyed::<&str>(vec![], RRF_K, 10);
        assert!(out.is_empty());
        let arm = vec![doc("a"), doc("b"), doc("c")];
        let out = rrf_fuse_keyed(vec![("k", arm)], RRF_K, 2);
        assert_eq!(out.len(), 2);
    }

    // ---- RANK1 — rrf_fuse_keyed_scored ---------------------------------

    fn scored(id: &str, s: Option<f32>) -> DocSummary {
        DocSummary {
            id: id.to_string(),
            score: s,
            ..Default::default()
        }
    }

    fn keyed_ids(out: &[(&str, DocSummary)]) -> Vec<String> {
        out.iter().map(|(k, d)| format!("{k}:{}", d.id)).collect()
    }

    #[test]
    fn scored_fuse_weight_zero_is_byte_identical_to_rrf_fuse_keyed() {
        let mk = || {
            vec![
                ("a", vec![scored("x", Some(3.0)), scored("y", Some(1.0))]),
                ("b", vec![scored("z", Some(9.0)), scored("x", None)]),
                ("a", vec![scored("y", Some(2.0))]),
            ]
        };
        let plain = rrf_fuse_keyed(mk(), RRF_K, 10);
        let zero = rrf_fuse_keyed_scored(mk(), RRF_K, 10, 0.0);
        assert_eq!(plain.len(), zero.len());
        for (p, z) in plain.iter().zip(zero.iter()) {
            assert_eq!(p.0, z.0);
            assert_eq!(p.1.id, z.1.id);
            assert_eq!(p.1.score.unwrap().to_bits(), z.1.score.unwrap().to_bits());
        }
    }

    #[test]
    fn scored_fuse_breaks_rank0_ties_by_raw_score() {
        let out = rrf_fuse_keyed_scored(
            vec![
                ("a", vec![scored("p", Some(3.0))]),
                ("b", vec![scored("q", Some(9.0))]),
            ],
            RRF_K,
            10,
            FED_SCORE_WEIGHT,
        );
        assert_eq!(keyed_ids(&out), vec!["b:q", "a:p"]);
    }

    #[test]
    fn scored_fuse_preserves_within_arm_order() {
        // Non-monotone raw scores inside arm "a": rank 1 scores higher than
        // rank 0. The clamp keeps rank 0 ahead.
        let out = rrf_fuse_keyed_scored(
            vec![
                (
                    "a",
                    vec![
                        scored("a0", Some(1.0)),
                        scored("a1", Some(10.0)),
                        scored("a2", Some(5.0)),
                    ],
                ),
                ("b", vec![scored("b0", Some(10.0))]),
            ],
            RRF_K,
            10,
            FED_SCORE_WEIGHT,
        );
        let a: Vec<&str> = out
            .iter()
            .filter(|(k, _)| *k == "a")
            .map(|(_, d)| d.id.as_str())
            .collect();
        assert_eq!(a, vec!["a0", "a1", "a2"]);
    }

    #[test]
    fn scored_fuse_missing_nan_negative_scores_are_neutral() {
        let mk = |sa, sb| vec![("a", vec![scored("p", sa)]), ("b", vec![scored("q", sb)])];
        // Both unusable: no m, so identical to rank-only (alpha first).
        for bad in [None, Some(f32::NAN), Some(-4.0)] {
            let out = rrf_fuse_keyed_scored(mk(bad, bad), RRF_K, 10, FED_SCORE_WEIGHT);
            assert_eq!(keyed_ids(&out), vec!["a:p", "b:q"]);
            assert!((out[0].1.score.unwrap() - 1.0 / RRF_K).abs() < 1e-9);
        }
        // One usable: the unusable one gets rel 0 and loses the tie.
        for bad in [None, Some(f32::NAN), Some(-4.0)] {
            let out = rrf_fuse_keyed_scored(mk(bad, Some(2.0)), RRF_K, 10, FED_SCORE_WEIGHT);
            assert_eq!(keyed_ids(&out), vec!["b:q", "a:p"]);
        }
        // Single non-empty arm: unmodulated, scores are plain RRF.
        let out = rrf_fuse_keyed_scored(
            vec![
                ("a", vec![scored("p", Some(5.0)), scored("r", Some(1.0))]),
                ("b", vec![]),
            ],
            RRF_K,
            10,
            FED_SCORE_WEIGHT,
        );
        assert_eq!(keyed_ids(&out), vec!["a:p", "a:r"]);
        assert_eq!(
            out[0].1.score.unwrap().to_bits(),
            (1.0f32 / RRF_K).to_bits()
        );
    }

    #[test]
    fn scored_fuse_bounded_influence() {
        // Corpus "b" has a rel=0 rank-0 hit; corpus "a" is the leader with
        // 30 strong hits. b's rank-0 must still beat a's rank-25.
        let a_arm: Vec<DocSummary> = (0..30)
            .map(|i| scored(&format!("a{i}"), Some(10.0)))
            .collect();
        let b_arm = vec![scored("b0", Some(0.0))];
        let out = rrf_fuse_keyed_scored(
            vec![("a", a_arm), ("b", b_arm)],
            RRF_K,
            100,
            FED_SCORE_WEIGHT,
        );
        let pos = |k: &str, id: &str| {
            out.iter()
                .position(|(kk, d)| *kk == k && d.id == id)
                .unwrap()
        };
        assert!(pos("b", "b0") < pos("a", "a25"));
    }

    #[test]
    fn scored_fuse_equal_scores_tie_by_arm_order() {
        let mk = || {
            vec![
                ("a", vec![scored("p", Some(4.0))]),
                ("b", vec![scored("q", Some(4.0))]),
                ("c", vec![scored("r", Some(4.0))]),
            ]
        };
        let first = keyed_ids(&rrf_fuse_keyed_scored(mk(), RRF_K, 10, FED_SCORE_WEIGHT));
        assert_eq!(first, vec!["a:p", "b:q", "c:r"]);
        for _ in 0..100 {
            let again = keyed_ids(&rrf_fuse_keyed_scored(mk(), RRF_K, 10, FED_SCORE_WEIGHT));
            assert_eq!(again, first);
        }
    }

    #[test]
    fn scored_fuse_keeps_same_id_distinct_across_keys() {
        let out = rrf_fuse_keyed_scored(
            vec![
                ("alpha", vec![scored("same", Some(2.0))]),
                ("beta", vec![scored("same", Some(8.0))]),
            ],
            RRF_K,
            10,
            FED_SCORE_WEIGHT,
        );
        assert_eq!(keyed_ids(&out), vec!["beta:same", "alpha:same"]);
    }

    // ---- ONERANK — one_list --------------------------------------------

    fn space() -> Option<(String, bool)> {
        Some(("large".to_string(), false))
    }

    fn lanes<'a>(
        kb: &'a str,
        space: Option<(String, bool)>,
        meaning: &[(&str, f32)],
        words: &[(&str, f32)],
    ) -> CorpusLanes<&'a str> {
        let docs = |hits: &[(&str, f32)]| {
            let hits = hits.iter().map(|(id, s)| scored(id, Some(*s)));
            hits.collect::<Vec<_>>()
        };
        CorpusLanes {
            kb,
            meaning: docs(meaning),
            words: docs(words),
            docs: 0,
            space,
            bonus: HashMap::new(),
        }
    }

    fn listed(corpora: Vec<CorpusLanes<&str>>, weights: LaneWeights) -> Vec<String> {
        let out = one_list(corpora, weights, None);
        out.iter()
            .map(|l| format!("{}:{}", l.kb, l.doc.id))
            .collect()
    }

    #[test]
    fn one_list_puts_the_second_of_a_good_corpus_before_the_first_of_a_poor_one() {
        // The order of "per-corpus" gives every first hit nearly the same
        // place, so `a:poor` would stand before `b:second`.
        let corpora = || {
            vec![
                lanes("a", space(), &[("poor", 0.40)], &[("poor", 1.0)]),
                lanes(
                    "b",
                    space(),
                    &[("first", 0.70), ("second", 0.69), ("third", 0.68)],
                    &[("first", 9.0), ("second", 8.0), ("third", 7.0)],
                ),
            ]
        };
        let want = ["b:first", "b:second", "b:third", "a:poor"];
        for weights in [
            LaneWeights::MEANING_FIRST,
            LaneWeights::MEANING_ONLY,
            LaneWeights::WORDS_ONLY,
        ] {
            assert_eq!(listed(corpora(), weights), want, "{weights:?}");
        }
    }

    #[test]
    fn one_list_counts_meaning_three_times() {
        assert_eq!(
            LaneWeights::MEANING_FIRST.meaning,
            3.0 * LaneWeights::MEANING_FIRST.words
        );
        // First by words and fifth by meaning, against second by both.
        let meaning = [
            ("m", 0.9),
            ("both", 0.8),
            ("x", 0.7),
            ("y", 0.6),
            ("w", 0.5),
        ];
        let words = [("w", 9.0), ("both", 8.0)];
        let one = vec![lanes("a", space(), &meaning, &words)];
        let out = one_list(one, LaneWeights::MEANING_FIRST, None);
        let ids: Vec<&str> = out.iter().map(|l| l.doc.id.as_str()).collect();
        assert_eq!(ids, ["both", "w", "m", "x", "y"]);
        let both = 1.5 / 61.0 + 0.5 / 61.0;
        assert!((out[0].doc.score.unwrap() - both).abs() < 1e-7);
        // Only by meaning is worth more than only by words, whatever the place.
        let one = vec![lanes("a", space(), &meaning[..1], &words[..1])];
        assert_eq!(listed(one, LaneWeights::MEANING_FIRST), ["a:m", "a:w"]);
    }

    #[test]
    fn a_word_that_is_looked_up_is_found_before_what_is_only_near() {
        let near: Vec<(String, f32)> = (0..50)
            .map(|i| (format!("near{i:02}"), 0.9 - i as f32 / 100.0))
            .collect();
        let near: Vec<(&str, f32)> = near.iter().map(|(id, s)| (id.as_str(), *s)).collect();
        let place = |q: &str| {
            let one = vec![lanes("a", space(), &near, &[("exact", 9.0)])];
            let order = listed(one, LaneWeights::for_search(q));
            order.iter().position(|id| id == "a:exact").unwrap()
        };
        // First, not second behind the nearest: both are the best of a list.
        assert_eq!(place("ERR_42_LOCK"), 0);
        assert_eq!(place(" retry  ERR_42_LOCK loop "), 0);
        assert_eq!(place("why does ERR_42_LOCK come back after a restart"), 0);
        assert_eq!(place("what happens when a lock is held"), 50);
    }

    #[test]
    fn a_sentence_with_an_identifier_in_it_is_a_lookup_too() {
        for q in [
            "why is retry_limit ignored after a restart",
            "what does ERR42 mean in the log",
            "where do we call parseQuery() from the page",
            "come si usa `fanout_cap` nel file",
        ] {
            assert_eq!(LaneWeights::for_search(q), LaneWeights::EVEN, "{q}");
        }
        for q in [
            "which server has 64gb of memory and costs little",
            "how do I sign in to GitHub from an iPhone",
            "what changed between 2025 and 2026 in the plan",
            "how does a __quiet__ week look for us",
        ] {
            assert_eq!(
                LaneWeights::for_search(q),
                LaneWeights::MEANING_FIRST,
                "{q}"
            );
        }
    }

    #[test]
    fn a_large_corpus_does_not_hide_a_small_one() {
        // One document of each has the rare word. BM25 gives it 7.2 in 2,000
        // documents and 2.6 in 20 when the text says it as often; the small
        // corpus says it more often.
        let corpora = |of_small| {
            let mut large = lanes("large", None, &[], &[("l", 7.2), ("m", 5.0)]);
            large.docs = 2_000;
            let mut small = lanes("small", None, &[], &[("s", 4.6)]);
            small.docs = of_small;
            vec![large, small]
        };
        let order = |of_small| listed(corpora(of_small), LaneWeights::WORDS_ONLY);
        assert_eq!(order(20), ["small:s", "large:l", "large:m"]);
        // Between corpora of one size the higher score is first, but a second
        // hit must be clearly better than the first of another corpus.
        assert_eq!(order(2_000), ["large:l", "small:s", "large:m"]);
        // One or two documents make no word rare.
        assert_eq!(across_corpora(1.0, 1, 0), across_corpora(1.0, 5, 0));
    }

    #[test]
    fn one_list_says_the_places_the_score_was_made_of() {
        let corpora = vec![
            lanes("a", space(), &[("p", 0.5)], &[("p", 9.0)]),
            lanes("b", space(), &[("q", 0.9)], &[("r", 3.0)]),
        ];
        let out = one_list(corpora, LaneWeights::MEANING_FIRST, None);
        let of = |id: &str| {
            let l = out.iter().find(|l| l.doc.id == id).unwrap();
            (l.meaning_rank, l.words_rank)
        };
        assert_eq!(of("p"), (Some(1), Some(0)));
        assert_eq!(of("q"), (Some(0), None));
        assert_eq!(of("r"), (None, Some(1)));
    }

    #[test]
    fn one_list_keeps_the_same_id_of_two_corpora_apart() {
        let corpora = vec![
            lanes("a", space(), &[("same", 0.9)], &[]),
            lanes("b", space(), &[], &[("same", 5.0)]),
        ];
        assert_eq!(
            listed(corpora, LaneWeights::MEANING_FIRST),
            ["a:same", "b:same"]
        );
    }

    #[test]
    fn one_list_never_compares_the_similarities_of_two_models() {
        // Every similarity of `small` is higher; it means nothing beside those
        // of `large`. One hit among five stands in the middle, at place 2.
        let small = Some(("small".to_string(), false));
        let large = [("l0", 0.5), ("l1", 0.4), ("l2", 0.3), ("l3", 0.2)];
        let corpora = vec![
            lanes("notes", small, &[("n", 0.99)], &[]),
            lanes("docs", space(), &large, &[]),
        ];
        let out = one_list(corpora, LaneWeights::MEANING_FIRST, None);
        let ids: Vec<&str> = out.iter().map(|l| l.doc.id.as_str()).collect();
        assert_eq!(ids, ["l0", "l1", "n", "l2", "l3"]);
        assert!((out[2].doc.score.unwrap() - 1.5 / 62.0).abs() < 1e-7);
        // The same model over passages is another space too.
        let passages = Some(("large".to_string(), true));
        let corpora = vec![
            lanes("a", space(), &[("p", 0.5), ("q", 0.4)], &[]),
            lanes("b", passages, &[("r", 0.9)], &[]),
        ];
        assert_eq!(
            listed(corpora, LaneWeights::MEANING_FIRST),
            ["a:p", "b:r", "a:q"]
        );
    }

    #[test]
    fn one_list_does_not_bury_a_corpus_without_vectors() {
        let near = [("m0", 0.9), ("m1", 0.8), ("m2", 0.7)];
        let corpora = |space_of_b| {
            vec![
                lanes("a", space(), &near, &[("m2", 2.0)]),
                lanes("b", space_of_b, &[], &[("exact", 9.0)]),
            ]
        };
        assert_eq!(
            listed(corpora(None), LaneWeights::MEANING_FIRST)[0],
            "b:exact"
        );
        // With vectors, a hit that is not near in meaning comes last.
        let known = listed(corpora(space()), LaneWeights::MEANING_FIRST);
        assert_eq!(known.last().unwrap(), "b:exact");
    }

    #[test]
    fn one_list_without_any_vectors_is_the_search_by_words() {
        let corpora = || {
            vec![
                lanes("a", None, &[], &[("p", 2.0), ("q", 1.0)]),
                lanes("b", None, &[], &[("r", 3.0)]),
            ]
        };
        let want = ["b:r", "a:p", "a:q"];
        assert_eq!(listed(corpora(), LaneWeights::MEANING_FIRST), want);
        assert_eq!(listed(corpora(), LaneWeights::WORDS_ONLY), want);
        // Not even the title moves it: the words have weighed it already.
        let mut titled = corpora();
        titled[0].words[1].title = "Zephyrine".into();
        let out = one_list(titled, LaneWeights::MEANING_FIRST, Some("zephyrine"));
        assert_eq!(out[2].doc.id, "q");
    }

    #[test]
    fn one_list_breaks_ties_by_the_order_of_the_corpora() {
        let corpora = || {
            vec![
                lanes("a", space(), &[("p", 0.5)], &[]),
                lanes("b", space(), &[("q", 0.5)], &[]),
                lanes("c", space(), &[("r", f32::NAN)], &[]),
            ]
        };
        let first = listed(corpora(), LaneWeights::MEANING_FIRST);
        assert_eq!(first, ["a:p", "b:q", "c:r"]);
        for _ in 0..50 {
            assert_eq!(listed(corpora(), LaneWeights::MEANING_FIRST), first);
        }
        assert!(listed(Vec::new(), LaneWeights::MEANING_FIRST).is_empty());
    }

    #[test]
    fn one_list_lifts_a_title_and_a_linked_document() {
        let corpus = || {
            let mut c = lanes("a", space(), &[("p", 0.9), ("q", 0.8), ("r", 0.7)], &[]);
            c.meaning[0].title = "Notes for the garden".into();
            c.meaning[2].title = "Perché la CITTÀ cresce".into();
            c
        };
        let order = |c, q| {
            let out = one_list(vec![c], LaneWeights::MEANING_FIRST, q);
            out.into_iter().map(|l| l.doc.id).collect::<Vec<_>>()
        };
        assert_eq!(order(corpus(), None), ["p", "q", "r"]);
        assert_eq!(order(corpus(), Some("la città")), ["r", "p", "q"]);
        assert_eq!(order(corpus(), Some("the plan for this")), ["p", "q", "r"]);
        let mut linked = corpus();
        linked.bonus = graph_bonuses(["p", "q", "r"], &degrees(&[("q", 0, 4)]), 1.0);
        assert_eq!(linked.bonus.len(), 1);
        assert_eq!(order(linked, None), ["q", "p", "r"]);
    }

    #[test]
    fn small_words_lift_no_title() {
        let q = "Come faccio per avere the backup of dei documenti, e che cosa serve con SSE?";
        let words = title_words(q);
        for w in ["per", "the", "dei", "che", "cosa", "come", "con", "sse"] {
            assert!(!words.iter().any(|x| x == w), "{w}: {words:?}");
        }
        for w in ["backup", "documenti", "serve"] {
            assert!(words.iter().any(|x| x == w), "{w}: {words:?}");
        }
        assert!(title_words("what is this with that?").is_empty());
    }

    #[test]
    fn title_boost_lifts_a_title_match_over_a_higher_scored_non_match() {
        // `a` outscores `b` slightly before boosting; `b`'s title matches
        // the query and `a`'s does not, so the boost flips the order.
        let mut hits = vec![
            {
                let mut d = doc_titled("a", "unrelated heading");
                d.score = Some(0.020);
                d
            },
            {
                let mut d = doc_titled("b", "Server-Sent Events in axum");
                d.score = Some(0.018);
                d
            },
        ];
        apply_title_boost(&mut hits, "server-sent events streaming", TITLE_BOOST);
        assert_eq!(hits[0].id, "b", "title match should be lifted to the top");
        // b: 0.018 * 1.5 = 0.027 > a: 0.020 (unchanged).
        assert!((hits[0].score.unwrap() - 0.027).abs() < 1e-6);
        assert!((hits[1].score.unwrap() - 0.020).abs() < 1e-6);
    }

    #[test]
    fn title_boost_zero_factor_is_a_noop() {
        let mut hits = vec![{
            let mut d = doc_titled("a", "axum SSE");
            d.score = Some(0.02);
            d
        }];
        apply_title_boost(&mut hits, "axum", 0.0);
        assert!((hits[0].score.unwrap() - 0.02).abs() < 1e-9);
    }

    fn degrees(pairs: &[(&str, u32, u32)]) -> std::collections::HashMap<String, (u32, u32)> {
        pairs
            .iter()
            .map(|(id, o, i)| (id.to_string(), (*o, *i)))
            .collect()
    }

    #[test]
    fn graph_boost_lifts_a_linked_doc_over_a_slightly_higher_unlinked_one() {
        // `a` outscores `b` by less than the max boost; `b` is the
        // most-linked artifact (full weight/60), `a` has no backlinks.
        let mut hits = vec![
            {
                let mut d = doc("a");
                d.score = Some(0.0200);
                d
            },
            {
                let mut d = doc("b");
                d.score = Some(0.0180);
                d
            },
        ];
        let deg = degrees(&[("b", 0, 9)]);
        apply_graph_boost(&mut hits, &deg, 1.0);
        // b: 0.018 + 1.0/60 * sqrt(9)/sqrt(9) = 0.018 + 0.01667 = 0.03467 > a.
        assert_eq!(hits[0].id, "b");
        assert!((hits[0].score.unwrap() - (0.018 + 1.0 / 60.0)).abs() < 1e-6);
        assert!(
            (hits[1].score.unwrap() - 0.020).abs() < 1e-9,
            "unlinked hit unchanged"
        );
    }

    #[test]
    fn graph_boost_scales_by_sqrt_of_indegree_ignores_outdegree() {
        let mut hits = vec![
            {
                let mut d = doc("quarter");
                d.score = Some(0.010);
                d
            },
            {
                let mut d = doc("fanout");
                d.score = Some(0.010);
                d
            },
        ];
        // in_max = 16 (held by an id not even in the pool). `quarter` has
        // in=4 → sqrt(4)/sqrt(16) = 0.5 of the full boost. `fanout` has a
        // huge OUT-degree and zero in — no boost.
        let deg = degrees(&[("hub", 0, 16), ("quarter", 0, 4), ("fanout", 99, 0)]);
        apply_graph_boost(&mut hits, &deg, 1.0);
        let q = hits.iter().find(|h| h.id == "quarter").unwrap();
        let f = hits.iter().find(|h| h.id == "fanout").unwrap();
        assert!((q.score.unwrap() - (0.010 + 0.5 / 60.0)).abs() < 1e-6);
        assert!(
            (f.score.unwrap() - 0.010).abs() < 1e-9,
            "out-degree must not boost"
        );
    }

    #[test]
    fn graph_boost_zero_weight_or_empty_graph_is_a_noop() {
        let mk = || {
            vec![{
                let mut d = doc("a");
                d.score = Some(0.02);
                d
            }]
        };
        let mut hits = mk();
        apply_graph_boost(&mut hits, &degrees(&[("a", 0, 5)]), 0.0);
        assert!((hits[0].score.unwrap() - 0.02).abs() < 1e-9);
        let mut hits = mk();
        apply_graph_boost(&mut hits, &degrees(&[]), 1.0);
        assert!((hits[0].score.unwrap() - 0.02).abs() < 1e-9);
        // A graph with edges but zero in-degree anywhere (impossible in
        // practice — every edge has a dst — but the guard is cheap).
        let mut hits = mk();
        apply_graph_boost(&mut hits, &degrees(&[("x", 3, 0)]), 1.0);
        assert!((hits[0].score.unwrap() - 0.02).abs() < 1e-9);
    }

    #[test]
    fn graph_boost_equal_scores_keep_fused_order() {
        // Neither hit has backlinks ⇒ scores unchanged ⇒ the stable sort
        // must preserve the incoming (fused) order exactly.
        let mut hits = vec![
            {
                let mut d = doc("first");
                d.score = Some(0.02);
                d
            },
            {
                let mut d = doc("second");
                d.score = Some(0.02);
                d
            },
        ];
        apply_graph_boost(&mut hits, &degrees(&[("elsewhere", 0, 2)]), 1.0);
        assert_eq!(ids(&hits), vec!["first", "second"]);
    }

    #[test]
    fn title_boost_ignores_short_tokens() {
        // "kb" (len 2) must not boost — too common a token to discriminate.
        let mut hits = vec![{
            let mut d = doc_titled("a", "kb research");
            d.score = Some(0.02);
            d
        }];
        apply_title_boost(&mut hits, "kb", TITLE_BOOST);
        assert!(
            (hits[0].score.unwrap() - 0.02).abs() < 1e-9,
            "2-char token should not trigger a boost"
        );
    }
}
