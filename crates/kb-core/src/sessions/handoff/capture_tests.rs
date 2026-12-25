//! One capture of each harness that is neither omp nor Claude Code, in the
//! shape its adapter writes, moved into both targets and read back by the
//! target's own reader.

use std::collections::HashSet;

use serde_json::{json, Value};

use super::claude::{read_capture_jsonl, read_claude_jsonl, write_claude_transcript};
use super::omp::{read_omp_session, write_omp_session};
use super::parse_marker;
use super::transplant::{plan_transplant, TransplantOptions, TransplantPlan};
use super::{Block, Conversation, Harness, SourceHarness, SourceKind};

struct Fixture {
    harness: SourceHarness,
    sid: &'static str,
    records: Vec<Value>,
    title: Option<&'static str>,
}

fn user(sid: &str, text: &str) -> Value {
    json!({"sessionId": sid, "timestamp": "2026-11-02T09:00:00Z", "cwd": "/work/app",
           "type": "user", "message": {"role": "user", "content": [{"type": "text", "text": text}]}})
}

fn assistant(sid: &str, blocks: Value) -> Value {
    json!({"sessionId": sid, "timestamp": "2026-11-02T09:00:01Z", "type": "assistant",
           "message": {"role": "assistant", "model": "some-model", "content": blocks}})
}

fn call(sid: &str, id: &str, name: &str, input: Value) -> Value {
    assistant(
        sid,
        json!([{"type": "tool_use", "id": id, "name": name, "input": input}]),
    )
}

fn result(sid: &str, id: &str, content: Value) -> Value {
    json!({"sessionId": sid, "timestamp": "2026-11-02T09:00:02Z", "type": "user",
           "message": {"role": "user", "content": [
               {"type": "tool_result", "tool_use_id": id, "content": content}]}})
}

fn text(t: &str) -> Value {
    json!([{"type": "text", "text": t}])
}

/// Every fixture asks "fix the parser", lists files with a shell call that
/// answers "src-listing", edits `src/a.rs` and closes with "parser fixed".
fn fixtures() -> Vec<Fixture> {
    let codex = "019a0000-1111-7222-8333-444455556666";
    let opencode = "ses_01HXYZ";
    let grok = "019f93d8-b58c-7b82-9fc6-bffef4dd7961";
    let kimi = "session_0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d";
    vec![
        Fixture {
            harness: SourceHarness::Codex,
            sid: codex,
            title: None,
            records: vec![
                json!({"sessionId": codex, "type": "adapter-meta", "adapter": "kb-capture-codex/1",
                       "harness": "codex", "cwd": "/work/app", "timestamp": "2026-11-02T08:59:59Z"}),
                json!({"sessionId": codex, "timestamp": "2026-11-02T09:00:00Z", "cwd": "/work/app",
                       "type": "user", "isMeta": true,
                       "message": {"role": "user", "content": [{"type": "text", "text": "<environment_context>x"}]}}),
                user(codex, "fix the parser"),
                call(codex, "call_1", "Bash", json!({"command": "ls src"})),
                result(codex, "call_1", text("src-listing")),
                // One patch over two files: the adapter repeats the id and
                // records no result.
                call(codex, "call_2-f", "Edit", json!({"file_path": "src/a.rs"})),
                call(codex, "call_2-f", "Write", json!({"file_path": "src/b.rs"})),
                assistant(codex, text("parser fixed")),
                json!({"sessionId": codex, "type": "file-history-snapshot",
                       "snapshot": {"trackedFileBackups": {"src/a.rs": {}}}}),
                json!({"sessionId": codex, "type": "assistant",
                       "message": {"role": "assistant", "model": "some-model", "content": [],
                                   "usage": {"input_tokens": 5, "output_tokens": 6}}}),
            ],
        },
        Fixture {
            harness: SourceHarness::Opencode,
            sid: opencode,
            title: Some("Parser work"),
            records: vec![
                json!({"sessionId": opencode, "type": "adapter-meta",
                       "adapter": "kb-capture-opencode/1", "harness": "opencode",
                       "cwd": "/work/app", "title": "Parser work"}),
                user(opencode, "fix the parser"),
                // The adapter writes "call" when the export has no call id.
                call(opencode, "call", "Bash", json!({"command": "ls src"})),
                result(opencode, "call", json!("src-listing")),
                call(
                    opencode,
                    "call",
                    "Edit",
                    json!({"file_path": "src/a.rs", "old_string": "a", "new_string": "b"}),
                ),
                result(opencode, "call", json!("edited")),
                assistant(opencode, text("parser fixed")),
            ],
        },
        Fixture {
            harness: SourceHarness::Grok,
            sid: grok,
            title: Some("Parser job"),
            records: vec![
                json!({"sessionId": grok, "type": "adapter-meta", "adapter": "kb-capture-grok/1",
                       "harness": "grok", "driver": "grokclaude", "cwd": "/work/app",
                       "generated_title": "Parser job"}),
                user(grok, "fix the parser"),
                assistant(
                    grok,
                    json!([
                        {"type": "thinking", "thinking": "secret reasoning"},
                        {"type": "tool_use", "id": "", "name": "Bash",
                         "input": {"command": "ls src"}},
                        {"type": "tool_use", "id": "", "name": "Edit",
                         "input": {"file_path": "src/a.rs"}},
                    ]),
                ),
                result(grok, "", text("src-listing")),
                result(grok, "", text("edited")),
                assistant(grok, text("parser fixed")),
            ],
        },
        Fixture {
            harness: SourceHarness::Kimi,
            sid: kimi,
            title: None,
            records: vec![
                json!({"sessionId": kimi, "type": "adapter-meta", "adapter": "kb-capture-kimi/1",
                       "harness": "kimi", "cwd": "/work/app"}),
                user(kimi, "fix the parser"),
                assistant(
                    kimi,
                    json!([{"type": "thinking", "thinking": "secret reasoning"}]),
                ),
                call(kimi, "Bash_0", "Bash", json!({"command": "ls src"})),
                result(kimi, "Bash_0", text("src-listing")),
                call(kimi, "Edit_1", "Edit", json!({"file_path": "src/a.rs"})),
                result(kimi, "Edit_1", text("edited")),
                assistant(kimi, text("parser fixed")),
            ],
        },
    ]
}

