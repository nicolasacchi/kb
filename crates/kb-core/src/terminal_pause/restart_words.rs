//! How a session stood when its machine stopped, and what its row says of it,
//! from the end of its own transcript.
//!
//! After a restart no beat tells and the terminal is gone. The transcript is on
//! the disk, so this also works after a crash. Two readings of the same lines:
//!
//! - [`judge`] says which of the four words of
//!   [`TermRestartWas`](super::restart::TermRestartWas) is true. It reads the
//!   agent's own records and nothing a person wrote.
//! - [`words`] is what the operator reads: his last message, the last answer, the
//!   open question. It is scrubbed for secrets here, before anybody has it, and
//!   whoever calls keeps it in memory only.
//!
//! Both read [`until`] a time: an agent that was opened again writes on into the
//! same file, and what it says then is not how it stood.

use serde_json::Value;

use super::restart::TermRestartWas as Was;
use crate::session_scrub::{scrub_transcript, ScrubOptions};
use crate::sessions::omp_tail::OmpTailTranslator;
use crate::sessions::tail::swap_inline_images;
use crate::sessions::turn_open::{broken_off, turn_open};
use crate::sessions::view::{
    conv_pending_asks, view_append, view_snapshot, InputView, Item, Role, Turn, ViewCarry,
    ViewEvent,
};
use crate::timeparse::parse_iso_utc;

/// An orderly stop ends a turn like the operator's own interrupt does. One this
/// close to it was the stop's doing.
const STOP_BREAKS_SECS: i64 = 10;
/// The longest text of a row, in characters; the page shows the start of it.
const TEXT_CHARS: usize = 2_000;
const COMMAND_CHARS: usize = 200;

/// What [`judge`] goes by besides the transcript.
#[derive(Debug, Clone, Copy, Default)]
pub struct Noted {
    /// Since when it asked.
    pub asks: Option<i64>,
    /// Something ran beside its turn.
    pub beside: bool,
    /// When the daemon stopped in order.
    pub stopped_unix: Option<i64>,
}

impl Noted {
    /// The note's own word, for a tool whose transcript is not read here and for a
    /// session without one.
    pub fn alone(&self) -> (Option<Was>, Option<i64>) {
        match (self.asks, self.beside) {
            (Some(at), _) => (Some(Was::Asked), Some(at)),
            (None, true) => (Some(Was::Command), None),
            (None, false) => (None, None),
        }
    }
}

fn records(lines: &str) -> impl DoubleEndedIterator<Item = Value> + '_ {
    let lines = lines.lines();
    lines.filter_map(|line| serde_json::from_str::<Value>(line).ok())
}

fn at(record: &Value) -> Option<i64> {
    record["timestamp"].as_str().and_then(parse_iso_utc)
}

/// The lines before the first one that was written after `cut_unix`.
pub fn until(lines: &str, cut_unix: i64) -> &str {
    let mut end = 0;
    for line in lines.split_inclusive('\n') {
        let record = serde_json::from_str::<Value>(line).ok();
        if record.as_ref().and_then(at).is_some_and(|t| t > cut_unix) {
            break;
        }
        end += line.len();
    }
    &lines[..end]
}

/// Something the operator said to the agent. Not a result, not the note of an
/// interrupt, not what the tool writes in his name.
fn is_prompt(record: &Value) -> bool {
    let flagged = |flag: &str| record[flag] == true;
    if flagged("isSidechain") || flagged("isMeta") || flagged("isCompactSummary") {
        return false;
    }
    let message = &record["message"];
    if message["role"] != "user" {
        return false;
    }
    let content = &message["content"];
    let text = content.as_str().or_else(|| {
        let blocks = content.as_array()?;
        blocks.iter().find_map(|b| b["text"].as_str())
    });
    text.is_some_and(|t| !t.starts_with('<') && !t.starts_with("[Request interrupted"))
}

fn is_answer(record: &Value) -> bool {
    record["isSidechain"] != true && record["message"]["role"] == "assistant"
}

/// The agent's answer came to its own end, and no person broke it off.
fn is_whole_answer(record: &Value) -> bool {
    let message = &record["message"];
    let reason = message["stop_reason"]
        .as_str()
        .or_else(|| message["stopReason"].as_str());
    is_answer(record) && !matches!(reason, None | Some("tool_use" | "toolUse" | "aborted"))
}

/// The name of the tool a block of an answer calls.
fn called(block: &Value) -> Option<&str> {
    let is = matches!(block["type"].as_str(), Some("tool_use" | "toolCall"));
    block["name"].as_str().filter(|_| is)
}

