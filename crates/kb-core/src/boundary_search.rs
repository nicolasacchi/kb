//! Search for the surfaces that sit on a trust boundary (the `[reader]` Host
//! and the guest Host): a hit is returned only when every term of the query is
//! present in the analysed text of that row AFTER the corpus `[outbound]` rules
//! were applied to it.
//!
//! The index is built over the RAW text of a document, and redaction only
//! shapes what is shown. A plain BM25 hit list therefore tells its caller
//! things the surface promises to withhold: a term inside a redacted span
//! (`secret-123` against a rule `SECRET-\d+`: the index lower-cases and splits
//! on punctuation, the rule's regex does not match the guess) and a term that
//! exists only in a document's kb-prompt. This module closes both:
//!
//! - [`fts_index_params`] is the ONE description of the index's analyzer.
//!   Storage creates and trains every index from it and [`Analyzer`] builds the
//!   checker from it, so the check cannot drift from the index. There is no
//!   tokenizer, stemmer or stop-word list in this crate: the analyzer is the
//!   index's own.
//! - [`judge`] is pure: redact each text column, analyse it, analyse the
//!   query, and answer [`Verdict::Justified`] only when the query has at least
//!   one term and every query term is among the row's terms.
//!
//! Only `title` and `body` are searched and checked ([`TEXT_COLUMNS`]). Every
//! visible heading and `<pre>` text is already part of `body`, so all the text a
//! reader can see is searched (the body joins text nodes with a space, so a
//! word broken by inline markup, `<b>H</b>ello`, is matched as its pieces);
//! `headings` and `code` were whole-document sweeps that older indexes
//! filled from inside a `<template>` (the kb-prompt bundle), and `prompt` is the
//! kb-prompt itself. Rows indexed before that was fixed keep what they were
//! indexed with, so a boundary search never reads those columns at all.
//!
//! The storage side ([`crate::storage::lance::Storage::boundary_candidates`])
//! returns candidates with their two text columns, never the `prompt` column,
//! and never a row in a hidden category ([`hidden_category_filter`]); the
//! server's floor (`routes/boundary.rs`) combines the two.
//!
//! Stated limits:
//! - Among the hits returned, the ORDER is the index's, so it still reflects
//!   raw term counts. Presence is the property; order is not.
//! - The candidates are the rows matching ANY word of the query, best-scoring
//!   first, cut at the candidate cap; which rows fall inside the cap is the
//!   index's choice. A readable document missing from the results can mean
//!   about a cap's worth of better-scoring rows the reader cannot see matched
//!   (hidden categories are excluded before the cap, a row the rules withhold
//!   is not).
//! - The check is against the indexed text with the rules applied, not against
//!   the converted read text. The check sees tag-less, whitespace-joined text.
//!   A value hidden on the page only by a rule that needs markup, line
//!   structure (`^`/`$`) or exact whitespace is therefore hidden on the page and
//!   still confirmable by search: write rules that match the plain text.
//! - Timing is not hidden: a guess that occurs only in withheld text makes the
//!   daemon read and analyse rows that an absent word does not.

use crate::reader_html::redact_text;
use crate::scrub::OutboundCache;
use crate::storage::lance::DocSummary;
use lance_index::scalar::inverted::tokenizer::document_tokenizer::LanceTokenizer;
use lance_index::scalar::InvertedIndexParams;
use std::collections::HashSet;

/// The text columns a boundary search matches and justifies against.
/// `prompt` is deliberately absent (a kb-prompt is never searchable on a
/// boundary) and so are `headings` and `code`: see the module doc.
pub const TEXT_COLUMNS: [&str; 2] = ["title", "body"];

/// A row whose `kb_category` starts with this is an agent-memory row: never
/// listed, searched or shown on a boundary. [`is_hidden_category`] and
/// [`hidden_category_filter`] both derive from it, so the storage predicate and
/// the server's `visible` check cannot become two rules.
pub const HIDDEN_CATEGORY_PREFIX: &str = "memory";

