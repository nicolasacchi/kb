//! One module per `kb` subcommand.

pub mod add;
pub mod atlas;
pub mod atlas_field;
pub mod backup;
pub mod bench;
pub mod board;
pub mod capture;
pub mod cat;
pub mod changes;
pub mod chores;
pub mod comments;
pub mod comments_watch;
pub mod compact;
pub mod config;
pub mod context;
pub mod daemon;
pub mod daycard;
pub mod desk;
pub mod dispatch;
pub mod dispatch_ask;
pub mod doctor;
pub mod download;
pub mod ebook;
pub mod events;
pub mod exclude;
pub mod find;
pub mod fleet;
pub mod get;
pub mod graph;
pub mod group;
pub mod guest;
pub mod guest_drops;
pub mod guest_live;
pub mod history;
pub mod idea;
pub mod import;
pub mod import_memory;
pub mod inbox;
pub mod index_page;
pub mod links;
pub mod lint;
pub mod list;
pub mod memory;
pub mod memory_exact;
pub mod metrics;
pub mod model;
pub mod mv;
pub mod new;
pub mod notes;
pub mod prompt;
pub mod proposals;
pub mod provenance;
pub mod pull;
pub mod push;
pub mod queries;
pub mod read;
pub mod reader;
pub mod reading;
pub mod recall_bench;
pub mod recall_ctx;
pub mod refs;
pub mod reindex;
pub mod related;
pub mod reset;
pub mod restore;
pub mod resurface;
pub mod search;
pub mod search_groups;
mod search_words;
pub mod secret;
pub mod session_bundle;
pub mod session_link;
pub mod session_processes;
pub mod session_read;
pub mod session_terminal;
pub mod sessions;
pub mod sessions_capture;
pub mod sessions_exact;
pub mod sessions_handoff;
pub mod sessions_lineage;
pub mod sessions_needs;
pub mod sessions_scrub;
pub mod sessions_segment_plan;
pub mod sessions_segment_plan_claude;
pub mod sessions_status;
pub mod sessions_unsaved;
mod sessions_workflows;
pub mod share;
pub mod show;
pub mod similar;
pub mod slate;
pub mod slo;
pub mod sources;
pub mod status;
pub mod synth;
pub mod tell;
pub mod timeline;
pub mod token;
pub mod tools;
pub mod turn;
pub mod users;
pub mod validate;
pub mod version;
pub mod versions;
pub mod whoami;
pub mod why_memory;

use anyhow::{Context, Result};
use kb_core::config::KbConfig;
use kb_core::paths::KbPaths;
use std::path::{Path, PathBuf};

/// Write a whole body to stdout. A reader that stops early (`… | head`) closes
/// the pipe; that is a normal end, not an error.
pub(crate) fn write_stdout(body: &[u8]) -> Result<()> {
    kb_core::stdio::write_stdout(body).context("write to stdout")
}

/// Resolve the kb.toml path: explicit `--config` wins; otherwise the daemon's
/// XDG config path. Falls back to `kb.toml` in the cwd if neither resolves.
pub fn resolve_config_path(explicit: Option<&PathBuf>) -> Result<PathBuf> {
    if let Some(p) = explicit {
        return Ok(p.clone());
    }
    let paths = KbPaths::new("default").context("XDG paths")?;
    Ok(paths.config_file())
}

/// Load `kb.toml` from `path`. If the file doesn't exist, returns
/// `KbConfig::default()` (so `kb add` and `kb status` don't blow up
/// before any kb is configured).
pub fn load_config_or_default(path: &Path) -> Result<KbConfig> {
    if path.exists() {
        Ok(KbConfig::load(path)?)
    } else {
        Ok(KbConfig::default())
    }
}
