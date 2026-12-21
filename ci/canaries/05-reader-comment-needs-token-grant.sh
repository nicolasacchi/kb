# Canary 05 -- a reader link may only see and add comments when ITS OWN token record carries the grant. Dropping the `rec.comments` half of the one predicate would let every live link write.
# shellcheck shell=bash
CANARY_DESC="comments_granted ignores the token's own comments grant"
CANARY_FILES=(crates/kb-server/src/routes/reader.rs)
CANARY_NEXTEST=(-p kb-server --test reader_surface -E 'test(comments_are_hidden_without_the_grant) | test(comment_post_without_the_token_grant_is_the_uniform_404)')
CANARY_MUST_FAIL=(comments_are_hidden_without_the_grant comment_post_without_the_token_grant_is_the_uniform_404)
canary_apply() {
  python3 ci/canaries/edit_once.py crates/kb-server/src/routes/reader.rs \
    '    rec.comments && rt.comment_allowed.contains(kb)' \
    '    (rec.comments || true) && rt.comment_allowed.contains(kb) // CANARY 05'
}
