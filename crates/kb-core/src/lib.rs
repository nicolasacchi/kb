//! kb-core — types, parsing, storage, indexer, events.
//!
//! No HTTP, no terminal, no CLI. Pure library consumed by `kb-server`
//! and `kb-cli`.

// Checking that a future built on lance's index code is `Send` goes deeper than
// the default limit allows for; lancedb raises it for the same reason.
#![recursion_limit = "256"]

pub mod anchors;
pub mod atlas;
pub mod atlas_field;
pub mod atlas_labels;
pub mod attachments;
pub mod boundary_search;
pub mod capture;
pub mod cascade;
pub mod chunk;
pub mod coderefs;
pub mod config;
pub mod corkboard;
pub mod desk;
pub mod dispatch;
pub mod docs_query;
pub mod embed;
pub mod embed_digests;
pub mod embed_ipc;
pub(crate) mod eml_text;
pub mod enrich;
pub mod error;
pub mod events;
pub mod exclusions;
pub mod extmap;
pub mod filestore;
pub mod find_words;
mod follow;
pub mod found_ref;
pub mod fsx;
pub mod fusion;
pub mod graph_report;
pub mod guest;
pub mod headings;
pub mod history;
pub mod identity;
pub mod ids;
pub mod iframe;
pub mod indexer;
pub mod invisible;
pub mod links;
pub mod lint;
pub mod lists;
pub mod markdown;
pub mod memory;
pub mod mentions;
pub mod meta_edit;
pub mod metrics;
pub mod near_words;
pub mod notes;
pub mod parser;
pub mod paths;
pub mod posture;
pub mod process_memory;
pub mod procrustes;
pub mod public_mirror;
pub mod query;
pub mod queue_wait;
pub mod reader_html;
pub mod reader_pages;
pub mod reader_tokens;
pub mod reading;
pub mod relocate;
pub mod resurface;
pub mod review;
pub mod scrub;
pub mod session_bundle;
pub mod session_render;
pub mod session_scrub;
pub mod sessions;
pub mod share;
pub mod sibling;
pub mod sidecar_spool;
pub mod slate;
pub mod slo;
pub mod stdio;
pub mod storage;
pub mod strutil;
pub mod terminal_pause;
#[cfg(test)]
pub(crate) mod test_support;
pub mod timeparse;
pub mod tracing_init;
pub mod triage;
pub mod types;
pub mod vcs;
pub mod versions;
pub mod watcher;
pub mod webhook_url;

pub use error::{Error, Result};
