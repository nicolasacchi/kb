//! Tests for `kb sessions segment-plan --harness claude`. Synthetic Claude
//! transcripts only, built by `Tx` with EXACT line sizes so every cut-rule test
//! states its arithmetic. No real transcript text appears anywhere.

use super::*;

/// One synthetic Claude Code transcript.
struct Tx {
    lines: Vec<String>,
    n: u32,
    /// The uuid of the last chained record (the next record's parent).
    tip: Option<String>,
}

/// A record whose whole line (with newline) is exactly `total` bytes.
fn sized(mk: &dyn Fn(usize) -> Value, total: usize) -> String {
    let base = mk(0).to_string().len() + 1;
    assert!(total >= base, "line of {total} bytes cannot hold {base}");
    mk(total - base).to_string()
}

fn pad(n: usize) -> String {
    "x".repeat(n)
}

impl Tx {
    fn new() -> Tx {
        Tx {
            lines: Vec::new(),
            n: 0,
            tip: None,
        }
    }

    fn uuid(&mut self) -> String {
        self.n += 1;
        format!("u-{:05}", self.n)
    }

    /// A human prompt of exactly `total` bytes, chained to the tip.
    fn human(&mut self, total: usize) -> String {
        let id = self.uuid();
        let parent = self.tip.clone();
        let sid = "sess-synth";
        let line = sized(
            &|p| {
                json!({"type": "user", "uuid": id, "parentUuid": parent, "sessionId": sid,
                       "cwd": "/c", "timestamp": format!("2026-01-01T00:00:{:02}.000Z", self.n % 60),
                       "message": {"role": "user", "content": format!("prompt {}", pad(p))}})
            },
            total,
        );
        self.lines.push(line);
        self.tip = Some(id.clone());
        id
    }

    /// An assistant record, optionally issuing one tool call.
    fn assistant(&mut self, total: usize, tool: Option<&str>) -> String {
        let id = self.uuid();
        let parent = self.tip.clone();
        let line = sized(
            &|p| {
                let mut blocks = vec![json!({"type": "text", "text": pad(p)})];
                if let Some(t) = tool {
                    blocks.push(json!({"type": "tool_use", "id": t, "name": "Bash", "input": {}}));
                }
                json!({"type": "assistant", "uuid": id, "parentUuid": parent,
                       "sessionId": "sess-synth", "message": {"role": "assistant", "content": blocks}})
            },
            total,
        );
        self.lines.push(line);
        self.tip = Some(id.clone());
        id
    }

    /// The tool_result carrier answering `tool`.
    fn result(&mut self, total: usize, tool: &str) -> String {
        let id = self.uuid();
        let parent = self.tip.clone();
        let line = sized(
            &|p| {
                json!({"type": "user", "uuid": id, "parentUuid": parent, "sessionId": "sess-synth",
                       "toolUseResult": {"stdout": pad(p)},
                       "message": {"role": "user", "content": [
                           {"type": "tool_result", "tool_use_id": tool, "content": "ok"}]}})
            },
            total,
        );
        self.lines.push(line);
        self.tip = Some(id.clone());
        id
    }

    /// A record that is not on the parentUuid chain.
    fn snapshot(&mut self) {
        self.lines.push(
            json!({"type": "file-history-snapshot", "messageId": "m", "snapshot": {}}).to_string(),
        );
    }

    /// A compact boundary: starts a new chain at `logicalParentUuid`.
    fn boundary(&mut self) -> String {
        let logical = self.tip.clone();
        self.boundary_to(logical.as_deref())
    }

    /// A compact boundary naming `logical`, which need not be in the file.
    fn boundary_to(&mut self, logical: Option<&str>) -> String {
        let id = self.uuid();
        self.lines.push(
            json!({"type": "system", "subtype": "compact_boundary", "uuid": id,
                   "parentUuid": null, "logicalParentUuid": logical,
                   "sessionId": "sess-synth"})
            .to_string(),
        );
        self.tip = Some(id.clone());
        id
    }

    fn last_prompt(&mut self, leaf: &str) {
        self.lines.push(
            json!({"type": "last-prompt", "lastPrompt": "p", "leafUuid": leaf, "sessionId": "sess-synth"})
                .to_string(),
        );
    }

