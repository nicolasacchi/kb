//! Offline `kb-code` git wiring (no daemon).
//!
//! Filter example: `cargo test -p kb-code-cli --test git_offline`

#[allow(unused)]
#[path = "../common/mod.rs"]
mod common;

mod closed_pipe;
mod git;
mod shrink;
