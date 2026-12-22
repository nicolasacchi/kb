# Canary 12 -- the guest surface must never serve a memory-scope corpus, even
# when a token names it and `[guest] corpora` lists it. Two independent
# layers hold the floor and the guest has NO waiver to leave only one of them
# standing (the reader's `unsafe_allow_personal_corpora` is what lets canary
# 04 break its request-time layer alone): the mount-time refusal
# (`exposure_refusal` drops the corpus from the ceiling) and the per-request
# `memory_scope.is_none()` check in the shared boundary resolver. This canary
# breaks BOTH, which is the only way to prove the pin can fail; the pinning
# test uses a corpus with a NEUTRAL name, so no name check masks the mutation.
# shellcheck shell=bash
CANARY_DESC="guest grant no longer skips memory-scope corpora (both layers)"
CANARY_FILES=(crates/kb-core/src/config.rs crates/kb-server/src/routes/boundary.rs)
CANARY_NEXTEST=(-p kb-server --test guest_surface -E 'test(a_memory_scope_corpus_with_a_neutral_name_is_never_reached_by_a_guest)')
CANARY_MUST_FAIL=(a_memory_scope_corpus_with_a_neutral_name_is_never_reached_by_a_guest)
canary_apply() {
  python3 ci/canaries/edit_once.py crates/kb-core/src/config.rs \
    '        if kb_section.memory_scope.is_some() {' \
    '        if false && kb_section.memory_scope.is_some() { // CANARY 12'
  python3 ci/canaries/edit_once.py crates/kb-server/src/routes/boundary.rs \
    '            if ctx.memory_scope.is_none() {' \
    '            if ctx.memory_scope.is_none() || true { // CANARY 12'
}
