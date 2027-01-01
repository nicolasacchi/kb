//! BPH-S2 — pausing idle terminals to free memory.
//!
//! Four pure, daemon-free pieces (the daemon in `kb-server::terminal::pause`
//! feeds them facts and executes what they decide):
//!
//! - [`wire`] — the closed vocabulary the SPA sees (ts-rs exported, every
//!   enum has a forward-compatible `Unknown`);
//! - [`policy`] — eligibility, ranking and the pressure state machine, over
//!   plain input structs and an injected clock (no registry, no IO);
//! - [`ledger`] — the `kb-term-pauses/1` append-only ledger, folded at read
//!   time (invariant #6, PAUSE amendment);
//! - [`open`] — the `kb-term-open/1` note of what runs, which a restart of the
//!   machine turns into rows of that ledger;
//! - [`restart`] — the `kb-term-restart/1` round: which of those are opened
//!   again, how each stood ([`restart_words`]) and how far it came.
//!
//! Nothing here is read by `derive_state`, the live registry or any ranking
//! module (invariant #11, PAUSE amendment); `no_ranking_module_reads_the_pause_ledger`
//! in [`ledger`] pins that with a source scan.

pub mod ledger;
pub mod open;
pub mod policy;
pub mod restart;
pub mod restart_words;
pub mod wire;
