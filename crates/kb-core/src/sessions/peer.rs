//! PEERMSG: messages between two agent sessions, as their transcripts have them.
//!
//! What a session RECEIVED is no words of the person. It is a `user` record with
//! `isMeta`, or, when it came while the agent worked, a `queued_command`
//! attachment. Both carry `origin {kind: "peer", from, name, body, msg_id}`.
//! What it SENT is a call of the tool `SendMessage`; the result names the same
//! `msg_id`. That id is the only thing the two transcripts share, so it is the
//! only thing a link is made of ([`holds`]).
//!
//! A helper that hands its work back is a peer to Claude Code too
//! (`senderTaskId`, `handback`), and a message to a helper is the same tool,
//! whose result has no `msg_id`. Those have their place already and are not
//! messages between sessions here.
//!
//! omp sessions write to one another too, and kb's translation of an omp
//! transcript (`omp_tail`, and the capture hook) says it in the same records.
//! omp's helpers have no label there, so they are told apart. It keeps no id
//! that both sides have: such a message has a name and never a link.
//!
//! Pure: no clock, no disk. Shown, never scored (invariant #11).

use serde_json::Value;

/// The tool Claude Code sends a message with.
const SEND_TOOL: &str = "SendMessage";
/// omp writes to an address of this kind instead.
const OMP_ADDRESS: &str = "agent://";

/// The longest name that is shown, in characters.
const NAME_MAX: usize = 120;

/// A message another session sent to this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Received {
    /// The address it came from. Never shown: it is a path on the host.
    pub from: Option<String>,
    pub name: Option<String>,
    pub text: String,
    pub msg_id: Option<String>,
}

/// The message in a record whose `origin` is this one; `whole` is the text of
/// the record, for a version that does not repeat the body in the origin.
pub(super) fn received(origin: Option<&Value>, whole: &str) -> Option<Received> {
    let origin = origin?;
    let text_at = |key: &str| origin.get(key).and_then(Value::as_str);
    let of_helper =
        origin.get("senderTaskId").is_some() || origin.get("handback") == Some(&Value::Bool(true));
    if text_at("kind") != Some("peer") || of_helper {
        return None;
    }
    let inside = whole.find("<cross-session-message").and_then(|at| {
        let body = whole[at..].split_once('>')?.1;
        Some(body.rsplit_once("</cross-session-message>")?.0)
    });
    let text = text_at("body").or(inside)?.trim();
    if text.is_empty() {
        return None;
    }
    Some(Received {
        from: text_at("from").map(str::to_string),
        name: text_at("name").and_then(clean_name),
        text: text.to_string(),
        msg_id: text_at("msg_id").and_then(message_id),
    })
}

/// `(to, text)` of a call of `tool` that may send a message.
pub(super) fn draft(tool: &str, input: &Value) -> Option<(String, String)> {
    let text_at = |key: &str| input.get(key).and_then(Value::as_str).map(str::trim);
    let (to, text) = match tool {
        SEND_TOOL => (text_at("to")?, text_at("message")?),
        "Write" => (
            text_at("path").filter(|to| to.starts_with(OMP_ADDRESS))?,
            text_at("content")?,
        ),
        _ => return None,
    };
    (!text.is_empty()).then(|| (to.to_string(), text.to_string()))
}

/// What the result of a call says of a message that went to another session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Sent {
    /// The name of the other session, when the result has it.
    pub name: Option<String>,
    pub msg_id: Option<String>,
}

/// The result of a call that sent a message to another session. `None` for a
/// message to a helper, and for one that was not sent.
pub(super) fn sent(typed: Option<&Value>, body: &str) -> Option<Sent> {
    if let Some(to) = typed.and_then(|v| v.get("ompSentTo")?.as_str()) {
        let name = clean_name(to);
        return Some(Sent { name, msg_id: None });
    }
    let msg_id = Some(sent_id(typed, body)?);
    Some(Sent { name: None, msg_id })
}

/// The id in the result of [`SEND_TOOL`]: the typed one when there is one, else
/// the one in the text of the block.
fn sent_id(typed: Option<&Value>, body: &str) -> Option<String> {
    let id = |v: &Value| {
        if v.get("success") == Some(&Value::Bool(false)) {
            return None;
        }
        v.get("msg_id").and_then(Value::as_str).and_then(message_id)
    };
    typed.and_then(id).or_else(|| {
        let v: Value = serde_json::from_str(body.trim()).ok()?;
        id(&v)
    })
}

