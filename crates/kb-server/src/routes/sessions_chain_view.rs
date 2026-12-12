//! CAPSEG - a segmented session reads as ONE conversation.
//!
//! A long session captured in segments (V0045: the raw id is part 1, the rest
//! are `<id>-pNN`; omp has always done this, Claude Code does since CAPSEG) is a
//! chain of ordinary capture sessions. `GET /api/sessions/{id}/view` used to read
//! only the one newest capture the id names: for the raw id that is part 1, the
//! OLDEST slice, with `segment` links to the others and nothing else.
//!
//! This module widens the read. Given ANY member id of a chain with at least two
//! contiguous parts (1..k), it joins the parts' decoded transcripts in chain
//! order - exactly what `kb sessions recover --chain` joins (the continuation
//! `adapter-meta` header of every part after the first dropped, every part ending
//! on a newline) - and hands the one document to the ONE interpreter
//! (`kb_core::sessions::view::session_view`). There is no second walker: turn ids
//! (`t-<uuid12>`), ordinals, `turns_total`, the outline, the stats and the
//! conversation rows are what the unsegmented transcript would have produced
//! byte for byte (a Claude chain is the original JSONL verbatim).
//!
//! Honest degrade: a chain with a hole (a part not landed yet, a failed read) is
//! not widened past the hole, and an unreadable member answers `None`, so the
//! caller falls back to the single newest capture exactly as before.
//!
//! Derived per request, cached in the view cache keyed on the chain's
//! `(artifact id, ended_at)` tuple, persisted nowhere.

use super::sessions::{locate_capture, session_chain_parts};
use crate::state::KbHandles;
use kb_core::sessions::view::{session_view, SessionView, TailBlocks, ViewOptions};
use std::path::PathBuf;
use std::sync::Arc;

/// The readable members of one chain.
pub(crate) struct ChainMembers {
    /// The kb holding the chain's first part.
    pub kb: String,
    /// `chain:<artifact>@<ended_at>,...` - the cache / memo identity. It changes
    /// whenever ANY member is re-captured.
    pub key: String,
    /// The newest member's `ended_at` (the capture-generation proxy).
    pub mtime_unix: i64,
    /// The members' capture files, in chain order.
    pub paths: Vec<PathBuf>,
}

/// The contiguous prefix `1..k` of a chain (k >= 2), resolved to capture files;
/// `None` for an ordinary session, a chain with fewer than two readable
/// contiguous parts, or a member whose capture cannot be located.
pub(crate) async fn members(state: &Arc<KbHandles>, session_id: &str) -> Option<ChainMembers> {
    let parts = session_chain_parts(state, session_id).await;
    let contiguous = parts
        .iter()
        .enumerate()
        .take_while(|(i, p)| p.idx == *i as i64 + 1)
        .count();
    if contiguous < 2 {
        return None;
    }
    let mut kb = String::new();
    let mut key = String::from("chain:");
    let mut mtime_unix = 0i64;
    let mut paths = Vec::with_capacity(contiguous);
    for p in parts.iter().take(contiguous) {
        let (k, artifact_id, abs, m) = locate_capture(state, &p.session_id).await?;
        if kb.is_empty() {
            kb = k;
        }
        key.push_str(&format!("{artifact_id}@{m},"));
        mtime_unix = mtime_unix.max(m);
        paths.push(abs);
    }
    Some(ChainMembers {
        kb,
        key,
        mtime_unix,
        paths,
    })
}

