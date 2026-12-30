//! HTTP-backed kb-cli integration tests (in-process daemon).
//!
//! Filter example: `cargo test -p kb-cli --test cli_http comments::`

#[allow(unused)]
#[path = "../common/mod.rs"]
mod common;

mod capture;
mod cat_read;
mod changes;
mod comments;
mod desk;
mod diff_between_epoch;
mod dispatch;
mod download;
mod ebook;
mod events;
mod exclude;
mod group;
mod guest_live;
mod import_memory;
mod memory_cli;
mod metrics;
mod notes;
mod queries;
mod search_groups;
mod search_json;
mod search_scope;
mod session_brief;
mod session_card;
mod session_touches;
mod share;
mod slate;
