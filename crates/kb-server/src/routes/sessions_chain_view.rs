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
//! Derived per request, persisted nowhere. The view cache holds one entry per
//! chain, whose version is its members' `(artifact id, ended_at)` list; the
//! single-capture view of an ordinary session is built here too, so both have
//! one builder.

use super::sessions::{chain_parts, locate_captures, LocatedSession};
use crate::middleware::error_to_problem_json;
use crate::replay_cache::CacheKey;
use crate::state::KbHandles;
use axum::response::Response;
use kb_core::session_scrub::{scrub_transcript, ScrubOptions};
use kb_core::sessions::view::{session_view, SessionView, TailBlocks, ViewOptions};
use kb_core::storage::sqlite::SegmentPart;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The readable members of one chain.
pub(crate) struct ChainMembers {
    /// The kb holding the chain's first part.
    pub kb: String,
    /// `chain:<first part's artifact>` - which chain this is, whatever its state.
    pub identity: String,
    /// `chain:<artifact>@<ended_at>,...` - the chain's state. It changes
    /// whenever ANY member is re-captured or a part is added.
    pub key: String,
    /// The newest member's `ended_at` (the capture-generation proxy).
    pub mtime_unix: i64,
    /// The members' capture files, in chain order.
    pub paths: Vec<PathBuf>,
}

/// The contiguous prefix `1..k` (k >= 2) of `parts`, a session's chain as
/// `session_chain_parts` returned it.
fn contiguous(parts: &[SegmentPart]) -> Option<&[SegmentPart]> {
    let n = parts
        .iter()
        .enumerate()
        .take_while(|(i, p)| p.idx == *i as i64 + 1)
        .count();
    (n >= 2).then(|| &parts[..n])
}

/// The contiguous prefix `1..k` of a chain (k >= 2), resolved to capture files
/// in one batched read; `None` for an ordinary session, a chain with fewer than
/// two readable contiguous parts, or a member whose capture cannot be located.
pub(crate) async fn members(state: &Arc<KbHandles>, parts: &[SegmentPart]) -> Option<ChainMembers> {
    let parts = contiguous(parts)?;
    let ids: Vec<String> = parts.iter().map(|p| p.session_id.clone()).collect();
    let (captures, _) = locate_captures(state, &ids).await;
    join_members(parts, &captures)
}

fn join_members(
    parts: &[SegmentPart],
    captures: &HashMap<String, LocatedSession>,
) -> Option<ChainMembers> {
    let mut kb = String::new();
    let mut identity = String::new();
    let mut key = String::from("chain:");
    let mut mtime_unix = 0i64;
    let mut paths = Vec::with_capacity(parts.len());
    for p in parts {
        let (k, artifact_id, abs, m) = captures.get(&p.session_id)?;
        if kb.is_empty() {
            kb = k.clone();
            identity = format!("chain:{artifact_id}");
        }
        key.push_str(&format!("{artifact_id}@{m},"));
        mtime_unix = mtime_unix.max(*m);
        paths.push(abs.clone());
    }
    Some(ChainMembers {
        kb,
        identity,
        key,
        mtime_unix,
        paths,
    })
}

/// Everything `/view` has to know about a session before it can look in the
/// view cache.
pub(crate) struct SessionPlace {
    /// The newest capture of the id asked for.
    pub capture: LocatedSession,
    /// Its chain, in order.
    pub parts: Vec<SegmentPart>,
    /// The chain's readable members, when it has at least two.
    pub chain: Option<ChainMembers>,
}

/// Session ids kept before the memo starts over; an entry is a few hundred
/// bytes and a refill is two small reads.
const PLACES_CAP: usize = 256;

/// `session id -> (session epoch, place)`. A std mutex, never held across an
/// await (invariant #15).
#[derive(Default)]
pub(crate) struct SessionPlaces(Mutex<HashMap<String, (u64, Arc<SessionPlace>)>>);

