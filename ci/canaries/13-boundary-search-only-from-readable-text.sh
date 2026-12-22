# Canary 13 -- a boundary search answers only from text the caller may read: a row is returned only when every query term is in its analysed text AFTER the corpus redaction rules ran. If `justified` says yes unconditionally, the index's raw match (which sees inside redacted spans, lower-cased and split on punctuation) is handed straight to the caller and a redacted value can be confirmed one spelling at a time.
# shellcheck shell=bash
CANARY_DESC="the boundary search justification accepts every candidate"
CANARY_FILES=(crates/kb-core/src/boundary_search.rs)
CANARY_NEXTEST=(-p kb-server --test reader_surface -E 'test(reader_search_does_not_confirm_a_redacted_value_in_any_spelling)')
CANARY_MUST_FAIL=(reader_search_does_not_confirm_a_redacted_value_in_any_spelling)
canary_apply() {
  python3 ci/canaries/edit_once.py crates/kb-core/src/boundary_search.rs \
    '    let mut missing: HashSet<&String> = query_terms.iter().collect();' \
    '    if true { return true; } // CANARY 13
    let mut missing: HashSet<&String> = query_terms.iter().collect();'
}
