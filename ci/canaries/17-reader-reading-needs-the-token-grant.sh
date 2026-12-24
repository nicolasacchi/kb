# Canary 17 -- a link reads as somebody only when ITS OWN token record names the user. Falling back to a listed user would hand every live link that user's reading state.
# shellcheck shell=bash
CANARY_DESC="reading_granted falls back to a user when the token names none"
CANARY_FILES=(crates/kb-core/src/reader_tokens.rs)
CANARY_NEXTEST=(-p kb-server --test reader_surface -E 'test(every_route_without_its_grant_is_the_uniform_404)')
CANARY_MUST_FAIL=(every_route_without_its_grant_is_the_uniform_404)
canary_apply() {
  python3 ci/canaries/edit_once.py crates/kb-core/src/reader_tokens.rs \
    '        .filter(|u| corpus_reading_progress && cfg.reading_users.iter().any(|r| r == u))' \
    '        .or(Some("alice")) // CANARY 17
        .filter(|u| corpus_reading_progress && cfg.reading_users.iter().any(|r| r == u))'
}
