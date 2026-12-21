# Canary 08 -- a comment POST with a foreign Origin or a cross-site Sec-Fetch-Site is refused (second line behind the unguessable path).
# shellcheck shell=bash
CANARY_DESC="post_origin_ok accepts every request"
CANARY_FILES=(crates/kb-server/src/routes/reader_comments.rs)
CANARY_NEXTEST=(-p kb-server --test reader_surface -E 'test(comment_post_with_a_foreign_origin_is_refused)')
CANARY_MUST_FAIL=(comment_post_with_a_foreign_origin_is_refused)
canary_apply() {
  python3 ci/canaries/edit_once.py crates/kb-server/src/routes/reader_comments.rs \
    '    let mut sfs = headers.get_all("sec-fetch-site").iter();' \
    '    if reader_hostname.len() < usize::MAX { return true; } // CANARY 08
    let mut sfs = headers.get_all("sec-fetch-site").iter();'
}
