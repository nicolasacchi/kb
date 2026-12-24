# Canary 16 -- a link keeps a user's reading state only when the operator listed that user in `[reader] reading_users` (and the corpus records reading at all). Dropping that half of the one predicate would let any token record name a user and read and change what they have read.
# shellcheck shell=bash
CANARY_DESC="reading_granted ignores [reader] reading_users and the corpus switch"
CANARY_FILES=(crates/kb-core/src/reader_tokens.rs)
CANARY_NEXTEST=(-p kb-server --test reader_surface -E 'test(every_route_without_its_grant_is_the_uniform_404)')
CANARY_MUST_FAIL=(every_route_without_its_grant_is_the_uniform_404)
canary_apply() {
  python3 ci/canaries/edit_once.py crates/kb-core/src/reader_tokens.rs \
    '        .filter(|u| corpus_reading_progress && cfg.reading_users.iter().any(|r| r == u))' \
    '        .filter(|_| corpus_reading_progress || cfg.reading_users.is_empty()) // CANARY 16'
}
