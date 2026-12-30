//! Whether the turn of a session is still open, from the last lines of its own
//! transcript: the agent works, or waits for an answer.
//!
//! For whoever has no beat to go by, such as a daemon that just started. The
//! agent writes the file itself, so what happened while the daemon was down is in
//! it too. The last record that belongs to the conversation decides. A call from
//! earlier on that never got its result does not keep a turn open for ever.
//!
//! [`super::live::classify_claude_transcript`] answers another question: to it a
//! compaction summary and the output of a local command are something the human
//! said, and the agent's turn. Here they are neither.

use serde_json::Value;

use super::omp_tail::entry_uuid;

/// `Some(true)`: it works or asks. `Some(false)`: its turn is over. `None`: the
/// lines do not say, or this harness is not read here. `lines` are the harness's
/// own; one that does not parse is passed over.
pub fn turn_open(harness: &str, lines: &str) -> Option<bool> {
    let judge = match harness {
        "claude" => claude,
        "omp" => omp,
        _ => return None,
    };
    from_the_end(lines).find_map(|record| judge(&record))
}

/// Each record of `lines`, the last one first.
fn from_the_end(lines: &str) -> impl Iterator<Item = Value> + '_ {
    let lines = lines.lines().rev();
    lines.filter_map(|line| serde_json::from_str::<Value>(line).ok())
}

/// Whether the last thing in `lines` is an answer that the person broke off.
pub fn broken_off(harness: &str, lines: &str) -> bool {
    let last = from_the_end(lines).find_map(|record| {
        let open = match harness {
            "claude" => claude(&record),
            "omp" => omp(&record),
            _ => None,
        }?;
        let by_him = record["type"] == "user" || record["message"]["stopReason"] == "aborted";
        Some(!open && by_him)
    });
    last == Some(true)
}

/// The id under which a capture has the last answer in `lines` that came to its
/// end: with it in the capture, everything the agent has said so far is saved.
/// `sid` is the session the lines are of.
pub fn last_answer(harness: &str, sid: &str, lines: &str) -> Option<String> {
    from_the_end(lines).find_map(|record| match harness {
        "claude" if record["type"] == "assistant" => {
            let over = claude(&record) == Some(false);
            let id = record["uuid"].as_str().filter(|_| over)?;
            Some(id.to_string())
        }
        "omp" if record["message"]["role"] == "assistant" => {
            let over = omp(&record) == Some(false);
            entry_uuid(sid, record["id"].as_str().filter(|_| over)?)
        }
        _ => None,
    })
}

/// Whether something an agent of Claude Code started in `lines` may still run
/// beside its turn: a command in the background, or a helper. Whether it ended
/// since is not looked at, so a "yes" is only a doubt.
pub fn started_beside(lines: &str) -> bool {
    from_the_end(lines).any(|record| {
        let blocks = record["message"]["content"].as_array();
        blocks.into_iter().flatten().any(|block| {
            let helper = ["Agent", "Task", "Workflow", "Monitor"];
            let name = block["name"].as_str().unwrap_or_default();
            block["type"] == "tool_use"
                && (helper.contains(&name) || block["input"]["run_in_background"] == true)
        })
    })
}

/// `None`: the record says nothing about whose turn it is.
fn claude(record: &Value) -> Option<bool> {
    let is = |flag: &str| record[flag] == true;
    if is("isSidechain") || is("isMeta") || is("isCompactSummary") {
        return None;
    }
    let message = &record["message"];
    match record["type"].as_str()? {
        // Without a reason it is still being written.
        "assistant" => Some(matches!(
            message["stop_reason"].as_str(),
            None | Some("tool_use")
        )),
        "user" => {
            let content = &message["content"];
            let text = content.as_str().or_else(|| content[0]["text"].as_str());
            let begins = |with: &str| text.is_some_and(|t| t.starts_with(with));
            if begins("[Request interrupted") {
                return Some(false);
            }
            // What the operator ran himself, and what it printed.
            let local = ["<local-command-", "<command-", "<bash-"];
            (!local.into_iter().any(begins)).then_some(true)
        }
        _ => None,
    }
}

