# Canary 09 -- comment text is untrusted input from a link holder: the reader page must escape it. Pushing the body unescaped is stored XSS in the reader.
# shellcheck shell=bash
CANARY_DESC="the reader pushes a comment body into the page unescaped"
CANARY_FILES=(crates/kb-server/src/routes/reader_render.rs)
CANARY_NEXTEST=(-p kb-server --test reader_surface -E 'test(comment_text_is_never_markup)')
CANARY_MUST_FAIL=(comment_text_is_never_markup)
canary_apply() {
  python3 ci/canaries/edit_once.py crates/kb-server/src/routes/reader_render.rs \
    '    s.push_str(&format!("<p class=\"c-b\">{}</p>\n", escape(&c.body)));' \
    '    s.push_str(&format!("<p class=\"c-b\">{}</p>\n", c.body)); // CANARY 09'
}