/// Whether the last answer ends in a question of the tool's own that nobody
/// answered. When it was put.
fn open_question(lines: &str) -> Option<i64> {
    let last = records(lines)
        .rev()
        .find(|r| is_answer(r) || r["message"]["role"].is_string())?;
    let blocks = last["message"]["content"]
        .as_array()
        .filter(|_| is_answer(&last))?;
    let asks = |name: &str| ["AskUserQuestion", "ExitPlanMode", "ask"].contains(&name);
    blocks
        .iter()
        .filter_map(called)
        .any(asks)
        .then(|| at(&last))?
}

/// How the session stood after `lines`, and since when. `None`: the lines do not
/// say, and neither does the note.
pub fn judge(harness: &str, lines: &str, noted: &Noted) -> (Option<Was>, Option<i64>) {
    let Some(open) = turn_open(harness, lines) else {
        return noted.alone();
    };
    if let Some(since) = noted.asks {
        // A turn that the stop broke off after the question is still a question.
        let after = |r: &Value| at(r).is_some_and(|t| t > since);
        let went_on = records(lines)
            .rev()
            .filter(after)
            .any(|r| is_prompt(&r) || is_whole_answer(&r));
        if !went_on {
            return (Some(Was::Asked), Some(since));
        }
    }
    if let Some(since) = open_question(lines) {
        return (Some(Was::Asked), Some(since));
    }
    let mut from_the_end = records(lines).rev();
    let stopped_by_the_stop = || {
        let last = records(lines)
            .rev()
            .find(|r| r["message"]["role"].is_string())
            .as_ref()
            .and_then(at);
        broken_off(harness, lines)
            && noted
                .stopped_unix
                .zip(last)
                .is_some_and(|(stop, last)| (stop - last).abs() <= STOP_BREAKS_SECS)
    };
    if open || stopped_by_the_stop() {
        let prompt = from_the_end.find(is_prompt);
        return (Some(Was::Working), prompt.as_ref().and_then(at));
    }
    let answer = from_the_end.find(is_answer);
    let was = if noted.beside {
        Was::Command
    } else {
        Was::Finished
    };
    (Some(was), answer.as_ref().and_then(at))
}

/// A question that was open: with its choices, when it had some.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Question {
    pub text: String,
    pub choices: Vec<String>,
}

/// What the transcript says, scrubbed for secrets. What it does not say is
/// absent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Words {
    /// The operator's last message, and when.
    pub prompt: Option<(String, Option<i64>)>,
    /// The agent's last words.
    pub answer: Option<String>,
    /// The tool it used last in its open turn, and on what.
    pub tool: Option<(String, String)>,
    pub questions: Vec<Question>,
    /// The last command it started beside its turn.
    pub command: Option<String>,
    /// How many files he had sent are named in what is read here.
    pub files: u32,
    /// The last record.
    pub last_unix: Option<i64>,
}

fn clip(text: &str, chars: usize) -> String {
    let text = text.trim();
    match text.char_indices().nth(chars) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_string(),
    }
}

/// [`Words`] of the terminal `term`. Reads and scrubs up to a window of a
/// transcript: run it off the async workers.
pub fn words(harness: &str, sid: &str, cwd: &str, term: &str, lines: &str) -> Words {
    let translated = match harness {
        "claude" => None,
        "omp" => Some(OmpTailTranslator::new(sid, cwd).push(lines).lines),
        _ => return Words::default(),
    };
    let swapped = swap_inline_images(translated.as_deref().unwrap_or(lines));
    let (clean, _) = scrub_transcript(&swapped, &ScrubOptions::secrets_only());
    let (events, carry) = view_append(ViewCarry::default(), &clean);
    let closed = events.into_iter().filter_map(|e| match e {
        ViewEvent::TurnClosed(turn) => Some(turn),
        ViewEvent::TaskUpdated(_) => None,
    });
    let mut turns: Vec<Turn> = closed.collect();
    turns.extend(view_snapshot(&carry));
    turns.retain(|t| !t.sidechain);
    let mut said = Words {
        last_unix: records(lines).rev().find_map(|r| at(&r)),
        files: files_sent(&clean, term),
        command: last_command(&clean),
        questions: questions(&clean),
        ..Words::default()
    };
    for turn in turns.iter().rev() {
        for item in turn.items.iter().rev() {
            match (turn.role, item) {
                (Role::Human, Item::Prose { text }) if is_his(text) => {
                    let when = turn.ts.as_deref().and_then(parse_iso_utc);
                    said.prompt = Some((clip(text, TEXT_CHARS), when));
                }
                (Role::Assistant, Item::Prose { text }) if !text.trim().is_empty() => {
                    said.answer.get_or_insert_with(|| clip(text, TEXT_CHARS));
                }
                (Role::Assistant, Item::ToolCall { name, headline, .. }) if said.tool.is_none() => {
                    let target = clip(headline, COMMAND_CHARS);
                    said.tool = Some((name.clone(), target));
                }
                _ => {}
            }
            if said.prompt.is_some() {
                break;
            }
        }
        if said.prompt.is_some() {
            break;
        }
    }
    if said.answer.is_none() {
        // His last message had no answer yet: the one before it.
        let mut before = turns.iter().rev().filter(|t| t.role == Role::Assistant);
        said.answer = before.find_map(|turn| {
            turn.items.iter().rev().find_map(|item| match item {
                Item::Prose { text } if !text.trim().is_empty() => Some(clip(text, TEXT_CHARS)),
                _ => None,
            })
        });
    }
    said
}

