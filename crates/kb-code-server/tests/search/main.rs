//! Search-lane HTTP harness (dedicated lanes + unified box).
//!
//! Filter example: `cargo test -p kb-code-server --test search`

#[allow(unused)]
#[path = "../common/mod.rs"]
mod common;

/// The one lock for tests that set `KB_CODE_TOKEN`, which belongs to the whole
/// process. A lock per file lets one test remove the token while another is
/// starting its daemon with it.
pub(crate) static ENV_SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

mod kb_presence_route;
mod kb_relay_routes;
mod search_routes;
mod search_unified;
mod session_card_route;
