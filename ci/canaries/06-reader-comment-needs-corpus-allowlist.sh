# Canary 06 -- the operator's `[reader] comment_corpora` allowlist is the second half of the predicate. Dropping it would let a granted token write in every corpus it can read.
# shellcheck shell=bash
CANARY_DESC="comments_granted ignores the corpus allowlist"
CANARY_FILES=(crates/kb-server/src/routes/reader.rs)
CANARY_NEXTEST=(-p kb-server --test reader_surface -E 'test(comment_post_outside_comment_corpora_is_the_uniform_404)')
CANARY_MUST_FAIL=(comment_post_outside_comment_corpora_is_the_uniform_404)
canary_apply() {
  python3 ci/canaries/edit_once.py crates/kb-server/src/routes/reader.rs \
    '    rec.comments && rt.comment_allowed.contains(kb)' \
    '    rec.comments && (rt.comment_allowed.contains(kb) || true) // CANARY 06'
}
