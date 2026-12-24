# Canary 10 -- a comment typed through a reader link must reach every agent-facing view with its `user`; without it the inbox and `kb context` show a link holder's text as the operator's own.
# shellcheck shell=bash
CANARY_DESC="the inbox row drops the comment's stored user"
CANARY_FILES=(crates/kb-server/src/routes/inbox.rs)
CANARY_NEXTEST=(--lib --test end_to_end -E 'test(inbox_rows_carry_the_reader_link_user) | test(context_comments_carry_the_reader_link_user)')
CANARY_MUST_FAIL=(inbox_rows_carry_the_reader_link_user context_comments_carry_the_reader_link_user)
canary_apply() {
  python3 ci/canaries/edit_once.py crates/kb-server/src/routes/inbox.rs \
    '                user: c.user.clone(),' \
    '                user: None, // CANARY 10'
}
