# Canary 07 -- a private note must never reach a reader link. `Visibility::Public` is the one selection point of the reader's comment display.
# shellcheck shell=bash
CANARY_DESC="the reader comment display selects every comment, private notes included"
CANARY_FILES=(crates/kb-server/src/routes/reader_comments.rs)
CANARY_NEXTEST=(-p kb-server --test reader_surface -E 'test(private_notes_never_reach_the_reader)')
CANARY_MUST_FAIL=(private_notes_never_reach_the_reader)
canary_apply() {
  python3 ci/canaries/edit_once.py crates/kb-server/src/routes/reader_comments.rs \
    '    let visible = file.visible(Visibility::Public);' \
    '    let visible = file.visible(Visibility::All); // CANARY 07'
}
