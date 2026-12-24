# Canary 11 -- the guest Host is diverted before routing; without the layer's Guest match the SPA shell, `/healthz` and every other route would answer on the guest name.
# shellcheck shell=bash
CANARY_DESC="the guest_boundary layer never matches the guest Host"
CANARY_FILES=(crates/kb-server/src/middleware.rs)
CANARY_NEXTEST=(--lib --test guest_boundary -E 'test(the_guest_host_answers_one_uniform_404_everywhere) | test(guest_boundary_diverts_only_the_guest_host)')
CANARY_MUST_FAIL=(the_guest_host_answers_one_uniform_404_everywhere guest_boundary_diverts_only_the_guest_host)
canary_apply() {
  python3 ci/canaries/edit_once.py crates/kb-server/src/middleware.rs \
    '    if state.origin.boundary_of(effective_host_name(&req)) == Boundary::Guest {' \
    '    if state.origin.boundary_of(effective_host_name(&req)) == Boundary::Guest && false { // CANARY 11'
}