fn omp(entry: &Value) -> Option<bool> {
    let message = &entry["message"];
    match entry["type"].as_str()? {
        // `/clear`.
        "reset_boundary" => Some(false),
        "message" => match message["role"].as_str()? {
            "assistant" => Some(matches!(
                message["stopReason"].as_str(),
                None | Some("toolUse")
            )),
            "user" | "toolResult" => Some(true),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file(records: &[Value]) -> String {
        records.iter().map(|r| format!("{r}\n")).collect()
    }

    #[test]
    fn the_last_word_of_a_claude_conversation_decides() {
        let says = |reason: Value| json!({"type": "assistant", "message": {"stop_reason": reason, "content": []}});
        let user = |content: Value| json!({"type": "user", "message": {"role": "user", "content": content}});
        let text = |text: &str| user(json!([{"type": "text", "text": text}]));
        let result = || user(json!([{"type": "tool_result", "tool_use_id": "t1"}]));
        let flagged = |flag: &str| {
            let mut record = user(json!("a text"));
            record[flag] = json!(true);
            record
        };
        let (calls, ends) = (|| says(json!("tool_use")), || says(json!("end_turn")));
        let cases: [(&str, Vec<Value>, Option<bool>); 18] = [
            ("a call, or a question", vec![calls()], Some(true)),
            (
                "one of two answered",
                vec![calls(), calls(), result()],
                Some(true),
            ),
            ("a result", vec![calls(), result()], Some(true)),
            ("a prompt", vec![ends(), user(json!("go on"))], Some(true)),
            (
                "a prompt in blocks",
                vec![ends(), text("go on")],
                Some(true),
            ),
            (
                "a helper is back",
                vec![ends(), user(json!("<task-notification>"))],
                Some(true),
            ),
            ("being written", vec![says(Value::Null)], Some(true)),
            ("the end", vec![calls(), result(), ends()], Some(false)),
            (
                "an error of the service",
                vec![says(json!("stop_sequence"))],
                Some(false),
            ),
            (
                "a call of long ago without a result",
                vec![calls(), user(json!("go on")), ends()],
                Some(false),
            ),
            (
                "a command after the end",
                vec![
                    ends(),
                    user(json!("<command-name>/model</command-name>")),
                    user(json!("<local-command-stdout>set</local-command-stdout>")),
                    user(json!("<bash-input>ls</bash-input>")),
                ],
                Some(false),
            ),
            (
                "a note after the end",
                vec![ends(), flagged("isMeta")],
                Some(false),
            ),
            (
                "a summary after the end",
                vec![ends(), flagged("isCompactSummary")],
                Some(false),
            ),
            (
                "a summary in a turn",
                vec![result(), flagged("isCompactSummary")],
                Some(true),
            ),
            (
                "a helper's own line",
                vec![ends(), flagged("isSidechain")],
                Some(false),
            ),
            (
                "interrupted",
                vec![
                    calls(),
                    result(),
                    text("[Request interrupted by user for tool use]"),
                ],
                Some(false),
            ),
            (
                "other records",
                vec![ends(), json!({"type": "system"})],
                Some(false),
            ),
            (
                "nothing of a conversation",
                vec![json!({"type": "mode"})],
                None,
            ),
        ];
        for (name, records, want) in cases {
            assert_eq!(turn_open("claude", &file(&records)), want, "{name}");
        }
        let torn = file(&[ends()]) + "{\"type\":\"assistant\",\"mess";
        assert_eq!(turn_open("claude", &torn), Some(false));
        assert_eq!(turn_open("claude", ""), None);
        assert_eq!(turn_open("codex", &file(&[ends()])), None);
    }

    #[test]
    fn the_last_answer_that_ended_is_named_as_a_capture_has_it() {
        let says = |id: &str, reason: Value| json!({"type": "assistant", "uuid": id, "message": {"stop_reason": reason}});
        let whole = [
            says("a1", json!("end_turn")),
            says("a2", json!("tool_use")),
            says("a3", Value::Null),
        ];
        let named = |rows: &[Value]| last_answer("claude", "s", &file(rows));
        assert_eq!(named(&whole).as_deref(), Some("a1"));
        assert_eq!(named(&whole[1..]), None);
        let sid = "0a0a0a0a-0000-7000-8000-000000000001";
        let omp = json!({"type": "message", "id": "00000007", "message": {"role": "assistant", "stopReason": "stop"}});
        assert_eq!(
            last_answer("omp", sid, &file(&[omp])).as_deref(),
            Some("00000007-0000-7000-8000-000000000001")
        );
    }

    #[test]
    fn an_answer_that_ended_was_not_broken_off() {
        let claude = |rows: &[Value]| broken_off("claude", &file(rows));
        let ends = json!({"type": "assistant", "message": {"stop_reason": "end_turn"}});
        let stop = json!({"type": "user", "message": {"content": [{"type": "text", "text": "[Request interrupted by user]"}]}});
        let command =
            json!({"type": "user", "message": {"content": "<command-name>/model</command-name>"}});
        assert!(!claude(std::slice::from_ref(&ends)));
        assert!(claude(&[ends.clone(), stop.clone(), command]));
        assert!(!claude(&[stop, ends]));
        let omp = |reason: &str| {
            let row =
                json!({"type": "message", "message": {"role": "assistant", "stopReason": reason}});
            broken_off("omp", &file(&[row]))
        };
        assert!(omp("aborted"));
        assert!(!omp("stop") && !omp("toolUse"));
    }

    #[test]
    fn what_was_started_beside_the_turn_is_a_doubt() {
        let call = |name: &str, input: Value| {
            file(&[
                json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": name, "input": input}]}}),
            ])
        };
        assert!(started_beside(&call(
            "Bash",
            json!({"run_in_background": true})
        )));
        assert!(started_beside(&call("Agent", json!({}))));
        assert!(!started_beside(&call("Bash", json!({"command": "ls"}))));
        assert!(!started_beside(""));
    }

    #[test]
    fn the_last_word_of_an_omp_conversation_decides() {
        let says = |reason: &str| json!({"type": "message", "message": {"role": "assistant", "stopReason": reason}});
        let of = |role: &str| json!({"type": "message", "message": {"role": role}});
        for (records, want) in [
            (vec![says("toolUse")], Some(true)),
            (vec![says("toolUse"), of("toolResult")], Some(true)),
            (vec![says("stop"), of("user")], Some(true)),
            (vec![of("assistant")], Some(true)),
            (vec![of("user"), says("stop")], Some(false)),
            (vec![of("user"), says("aborted")], Some(false)),
            (vec![of("user"), says("error")], Some(false)),
            (
                vec![says("toolUse"), json!({"type": "reset_boundary"})],
                Some(false),
            ),
            (
                vec![says("stop"), json!({"type": "model_change"})],
                Some(false),
            ),
            (vec![json!({"type": "session"})], None),
        ] {
            assert_eq!(turn_open("omp", &file(&records)), want, "{records:?}");
        }
    }
}