/// Is a row in `category` hidden on a boundary? (`None` is not hidden.)
pub fn is_hidden_category(category: Option<&str>) -> bool {
    category.is_some_and(|c| c.starts_with(HIDDEN_CATEGORY_PREFIX))
}

/// The lance predicate that keeps exactly the rows [`is_hidden_category`]
/// keeps. A row with no category has a NULL here, which `NOT LIKE` alone would
/// drop.
pub fn hidden_category_filter() -> String {
    format!("(kb_category IS NULL OR kb_category NOT LIKE '{HIDDEN_CATEGORY_PREFIX}%')")
}

/// The analyzer parameters of every full-text index kb builds. The one place
/// they are chosen: `ensure_fts_index` creates each index entry from this value,
/// `update_fts_index` trains from it, and [`Analyzer::new`] builds the boundary
/// check from the same value.
pub fn fts_index_params() -> InvertedIndexParams {
    InvertedIndexParams::default()
}

/// One search candidate with the indexed text it matched on.
#[derive(Debug, Clone)]
pub struct BoundaryCandidate {
    pub summary: DocSummary,
    pub title: String,
    pub body: String,
}

impl BoundaryCandidate {
    /// The text columns in [`TEXT_COLUMNS`] order.
    fn texts(&self) -> [&str; 2] {
        [&self.title, &self.body]
    }
}

/// The index's own tokenizer, built from [`fts_index_params`].
pub struct Analyzer {
    tokenizer: Box<dyn LanceTokenizer>,
}

impl Analyzer {
    pub fn new() -> crate::Result<Self> {
        let tokenizer = fts_index_params()
            .build()
            .map_err(|e| crate::Error::Storage(format!("fts analyzer: {e}")))?;
        Ok(Self { tokenizer })
    }

    /// Remove from `missing` every term the index would store for `text`.
    /// Streams the tokens: nothing is collected per row.
    fn drain_present(&mut self, text: &str, missing: &mut HashSet<String>) {
        let mut stream = self.tokenizer.token_stream_for_doc(text);
        stream.process(&mut |t| {
            missing.remove(t.text.as_str());
        });
    }

    /// Every term the index would store for `text`, in order, with the bytes of
    /// `text` it was written at.
    pub fn each_term(&mut self, text: &str, mut each: impl FnMut(&str, std::ops::Range<usize>)) {
        let mut stream = self.tokenizer.token_stream_for_doc(text);
        stream.process(&mut |t| each(t.text.as_str(), t.offset_from..t.offset_to));
    }

    /// The terms the index looks up for the query `text`. Empty when the query
    /// is only stop words or punctuation.
    pub fn query_terms(&mut self, text: &str) -> HashSet<String> {
        let mut out = HashSet::new();
        let mut stream = self.tokenizer.token_stream_for_search(text);
        stream.process(&mut |t| {
            out.insert(t.text.clone());
        });
        out
    }
}

/// What the check made of one candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Every query term is in the row's text with the rules applied.
    Justified,
    /// Not justified, but it WOULD be on the raw text: the rules made the
    /// difference. The only verdict that tells a caller its query touched
    /// withheld text.
    Withheld,
    /// Some term is in neither the redacted nor the raw text.
    NoMatch,
}

