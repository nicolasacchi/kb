# Canary 18 -- a link may resolve or reopen only what its holder wrote. Without the check anybody with a comments link could close the operator's open threads.
# shellcheck shell=bash
CANARY_DESC="set_own_status changes everybody's comments"
CANARY_FILES=(crates/kb-server/src/routes/reader_comments.rs)
CANARY_NEXTEST=(-p kb-server --test reader_surface -E 'test(somebody_elses_comment_can_be_answered_but_not_resolved)')
CANARY_MUST_FAIL=(somebody_elses_comment_can_be_answered_but_not_resolved)
canary_apply() {
  python3 ci/canaries/edit_once.py crates/kb-server/src/routes/reader_comments.rs \
    '        if !me.wrote_comment(c) {' \
    '        if !me.wrote_comment(c) && !c.id.starts_with("c_") { // CANARY 18'
}