/// Drop `body`'s first line when it is a continuation `adapter-meta` header
/// (`kb sessions recover --chain`'s rule), appending the rest to `out`, and
/// make sure `out` ends on a newline.
fn append_part(out: &mut String, body: &str, continuation: bool) {
    let skip = usize::from(
        continuation
            && body
                .split_inclusive('\n')
                .next()
                .is_some_and(is_continuation_header),
    );
    for line in body.split_inclusive('\n').skip(skip) {
        out.push_str(line);
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn is_continuation_header(line: &str) -> bool {
    let t = line.trim();
    if !t.starts_with('{') || !t.contains("segmentOf") {
        return false;
    }
    serde_json::from_str::<serde_json::Value>(t)
        .map(|v| v["type"] == "adapter-meta" && v.get("segmentOf").is_some())
        .unwrap_or(false)
}

/// Blocking: read every member, recover its transcript and tail blocks, join.
pub(crate) fn read_joined(paths: &[PathBuf]) -> std::io::Result<(String, TailBlocks)> {
    let mut jsonl = String::new();
    let mut tail = TailBlocks::default();
    for (i, p) in paths.iter().enumerate() {
        let html = std::fs::read_to_string(p)?;
        let body = kb_core::sessions::recover_jsonl_from_capture(&html).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "no transcript in capture")
        })?;
        append_part(&mut jsonl, &body, i > 0);
        let t = TailBlocks::from_html(&html);
        for c in t.commits {
            let dup = tail
                .commits
                .iter()
                .any(|x| x.kind == c.kind && x.sha == c.sha && x.sha.is_some());
            if !dup {
                tail.commits.push(c);
            }
        }
        if let Some(block) = t.subagents {
            let merged = tail.subagents.get_or_insert_with(Default::default);
            merged.agents.extend(block.agents);
            merged.truncated |= block.truncated;
        }
    }
    Ok((jsonl, tail))
}

/// The chain's one [`SessionView`], as `view` serves it.
pub(crate) struct ChainView {
    pub view: Arc<SessionView>,
    pub mtime_unix: i64,
    pub scrubbed: bool,
    pub redactions: u32,
}

/// `Some` when `session_id` belongs to a chain of >= 2 readable contiguous parts.
/// `scrub`/`tag` are the request's redaction posture exactly as the single-capture
/// path uses them (scrub FIRST, then interpret, invariant #4).
pub(crate) async fn chain_view(
    state: &Arc<KbHandles>,
    session_id: &str,
    scrub: kb_core::session_scrub::ScrubOptions,
    tag: &str,
) -> Option<ChainView> {
    let m = members(state, session_id).await?;
    if let Some(hit) = state.view_cache.get(&m.kb, &m.key, m.mtime_unix, tag) {
        return Some(ChainView {
            view: hit,
            mtime_unix: m.mtime_unix,
            scrubbed: scrub.any(),
            redactions: 0,
        });
    }
    let paths = m.paths.clone();
    let built = tokio::task::spawn_blocking(move || {
        let (jsonl, tail) = read_joined(&paths).ok()?;
        let (text, report) = if scrub.any() {
            kb_core::session_scrub::scrub_transcript(&jsonl, &scrub)
        } else {
            (jsonl, kb_core::session_scrub::ScrubReport::default())
        };
        Some((
            session_view(&text, &tail, &ViewOptions::default()),
            report.total,
        ))
    })
    .await
    .ok()??;
    let view = Arc::new(built.0);
    state
        .view_cache
        .put(&m.kb, &m.key, m.mtime_unix, tag, view.clone());
    Some(ChainView {
        view,
        mtime_unix: m.mtime_unix,
        scrubbed: built.1 > 0,
        redactions: built.1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HDR: &str = r#"{"sessionId":"s-p02","type":"adapter-meta","harness":"claude","segmentOf":"s","segmentIdx":2,"rawSessionId":"s"}"#;

    #[test]
    fn a_continuation_header_is_dropped_and_the_rest_is_verbatim() {
        let mut out = String::new();
        append_part(&mut out, "{\"a\":1}\n{\"b\":2}\n", false);
        append_part(&mut out, &format!("{HDR}\n{{\"c\":3}}\n{{\"d\":4}}"), true);
        assert_eq!(out, "{\"a\":1}\n{\"b\":2}\n{\"c\":3}\n{\"d\":4}\n");
    }

    #[test]
    fn only_a_real_header_is_dropped_never_a_record_that_mentions_the_key() {
        let mut out = String::new();
        append_part(&mut out, "{\"a\":1}\n", false);
        append_part(
            &mut out,
            "{\"type\":\"user\",\"text\":\"segmentOf adapter-meta\"}\n",
            true,
        );
        assert_eq!(
            out,
            "{\"a\":1}\n{\"type\":\"user\",\"text\":\"segmentOf adapter-meta\"}\n"
        );
    }

    #[test]
    fn a_part_without_a_trailing_newline_never_fuses_with_the_next() {
        let mut out = String::new();
        append_part(&mut out, "{\"a\":1}", false);
        append_part(&mut out, "{\"b\":2}\n", true);
        assert_eq!(out, "{\"a\":1}\n{\"b\":2}\n");
    }
}
