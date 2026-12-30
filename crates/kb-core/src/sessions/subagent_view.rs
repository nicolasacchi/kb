//! One subagent's conversation, read out of its parent session's capture.
//!
//! A capture holds every subagent sidecar twice: a digest row in the
//! [`super::SUBAGENTS_BLOCK_ID`] block (the rows `fields=subagents` of
//! `GET /api/sessions/{sid}/view` serves) and the sidecar's own JSONL in the
//! [`super::SIDECAR_TEXT_BLOCK_ID`] block, capped per agent and in total.
//! [`subagent_text`] finds one agent's stored lines and undoes the cap's cut;
//! the caller feeds them to the ONE interpreter
//! ([`super::view::session_view`]), exactly as it feeds the main transcript.
//! Nothing here reads a record or builds a turn.
//!
//! **The stored lines are Claude-shaped for every harness.** A Claude Code
//! sidecar is stored as the harness wrote it. The omp capture adapter
//! translates each sidecar with the same program it runs over the main
//! transcript before `kb sessions capture` walks the sidecar directory, so an
//! omp sidecar is stored already translated (an `adapter-meta` line, then the
//! lines [`super::omp_tail`] also emits) and needs no adapter on the way out.
//!
//! **The cap.** A sidecar over its budget is stored as a head slice, one
//! marker line and a tail slice (`sessions::sidecar_truncation_marker`). Both
//! slices are cut at a byte count, so the line on either side of the marker
//! may be torn. The marker goes, a torn line goes, and every whole line stays
//! in file order. The agents of one capture also share a total budget in id
//! order: an agent stored after it is spent is the marker alone, a cut
//! transcript with no line left.
//!
//! Pure: no I/O, no clock. Derived per request, persisted nowhere.

use serde::Serialize;

use super::{extract_sidecar_text_block, extract_sidecar_text_of, extract_subagents_block};

/// What an `?agent=` read of `GET /api/sessions/{sid}/view` says about the
/// subagent whose turns it served.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SubagentViewInfo {
    /// The `agent_id` of the subagent row the turns belong to.
    pub agent: String,
    /// False when the capture has the row but stores no transcript text for it.
    pub available: bool,
    /// True when the capture cap cut the stored text. The whole lines on both
    /// sides of the cut are served.
    pub truncated: bool,
}

/// The text before the dropped-byte count of the capture's cut marker line.
const CUT_OPEN: &str = "\n[kb-sidecar-text: truncated ";
/// The text after it.
const CUT_CLOSE: &str = " bytes]\n";

/// What one capture holds for one subagent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubagentText {
    /// No row of the capture's subagent digest names the agent.
    NoRow,
    /// The row exists and the capture stores no text for it (a capture
    /// written before the sidecar-text block existed).
    NoText,
    /// The stored lines, whole lines only, each newline-terminated.
    Stored {
        jsonl: String,
        /// The capture cap cut the text.
        truncated: bool,
    },
}

/// Look `agent` up in one capture's HTML. `agent` is a row's `agent_id`
/// exactly as the digest block (and so `fields=subagents`) carries it; a
/// label that only the text block knows (a workflow journal) is not a row.
/// When two sidecars share an id the first stored one is read.
pub fn subagent_text(html: &str, agent: &str) -> SubagentText {
    let has_row = extract_subagents_block(html)
        .is_some_and(|block| block.agents.iter().any(|a| a.agent_id == agent));
    if !has_row {
        return SubagentText::NoRow;
    }
    match extract_sidecar_text_of(html, agent) {
        None => SubagentText::NoText,
        Some(text) => {
            let (jsonl, truncated) = whole_lines(text);
            SubagentText::Stored { jsonl, truncated }
        }
    }
}

/// The stored lines of every subagent of one capture, as `(agent_id, lines)` in
/// the order of the file: for each what [`subagent_text`] answers as `Stored`.
/// The first one of two with the same id.
pub fn stored_subagents(html: &str) -> Vec<(String, String)> {
    let Some(rows) = extract_subagents_block(html) else {
        return Vec::new();
    };
    let mut open: std::collections::HashSet<&str> =
        rows.agents.iter().map(|a| a.agent_id.as_str()).collect();
    extract_sidecar_text_block(html)
        .into_iter()
        .filter(|(agent, _)| open.remove(agent.as_str()))
        .map(|(agent, text)| (agent, whole_lines(text).0))
        .collect()
}

