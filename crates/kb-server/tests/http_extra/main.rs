//! In-process HTTP extras: coderefs, exclusions, events filters, SLOs,
//! CT-F3 unlinked mentions, SL2 slates.
//!
//! Filter example: `cargo test -p kb-server --test http_extra events_filters::`

#[allow(unused)]
#[path = "../common/mod.rs"]
mod common;

mod artifact_asof;
mod changes;
mod coderefs;
mod dispatch;
mod dispatch_ops;
mod docs_asof;
mod events_filters;
mod exclusions;
mod find_ground;
mod git_binding;
mod links_suggest;
mod memory_list;
mod memory_verdicts;
mod recall_dedup;
mod search_words;
mod session_brief;
mod session_card;
mod session_links;
mod session_names;
mod session_other_end;
mod session_subagent_view;
mod session_touches;
mod since_visit;
mod slates;
mod slates_rotation;
mod slates_search;
mod slo;
mod usage_counts;
