# Canary 12 -- the guest surface must never serve a memory-scope corpus, even
# when a token names it and `[guest] corpora` lists it. The per-request
# `memory_scope.is_none()` check in the shared boundary resolver is the
# unconditional floor: dropping it hands an agent-memory corpus to a bearer
# token. The pinning test uses a corpus with a NEUTRAL name, so the name
# check cannot mask the mutation.
# shellcheck shell=bash
CANARY_DESC="guest grant no longer skips memory-scope corpora"
CANARY_FILES=(crates/kb-server/src/routes/boundary.rs)
CANARY_NEXTEST=(-p kb-server --test guest_surface -E 'test(a_memory_scope_corpus_with_a_neutral_name_is_never_reached_by_a_guest)')
CANARY_MUST_FAIL=(a_memory_scope_corpus_with_a_neutral_name_is_never_reached_by_a_guest)
canary_apply() {
  python3 ci/canaries/edit_once.py crates/kb-server/src/routes/boundary.rs \
    '            if ctx.memory_scope.is_none() {' \
    '            if ctx.memory_scope.is_none() || true { // CANARY 12'
}
