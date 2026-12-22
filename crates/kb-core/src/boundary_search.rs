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
//! exists only in a document's kb-prompt (its own indexed column). This module
//! closes both:
//!
//! - [`fts_index_params`] is the ONE description of the index's analyzer.
//!   `ensure_fts_index` builds the index from it and [`Analyzer`] builds the
//!   checker from it, so the check cannot drift from the index. There is no
//!   tokenizer, stemmer or stop-word list in this crate: the analyzer is the
//!   index's own.
//! - [`justified`] is pure: redact each text column, analyse it, analyse the
//!   query, and answer `true` only when the query has at least one term and
//!   every query term is among the row's terms.
//!
//! The storage side ([`crate::storage::lance::Storage::boundary_candidates`])
//! returns candidates with their four text columns and never the `prompt`
//! column; the server's floor (`routes/boundary.rs`) combines the two.
//!
//! Stated limits:
//! - Among the hits returned, the ORDER is the index's, so it still reflects
//!   raw term counts. Presence is the property; order is not.
//! - With more than the candidate cap matching, which rows are examined is the
//!   index's choice.
//! - The check is against the indexed text with the rules applied, not against
//!   the converted read text; a rule that only matches across markup is covered
//!   by the read pipeline's own passes, not by this check.

use crate::reader_html::redact_text;
use crate::scrub::OutboundCache;
use crate::storage::lance::DocSummary;
use lance_index::scalar::inverted::tokenizer::document_tokenizer::LanceTokenizer;
use lance_index::scalar::InvertedIndexParams;
use std::collections::HashSet;

/// The text columns a boundary search matches and justifies against. `prompt`
/// is deliberately absent: a kb-prompt is never searchable on a boundary.
pub const TEXT_COLUMNS: [&str; 4] = ["title", "body", "headings", "code"];

/// The analyzer parameters of every full-text index kb builds. The one place
/// they are chosen: `ensure_fts_index` creates each index from this value and
/// [`Analyzer::new`] builds the boundary check from the same value.
pub fn fts_index_params() -> InvertedIndexParams {
    InvertedIndexParams::default()
}

/// One search candidate with the indexed text it matched on.
#[derive(Debug, Clone)]
pub struct BoundaryCandidate {
    pub summary: DocSummary,
    pub title: String,
    pub body: String,
    pub headings: String,
    pub code: String,
}

impl BoundaryCandidate {
    /// The four text columns in [`TEXT_COLUMNS`] order.
    fn texts(&self) -> [&str; 4] {
        [&self.title, &self.body, &self.headings, &self.code]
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

    /// The terms the index stores for `text`.
    pub fn doc_terms(&mut self, text: &str) -> HashSet<String> {
        let mut out = HashSet::new();
        let mut stream = self.tokenizer.token_stream_for_doc(text);
        stream.process(&mut |t| {
            out.insert(t.text.clone());
        });
        out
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

/// Is `candidate` a hit the caller may be told about? `query_terms` come from
/// [`Analyzer::query_terms`] on the same query that produced the candidate.
///
/// True only when `query_terms` is non-empty and each term occurs in the
/// analysed text of the candidate's four columns after the `rules` were applied
/// to each column. A query that analyses to nothing justifies no row.
pub fn justified(
    analyzer: &mut Analyzer,
    query_terms: &HashSet<String>,
    candidate: &BoundaryCandidate,
    rules: Option<&OutboundCache>,
) -> bool {
    if query_terms.is_empty() {
        return false;
    }
    let mut missing: HashSet<&String> = query_terms.iter().collect();
    for text in candidate.texts() {
        if text.is_empty() {
            continue;
        }
        let have = analyzer.doc_terms(&redact_text(text, rules));
        missing.retain(|t| !have.contains(*t));
        if missing.is_empty() {
            return true;
        }
    }
    false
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

    fn cand(title: &str, body: &str, headings: &str, code: &str) -> BoundaryCandidate {
        BoundaryCandidate {
            summary: DocSummary::default(),
            title: title.into(),
            body: body.into(),
            headings: headings.into(),
            code: code.into(),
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
        let c = cand("Notes", "Contact SECRET-123456 now. Quokka here.", "", "");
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
        let c = cand("Notes", "Contact SECRET-123456 now. Quokka here.", "", "");
        assert!(!check("quokka 123456", &c, Some(&r)));
        assert!(check("quokka contact", &c, Some(&r)));
    }

    #[test]
    fn the_word_in_plain_prose_justifies_a_row_that_also_has_a_redacted_span() {
        let r = rules(r"SECRET-\d+");
        let c = cand("Notes", "SECRET-123456 and also a secret garden.", "", "");
        assert!(check("secret", &c, Some(&r)));
        assert!(!check("secret 123456", &c, Some(&r)));
    }

    #[test]
    fn terms_may_be_spread_across_columns() {
        let c = cand("Alpha", "plain body", "Heading words", "fn zebrafish() {}");
        assert!(check("alpha zebrafish heading", &c, None));
        assert!(!check("alpha missing", &c, None));
    }

    #[test]
    fn a_redaction_rule_applies_to_the_title_too() {
        let r = rules(r"SECRET-\d+");
        let c = cand("Ledger SECRET-987", "body text", "", "");
        assert!(!check("987", &c, Some(&r)));
        assert!(check("ledger", &c, Some(&r)));
    }

    #[test]
    fn a_query_of_only_stop_words_justifies_nothing() {
        let c = cand("The and of", "the and of it", "", "");
        let mut a = Analyzer::new().unwrap();
        assert!(a.query_terms("the and of").is_empty());
        assert!(!check("the and of", &c, None));
        assert!(!check("", &c, None));
        assert!(!check("   ", &c, None));
    }

    #[test]
    fn the_index_analyzer_stems_both_sides() {
        let c = cand("Annual report", "the reports were filed", "", "");
        assert!(check("reports", &c, None));
        assert!(check("report", &cand("", "Reports", "", ""), None));
        // A raw token comparison would say no: `filed` is stored as its stem.
        assert!(check("filing", &c, None));
    }

    #[test]
    fn the_analyzer_folds_ascii_and_case() {
        let c = cand("Zürich", "A VISIT to Basel", "", "");
        assert!(check("zurich", &c, None));
        assert!(check("ZURICH visit basel", &c, None));
    }

    #[test]
    fn empty_text_columns_are_fine() {
        let c = cand("", "", "", "");
        assert!(!check("anything", &c, None));
        let c = cand("", "only body", "", "");
        assert!(check("body", &c, None));
    }
}