/// Judge `candidate` for the query whose analysed terms are `query_terms`
/// ([`Analyzer::query_terms`] on the same query that produced the candidate).
///
/// [`Verdict::Justified`] only when `query_terms` is non-empty and each term
/// occurs in the analysed text of the candidate's [`TEXT_COLUMNS`] after the
/// `rules` were applied to each column. A query that analyses to nothing
/// justifies no row. The raw text is analysed only for a candidate the redacted
/// check refused AND only when the rules changed one of its texts.
pub fn judge(
    analyzer: &mut Analyzer,
    query_terms: &HashSet<String>,
    candidate: &BoundaryCandidate,
    rules: Option<&OutboundCache>,
) -> Verdict {
    if query_terms.is_empty() {
        return Verdict::NoMatch;
    }
    // A corpus with no rules never copies a text.
    let active = rules.filter(|c| !c.rules.is_empty());
    let mut missing = query_terms.clone();
    let mut changed = false;
    for text in candidate.texts() {
        if text.is_empty() {
            continue;
        }
        if active.is_some() {
            let redacted = redact_text(text, active);
            changed |= redacted != text;
            analyzer.drain_present(&redacted, &mut missing);
        } else {
            analyzer.drain_present(text, &mut missing);
        }
        if missing.is_empty() {
            return Verdict::Justified;
        }
    }
    if !changed {
        return Verdict::NoMatch;
    }
    let mut missing = query_terms.clone();
    for text in candidate.texts() {
        if text.is_empty() {
            continue;
        }
        analyzer.drain_present(text, &mut missing);
        if missing.is_empty() {
            return Verdict::Withheld;
        }
    }
    Verdict::NoMatch
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{OutboundSection, RegexRule};

    fn rules(pattern: &str) -> std::sync::Arc<OutboundCache> {
        OutboundCache::from_section(&OutboundSection {
            strip_kb_prompt: false,
            redactions: vec![RegexRule {
                pattern: pattern.to_string(),
                replacement: "[redacted]".to_string(),
            }],
        })
        .expect("one rule yields a cache")
    }

    /// [`judge`] as a yes/no (the production caller needs the whole verdict).
    fn justified(
        analyzer: &mut Analyzer,
        query_terms: &HashSet<String>,
        candidate: &BoundaryCandidate,
        rules: Option<&OutboundCache>,
    ) -> bool {
        judge(analyzer, query_terms, candidate, rules) == Verdict::Justified
    }

    fn cand(title: &str, body: &str) -> BoundaryCandidate {
        BoundaryCandidate {
            summary: DocSummary::default(),
            title: title.into(),
            body: body.into(),
        }
    }

    fn check(
        query: &str,
        c: &BoundaryCandidate,
        r: Option<&std::sync::Arc<OutboundCache>>,
    ) -> bool {
        let mut a = Analyzer::new().unwrap();
        let q = a.query_terms(query);
        justified(&mut a, &q, c, r.map(|r| &**r))
    }

    #[test]
    fn a_term_only_inside_a_redacted_span_is_not_justified() {
        let r = rules(r"SECRET-\d+");
        let c = cand("Notes", "Contact SECRET-123456 now. Quokka here.");
        for q in ["secret-123456", "SECRET 123456", "123456", "secret"] {
            assert!(!check(q, &c, Some(&r)), "`{q}` confirmed a redacted span");
        }
        assert!(check("quokka", &c, Some(&r)));
        // The same query WITHOUT the rule would have matched: the rule is the
        // property under test, not the analyzer.
        assert!(check("secret", &c, None));
    }

    #[test]
    fn a_two_term_query_needs_both_terms_outside_the_span() {
        let r = rules(r"SECRET-\d+");
        let c = cand("Notes", "Contact SECRET-123456 now. Quokka here.");
        assert!(!check("quokka 123456", &c, Some(&r)));
        assert!(check("quokka contact", &c, Some(&r)));
    }

    #[test]
    fn the_word_in_plain_prose_justifies_a_row_that_also_has_a_redacted_span() {
        let r = rules(r"SECRET-\d+");
        let c = cand("Notes", "SECRET-123456 and also a secret garden.");
        assert!(check("secret", &c, Some(&r)));
        assert!(!check("secret 123456", &c, Some(&r)));
    }

    #[test]
    fn terms_may_be_spread_across_title_and_body() {
        let c = cand("Alpha", "plain body with Heading words and zebrafish");
        assert!(check("alpha zebrafish heading", &c, None));
        assert!(!check("alpha missing", &c, None));
    }

    #[test]
    fn a_redaction_rule_applies_to_the_title_too() {
        let r = rules(r"SECRET-\d+");
        let c = cand("Ledger SECRET-987", "body text");
        assert!(!check("987", &c, Some(&r)));
        assert!(check("ledger", &c, Some(&r)));
    }

    #[test]
    fn a_query_of_only_stop_words_justifies_nothing() {
        let c = cand("The and of", "the and of it");
        let mut a = Analyzer::new().unwrap();
        assert!(a.query_terms("the and of").is_empty());
        assert!(!check("the and of", &c, None));
        assert!(!check("", &c, None));
        assert!(!check("   ", &c, None));
    }

    #[test]
    fn the_index_analyzer_stems_both_sides() {
        let c = cand("Annual report", "the reports were filed");
        assert!(check("reports", &c, None));
        assert!(check("report", &cand("", "Reports"), None));
        // A raw token comparison would say no: `filed` is stored as its stem.
        assert!(check("filing", &c, None));
    }

    #[test]
    fn the_analyzer_folds_ascii_and_case() {
        let c = cand("Zürich", "A VISIT to Basel");
        assert!(check("zurich", &c, None));
        assert!(check("ZURICH visit basel", &c, None));
    }

    #[test]
    fn each_term_says_where_it_was_written() {
        let text = "Perché the Reports";
        let mut at = Vec::new();
        Analyzer::new().unwrap().each_term(text, |term, bytes| {
            at.push((term.to_string(), &text[bytes]))
        });
        let written: Vec<&str> = at.iter().map(|(_, w)| *w).collect();
        assert_eq!(written, ["Perché", "Reports"]);
        assert_eq!(at[1].0, "report");
    }

    #[test]
    fn empty_text_columns_are_fine() {
        let c = cand("", "");
        assert!(!check("anything", &c, None));
        let c = cand("", "only body");
        assert!(check("body", &c, None));
    }

    fn verdict(
        query: &str,
        c: &BoundaryCandidate,
        r: Option<&std::sync::Arc<OutboundCache>>,
    ) -> Verdict {
        let mut a = Analyzer::new().unwrap();
        let q = a.query_terms(query);
        judge(&mut a, &q, c, r.map(|r| &**r))
    }

    // GSEARCH review R2 — `Withheld` is "the rules made the difference", and
    // nothing else. Deleting the raw pass (the second loop of `judge`) makes
    // the `Withheld` assertions fail. The `if !changed` gate before it changes
    // no verdict (unchanged text analyses to the same terms as the first
    // pass): it only skips analysing identical text twice.
    #[test]
    fn withheld_means_the_rules_made_the_difference_and_nothing_else() {
        let r = rules(r"SECRET-\d+");
        let c = cand("Notes", "Contact SECRET-123456 now. Quokka here.");
        assert_eq!(verdict("123456", &c, Some(&r)), Verdict::Withheld);
        assert_eq!(verdict("quokka 123456", &c, Some(&r)), Verdict::Withheld);
        assert_eq!(verdict("quokka", &c, Some(&r)), Verdict::Justified);
        // `garden` is nowhere, redacted or raw: an ordinary miss, even though
        // the rules changed this row's text.
        assert_eq!(verdict("quokka garden", &c, Some(&r)), Verdict::NoMatch);
        // No rules: nothing is withheld, a hit is a hit and a miss is a miss.
        assert_eq!(verdict("123456", &c, None), Verdict::Justified);
        assert_eq!(verdict("quokka garden", &c, None), Verdict::NoMatch);
        assert_eq!(verdict("", &c, Some(&r)), Verdict::NoMatch);
    }

    #[test]
    fn a_rule_that_changes_nothing_in_the_row_never_reports_withheld() {
        let r = rules(r"SECRET-\d+");
        let c = cand("Notes", "Only quokka here.");
        assert_eq!(verdict("garden", &c, Some(&r)), Verdict::NoMatch);
        assert_eq!(verdict("quokka", &c, Some(&r)), Verdict::Justified);
    }

    // GSEARCH review R3 — the storage predicate and `is_hidden_category` come
    // from one prefix.
    #[test]
    fn the_hidden_category_filter_is_derived_from_the_same_prefix() {
        assert!(hidden_category_filter().contains(HIDDEN_CATEGORY_PREFIX));
        for hidden in ["memory", "memory-session", "memory-kb", "memory-x"] {
            assert!(is_hidden_category(Some(hidden)), "{hidden}");
        }
        for shown in ["note", "research", "mem", ""] {
            assert!(!is_hidden_category(Some(shown)), "{shown}");
        }
        assert!(!is_hidden_category(None));
    }
}