impl SessionPlaces {
    fn get(&self, session_id: &str, epoch: u64) -> Option<Arc<SessionPlace>> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(session_id)
            .filter(|(at, _)| *at == epoch)
            .map(|(_, place)| Arc::clone(place))
    }

    fn put(&self, session_id: &str, epoch: u64, place: Arc<SessionPlace>) {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if g.len() >= PLACES_CAP && !g.contains_key(session_id) {
            g.clear();
        }
        g.insert(session_id.to_string(), (epoch, place));
    }
}

/// Locate `session_id`'s newest capture and its chain; `None` when no corpus
/// holds a capture of it. Answered from memory while no session was written
/// since the last call. An answer one of the corpora failed to contribute to is
/// used but not kept.
pub(crate) async fn place(state: &Arc<KbHandles>, session_id: &str) -> Option<Arc<SessionPlace>> {
    // Read before the lookups: a capture landing during them moves the epoch
    // on, so what they saw is kept under a value nobody will ask for.
    let epoch = state.session_epoch();
    if let Some(hit) = state.session_places.get(session_id, epoch) {
        return Some(hit);
    }
    let own = [session_id.to_string()];
    let ((mut captures, captures_ok), (parts, parts_ok)) =
        tokio::join!(locate_captures(state, &own), chain_parts(state, session_id));
    let capture = captures.remove(session_id)?;
    let (chain, chain_ok) = match contiguous(&parts) {
        Some(run) => {
            let ids: Vec<String> = run.iter().map(|p| p.session_id.clone()).collect();
            let (captures, ok) = locate_captures(state, &ids).await;
            (join_members(run, &captures), ok)
        }
        None => (None, true),
    };
    let place = Arc::new(SessionPlace {
        capture,
        parts,
        chain,
    });
    if captures_ok && parts_ok && chain_ok {
        state
            .session_places
            .put(session_id, epoch, Arc::clone(&place));
    }
    Some(place)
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
    join_captures(paths.iter().map(std::fs::read_to_string))
}

/// [`read_joined`] for captures that are read already, or as they are read.
pub(crate) fn join_captures<S: AsRef<str>>(
    captures: impl IntoIterator<Item = std::io::Result<S>>,
) -> std::io::Result<(String, TailBlocks)> {
    join_with_starts(captures).map(|(jsonl, tail, _)| (jsonl, tail))
}

/// [`join_captures`], and the line each part begins at.
pub(crate) fn join_with_starts<S: AsRef<str>>(
    captures: impl IntoIterator<Item = std::io::Result<S>>,
) -> std::io::Result<(String, TailBlocks, Vec<usize>)> {
    let mut jsonl = String::new();
    let mut starts = Vec::new();
    let mut lines = 0;
    let mut tail = TailBlocks::default();
    for (i, html) in captures.into_iter().enumerate() {
        let html = html?;
        let html = html.as_ref();
        let body = kb_core::sessions::recover_jsonl_from_capture(html).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "no transcript in capture")
        })?;
        let from = jsonl.len();
        append_part(&mut jsonl, &body, i > 0);
        starts.push(lines);
        lines += jsonl[from..].lines().count();
        let t = TailBlocks::from_html(html);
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
        // The last part of a chain counts the workflow agents of all of it, so
        // a later block replaces an earlier one: adding them would count twice.
        tail.workflows = t.workflows.or(tail.workflows);
    }
    Ok((jsonl, tail, starts))
}

/// Why a capture could not be decoded.
#[derive(Debug)]
pub(crate) enum CaptureError {
    Unreadable,
    NoTranscript,
    /// The blocking task did not finish.
    Failed(String),
}

impl CaptureError {
    /// The answer of a route that has nothing else to serve. `what` names the
    /// step that failed.
    pub fn into_response(self, session_id: &str, what: &str) -> Response {
        let error = match self {
            Self::Unreadable => {
                kb_core::Error::NotFound(format!("capture unreadable for session {session_id}"))
            }
            Self::NoTranscript => kb_core::Error::NotFound(format!(
                "no transcript in capture for session {session_id}"
            )),
            Self::Failed(e) => {
                tracing::warn!(session_id = %session_id, error = %e, "{what} joined with error");
                kb_core::Error::Internal(anyhow::anyhow!("{what} failed: {e}"))
            }
        };
        error_to_problem_json(&error)
    }
}

