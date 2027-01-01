//! Offline kb-cli integration tests (no daemon boot).
//!
//! Filter example: `cargo test -p kb-cli --test cli_offline lookup::`

#[allow(unused)]
#[path = "../common/mod.rs"]
mod common;

mod adapter_codex;
mod adapter_grok;
mod adapter_opencode;
mod atlas;
mod chores;
mod closed_pipe;
mod doctor;
mod doctor_hooks;
mod doctor_term;
mod doctor_term_daemon;
mod doctor_term_files;
mod doctor_why_hook;
mod fleet;
mod group;
mod hook_shell;
mod import_memory;
mod inbox;
mod json_output;
mod lookup;
mod needs;
mod omp_tail_parity;
mod paused_corpus;
mod public_mirror;
mod pull;
mod push;
mod reindex;
mod secret;
mod sessions_handoff;
mod sessions_scrub;
mod slate_watch_runs;
mod status;
mod status_watch;
mod tell;
mod test_sandbox_lint;
mod token;
mod version;