/// Who `to` names. An address (`uds:/run/…`) is no name: `None`.
pub(super) fn named(to: &str) -> Option<String> {
    let address = to.split_once(':').is_some_and(|(scheme, rest)| {
        let word = !scheme.is_empty() && scheme.bytes().all(|b| b.is_ascii_lowercase());
        word && !rest.is_empty() && !to.contains(char::is_whitespace)
    });
    if address || to.starts_with('/') {
        return None;
    }
    clean_name(to)
}

/// One line without control characters, cut to [`NAME_MAX`]. Also without the
/// signs that turn the direction of a text: they would turn "Message from" too.
fn clean_name(name: &str) -> Option<String> {
    let turns = |c: &char| {
        matches!(
            c,
            '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
    };
    let line: String = name
        .chars()
        .filter(|c| !turns(c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then(|| super::truncate_chars(&line, NAME_MAX))
}

/// The id when it has the shape of one: a UUID.
pub fn message_id(id: &str) -> Option<String> {
    let shaped = id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        });
    shaped.then(|| id.to_string())
}

/// Whether a transcript sent (`sent`) or received the message `msg_id`. Only the
/// record of the act itself counts: a session that printed the transcript of
/// another one has the id in a text, and that is no message.
pub fn holds(jsonl: &str, msg_id: &str, sent: bool) -> bool {
    jsonl
        .lines()
        .filter(|line| line.contains(msg_id))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .any(|v| {
            let is_it = |at: Option<&Value>| {
                at.and_then(|a| a.get("msg_id")).and_then(Value::as_str) == Some(msg_id)
            };
            if sent {
                return is_it(v.get("toolUseResult"));
            }
            [v.get("origin"), v.pointer("/attachment/origin")]
                .into_iter()
                .any(|origin| is_it(origin) && received(origin, "").is_some())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "11111111-2222-4333-8444-555555555555";

    fn origin() -> Value {
        json!({"kind": "peer", "from": "uds:/run/x/1.sock", "msg_id": ID,
               "name": "Paint\nthe shed", "body": "the brush is dry"})
    }

    #[test]
    fn a_message_of_another_session_is_read_and_a_helpers_is_not() {
        let got = received(Some(&origin()), "").unwrap();
        assert_eq!(got.name.as_deref(), Some("Paint the shed"));
        assert_eq!(got.text, "the brush is dry");
        assert_eq!(got.msg_id.as_deref(), Some(ID));

        for (key, value) in [
            ("senderTaskId", json!("a1b2")),
            ("handback", json!(true)),
            ("kind", json!("coordinator")),
            ("body", json!("  ")),
        ] {
            let mut other = origin();
            other[key] = value;
            assert_eq!(received(Some(&other), ""), None, "{key}");
        }
        assert_eq!(received(None, "<cross-session-message>x"), None);
    }

    #[test]
    fn without_a_body_the_text_of_the_record_is_read() {
        let mut o = origin();
        o.as_object_mut().unwrap().remove("body");
        let whole = "Another Claude session sent a message:\n\
                     <cross-session-message from=\"a\" from-name=\"b\">\nuse <b> now\n\
                     </cross-session-message>\n\nA note of the tool.";
        assert_eq!(received(Some(&o), whole).unwrap().text, "use <b> now");
        assert_eq!(received(Some(&o), "nothing here"), None);
    }

    #[test]
    fn only_a_result_with_an_id_went_to_another_session() {
        let ok = json!({"success": true, "msg_id": ID});
        assert_eq!(sent_id(Some(&ok), "").as_deref(), Some(ID));
        assert_eq!(sent_id(None, &ok.to_string()).as_deref(), Some(ID));
        let helper = json!({"success": true, "pin": {"id": "a1b2"}});
        assert_eq!(sent_id(Some(&helper), &helper.to_string()), None);
        let failed = json!({"success": false, "msg_id": ID});
        assert_eq!(sent_id(Some(&failed), &failed.to_string()), None);
        assert_eq!(sent_id(None, "sent"), None);
    }

    #[test]
    fn a_name_cannot_turn_the_words_beside_it() {
        assert_eq!(
            named("\u{202e}Paint\u{2066} the shed").as_deref(),
            Some("Paint the shed")
        );
        assert_eq!(named("\u{202e}\u{200f}"), None);
    }

    #[test]
    fn an_address_is_no_name() {
        assert_eq!(named("uds:/run/x/1.sock"), None);
        assert_eq!(named("bridge:abc"), None);
        assert_eq!(named("/run/x/1.sock"), None);
        assert_eq!(named("docs: fix it").as_deref(), Some("docs: fix it"));
        assert_eq!(named("Paint the shed").as_deref(), Some("Paint the shed"));
    }

    #[test]
    fn only_the_record_of_the_act_holds_a_message() {
        let got = json!({"type": "user", "isMeta": true, "origin": origin()}).to_string();
        let queued = json!({"type": "attachment", "attachment": {"origin": origin()}}).to_string();
        let sent = json!({"type": "user", "toolUseResult": {"success": true, "msg_id": ID}});
        let sent = sent.to_string();
        for line in [&got, &queued] {
            assert!(holds(line, ID, false), "{line}");
            assert!(!holds(line, ID, true), "{line}");
        }
        assert!(holds(&sent, ID, true) && !holds(&sent, ID, false));

        // A session that read those lines says the id, and did neither.
        let printed =
            json!({"type": "user", "toolUseResult": {"stdout": format!("{got}\n{sent}")}});
        for way in [true, false] {
            assert!(!holds(&printed.to_string(), ID, way));
        }
    }

    /// The lines kb makes of an omp transcript.
    fn omp(entries: &[(&str, Value)]) -> String {
        let mut raw = String::new();
        for (i, (kind, fields)) in entries.iter().enumerate() {
            let mut row = json!({"type": kind, "id": format!("0000000{i}"),
                "parentId": i.checked_sub(1).map(|p| format!("0000000{p}")),
                "timestamp": format!("2026-12-01T10:0{i}:00.000Z")});
            let fields = fields.as_object().unwrap().clone();
            row.as_object_mut().unwrap().extend(fields);
            raw.push_str(&format!("{row}\n"));
        }
        let sid = "5e550000-0000-4000-8000-0000000000aa";
        let mut tail = crate::sessions::omp_tail::OmpTailTranslator::new(sid, "/work/shed");
        tail.push(&raw).lines
    }

    fn omp_got(label: Option<&str>, text: &str) -> (&'static str, Value) {
        let mut details = json!({"id": "x", "from": "4242", "message": text});
        if let Some(label) = label {
            details["fromLabel"] = json!(label);
        }
        let row = json!({"customType": "irc:incoming", "content": "<irc>", "details": details});
        ("custom_message", row)
    }

    fn omp_writes(id: &str, to: &str, text: &str) -> (&'static str, Value) {
        let input = json!({"path": to, "content": text, "i": "Telling"});
        let call = json!({"type": "toolCall", "id": id, "name": "write", "arguments": input});
        (
            "message",
            json!({"message": {"role": "assistant", "content": [call]}}),
        )
    }

    fn omp_wrote(id: &str, label: Option<&str>, failed: bool) -> (&'static str, Value) {
        let mut message = json!({"op": "send", "from": "Main", "to": "4242"});
        if let Some(label) = label {
            message["toLabel"] = json!(label);
        }
        let row = json!({"role": "toolResult", "toolCallId": id, "toolName": "write",
            "isError": failed, "details": {"message": message},
            "content": [{"type": "text", "text": "Delivered to 4242."}]});
        ("message", json!({"message": row}))
    }

    #[test]
    fn omp_sessions_write_to_one_another_too() {
        let asked = json!({"message": {"role": "user", "content": [{"type": "text",
            "text": "paint the shed"}]}});
        let lines = omp(&[
            ("message", asked),
            omp_writes("t1", "agent://4242?progress", "The door is done."),
            // It comes between a call and its result, which are still one step.
            omp_got(Some("Fence <b>plan</b>"), "The fence is dry."),
            omp_wrote("t1", Some("Garden\npath"), false),
            // To a helper and from one: they have their place.
            omp_writes("t2", "agent://Roof", "Look at the roof."),
            omp_wrote("t2", None, false),
            omp_got(None, "The roof is fine."),
            // One that did not arrive.
            omp_writes("t3", "agent://4242", "Are you there?"),
            omp_wrote("t3", Some("Garden path"), true),
        ]);
        let v = session_view(&lines, &TailBlocks::default(), &ViewOptions::default());
        let got = messages(&v);
        let got: Vec<_> = got.into_iter().map(|m| (m.2, m.3, m.4)).collect();
        assert_eq!(
            got,
            [
                (true, "Garden path", "The door is done."),
                (false, "Fence <b>plan</b>", "The fence is dry."),
            ]
        );
        let all = serde_json::to_string(&v.turns).unwrap();
        assert!(!all.contains("The roof is fine."), "{all}");
        assert_eq!(all.matches("The door is done.").count(), 1, "{all}");
        let calls = all.matches(r#""item":"ToolCall""#).count();
        assert_eq!(calls, 2, "{all}");
        assert_eq!(v.header.turns_human, 1);
        assert_eq!(v.header.opening.as_ref().unwrap().text, "paint the shed");
    }

    // --- in the conversation ------------------------------------------------

    use crate::sessions::view::{
        conversation, session_view, view_append, view_snapshot, ConvOpts, Item, Role, SessionView,
        TailBlocks, ViewCarry, ViewOptions,
    };

    const TALK: &str = include_str!("../../tests/session_fixtures/peer-messages.jsonl");

    fn view() -> SessionView {
        session_view(TALK, &TailBlocks::default(), &ViewOptions::default())
    }

    /// `(turn, its role, sent, name, text)` of every message.
    fn messages(v: &SessionView) -> Vec<(u32, Role, bool, &str, &str)> {
        fn of(i: &Item) -> Option<(bool, &str, &str)> {
            match i {
                Item::PeerMessage {
                    sent, name, text, ..
                } => Some((*sent, name.as_deref().unwrap_or("-"), text)),
                _ => None,
            }
        }
        v.turns
            .iter()
            .flat_map(|t| t.items.iter().filter_map(of).map(move |m| (t, m)))
            .map(|(t, (sent, name, text))| (t.ordinal, t.role, sent, name, text))
            .collect()
    }

    #[test]
    fn both_ways_show_and_none_is_the_persons() {
        let v = view();
        let a = Role::Assistant;
        let fence = "Fence <b>plan</b>";
        assert_eq!(
            messages(&v),
            vec![
                (
                    3,
                    a,
                    false,
                    fence,
                    "The fence is dry.\nYou can take the brush."
                ),
                // Sent to an address: the name is the one it wrote under.
                (3, a, true, fence, "Thank you, I take the brush now."),
                // It came while the agent worked.
                (5, a, false, fence, "Please bring the brush back later."),
                (6, a, true, "Garden path", "The shed is done."),
                // Nothing answered it before the person wrote.
                (7, a, false, "Garden path", "The path is open again."),
            ]
        );
        assert_eq!(v.turns[6].id, "t-000000140000");

        // His words are his own two, everywhere they are counted or quoted.
        let asked: Vec<&str> = v.outline.iter().map(|r| r.preview.as_str()).collect();
        assert_eq!(asked, ["paint the shed", "and the window?"]);
        assert_eq!(v.header.turns_human, 2);
        assert_eq!(v.header.opening.as_ref().unwrap().text, "paint the shed");
        let all = ConvOpts {
            limit: 10,
            ..ConvOpts::default()
        };
        let rows = conversation(&v, &all).rows;
        let prompts: Vec<&str> = rows.iter().map(|r| r.prompt.as_str()).collect();
        assert_eq!(prompts, ["paint the shed", "and the window?"]);
        for t in v.turns.iter().filter(|t| t.role == Role::Human) {
            assert_eq!(t.items.len(), 1, "{:?}", t.items);
        }
        // No address of the host is shown.
        assert!(!serde_json::to_string(&v).unwrap().contains(".sock"));
    }

    #[test]
    fn a_message_to_a_helper_stays_a_tool_call_and_its_answer_is_not_shown_twice() {
        let v = view();
        let calls: Vec<&str> = v
            .turns
            .iter()
            .flat_map(|t| &t.items)
            .filter_map(|i| match i {
                Item::ToolCall { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(calls, ["Bash", SEND_TOOL]);
        let all = serde_json::to_string(&v.turns).unwrap();
        assert!(!all.contains("The roof is fine."), "{all}");
        // The calls are counted as before.
        assert_eq!(v.header.tool_calls, 4);
    }

    #[test]
    fn a_failed_message_stays_a_tool_call() {
        let failed = TALK.replace(
            r#""type":"tool_result","tool_use_id":"tu4""#,
            r#""type":"tool_result","is_error":true,"tool_use_id":"tu4""#,
        );
        assert_ne!(failed, TALK);
        let v = session_view(&failed, &TailBlocks::default(), &ViewOptions::default());
        assert!(messages(&v).iter().all(|m| m.4 != "The shed is done."));
    }

    #[test]
    fn the_live_tail_has_a_message_before_it_is_answered() {
        let upto: Vec<&str> = TALK.lines().take(3).collect();
        let (_, carry) = view_append(ViewCarry::default(), &upto.join("\n"));
        let now = view_snapshot(&carry);
        let last = now.last().unwrap();
        assert_eq!(last.role, Role::Assistant);
        assert!(matches!(
            last.items.as_slice(),
            [Item::PeerMessage { sent: false, .. }]
        ));
    }

    #[test]
    fn a_session_begun_by_a_message_has_no_first_prompt() {
        let first: Vec<&str> = TALK.lines().skip(2).take(2).collect();
        let html = format!(
            "<html><body><pre>{}</pre></body></html>",
            first
                .join("\n")
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        );
        let parse = crate::sessions::parse_session_html_full(&html, "x.html", 0);
        assert_eq!(parse.facts.first_user_prompt, None);
        assert_eq!(parse.activity.user_turns, 0);
    }
}