/// Blocking: one capture's `(html, transcript)`.
pub(crate) fn read_transcript(path: &Path) -> Result<(String, String), CaptureError> {
    let html = std::fs::read_to_string(path).map_err(|_| CaptureError::Unreadable)?;
    let jsonl =
        kb_core::sessions::recover_jsonl_from_capture(&html).ok_or(CaptureError::NoTranscript)?;
    Ok((html, jsonl))
}

/// A decoded transcript, as `/view` and the brief serve it.
pub(crate) struct ServedView {
    pub view: Arc<SessionView>,
    pub mtime_unix: i64,
    pub scrubbed: bool,
    pub redactions: u32,
}

/// The one view of the chain `m`; `None` when a member cannot be read.
/// `scrub`/`tag` are the request's redaction posture exactly as [`single_view`]
/// takes them.
pub(crate) async fn chain_view(
    state: &Arc<KbHandles>,
    m: &ChainMembers,
    scrub: ScrubOptions,
    tag: &str,
) -> Option<ServedView> {
    let key = CacheKey {
        kb: &m.kb,
        identity: &m.identity,
        version: &m.key,
        mtime_unix: m.mtime_unix,
        scrub: tag,
    };
    let paths = m.paths.clone();
    let read = move || read_joined(&paths).map_err(|_| CaptureError::Unreadable);
    serve(state, key, scrub, read).await.ok()
}

/// The view of one capture on its own.
pub(crate) async fn single_view(
    state: &Arc<KbHandles>,
    capture: &LocatedSession,
    scrub: ScrubOptions,
    tag: &str,
) -> Result<ServedView, CaptureError> {
    let (kb, artifact_id, abs, mtime_unix) = capture;
    let key = CacheKey::capture(kb, artifact_id, *mtime_unix, tag);
    let abs = abs.clone();
    let read = move || {
        let (html, jsonl) = read_transcript(&abs)?;
        Ok::<_, CaptureError>((jsonl, TailBlocks::from_html(&html)))
    };
    serve(state, key, scrub, read).await
}