fn is_his(text: &str) -> bool {
    let text = text.trim_start();
    !text.is_empty() && !text.starts_with("[Request interrupted")
}

/// The questions of the last answer, when nobody answered them. `lines` have
/// Claude's shape.
fn questions(lines: &str) -> Vec<Question> {
    if open_question(lines).is_none() {
        return Vec::new();
    }
    let Some(last) = records(lines).rev().find(is_answer) else {
        return Vec::new();
    };
    let blocks = last["message"]["content"].as_array();
    let blocks = blocks.into_iter().flatten();
    blocks
        .filter_map(|b| {
            let name = called(b).filter(|n| ["AskUserQuestion", "ExitPlanMode"].contains(n))?;
            let pretty = b["input"].to_string();
            Some(conv_pending_asks(name, &InputView::Small { pretty }))
        })
        .flatten()
        .filter(|ask| !ask.q.is_empty())
        .map(|ask| Question {
            text: ask.q,
            choices: ask.options,
        })
        .collect()
}

/// What the agent called the last command it started in the background, else its
/// first line. A hint for the operator; nobody runs it again.
fn last_command(lines: &str) -> Option<String> {
    records(lines).rev().find_map(|record| {
        let blocks = record["message"]["content"].as_array()?;
        blocks.iter().rev().find_map(|block| {
            let input = &block["input"];
            let beside = called(block).is_some()
                && (input["run_in_background"] == true || input["async"] == true);
            let name = |key: &str| input[key].as_str().map(str::trim).filter(|t| !t.is_empty());
            let said = name("description").or_else(|| name("command")?.lines().next());
            said.filter(|_| beside).map(|t| clip(t, COMMAND_CHARS))
        })
    })
}