fn jsonl(records: &[Value]) -> String {
    records.iter().map(|r| format!("{r}\n")).collect()
}

fn plan(conv: &Conversation, target: Harness) -> TransplantPlan {
    plan_transplant(
        conv,
        &TransplantOptions {
            target,
            new_session_id: "11111111-2222-4333-8444-555555555555".to_string(),
            cwd: "/work/app".to_string(),
            now: "2026-11-16T12:00:00.000Z".to_string(),
            tail_budget_chars: TransplantOptions::DEFAULT_TAIL_BUDGET_CHARS,
            tool_result_max_chars: TransplantOptions::DEFAULT_TOOL_RESULT_MAX_CHARS,
            target_model: None,
        },
    )
}

/// What the target's reader must find in the placed file.
fn assert_carried(back: &Conversation, f: &Fixture, shell: &str) {
    let who = format!("{:?} -> {:?}", f.harness, back.harness);
    assert_eq!(
        parse_marker(&back.turns[0].text()),
        Some((f.harness, f.sid.to_string())),
        "{who}: the first prompt names the real source"
    );
    let all: Vec<String> = back.turns.iter().map(|t| t.text()).collect();
    let all = all.join("\n");
    for wanted in [
        "fix the parser",
        "[tool call · Edit: src/a.rs]",
        "parser fixed",
    ] {
        assert!(all.contains(wanted), "{who}: {wanted} in {all}");
    }
    assert!(!all.contains("secret reasoning"), "{who}: {all}");

    let mut calls: HashSet<&str> = HashSet::new();
    let mut shell_answer = None;
    for block in back.turns.iter().flat_map(|t| &t.blocks) {
        match block {
            Block::ToolCall { id, name, input } => {
                assert!(calls.insert(id), "{who}: the id {id} is there twice");
                assert_eq!(name, shell, "{who}: only the shell call is native");
                assert_eq!(input["command"], "ls src", "{who}");
            }
            Block::ToolResult { call_id, text, .. } => {
                assert!(calls.contains(call_id.as_str()), "{who}: orphan {call_id}");
                shell_answer = Some(text.as_str());
            }
            _ => {}
        }
    }
    assert_eq!(calls.len(), 1, "{who}");
    assert_eq!(shell_answer, Some("src-listing"), "{who}");
}

#[test]
fn a_capture_of_every_other_harness_moves_into_both_targets() {
    for f in fixtures() {
        let conv = read_capture_jsonl(&jsonl(&f.records), None, Some("/c/cap.html")).unwrap();
        assert_eq!(conv.harness, f.harness);
        assert_eq!(conv.session_id, f.sid);
        assert_eq!(conv.source_kind, SourceKind::Capture);
        assert_eq!(conv.cwd.as_deref(), Some("/work/app"));
        assert_eq!(conv.title.as_deref(), f.title, "{:?}", f.harness);
        assert_eq!(conv.turns[0].text(), "fix the parser", "{:?}", f.harness);

        let claude = write_claude_transcript(&plan(&conv, Harness::Claude), "2.1.318");
        let back = read_claude_jsonl(&claude, SourceKind::Raw, None).unwrap();
        assert_eq!(back.harness, SourceHarness::Claude);
        assert_carried(&back, &f, "Bash");
        // The session parser records the lineage from the same line.
        let act = crate::sessions::parse_session_activity(&claude);
        assert_eq!(
            act.continued_from_harness.as_deref(),
            Some(f.harness.as_str())
        );
        assert_eq!(act.continued_from_session_id.as_deref(), Some(f.sid));

        let omp = write_omp_session(&plan(&conv, Harness::Omp), "/home/u", "/tmp");
        let back = read_omp_session(&omp.contents, None).unwrap();
        assert_eq!(back.harness, SourceHarness::Omp);
        assert_carried(&back, &f, "bash");
    }
}

/// A capture without its `adapter-meta` line is told by the envelope; one that
/// has the line is never overruled.
#[test]
fn a_known_harness_only_fills_the_gap() {
    let f = &fixtures()[1];
    let without = jsonl(&f.records[1..]);
    let conv = read_capture_jsonl(&without, Some("opencode"), None).unwrap();
    assert_eq!(conv.harness, SourceHarness::Opencode);
    let conv = read_capture_jsonl(&without, None, None).unwrap();
    assert_eq!(conv.harness, SourceHarness::Claude);
    let conv = read_capture_jsonl(&jsonl(&f.records), Some("claude"), None).unwrap();
    assert_eq!(conv.harness, SourceHarness::Opencode);
}

#[test]
fn an_unrecorded_folder_is_no_folder() {
    let sid = "s-1";
    let conv = read_capture_jsonl(
        &jsonl(&[
            json!({"sessionId": sid, "type": "adapter-meta", "harness": "kimi", "cwd": "unknown"}),
            json!({"sessionId": sid, "type": "user", "cwd": "unknown",
                   "message": {"role": "user", "content": "hi"}}),
        ]),
        None,
        None,
    )
    .unwrap();
    assert_eq!(conv.cwd, None);
}