/// The view cached under `key`, else the one `read`'s transcript makes: scrub
/// FIRST, then interpret (invariant #4), all of it off the async workers.
async fn serve<F>(
    state: &Arc<KbHandles>,
    key: CacheKey<'_>,
    scrub: ScrubOptions,
    read: F,
) -> Result<ServedView, CaptureError>
where
    F: FnOnce() -> Result<(String, TailBlocks), CaptureError> + Send + 'static,
{
    let mut built: Option<u32> = None;
    let build = async {
        let decoded = tokio::task::spawn_blocking(move || {
            let (jsonl, mut tail) = read()?;
            let bytes = jsonl.len();
            let (text, redactions) = if scrub.any() {
                let (text, report) = scrub_transcript(&jsonl, &scrub);
                let named = tail.workflows.as_mut().map_or(0, |w| w.scrub(&scrub));
                (text, report.total + named)
            } else {
                (jsonl, 0)
            };
            let view = session_view(&text, &tail, &ViewOptions::default());
            Ok::<_, CaptureError>((bytes, Arc::new(view), redactions))
        })
        .await
        .map_err(|e| CaptureError::Failed(e.to_string()))?;
        let (bytes, view, redactions) = decoded?;
        built = Some(redactions);
        Ok::<_, CaptureError>((bytes, view))
    };
    let view = state.view_cache.build_once(key, build).await?;
    // The count of what was redacted is known to the request that built the
    // view. A hit reports only that a layer was asked for.
    let (scrubbed, redactions) = match built {
        Some(n) => (n > 0, n),
        None => (scrub.any(), 0),
    };
    Ok(ServedView {
        view,
        mtime_unix: key.mtime_unix,
        scrubbed,
        redactions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capture_html(prompts: &[&str]) -> String {
        let lines: Vec<String> = prompts
            .iter()
            .enumerate()
            .map(|(i, prompt)| {
                serde_json::json!({
                    "type": "user", "sessionId": "s1", "promptSource": "typed",
                    "uuid": format!("{:08x}-0000-4000-8000-000000000000", i + 1),
                    "timestamp": format!("2026-06-01T10:{i:02}:00Z"),
                    "message": {"role": "user", "content": prompt},
                })
                .to_string()
            })
            .collect();
        let transcript = lines.join("\n");
        format!("<html><body><pre>{transcript}\n</pre></body></html>")
    }

    fn capture(path: &Path, mtime_unix: i64) -> LocatedSession {
        ("mem".into(), "art".into(), path.to_path_buf(), mtime_unix)
    }

    fn state(tmp: &tempfile::TempDir) -> Arc<KbHandles> {
        let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "views"));
        Arc::new(KbHandles::new("views".into(), paths, chrono::Utc::now()))
    }

    /// One session is decoded once per posture, a re-capture replaces what it
    /// held, and a build of the old capture that finishes last changes nothing.
    #[tokio::test]
    async fn a_session_is_decoded_once_per_posture_and_held_once() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state(&tmp);
        let key = format!("{}{}", "AKIA", "ABCDEFGHIJKLMNOP");
        let file = tmp.path().join("s1.html");
        std::fs::write(&file, capture_html(&[&format!("the key is {key}")])).unwrap();
        let first = capture(&file, 100);
        let (raw, secrets) = (ScrubOptions::default(), ScrubOptions::secrets_only());

        let (a, b, scrubbed) = tokio::join!(
            single_view(&state, &first, raw, ""),
            single_view(&state, &first, raw, ""),
            single_view(&state, &first, secrets, "s"),
        );
        let (a, b, scrubbed) = (a.unwrap(), b.unwrap(), scrubbed.unwrap());
        assert!(
            Arc::ptr_eq(&a.view, &b.view),
            "two cold requests, one build"
        );
        assert!(serde_json::to_string(&a.view.turns).unwrap().contains(&key));
        assert!(!serde_json::to_string(&scrubbed.view.turns)
            .unwrap()
            .contains(&key));
        assert!(scrubbed.scrubbed && scrubbed.redactions > 0);
        assert_eq!(state.view_cache.len(), 2, "one entry per posture");

        std::fs::write(&file, capture_html(&["later prompt"])).unwrap();
        let newer = capture(&file, 200);
        let new = single_view(&state, &newer, raw, "").await.unwrap();
        assert_eq!(new.mtime_unix, 200);
        assert!(serde_json::to_string(&new.view.turns)
            .unwrap()
            .contains("later prompt"));
        assert_eq!(state.view_cache.len(), 2, "the re-capture took its place");

        single_view(&state, &first, raw, "").await.unwrap();
        let again = single_view(&state, &newer, raw, "").await.unwrap();
        assert!(Arc::ptr_eq(&new.view, &again.view));
        assert_eq!(state.view_cache.len(), 2);
    }

    /// A chain is one session however often a part is captured or added.
    #[tokio::test]
    async fn a_growing_chain_holds_one_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state(&tmp);
        let part = |idx: i64| SegmentPart {
            session_id: format!("s1-{idx}"),
            artifact_id: format!("art-{idx}"),
            idx,
            started_at: 1,
            ended_at: 100 * idx,
            segment_of: (idx > 1).then(|| "s1-1".to_string()),
        };
        let parts = [part(1), part(2), part(3)];
        let mut captures = HashMap::new();
        for p in &parts {
            let file = tmp.path().join(format!("{}.html", p.idx));
            std::fs::write(&file, capture_html(&["a prompt"])).unwrap();
            let place = ("mem".to_string(), p.artifact_id.clone(), file, p.ended_at);
            captures.insert(p.session_id.clone(), place);
        }
        let raw = ScrubOptions::default();
        for k in [2, 3] {
            let m = join_members(&parts[..k], &captures).unwrap();
            let served = chain_view(&state, &m, raw, "").await.unwrap();
            assert_eq!(served.mtime_unix, 100 * k as i64);
            let hit = chain_view(&state, &m, raw, "").await.unwrap();
            assert!(Arc::ptr_eq(&served.view, &hit.view));
            assert_eq!(state.view_cache.len(), 1);
        }
    }

    #[tokio::test]
    async fn an_undecodable_capture_says_why_and_is_not_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state(&tmp);
        let file = tmp.path().join("s1.html");
        let place = capture(&file, 100);
        let raw = ScrubOptions::default();
        let gone = single_view(&state, &place, raw, "").await;
        assert!(matches!(gone, Err(CaptureError::Unreadable)));
        std::fs::write(&file, "<html><body>no transcript</body></html>").unwrap();
        let empty = single_view(&state, &place, raw, "").await;
        assert!(matches!(empty, Err(CaptureError::NoTranscript)));
        assert_eq!(state.view_cache.len(), 0);
        std::fs::write(&file, capture_html(&["a prompt"])).unwrap();
        assert!(single_view(&state, &place, raw, "").await.is_ok());
    }

    fn workflow_block(agents: &[(&str, &str)]) -> String {
        use kb_core::sessions::workflow_agents::*;
        let agents: Vec<WorkflowAgent> = agents
            .iter()
            .map(|(id, label)| WorkflowAgent {
                agent_id: id.to_string(),
                label: Some(label.to_string()),
                phase: None,
                model: None,
                state: WorkflowAgentState::Finished,
                tokens: 10,
                tool_calls: 1,
                errors: 0,
            })
            .collect();
        let totals = WorkflowTotals {
            agents: agents.len() as u32,
            tokens: 10 * agents.len() as u64,
            ..WorkflowTotals::default()
        };
        let run = WorkflowRun {
            run_id: "wf_1".into(),
            name: None,
            status: None,
            started_unix: None,
            totals,
            agents,
            not_listed: 0,
        };
        render_workflows_block(Some(&WorkflowsBlock {
            since_unix: 1,
            totals,
            runs: vec![run],
            ..WorkflowsBlock::default()
        }))
    }

    /// The last part of a chain has them all. A part that was the last one when
    /// it was stored may still have a list of its own: that is never added.
    #[test]
    fn a_chain_counts_its_workflow_agents_once() {
        let tmp = tempfile::tempdir().unwrap();
        let write = |name: &str, block: &str| {
            let html = capture_html(&["a prompt"]).replace("</body>", &format!("{block}</body>"));
            let file = tmp.path().join(name);
            std::fs::write(&file, html).unwrap();
            file
        };
        let first = write("1.html", &workflow_block(&[("a1", "one")]));
        let last = write("2.html", &workflow_block(&[("a1", "one"), ("a2", "two")]));
        let none = write("3.html", "");
        let agents = |paths: &[PathBuf]| {
            let (_, tail) = read_joined(paths).unwrap();
            tail.workflows.map(|w| (w.totals.agents, w.totals.tokens))
        };
        assert_eq!(agents(&[first.clone(), last.clone()]), Some((2, 20)));
        assert_eq!(agents(&[first, last, none.clone()]), Some((2, 20)));
        assert_eq!(agents(&[none]), None);
    }

    /// Invariant #4: a label is text of the session, so it is redacted as the
    /// transcript is.
    #[tokio::test]
    async fn a_label_is_redacted_when_the_reader_asks_for_it() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state(&tmp);
        let file = tmp.path().join("s1.html");
        let secret = format!("ghp_{}", "a1B2".repeat(9));
        let block = workflow_block(&[("a1", &format!("use {secret}"))]);
        let html = capture_html(&["a prompt"]).replace("</body>", &format!("{block}</body>"));
        std::fs::write(&file, html).unwrap();
        let place = capture(&file, 100);
        let label = |served: &ServedView| {
            let w = served.view.workflow_agents.as_ref().unwrap();
            w.runs[0].agents[0].label.clone().unwrap()
        };
        let raw = single_view(&state, &place, ScrubOptions::default(), "").await;
        assert!(label(&raw.unwrap()).contains(&secret));
        let safe = ScrubOptions::secrets_only();
        let safe = single_view(&state, &place, safe, "s").await.unwrap();
        assert!(!label(&safe).contains(&secret));
        assert_eq!(safe.redactions, 1);
    }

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
