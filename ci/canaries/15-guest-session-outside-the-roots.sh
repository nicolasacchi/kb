# Canary 15 -- a guest key that follows sessions must see only the sessions whose
# working directory lies under a configured `[guest] session_roots` entry, by
# whole path components. This canary lets every absolute directory match a root,
# which is what a prefix or "contains" mistake would also do; the pinning test
# plants sessions outside the roots, under a sibling whose name starts like a
# root, and under a `..` path, and wants none of them listed or readable.
# shellcheck shell=bash
CANARY_DESC="guest session visibility no longer requires a directory under a root"
CANARY_FILES=(crates/kb-core/src/config.rs)
CANARY_NEXTEST=(-p kb-server --test guest_sessions -E 'test(a_session_outside_the_roots_is_not_listed_and_every_refusal_is_the_one_not_found)')
CANARY_MUST_FAIL=(a_session_outside_the_roots_is_not_listed_and_every_refusal_is_the_one_not_found)
canary_apply() {
  python3 ci/canaries/edit_once.py crates/kb-core/src/config.rs \
    '            .filter(|r| p.starts_with(r))' \
    '            .filter(|r| p.starts_with(r) || true) // CANARY 15'
}