/// The byte range of the cut marker in one agent's stored text. A real
/// newline never sits inside a JSONL record, so the marker can only match at
/// the start of a line.
fn find_cut(stored: &str) -> Option<std::ops::Range<usize>> {
    stored.match_indices(CUT_OPEN).find_map(|(at, _)| {
        let rest = &stored[at + CUT_OPEN.len()..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        (digits > 0 && rest[digits..].starts_with(CUT_CLOSE))
            .then(|| at..at + CUT_OPEN.len() + digits + CUT_CLOSE.len())
    })
}

/// One agent's stored text as whole lines, and whether the cap cut it.
fn whole_lines(stored: String) -> (String, bool) {
    let Some(cut) = find_cut(&stored) else {
        return (stored, false);
    };
    let (head, tail) = (&stored[..cut.start], &stored[cut.end..]);
    let mut out = String::with_capacity(head.len() + tail.len() + 1);
    let (whole, last) = match head.rfind('\n') {
        Some(i) => head.split_at(i + 1),
        None => ("", head),
    };
    out.push_str(whole);
    push_if_whole(&mut out, last);
    let (first, rest) = match tail.find('\n') {
        Some(i) => (&tail[..i], &tail[i + 1..]),
        None => (tail, ""),
    };
    push_if_whole(&mut out, first);
    out.push_str(rest);
    (out, true)
}

/// Keep a line that sits beside the cut only when it is a whole JSON value.
/// A slice that ends or starts inside a record leaves its braces unbalanced,
/// so a torn record never parses; a cut that fell on a line boundary leaves
/// the line whole and it stays.
fn push_if_whole(out: &mut String, line: &str) {
    let t = line.trim();
    if !t.is_empty() && serde_json::from_str::<serde::de::IgnoredAny>(t).is_ok() {
        out.push_str(line);
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::omp_tail::OmpTailTranslator;
    use crate::sessions::view::{
        session_view, turn_id_from_uuid, Item, Role, TailBlocks, Turn, ViewOptions,
    };
    use crate::sessions::{
        extract_sidecar_text_block, parse_subagent_jsonl, render_sidecar_text_block,
        replace_sidecar_text_block, replace_subagents_block, sidecar_head_tail_split,
        sidecar_truncation_marker, SIDECAR_TEXT_AGENT_CAP_BYTES, SIDECAR_TEXT_TOTAL_CAP_BYTES,
    };
    use serde_json::json;

    const MAIN: &str = concat!(
        r#"{"type":"user","message":{"role":"user","content":"delegate it"},"uuid":"99999999-0000-4000-8000-000000000001","sessionId":"parent-1"}"#,
        "\n",
    );

    fn claude_sidecar() -> String {
        [
            json!({"parentUuid": null, "isSidechain": true, "agentId": "a1", "type": "user",
                   "message": {"role": "user", "content": "find the widget"},
                   "uuid": "aaaaaaaa-0000-4000-8000-000000000001", "sessionId": "parent-1"}),
            json!({"isSidechain": true, "agentId": "a1", "type": "assistant", "requestId": "req_1",
                   "message": {"role": "assistant", "model": "model-x", "content": [
                       {"type": "tool_use", "id": "toolu_1", "name": "Read",
                        "input": {"file_path": "/work/widget.py"}}]},
                   "uuid": "aaaaaaaa-0000-4000-8000-000000000002", "sessionId": "parent-1"}),
            json!({"isSidechain": true, "agentId": "a1", "type": "user",
                   "message": {"role": "user", "content": [
                       {"type": "tool_result", "tool_use_id": "toolu_1", "content": "widget body"}]},
                   "uuid": "aaaaaaaa-0000-4000-8000-000000000003", "sessionId": "parent-1"}),
            json!({"isSidechain": true, "agentId": "a1", "type": "assistant", "requestId": "req_2",
                   "message": {"role": "assistant", "model": "model-x", "content": [
                       {"type": "text", "text": "The widget is fine."}]},
                   "uuid": "aaaaaaaa-0000-4000-8000-000000000004", "sessionId": "parent-1"}),
        ]
        .iter()
        .map(|v| format!("{v}\n"))
        .collect()
    }

    /// A capture as `kb sessions capture` writes it: the main `<pre>`, the
    /// digest block, and (with `text`) the sidecar-text block labelled with
    /// each digest's own agent id.
    fn capture(sidecars: &[(&str, &str)], text: bool) -> String {
        let esc = MAIN
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let base = format!("<html><body><pre>{esc}</pre>\n</body></html>");
        let digests: Vec<_> = sidecars
            .iter()
            .map(|(stem, raw)| parse_subagent_jsonl(raw, stem))
            .collect();
        let html = replace_subagents_block(&base, &digests);
        if !text {
            return html;
        }
        let pairs: Vec<(String, String)> = digests
            .iter()
            .zip(sidecars)
            .map(|(d, (_, raw))| (d.agent_id.clone(), raw.to_string()))
            .collect();
        replace_sidecar_text_block(&html, render_sidecar_text_block(&pairs))
    }

    fn turns(jsonl: &str) -> Vec<Turn> {
        session_view(jsonl, &TailBlocks::default(), &ViewOptions::default()).turns
    }

    fn stored(html: &str, agent: &str) -> (String, bool) {
        match subagent_text(html, agent) {
            SubagentText::Stored { jsonl, truncated } => (jsonl, truncated),
            other => panic!("expected stored text for {agent}, got {other:?}"),
        }
    }

    fn prose(turns: &[Turn]) -> Vec<&str> {
        turns
            .iter()
            .flat_map(|t| &t.items)
            .filter_map(|i| match i {
                Item::Prose { text } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_claude_sidecar_reads_back_whole_and_the_engine_turns_it() {
        let raw = claude_sidecar();
        let html = capture(&[("a1", raw.as_str())], true);
        let (jsonl, truncated) = stored(&html, "a1");
        assert_eq!(jsonl, raw, "an uncapped sidecar is stored verbatim");
        assert!(!truncated);

        let got = turns(&jsonl);
        assert_eq!(
            got.iter().map(|t| t.role).collect::<Vec<_>>(),
            vec![Role::Human, Role::Assistant, Role::Assistant],
            "the result carrier folds into its call and is not a turn"
        );
        assert_eq!(
            got[0].id,
            turn_id_from_uuid("aaaaaaaa-0000-4000-8000-000000000001")
        );
        assert_eq!(prose(&got), vec!["find the widget", "The widget is fine."]);
        assert!(got.iter().all(|t| t.sidechain));
        let call = got[1].items.iter().find_map(|i| match i {
            Item::ToolCall { name, result, .. } => Some((name.as_str(), result.is_some())),
            _ => None,
        });
        assert_eq!(call, Some(("Read", true)), "the call carries its result");
    }

    #[test]
    fn every_stored_subagent_is_listed_once_and_only_with_a_row() {
        let raw = claude_sidecar();
        let html = capture(&[("a1", raw.as_str())], true);
        assert_eq!(stored_subagents(&html), [("a1".to_string(), raw.clone())]);
        // Text that no row names cannot be opened, so it is not listed.
        let others = [
            ("journal".to_string(), raw.clone()),
            ("a1".into(), raw.clone()),
        ];
        let twice: Vec<_> = others.iter().chain([&others[1]]).cloned().collect();
        let html = replace_sidecar_text_block(&html, render_sidecar_text_block(&twice));
        assert_eq!(stored_subagents(&html), [("a1".to_string(), raw)]);
        assert!(stored_subagents("<pre>no blocks</pre>").is_empty());
    }

    #[test]
    fn the_same_stored_text_gives_the_same_turn_ids() {
        let raw = claude_sidecar();
        let html = capture(&[("a1", raw.as_str())], true);
        let ids = |html: &str| -> Vec<String> {
            turns(&stored(html, "a1").0)
                .into_iter()
                .map(|t| t.id)
                .collect()
        };
        assert_eq!(ids(&html), ids(&html));
        assert_eq!(ids(&html).len(), 3);
    }

    /// The omp capture stores a sidecar already translated. The translator
    /// here is the Rust twin of the capture's program, used only to produce
    /// the lines a capture holds.
    #[test]
    fn an_omp_sidecar_is_stored_translated_and_reads_the_same_way() {
        let sid = "0a1b2c3d-1111-4222-8333-444455556666";
        let native = [
            json!({"type": "session", "version": 3, "id": sid, "cwd": "/work/demo"}),
            json!({"type": "message", "id": "00000001", "parentId": null,
                   "timestamp": "2026-08-24T11:05:01.000Z",
                   "message": {"role": "user", "content": [
                       {"type": "text", "text": "investigate the widget module"}]}}),
            json!({"type": "message", "id": "00000002", "parentId": "00000001",
                   "timestamp": "2026-08-24T11:05:02.000Z",
                   "message": {"role": "assistant", "model": "prov/model-x", "content": [
                       {"type": "toolCall", "id": "call_1", "name": "read",
                        "arguments": {"path": "/work/widget.py"}}]}}),
            json!({"type": "message", "id": "00000003", "parentId": "00000002",
                   "timestamp": "2026-08-24T11:05:03.000Z",
                   "message": {"role": "toolResult", "toolCallId": "call_1", "toolName": "read",
                               "isError": false,
                               "content": [{"type": "text", "text": "widget body"}]}}),
            json!({"type": "message", "id": "00000004", "parentId": "00000003",
                   "timestamp": "2026-08-24T11:05:04.000Z",
                   "message": {"role": "assistant", "model": "prov/model-x", "content": [
                       {"type": "text", "text": "Investigated, the widget looks fine."}]}}),
        ]
        .iter()
        .map(|v| format!("{v}\n"))
        .collect::<String>();
        let translated = OmpTailTranslator::new(sid, "/work/demo").push(&native);
        assert!(!translated.reset);
        let meta = json!({"sessionId": sid, "type": "adapter-meta", "adapter": "kb-capture-omp/1",
                          "harness": "omp", "cwd": "/work/demo"});
        let raw = format!("{meta}\n{}", translated.lines);

        let html = capture(&[("Explorer", raw.as_str())], true);
        let (jsonl, truncated) = stored(&html, "Explorer");
        assert_eq!(jsonl, raw);
        assert!(!truncated);

        let got = turns(&jsonl);
        assert_eq!(
            got.iter().map(|t| t.role).collect::<Vec<_>>(),
            vec![Role::Human, Role::Assistant, Role::Assistant]
        );
        assert_eq!(
            prose(&got),
            vec![
                "investigate the widget module",
                "Investigated, the widget looks fine."
            ]
        );
        assert_eq!(
            got[0].id,
            turn_id_from_uuid("00000001-1111-4222-8333-444455556666"),
            "the id the capture mints for the entry"
        );
        assert!(got[1]
            .items
            .iter()
            .any(|i| matches!(i, Item::ToolCall { name, result: Some(_), .. } if name == "Read")));
    }

    #[test]
    fn an_agent_no_digest_row_names_is_no_row() {
        let raw = claude_sidecar();
        let html = capture(&[("a1", raw.as_str())], true);
        assert_eq!(subagent_text(&html, "nobody"), SubagentText::NoRow);
        assert_eq!(subagent_text(&html, ""), SubagentText::NoRow);
        assert_eq!(
            subagent_text("<html><body><pre></pre></body></html>", "a1"),
            SubagentText::NoRow,
            "a capture without sidecars"
        );
    }

    /// The text block also carries evidence that is not a subagent (a
    /// workflow journal). It has text and no row, so it is not served.
    #[test]
    fn a_text_block_label_without_a_digest_row_is_no_row() {
        let raw = claude_sidecar();
        let base = capture(&[("a1", raw.as_str())], false);
        let block = render_sidecar_text_block(&[
            ("a1".to_string(), raw.clone()),
            ("workflow:wf_1".to_string(), "{\"step\":1}\n".to_string()),
        ]);
        let html = replace_sidecar_text_block(&base, block);
        assert_eq!(subagent_text(&html, "workflow:wf_1"), SubagentText::NoRow);
        assert_eq!(stored(&html, "a1").0, raw);
    }

    #[test]
    fn a_row_without_stored_text_is_no_text() {
        let raw = claude_sidecar();
        let html = capture(&[("a1", raw.as_str())], false);
        assert_eq!(subagent_text(&html, "a1"), SubagentText::NoText);
    }

    #[test]
    fn each_agent_reads_its_own_text() {
        let a1 = claude_sidecar();
        let a2 = a1
            .replace("\"a1\"", "\"a2\"")
            .replace("aaaaaaaa-", "bbbbbbbb-")
            .replace("The widget is fine.", "Second agent done.");
        let html = capture(&[("a1", a1.as_str()), ("a2", a2.as_str())], true);
        assert_eq!(stored(&html, "a1").0, a1);
        assert_eq!(stored(&html, "a2").0, a2);
    }

    /// Reading one agent decodes that entry alone, and it must be the entry
    /// the whole-block parse returns: ids and text that need unescaping.
    #[test]
    fn one_entry_decodes_exactly_as_the_whole_block_does() {
        let pairs = vec![
            (
                "a&b \"q\" <c>".to_string(),
                "{\"t\":\"x < y && z > w\"}\n".to_string(),
            ),
            ("plain".to_string(), "{\"t\":\"&amp; stays\"}\n".to_string()),
        ];
        let html = replace_sidecar_text_block(
            "<html><body><pre></pre>\n</body></html>",
            render_sidecar_text_block(&pairs),
        );
        assert_eq!(extract_sidecar_text_block(&html), pairs);
        for (id, text) in &pairs {
            assert_eq!(extract_sidecar_text_of(&html, id).as_ref(), Some(text));
        }
        assert_eq!(extract_sidecar_text_of(&html, "absent"), None);
        assert_eq!(extract_sidecar_text_of("<html></html>", "plain"), None);
    }

    /// Through the real capture writer: the agents share one total budget in
    /// id order, so an agent that sorts after the budget is spent is stored
    /// as the marker alone. That is a transcript with a row, with text, cut
    /// whole: no line survives and the cut is reported.
    #[test]
    fn an_agent_past_the_total_cap_is_stored_cut_whole() {
        let filler = "x".repeat(SIDECAR_TEXT_AGENT_CAP_BYTES);
        let spenders = SIDECAR_TEXT_TOTAL_CAP_BYTES.div_ceil(SIDECAR_TEXT_AGENT_CAP_BYTES);
        let last = claude_sidecar().replace("\"a1\"", "\"z-last\"");
        let mut pairs: Vec<(String, String)> = (0..spenders)
            .map(|i| (format!("b{i:02}"), filler.clone()))
            .collect();
        pairs.push(("z-last".to_string(), last.clone()));
        let base = capture(&[("z-last", last.as_str())], false);
        let html = replace_sidecar_text_block(&base, render_sidecar_text_block(&pairs));

        assert_eq!(
            subagent_text(&html, "z-last"),
            SubagentText::Stored {
                jsonl: String::new(),
                truncated: true
            }
        );
        assert!(
            turns("").is_empty(),
            "the engine turns no line into no turn"
        );
    }

    #[test]
    fn the_cut_marker_is_the_one_the_capture_writes() {
        for dropped in [0usize, 7, 1_234_567] {
            let marker = sidecar_truncation_marker(dropped);
            assert_eq!(find_cut(&marker), Some(0..marker.len()), "{marker:?}");
        }
        assert_eq!(
            find_cut("{\"a\":1}\n[kb-sidecar-text: truncated many bytes]\n"),
            None
        );
        assert_eq!(find_cut(&claude_sidecar()), None);
    }

    fn prompt_line(i: usize, pad: usize) -> String {
        let v = json!({"type": "user", "uuid": format!("{i:08x}-0000-4000-8000-000000000000"),
                       "message": {"role": "user", "content": format!("p{i} {}", "x".repeat(pad))}});
        v.to_string()
    }

    /// Through the real capture writer: a sidecar over the per-agent cap is
    /// stored head, marker, tail. Every whole line on either side of the cut
    /// comes back, the two torn lines and the marker do not, and the engine
    /// turns exactly those lines.
    #[test]
    fn a_capped_sidecar_keeps_every_whole_line_and_says_truncated() {
        let lines: Vec<String> = (0..2600).map(|i| prompt_line(i, 900)).collect();
        let raw: String = lines.iter().map(|l| format!("{l}\n")).collect();
        assert!(raw.len() > SIDECAR_TEXT_AGENT_CAP_BYTES);

        let (head_len, tail_len) = sidecar_head_tail_split(SIDECAR_TEXT_AGENT_CAP_BYTES);
        let tail_start = raw.len() - tail_len;
        let mut expected = String::new();
        let mut expected_ids = Vec::new();
        let (mut before, mut after, mut at) = (0usize, 0usize, 0usize);
        for (i, l) in lines.iter().enumerate() {
            let (start, end) = (at, at + l.len());
            at = end + 1;
            let in_head = end <= head_len;
            let in_tail = start >= tail_start;
            if in_head || in_tail {
                expected.push_str(l);
                expected.push('\n');
                expected_ids.push(turn_id_from_uuid(&format!(
                    "{i:08x}-0000-4000-8000-000000000000"
                )));
            }
            before += usize::from(in_head);
            after += usize::from(in_tail);
        }
        assert!(before > 0 && after > 0 && before + after < lines.len());

        let html = capture(&[("big", raw.as_str())], true);
        let (jsonl, truncated) = stored(&html, "big");
        assert!(truncated);
        assert_eq!(jsonl.len(), expected.len());
        assert!(jsonl == expected, "whole lines only, in file order");

        let got: Vec<String> = turns(&jsonl).into_iter().map(|t| t.id).collect();
        assert_eq!(got, expected_ids);
    }

    #[test]
    fn a_torn_line_on_either_side_of_the_cut_is_dropped() {
        let l: Vec<String> = (0..4).map(|i| prompt_line(i, 20)).collect();
        // The head ends inside line 1 and the tail starts inside line 2.
        let torn = format!(
            "{}\n{}{}{}\n{}\n",
            l[0],
            &l[1][..10],
            sidecar_truncation_marker(99),
            &l[2][10..],
            l[3]
        );
        assert_eq!(
            whole_lines(torn),
            (format!("{}\n{}\n", l[0], l[3]), true),
            "the torn halves and the marker are gone"
        );
    }

    #[test]
    fn a_cut_on_line_boundaries_drops_no_line() {
        let l: Vec<String> = (0..4).map(|i| prompt_line(i, 20)).collect();
        // The head ends right after line 1's text; the tail starts at line 3.
        let clean = format!(
            "{}\n{}{}{}\n",
            l[0],
            l[1],
            sidecar_truncation_marker(l[2].len() + 2),
            l[3]
        );
        assert_eq!(
            whole_lines(clean),
            (format!("{}\n{}\n{}\n", l[0], l[1], l[3]), true)
        );
        // The head ends on a newline: an empty line sits before the marker.
        let after_newline = format!("{}\n{}{}\n", l[0], sidecar_truncation_marker(5), l[3]);
        assert_eq!(
            whole_lines(after_newline),
            (format!("{}\n{}\n", l[0], l[3]), true)
        );
    }

    /// A budget of zero (the total cap was spent by earlier agents) stores
    /// the marker alone: no line, and the cut is still reported.
    #[test]
    fn a_marker_alone_is_an_empty_truncated_transcript() {
        assert_eq!(
            whole_lines(sidecar_truncation_marker(4096)),
            (String::new(), true)
        );
        assert_eq!(whole_lines(String::new()), (String::new(), false));
    }

    #[test]
    fn the_info_serialises_as_three_plain_members() {
        let info = SubagentViewInfo {
            agent: "a1".to_string(),
            available: true,
            truncated: false,
        };
        assert_eq!(
            serde_json::to_string(&info).unwrap(),
            r#"{"agent":"a1","available":true,"truncated":false}"#
        );
    }
}