    /// `turns` full turns: human, a tool call, its result, an answer; each
    /// record `rec` bytes.
    fn turns(&mut self, turns: usize, rec: usize) {
        for i in 0..turns {
            self.snapshot();
            self.human(rec);
            let tool = format!("tool-{}-{}", self.n, i);
            self.assistant(rec, Some(&tool));
            self.result(rec, &tool);
            self.assistant(rec, None);
        }
    }

    /// One turn whose three calls run in parallel, as Claude Code writes it: a
    /// record per call, each the parent of the next, and each result a child of
    /// its OWN call. Only the last result is on the chain.
    fn parallel_turn(&mut self, rec: usize) -> String {
        let prompt = self.human(rec);
        let calls: Vec<(String, String)> = (0..3)
            .map(|i| {
                let tool = format!("par-{}-{i}", self.n);
                (self.assistant(rec, Some(&tool)), tool)
            })
            .collect();
        for (call, tool) in calls {
            self.tip = Some(call);
            self.result(rec, &tool);
        }
        self.assistant(rec, None);
        prompt
    }

    fn text(&self) -> String {
        let mut s = self.lines.join("\n");
        s.push('\n');
        s
    }
}

fn opts(target: u64) -> COpts {
    COpts {
        target_bytes: target,
        adapter_ver: "t1".to_string(),
        print_chain: true,
        write_state: true,
    }
}

fn plan(src: &Path, state: &Path, target: u64) -> ClaudePlan {
    plan_file_claude(src, state, &opts(target)).unwrap()
}

/// The JSON of the source line that starts at `offset`.
fn line_at(src: &Path, offset: u64) -> Value {
    let bytes = std::fs::read(src).unwrap();
    let rest = &bytes[offset as usize..];
    let end = rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len());
    serde_json::from_slice(&rest[..end]).unwrap()
}

fn emitted(src: &Path, p: &ClaudePlan) -> Vec<u8> {
    let mut all = Vec::new();
    for i in 1..=p.parts.len() {
        emit_part_claude(src, p, i, &mut all).unwrap();
    }
    all
}

fn rig(text: &str) -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("s.jsonl");
    std::fs::write(&src, text).unwrap();
    let state = dir.path().join("state");
    (dir, src, state)
}

#[test]
fn cuts_land_only_before_human_prompts_and_the_parts_reassemble_the_source() {
    let mut tx = Tx::new();
    tx.turns(12, 400);
    let text = tx.text();
    let (_d, src, state) = rig(&text);
    let p = plan(&src, &state, 3000);
    assert!(p.parts.len() >= 3, "{}", p.json);
    assert_eq!(p.parts[0].start_offset, 0);
    for w in p.parts.windows(2) {
        assert_eq!(w[0].end_offset, w[1].start_offset, "parts are contiguous");
    }
    assert_eq!(p.parts.last().unwrap().end_offset, text.len() as u64);
    for part in p.parts.iter().skip(1) {
        let rec = line_at(&src, part.start_offset);
        assert_eq!(rec["type"], "user", "a part starts at a prompt");
        assert!(
            rec["message"]["content"].is_string() && rec.get("toolUseResult").is_none(),
            "a part never starts at a tool_result carrier: {rec}"
        );
    }
    assert_eq!(emitted(&src, &p), text.as_bytes(), "emit is byte-verbatim");
    assert_eq!(p.json["harness"], "claude");
    assert_eq!(p.json["schema"], "segment-plan/1");
    assert_eq!(p.json["session_id"], "sess-synth");
}