/// How many different files of the terminal's upload folder his messages name.
fn files_sent(lines: &str, term: &str) -> u32 {
    let folder = format!("/s/{term}/up/");
    let mut names = std::collections::HashSet::new();
    for record in records(lines).filter(is_prompt) {
        let text = record["message"]["content"].to_string();
        for after in text.split(&*folder).skip(1) {
            let is_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
            let end = after.find(|c: char| !is_name(c)).unwrap_or(after.len());
            names.insert(after[..end].to_string());
        }
    }
    u32::try_from(names.len()).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOON: i64 = 1_798_718_400; // 2026-12-31T12:00:00Z

    fn time(secs: i64) -> String {
        chrono::DateTime::from_timestamp(NOON + secs, 0)
            .unwrap()
            .format("%Y-%m-%dT%H:%M:%S.000Z")
            .to_string()
    }

    /// The records of one conversation. omp's name the one before them.
    fn file(records: &[Value]) -> String {
        let mut before = Value::Null;
        let line = |r: &Value| {
            let mut r = r.clone();
            if r["type"] == "message" {
                r["parentId"] = std::mem::replace(&mut before, r["id"].clone());
            }
            format!("{r}\n")
        };
        records.iter().map(line).collect()
    }

    // ------------------------------------------------------------ both tools

    fn asked_by_him(tool: &str, secs: i64, text: &str) -> Value {
        match tool {
            "claude" => json!({"type": "user", "uuid": format!("u{secs}"), "timestamp": time(secs),
                "message": {"role": "user", "content": text}}),
            _ => json!({"type": "message", "id": format!("{secs:08x}"), "timestamp": time(secs),
                "message": {"role": "user", "content": [{"type": "text", "text": text}]}}),
        }
    }

    fn says(tool: &str, secs: i64, text: &str, over: bool) -> Value {
        let content = json!([{"type": "text", "text": text}]);
        match tool {
            "claude" => {
                json!({"type": "assistant", "uuid": format!("a{secs}"), "timestamp": time(secs),
                "message": {"role": "assistant", "content": content,
                    "stop_reason": if over { "end_turn" } else { "tool_use" }}})
            }
            _ => json!({"type": "message", "id": format!("{secs:08x}"), "timestamp": time(secs),
                "message": {"role": "assistant", "content": content,
                    "stopReason": if over { "stop" } else { "toolUse" }}}),
        }
    }

    fn calls(tool: &str, secs: i64, name: &str, input: Value) -> Value {
        match tool {
            "claude" => {
                json!({"type": "assistant", "uuid": format!("a{secs}"), "timestamp": time(secs),
                "message": {"role": "assistant", "stop_reason": "tool_use",
                    "content": [{"type": "tool_use", "id": "t1", "name": name, "input": input}]}})
            }
            _ => json!({"type": "message", "id": format!("{secs:08x}"), "timestamp": time(secs),
                "message": {"role": "assistant", "stopReason": "toolUse",
                    "content": [{"type": "toolCall", "id": "t1", "name": name, "arguments": input}]}}),
        }
    }

    /// What an interrupt, his or a stop's, leaves.
    fn broken(tool: &str, secs: i64) -> Value {
        match tool {
            "claude" => json!({"type": "user", "uuid": format!("u{secs}"), "timestamp": time(secs),
                "message": {"role": "user",
                    "content": [{"type": "text", "text": "[Request interrupted by user]"}]}}),
            _ => json!({"type": "message", "id": format!("{secs:08x}"), "timestamp": time(secs),
                "message": {"role": "assistant", "content": [], "stopReason": "aborted"}}),
        }
    }

    fn noted(asks: Option<i64>, beside: bool, stopped: Option<i64>) -> Noted {
        Noted {
            asks: asks.map(|s| NOON + s),
            beside,
            stopped_unix: stopped.map(|s| NOON + s),
        }
    }

    #[test]
    fn the_first_word_that_is_true_is_said() {
        for tool in ["claude", "omp"] {
            let ask_name = if tool == "omp" {
                "ask"
            } else {
                "AskUserQuestion"
            };
            let question = json!({"questions": [{"question": "Both?"}]});
            let him = |s| asked_by_him(tool, s, "do it");
            let run = |s| calls(tool, s, "Bash", json!({"command": "ls"}));
            let done = |s| says(tool, s, "Done.", true);
            let nothing = Noted::default();
            let cases = [
                (
                    "a turn that is open",
                    vec![him(0), run(5)],
                    nothing,
                    Some(Was::Working),
                    Some(0),
                ),
                (
                    "a turn that is over",
                    vec![him(0), done(9)],
                    nothing,
                    Some(Was::Finished),
                    Some(9),
                ),
                (
                    "a command beside it",
                    vec![him(0), done(9)],
                    noted(None, true, None),
                    Some(Was::Command),
                    Some(9),
                ),
                (
                    "a permission",
                    vec![him(0), run(5)],
                    noted(Some(6), false, None),
                    Some(Was::Asked),
                    Some(6),
                ),
                (
                    "a permission, and the stop broke the turn off",
                    vec![him(0), run(5), broken(tool, 60)],
                    noted(Some(6), false, Some(61)),
                    Some(Was::Asked),
                    Some(6),
                ),
                (
                    "a question the note missed",
                    vec![him(0), calls(tool, 5, ask_name, question.clone())],
                    nothing,
                    Some(Was::Asked),
                    Some(5),
                ),
                (
                    "a question he answered with a message",
                    vec![him(0), run(5), him(8)],
                    noted(Some(6), false, None),
                    Some(Was::Working),
                    Some(8),
                ),
                (
                    "a question of long ago",
                    vec![him(0), run(5), him(8), done(9)],
                    noted(Some(6), false, None),
                    Some(Was::Finished),
                    Some(9),
                ),
                (
                    "the stop broke the turn off",
                    vec![him(0), broken(tool, 60)],
                    noted(None, false, Some(61)),
                    Some(Was::Working),
                    Some(0),
                ),
            ];
            for (name, rows, noted, was, since) in cases {
                let got = judge(tool, &file(&rows), &noted);
                assert_eq!(got, (was, since.map(|s: i64| NOON + s)), "{tool}: {name}");
            }
            // His own interrupt, hours before, or with nobody to say when it stopped.
            for stopped in [Some(7_200), None] {
                let rows = file(&[him(0), broken(tool, 60)]);
                let got = judge(tool, &rows, &noted(None, false, stopped)).0;
                assert_eq!(got, Some(Was::Finished), "{tool}");
            }
        }
    }

    #[test]
    fn without_a_transcript_only_the_note_speaks() {
        let open = file(&[calls("claude", 0, "Bash", json!({}))]);
        for (tool, lines) in [("codex", &*open), ("claude", ""), ("omp", "")] {
            assert_eq!(judge(tool, lines, &Noted::default()), (None, None));
            let asks = noted(Some(3), true, None);
            assert_eq!(
                judge(tool, lines, &asks),
                (Some(Was::Asked), Some(NOON + 3))
            );
            let beside = noted(None, true, None);
            assert_eq!(judge(tool, lines, &beside), (Some(Was::Command), None));
        }
    }

    #[test]
    fn what_came_after_the_stop_is_not_read() {
        let before = [
            asked_by_him("claude", 0, "do it"),
            says("claude", 5, "Busy.", false),
        ];
        let mut all = before.to_vec();
        all.push(json!({"type": "mode"}));
        all.push(asked_by_him("claude", 600, "go on"));
        all.push(json!({"type": "mode"}));
        let lines = file(&all);
        let kept = until(&lines, NOON + 300);
        assert_eq!(kept.lines().count(), 3);
        assert_eq!(until(&lines, NOON + 600), lines);
        let said = words("claude", "s", "/w", "abcd1234", kept);
        assert_eq!(said.prompt.unwrap().0, "do it");
        assert_eq!(said.last_unix, Some(NOON + 5));
    }

    #[test]
    fn a_row_says_what_he_asked_what_it_said_and_what_it_did() {
        for tool in ["claude", "omp"] {
            let key = format!("sk-ant-api03-{}", "a1B2c3D4e5F6g7H8".repeat(6));
            let sent = "Look at /run/user/1/kb-term/s/abcd1234/up/0a1b.png and use it";
            let lines = file(&[
                asked_by_him(tool, 0, "first"),
                says(tool, 1, "Yes.", true),
                asked_by_him(tool, 2, sent),
                says(tool, 3, &format!("The key is {key}."), false),
                calls(
                    tool,
                    4,
                    "Bash",
                    json!({"command": "npm run dev", "description": "Test server",
                        "run_in_background": true}),
                ),
            ]);
            let sid = "0a0a0a0a-0000-7000-8000-000000000001";
            let said = words(tool, sid, "/w", "abcd1234", &lines);
            assert_eq!(
                said.prompt,
                Some((sent.to_string(), Some(NOON + 2))),
                "{tool}"
            );
            let answer = said.answer.unwrap();
            assert!(
                answer.starts_with("The key is") && !answer.contains(&key),
                "{answer}"
            );
            assert_eq!(said.tool.unwrap().0, "Bash");
            assert_eq!(said.command.as_deref(), Some("Test server"));
            assert_eq!(said.files, 1);
            assert!(said.questions.is_empty());
        }
    }

    #[test]
    fn an_open_question_is_told_with_its_choices() {
        let ask = json!({"questions": [{"question": "Keep the filters?",
            "options": [{"label": "Yes, all"}, {"label": "Only two"}]}]});
        for (tool, name) in [("claude", "AskUserQuestion"), ("omp", "ask")] {
            let rows = [
                asked_by_him(tool, 0, "do it"),
                calls(tool, 5, name, ask.clone()),
            ];
            let sid = "0a0a0a0a-0000-7000-8000-000000000001";
            let said = words(tool, sid, "/w", "abcd1234", &file(&rows));
            let want = Question {
                text: "Keep the filters?".to_string(),
                choices: vec!["Yes, all".to_string(), "Only two".to_string()],
            };
            assert_eq!(said.questions, [want], "{tool}");
        }
    }

    #[test]
    fn an_answer_from_before_his_last_message_is_still_the_last_one() {
        let rows = [
            asked_by_him("claude", 0, "first"),
            says("claude", 1, "Yes.", true),
            asked_by_him("claude", 2, "second"),
        ];
        let said = words("claude", "s", "/w", "abcd1234", &file(&rows));
        assert_eq!(said.answer.as_deref(), Some("Yes."));
        assert_eq!(said.prompt.unwrap().0, "second");
        assert_eq!(said.tool, None);
    }
}
