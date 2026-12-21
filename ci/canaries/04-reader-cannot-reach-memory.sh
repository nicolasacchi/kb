# Canary 04 -- the reader surface must never serve a memory-scope corpus, even
# when a token names it and even when `unsafe_allow_personal_corpora` waives
# every config-time refusal. The per-request `memory_scope.is_none()` check is
# the unconditional floor: dropping it hands an agent-memory corpus to a bearer
# link. The pinning test uses a corpus with a NEUTRAL name and the unsafe flag
# on, so the config-time layer cannot mask the mutation.
# shellcheck shell=bash
CANARY_DESC="reader grant no longer skips memory-scope corpora"
CANARY_FILES=(crates/kb-server/src/routes/boundary.rs)
CANARY_NEXTEST=(-p kb-server --test reader_surface -E 'test(memory_scope_corpus_with_a_neutral_name_404_even_if_listed)')
CANARY_MUST_FAIL=(memory_scope_corpus_with_a_neutral_name_404_even_if_listed)
canary_apply() {
  python3 ci/canaries/edit_once.py crates/kb-server/src/routes/boundary.rs \
    '            if ctx.memory_scope.is_none() {' \
    '            if ctx.memory_scope.is_none() || true { // CANARY 04'
}