#[test]
fn a_tool_call_still_waiting_for_its_result_blocks_the_cut() {
    // target 1000: H1 at 600 would be the chosen cut, but a tool call issued
    // since the previous prompt is unanswered when H1 arrives, so H1 is not a
    // legal cut and the first legal prompt past the target (H2) wins.
    let mut tx = Tx::new();
    tx.human(300);
    tx.assistant(300, Some("tool-open"));
    let h1 = tx.human(300);
    tx.assistant(300, None);
    let h2 = tx.human(300);
    tx.assistant(300, None);
    tx.human(300);
    tx.assistant(300, None);
    let (_d, src, state) = rig(&tx.text());
    let p = plan(&src, &state, 1000);
    assert!(p.parts.len() >= 2, "{}", p.json);
    let starts: Vec<String> = p
        .parts
        .iter()
        .skip(1)
        .map(|x| {
            line_at(&src, x.start_offset)["uuid"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert!(
        !starts.contains(&h1),
        "cut at the unanswered-call prompt: {starts:?}"
    );
    assert_eq!(starts[0], h2, "{}", p.json);
}

#[test]
fn a_tool_call_and_its_result_are_never_split() {
    // Every turn here is human, tool call, result, answer. Sweep the target so
    // the preferred cut walks across every record: no part may begin at a
    // tool_result carrier or an assistant record.
    let mut tx = Tx::new();
    tx.turns(10, 350);
    let text = tx.text();
    for target in (900..4000).step_by(137) {
        let (_d, src, state) = rig(&text);
        let p = plan(&src, &state, target);
        for part in p.parts.iter().skip(1) {
            let rec = line_at(&src, part.start_offset);
            assert_eq!(rec["type"], "user", "target {target}");
            assert!(rec.get("toolUseResult").is_none(), "target {target}: {rec}");
        }
    }
}

#[test]
fn a_rewound_branch_is_never_a_cut() {
    // u1 a1 | dead branch: u2d a2d | live branch: u2 a2 ... The dead prompt sits
    // exactly where the cut rule would like it; it must not be chosen.
    let mut tx = Tx::new();
    tx.human(300);
    let a1 = tx.assistant(300, None);
    let dead = tx.human(300);
    tx.assistant(300, None);
    tx.tip = Some(a1);
    let live = tx.human(300);
    tx.assistant(300, None);
    tx.human(300);
    let leaf = tx.assistant(300, None);
    tx.last_prompt(&leaf);
    let (_d, src, state) = rig(&tx.text());
    let p = plan(&src, &state, 1000);
    assert!(p.parts.len() >= 2, "{}", p.json);
    for part in p.parts.iter().skip(1) {
        let uuid = line_at(&src, part.start_offset)["uuid"]
            .as_str()
            .unwrap()
            .to_string();
        assert_ne!(uuid, dead, "cut at a record the conversation left");
    }
    let first = line_at(&src, p.parts[1].start_offset)["uuid"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(first, live, "{}", p.json);
}

#[test]
fn turns_written_after_the_last_prompt_record_still_have_legal_cuts() {
    // `last-prompt` names the leaf as of ITS write; the newest turns continue
    // that leaf and are written behind it. They are on the conversation, so
    // the newest stretch must not become one uncuttable part.
    let mut tx = Tx::new();
    tx.turns(4, 400);
    let leaf = tx.tip.clone().unwrap();
    tx.last_prompt(&leaf);
    tx.turns(12, 400);
    let text = tx.text();
    let (_d, src, state) = rig(&text);
    let p = plan(&src, &state, 3000);
    let lp = text.find("\"last-prompt\"").unwrap() as u64;
    let after: Vec<_> = p.parts.iter().filter(|x| x.start_offset > lp).collect();
    assert!(after.len() >= 2, "no cut after the last-prompt: {}", p.json);
    assert_eq!(emitted(&src, &p), text.as_bytes());
}

#[test]
fn a_prompt_after_a_compact_boundary_is_preferred() {
    let mut tx = Tx::new();
    tx.human(250);
    tx.assistant(250, None);
    tx.human(250);
    tx.assistant(250, None);
    tx.boundary();
    let after = tx.human(250);
    tx.assistant(250, None);
    tx.human(250);
    tx.assistant(250, None);
    let (_d, src, state) = rig(&tx.text());
    let p = plan(&src, &state, 2000);
    assert!(p.parts.len() >= 2, "{}", p.json);
    assert_eq!(p.parts[0].cut, "compaction");
    let first = line_at(&src, p.parts[1].start_offset)["uuid"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(first, after);
}

#[test]
fn a_boundary_naming_an_absent_record_keeps_the_cuts_before_it() {
    let mut tx = Tx::new();
    tx.turns(8, 400);
    let boundary_at = tx.text().len() as u64;
    tx.boundary_to(Some("not-in-this-file"));
    tx.turns(8, 400);
    let text = tx.text();
    let (_d, src, state) = rig(&text);
    let p = plan(&src, &state, 3000);
    let later: Vec<u64> = p.parts.iter().skip(1).map(|x| x.start_offset).collect();
    assert!(
        later.iter().any(|&o| o < boundary_at),
        "no cut before the boundary: {}",
        p.json
    );
    assert!(later.iter().any(|&o| o > boundary_at), "{}", p.json);
    for &o in &later {
        let rec = line_at(&src, o);
        assert!(
            rec["type"] == "user" && rec["message"]["content"].is_string(),
            "a part starts at a prompt: {rec}"
        );
    }
    assert_eq!(emitted(&src, &p), text.as_bytes());
}

#[test]
fn a_record_without_any_parent_still_ends_the_chain() {
    // Three ways the history before a record is NOT continued: a boundary with
    // no `logicalParentUuid`, a plain record with no parent, and a parent that
    // is set but absent. No prompt before the record is a cut.
    for case in ["boundary", "plain", "absent parent"] {
        let mut tx = Tx::new();
        tx.turns(3, 400);
        let end_at = tx.text().len() as u64;
        match case {
            "boundary" => {
                tx.boundary_to(None);
            }
            "plain" => tx.tip = None,
            _ => tx.tip = Some("not-in-this-file".to_string()),
        }
        tx.turns(8, 400);
        let (_d, src, state) = rig(&tx.text());
        let p = plan(&src, &state, 3000);
        assert!(p.parts.len() >= 2, "{case}: {}", p.json);
        for part in p.parts.iter().skip(1) {
            assert!(part.start_offset >= end_at, "{case}: {}", p.json);
        }
    }
}

#[test]
fn a_decided_part_never_changes_when_the_transcript_grows() {
    frozen_parts_survive_growth(|_| {});
}

#[test]
fn a_decided_part_survives_a_boundary_naming_an_absent_record() {
    frozen_parts_survive_growth(|tx| {
        tx.boundary_to(Some("not-in-this-file"));
    });
}

/// Plan, append `between` and more turns, plan again: every part frozen the
/// first time is unchanged and reused.
fn frozen_parts_survive_growth(between: impl Fn(&mut Tx)) {
    let mut tx = Tx::new();
    tx.turns(8, 400);
    let (_d, src, state) = rig(&tx.text());
    let before = plan(&src, &state, 3000);
    let frozen: Vec<&CPart> = before.parts.iter().filter(|p| p.frozen).collect();
    assert!(frozen.len() >= 2, "{}", before.json);

    between(&mut tx);
    tx.turns(6, 400);
    std::fs::write(&src, tx.text()).unwrap();
    let after = plan(&src, &state, 3000);
    assert_eq!(
        after.json["checkpoint"]["status"], "valid",
        "{}",
        after.json
    );
    assert!(after.json["divergence"].is_null(), "{}", after.json);
    for (i, f) in frozen.iter().enumerate() {
        let g = &after.parts[i];
        assert!(
            g.frozen && g.reused,
            "part {} reused: {}",
            i + 1,
            after.json
        );
        assert_eq!(
            (
                g.first_id.as_str(),
                g.last_id.as_str(),
                g.start_offset,
                g.end_offset
            ),
            (
                f.first_id.as_str(),
                f.last_id.as_str(),
                f.start_offset,
                f.end_offset
            )
        );
    }
    assert!(after.parts.len() > before.parts.len());
}

#[test]
fn a_stretch_with_no_legal_cut_stays_one_part() {
    // One prompt, then a long run of assistant records: nothing to cut at, and
    // no hard cut (it could split a call from its result).
    let mut tx = Tx::new();
    tx.human(300);
    for _ in 0..30 {
        tx.assistant(300, None);
    }
    let (_d, src, state) = rig(&tx.text());
    let p = plan(&src, &state, 1000);
    assert_eq!(p.parts.len(), 1, "{}", p.json);
    assert!(!p.parts[0].frozen);
    assert_eq!(p.json["parts"][0]["bytes"], tx.text().len() as u64);
}

#[test]
fn a_rewritten_source_rebuilds_the_checkpoint_instead_of_trusting_it() {
    let mut tx = Tx::new();
    tx.turns(8, 400);
    let text = tx.text();
    let (_d, src, state) = rig(&text);
    let first = plan(&src, &state, 3000);
    assert_eq!(first.json["checkpoint"]["status"], "absent");
    let again = plan(&src, &state, 3000);
    assert_eq!(again.json["checkpoint"]["status"], "valid");
    // Same length, different bytes inside the indexed window: the in-place
    // rewrite (a compaction rewriting the file) must not be trusted.
    let mut bytes = text.into_bytes();
    let at = bytes.len() - 20;
    bytes[at] = if bytes[at] == b'z' { b'y' } else { b'z' };
    std::fs::write(&src, bytes).unwrap();
    let rebuilt = plan(&src, &state, 3000);
    assert_eq!(
        rebuilt.json["checkpoint"]["status"], "rebuilt",
        "{}",
        rebuilt.json
    );
}

#[test]
fn garbage_lines_and_an_unterminated_tail_ride_along_verbatim() {
    let mut tx = Tx::new();
    tx.turns(6, 400);
    let mut text = tx.text();
    text.push_str("this line is not json\n");
    text.push_str("{\"type\":\"user\",\"uuid\":\"u-tail\",\"message\":{\"content\":\"unterminated");
    let (_d, src, state) = rig(&text);
    let p = plan(&src, &state, 2500);
    assert!(p.parts.len() >= 2, "{}", p.json);
    assert_eq!(emitted(&src, &p), text.as_bytes());
    assert_eq!(p.parts.last().unwrap().end_offset, text.len() as u64);
}

#[test]
fn an_unknown_harness_is_refused_by_the_cli_entry() {
    let (_d, src, state) = rig("{}\n");
    let err = super::super::sessions_segment_plan::run(
        src,
        state,
        Some(10),
        String::new(),
        None,
        false,
        true,
        false,
        "codex",
    )
    .unwrap_err();
    assert!(err.to_string().contains("--harness"), "{err}");
}

/// The uuid each part after the first starts at.
fn starts(src: &Path, p: &ClaudePlan) -> Vec<String> {
    p.parts
        .iter()
        .skip(1)
        .map(|x| {
            let rec = line_at(src, x.start_offset);
            rec["uuid"].as_str().unwrap().to_string()
        })
        .collect()
}

#[test]
fn results_of_parallel_calls_off_the_chain_close_their_calls() {
    let mut tx = Tx::new();
    let prompts: Vec<String> = (0..10).map(|_| tx.parallel_turn(300)).collect();
    let text = tx.text();
    let (_d, src, state) = rig(&text);
    // A turn is 8 records, 2400 bytes: every prompt is a cut at this target.
    let p = plan(&src, &state, 2400);
    assert_eq!(starts(&src, &p), prompts[1..], "{}", p.json);
    assert_eq!(emitted(&src, &p), text.as_bytes());
}

#[test]
fn a_result_off_the_chain_written_after_the_prompt_still_blocks_the_cut() {
    let mut tx = Tx::new();
    tx.human(300);
    let call = tx.assistant(300, Some("tool-slow"));
    let h1 = tx.human(300);
    let on = tx.tip.clone();
    tx.tip = Some(call);
    tx.result(300, "tool-slow");
    tx.tip = on;
    let h2 = tx.human(300);
    tx.assistant(300, None);
    let (_d, src, state) = rig(&tx.text());
    let got = starts(&src, &plan(&src, &state, 1000));
    assert!(
        !got.contains(&h1),
        "a call was cut from its result: {got:?}"
    );
    assert_eq!(got, [h2]);
}

#[test]
fn a_gap_over_twice_the_target_does_not_end_the_plan() {
    // No legal cut in [500, 2000]; the next one leaves 2400, under the limit.
    let mut tx = Tx::new();
    tx.human(300);
    for _ in 0..7 {
        tx.assistant(300, None);
    }
    let undecided = tx.text();
    let next = tx.human(300);
    for _ in 0..6 {
        tx.assistant(300, None);
        tx.human(300);
    }
    let text = tx.text();
    let (_d, src, state) = rig(&undecided);
    let p = plan(&src, &state, 1000);
    assert_eq!(p.parts.len(), 1, "{}", p.json);
    assert!(!p.parts[0].frozen, "nothing is decided yet: {}", p.json);
    std::fs::write(&src, &text).unwrap();
    let p = plan(&src, &state, 1000);
    assert_eq!(p.parts[0].cut, "user-far", "{}", p.json);
    assert_eq!(starts(&src, &p)[0], next);
    assert!(p.parts.len() >= 4, "{}", p.json);
    assert_eq!(emitted(&src, &p), text.as_bytes());
}

#[test]
fn a_gap_over_the_limit_is_left_alone_with_the_last_small_cut_before_it() {
    let mut tx = Tx::new();
    tx.snapshot();
    tx.human(200);
    tx.assistant(200, None);
    let small = tx.human(200);
    for _ in 0..12 {
        tx.assistant(300, None);
    }
    let gap = tx.text();
    let next = tx.human(300);
    for _ in 0..6 {
        tx.assistant(300, None);
        tx.human(300);
    }
    let text = tx.text();
    let (_d, src, state) = rig(&gap);
    // Already past the limit: the small cut is decided before the gap ends.
    let p = plan(&src, &state, 1000);
    assert_eq!(p.parts[0].cut, "user-early", "{}", p.json);
    assert_eq!(starts(&src, &p), std::slice::from_ref(&small));
    std::fs::write(&src, &text).unwrap();
    let p = plan(&src, &state, 1000);
    let got = starts(&src, &p);
    assert_eq!(got[..2], [small, next], "{}", p.json);
    assert!(p.parts[0].reused, "{}", p.json);
    assert_eq!(p.parts[1].cut, "user-far", "{}", p.json);
    assert!(p.parts.len() >= 5, "{}", p.json);
    assert_eq!(emitted(&src, &p), text.as_bytes());
}

#[test]
fn the_lines_before_the_first_prompt_are_never_a_part() {
    let mut tx = Tx::new();
    tx.snapshot();
    tx.human(200);
    for _ in 0..12 {
        tx.assistant(300, None);
    }
    let next = tx.human(300);
    let (_d, src, state) = rig(&tx.text());
    let p = plan(&src, &state, 1000);
    assert_eq!(starts(&src, &p), [next], "{}", p.json);
}

/// What the parts are, apart from what a checkpoint adds.
fn shape(p: &CPart) -> (u64, u64, &'static str) {
    (p.start_offset, p.end_offset, p.cut)
}

#[test]
fn a_decision_never_changes_when_lines_are_appended() {
    // Line by line, planned from nothing each time: short and long turns,
    // parallel calls, gaps past the limit, compactions.
    for seed in 0..6usize {
        let mut tx = Tx::new();
        for i in 0..14usize {
            match (i * 5 + seed) % 7 {
                0 | 1 => tx.turns(1, 350),
                2 | 3 => {
                    tx.parallel_turn(320);
                }
                4 => {
                    tx.human(250);
                    for _ in 0..(8 + 3 * seed) {
                        tx.assistant(300, None);
                    }
                }
                5 => {
                    tx.boundary();
                }
                _ => {
                    tx.human(300);
                }
            }
        }
        let mut before: Vec<(u64, u64, &'static str)> = Vec::new();
        for k in 1..=tx.lines.len() {
            let (_d, src, state) = rig(&(tx.lines[..k].join("\n") + "\n"));
            let p = plan(&src, &state, 1000);
            let frozen: Vec<_> = p.parts.iter().filter(|x| x.frozen).map(shape).collect();
            assert!(
                frozen.starts_with(&before),
                "seed {seed} line {k}: {before:?} became {frozen:?}"
            );
            before = frozen;
        }
        assert!(before.len() >= 4, "seed {seed}: {before:?}");
    }
}

/// A checkpoint as an older kb left it: one frozen part of the first `lines`
/// lines, whatever today's rules would choose.
fn store_one_part(state: &Path, lines: usize) {
    let loaded = read_state(state).unwrap().unwrap();
    let (first_id, last_id) = boundary_ids(&loaded.entries[..lines]);
    let trailer = Trailer {
        part_count: 2,
        parts: vec![StoredPart {
            idx: 1,
            first_id,
            last_id,
            n_entries: lines as u64,
        }],
        ..loaded.trailer
    };
    write_state(state, &loaded.entries, trailer).unwrap();
}

#[test]
fn parts_of_an_older_plan_stay_and_the_rest_is_cut_with_todays_rules() {
    // 8 lines a turn. Today part 1 is two turns; the older plan froze three.
    let mut tx = Tx::new();
    for _ in 0..12 {
        tx.parallel_turn(300);
    }
    let text = tx.text();
    let (_d, src, state) = rig(&text);
    let target = 5000;
    let fresh = plan(&src, &state, target);
    assert_eq!(fresh.parts[0].n_entries, 16, "{}", fresh.json);

    store_one_part(&state, 24);
    let p = plan(&src, &state, target);
    assert_eq!(p.json["checkpoint"]["status"], "valid", "{}", p.json);
    assert!(p.json["divergence"].is_null(), "{}", p.json);
    assert!(p.parts[0].frozen && p.parts[0].reused, "{}", p.json);
    assert_eq!(p.parts[0].n_entries, 24);
    assert_eq!(p.parts[0].cut, "user-late");
    assert_eq!(p.parts[1].n_entries, 16, "{}", p.json);
    assert_eq!(emitted(&src, &p), text.as_bytes(), "no overlap, no gap");

    // Resumed later: every frozen part is the same one, and is reused.
    for _ in 0..4 {
        tx.parallel_turn(300);
    }
    std::fs::write(&src, tx.text()).unwrap();
    let later = plan(&src, &state, target);
    let kept = p.parts.iter().filter(|x| x.frozen).count();
    for (a, b) in p.parts.iter().zip(&later.parts).take(kept) {
        assert!(b.reused, "{}", later.json);
        assert_eq!(shape(a), shape(b));
    }
    assert!(later.parts.len() > p.parts.len());
    assert_eq!(emitted(&src, &later), tx.text().as_bytes());

    // A checkpoint that has to be rebuilt keeps them too.
    let mut o = opts(target);
    o.adapter_ver = "t2".to_string();
    let rebuilt = plan_file_claude(&src, &state, &o).unwrap();
    assert_eq!(rebuilt.json["checkpoint"]["status"], "rebuilt");
    assert_eq!(rebuilt.parts[0].n_entries, 24, "{}", rebuilt.json);
    assert!(rebuilt.json["divergence"].is_null(), "{}", rebuilt.json);

    // Another target plans everything again, and says so.
    let other = plan(&src, &state, target + 1);
    assert_eq!(other.parts[0].n_entries, 16, "{}", other.json);
    assert_eq!(other.json["divergence"]["first_mismatch_part"], 1);
}

#[test]
fn a_rewind_behind_a_frozen_boundary_keeps_the_parts_before_it() {
    let mut tx = Tx::new();
    tx.turns(3, 400);
    let mid = tx.tip.clone();
    tx.turns(9, 400);
    let (_d, src, state) = rig(&tx.text());
    let before = plan(&src, &state, 3000);
    assert!(before.parts.iter().filter(|p| p.frozen).count() >= 3);
    // The conversation goes on from the third turn: the prompts behind it left
    // the chain, and part 3 ended at one of them.
    tx.tip = mid;
    tx.turns(6, 400);
    std::fs::write(&src, tx.text()).unwrap();
    let after = plan(&src, &state, 3000);
    assert_eq!(
        after.json["divergence"]["first_mismatch_part"], 3,
        "{}",
        after.json
    );
    assert!(after.parts[1].reused && !after.parts[2].reused);
    for (a, b) in after.parts.iter().zip(&before.parts).take(2) {
        assert_eq!(shape(a), shape(b));
    }
    assert_eq!(emitted(&src, &after), tx.text().as_bytes());
}

#[test]
fn a_part_over_the_limit_is_planned_again_when_its_prompts_come_back() {
    let mut tx = Tx::new();
    tx.human(300);
    let root = tx.assistant(300, None);
    tx.turns(4, 400);
    let old_leaf = tx.tip.clone().unwrap();
    // A rewind to the first answer takes every prompt after it off the chain.
    tx.tip = Some(root);
    let next = tx.human(300);
    let (_d, src, state) = rig(&tx.text());
    let p = plan(&src, &state, 2000);
    assert_eq!(starts(&src, &p), [next], "{}", p.json);
    assert!(p.parts[0].frozen && p.parts[0].cut == "user-far");
    assert!(p.parts[0].end_offset > far_limit(2000), "{}", p.json);
    // The rewind is taken back.
    tx.last_prompt(&old_leaf);
    std::fs::write(&src, tx.text()).unwrap();
    let p = plan(&src, &state, 2000);
    assert!(p.parts.len() >= 3, "{}", p.json);
    for part in &p.parts {
        let bytes = part.end_offset - part.start_offset;
        assert!(bytes <= far_limit(2000), "{}", p.json);
    }
    assert_eq!(emitted(&src, &p), tx.text().as_bytes());
}
