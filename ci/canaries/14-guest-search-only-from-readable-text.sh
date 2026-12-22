# Canary 14 -- the GUEST surface: a boundary search answers only from text the caller may read: a row is returned only when every query term is in its analysed text AFTER the corpus redaction rules ran. If `judge` says `Justified` unconditionally, the index's raw match (which sees inside redacted spans, lower-cased and split on punctuation) is handed straight to the caller and a redacted value can be confirmed one spelling at a time.
# shellcheck shell=bash
CANARY_DESC="the boundary search judge justifies every candidate (guest surface)"
CANARY_FILES=(crates/kb-core/src/boundary_search.rs)
CANARY_NEXTEST=(-p kb-server --test guest_surface -E 'test(a_guest_search_does_not_confirm_a_redacted_value_in_any_spelling)')
CANARY_MUST_FAIL=(a_guest_search_does_not_confirm_a_redacted_value_in_any_spelling)
canary_apply() {
  python3 ci/canaries/edit_once.py crates/kb-core/src/boundary_search.rs \
    '    let mut changed = false;' \
    '    if true { return Verdict::Justified; } // CANARY 14
    let mut changed = false;'
}
