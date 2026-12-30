//! WAYS-SEEN: where the other ways of a conversation stand in it.
//!
//! A link says at which message two sessions part ([`LeftAt::message_key`]); a
//! reader of the conversation needs the turn that message is in. Only the
//! transcript knows both, so it is read for that, once for each capture and only
//! for a session with such a link. A point nobody knows is left out: it is never
//! guessed.
//!
//! The session that was left by going back says so at its end, which needs no
//! point; once the person wrote on in it again, that is not where it ended, and the
//! other one stands where the two part, as every way does.
//!
//! Derived, never stored, and no part of any order (#11).
//!
//! [`LeftAt::message_key`]: kb_core::sessions::links::LeftAt

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use kb_core::sessions::links::{message_key, LinkKind, SessionWay};
use kb_core::sessions::view::{turn_id_from_uuid, Item, Role, SessionView, Turn};
use kb_core::timeparse::parse_iso_utc;
use serde::Serialize;
use serde_json::Value;

use super::sessions_chain_view::{read_joined, read_transcript, SessionPlace};
use crate::state::KbHandles;

/// Sessions whose points are kept before the memo starts over.
const KEPT: usize = 256;

// One other session at its place in this conversation. `turn_id`: the last turn
// both have; absent when the line belongs at the end. `origin`: the other one is
// where this one came from.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WayPoint {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub turn_id: Option<String>,
    pub origin: bool,
    pub way: SessionWay,
}

/// The turn of each message asked for; `None` when the capture has it not.
type Points = HashMap<String, Option<String>>;

/// `session id -> (its capture, the points)`. A std mutex, never held across an
/// await (#15).
#[derive(Default)]
pub(crate) struct PointsKept(Mutex<HashMap<String, (String, Points)>>);

impl PointsKept {
    /// What is known for `keys`, when it is all of them.
    fn get(&self, session: &str, capture: &str, keys: &[String]) -> Option<Points> {
        let kept = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (of, points) = kept.get(session)?;
        let all = of == capture && keys.iter().all(|k| points.contains_key(k));
        all.then(|| points.clone())
    }

    fn put(&self, session: &str, capture: &str, points: Points) {
        let mut kept = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if kept.len() >= KEPT && !kept.contains_key(session) {
            kept.clear();
        }
        kept.insert(session.to_string(), (capture.to_string(), points));
    }
}

/// The turn each of `keys` is in: of the row itself, or of the last turn before
/// it when no turn is made of that row.
fn turns_of(harness: &str, jsonl: &str, keys: &[String], turns: &[Turn]) -> Points {
    let main = || turns.iter().filter(|t| !t.sidechain);
    let ids: HashSet<&str> = main().map(|t| t.id.as_str()).collect();
    let by_line: HashMap<u32, &str> = main()
        .flat_map(|t| t.raw_lines.iter().map(move |l| (*l, t.id.as_str())))
        .collect();
    let mut out: Points = keys.iter().map(|k| (k.clone(), None)).collect();
    let mut at: Option<&str> = None;
    for (n, line) in jsonl.lines().enumerate() {
        let row: Option<Value> = serde_json::from_str(line.trim()).ok();
        // What the person wrote has no `raw_lines`; its id is of its row.
        let own = by_line.get(&(n as u32)).copied().or_else(|| {
            let uuid = row.as_ref()?.get("uuid")?.as_str()?;
            ids.get(turn_id_from_uuid(uuid).as_str()).copied()
        });
        at = own.or(at);
        let key = row.as_ref().and_then(|v| message_key(harness, v));
        if let Some(point) = key.and_then(|k| out.get_mut(&k)) {
            *point = at.map(str::to_string);
        }
    }
    out
}

/// Whether the person wrote in it after `at`. A command is none: the tool notes
/// its own when it leaves a conversation.
fn wrote_after(turns: &[Turn], at: Option<i64>) -> bool {
    let Some(at) = at else { return false };
    turns.iter().rev().any(|t| {
        let words = |i: &Item| matches!(i, Item::Prose { text } if !text.trim_start().starts_with("<command-"));
        let wrote = || t.items.iter().any(words);
        let late = t.ts.as_deref().and_then(parse_iso_utc);
        !t.sidechain && matches!(t.role, Role::Human) && late.is_some_and(|ts| ts > at) && wrote()
    })
}

/// The other ways of `session_id` in the conversation `view` shows. `None` when
/// there are none, or when no place of them is known.
pub(crate) async fn ways_at(
    state: &Arc<KbHandles>,
    session_id: &str,
    place: &SessionPlace,
    view: &Arc<SessionView>,
) -> Option<Vec<WayPoint>> {
    let known = crate::session_links::known(state).await;
    let whole = known.whole(session_id).to_string();
    let ways = known.ways_of(state, &whole);
    let shown = |way: &SessionWay| way.kind.copies() && way.kind != LinkKind::Question;
    let from = ways.origin.into_iter().map(|way| (true, way));
    let to = ways.ways.into_iter().map(|way| (false, way));
    let all: Vec<(bool, SessionWay)> = from.chain(to).filter(|(_, way)| shown(way)).collect();
    // Where it was left by going back is not where the line stands.
    let at_end = |origin: bool, way: &SessionWay| {
        !origin && way.kind == LinkKind::Back && !wrote_after(&view.turns, way.at_unix)
    };
    let mut keys: Vec<String> = all
        .iter()
        .filter(|(origin, way)| !at_end(*origin, way))
        .filter_map(|(_, way)| way.left_at.message_key.clone())
        .collect();
    keys.sort();
    keys.dedup();
    let points = if keys.is_empty() {
        Points::new()
    } else {
        let harness = known.tool_of(&whole).unwrap_or_default().to_string();
        points(state, &whole, harness, place, view, keys).await
    };
    let placed = all.into_iter().filter_map(|(origin, way)| {
        let turn_id = if at_end(origin, &way) {
            None
        } else {
            Some(points.get(way.left_at.message_key.as_ref()?)?.clone()?)
        };
        Some(WayPoint {
            turn_id,
            origin,
            way,
        })
    });
    let placed: Vec<WayPoint> = placed.collect();
    (!placed.is_empty()).then_some(placed)
}

async fn points(
    state: &Arc<KbHandles>,
    session: &str,
    harness: String,
    place: &SessionPlace,
    view: &Arc<SessionView>,
    keys: Vec<String>,
) -> Points {
    let (_, artifact_id, path, mtime_unix) = &place.capture;
    let (capture, paths): (String, Vec<PathBuf>) = match &place.chain {
        Some(chain) => (chain.key.clone(), chain.paths.clone()),
        None => (format!("{artifact_id}@{mtime_unix}"), vec![path.clone()]),
    };
    let kept = &state.terminals.links.points;
    if let Some(points) = kept.get(session, &capture, &keys) {
        return points;
    }
    let view = Arc::clone(view);
    // Scrubbing changes text inside a row, never the ids nor the count of rows.
    let read = tokio::task::spawn_blocking(move || {
        let jsonl = match paths.as_slice() {
            [one] => read_transcript(one).ok()?.1,
            many => read_joined(many).ok()?.0,
        };
        Some(turns_of(&harness, &jsonl, &keys, &view.turns))
    });
    let Ok(Some(points)) = read.await else {
        return Points::new();
    };
    kept.put(session, &capture, points.clone());
    points
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::sessions::view::{session_view, TailBlocks, ViewOptions};
    use serde_json::json;

    fn uuid(n: u32) -> String {
        format!("{n:08x}-0000-4000-8000-000000000000")
    }

    fn row(n: u32, role: &str, text: &str, from: Option<u32>) -> String {
        let mut v = json!({
            "type": role, "sessionId": "s1", "uuid": uuid(n),
            "timestamp": format!("2026-06-01T10:{n:02}:00Z"),
            "message": {"role": role, "content": text},
        });
        if role == "assistant" {
            v["requestId"] = json!(format!("r{}", n / 2));
            v["message"]["content"] = json!([{"type": "text", "text": text}]);
        } else {
            v["promptSource"] = json!("typed");
        }
        if let Some(from) = from {
            v["forkedFrom"] = json!({"sessionId": "s0", "messageUuid": uuid(from)});
        }
        v.to_string()
    }

    fn at(rows: &[String], key: u32) -> Option<String> {
        let jsonl = rows.join("\n");
        let view = session_view(&jsonl, &TailBlocks::default(), &ViewOptions::default());
        turns_of("claude", &jsonl, &[uuid(key)], &view.turns)
            .remove(&uuid(key))
            .unwrap()
    }

    #[test]
    fn a_point_is_the_turn_its_message_is_in() {
        let rows = [
            row(1, "user", "first", None),
            // One answer, written in two rows.
            row(2, "assistant", "a", None),
            row(3, "assistant", "b", None),
            row(4, "user", "second", None),
        ];
        assert_eq!(at(&rows, 1), Some(turn_id_from_uuid(&uuid(1))));
        assert_eq!(at(&rows, 3), Some(turn_id_from_uuid(&uuid(2))));
        assert_eq!(at(&rows, 4), Some(turn_id_from_uuid(&uuid(4))));
        assert_eq!(at(&rows, 9), None, "never guessed");
    }

    #[test]
    fn a_copy_is_found_by_the_message_it_was_copied_from() {
        let rows = [
            row(11, "user", "first", Some(1)),
            row(12, "assistant", "a", Some(2)),
            row(13, "user", "its own", None),
        ];
        assert_eq!(at(&rows, 2), Some(turn_id_from_uuid(&uuid(12))));
    }

    #[test]
    fn only_what_the_person_wrote_later_goes_on() {
        let rows = [
            row(1, "user", "first", None),
            row(2, "assistant", "a", None),
            row(4, "user", "written after the return", None),
            row(5, "assistant", "b", None),
            row(
                7,
                "user",
                "<command-name>/resume</command-name>\n<command-args>x</command-args>",
                None,
            ),
        ];
        let jsonl = rows.join("\n");
        let view = session_view(&jsonl, &TailBlocks::default(), &ViewOptions::default());
        let at = |minute: u32| parse_iso_utc(&format!("2026-06-01T10:{minute:02}:30Z"));
        assert!(wrote_after(&view.turns, at(3)));
        assert!(
            !wrote_after(&view.turns, at(4)),
            "an answer and a command are none"
        );
        assert!(!wrote_after(&view.turns, None));
    }

    #[test]
    fn points_are_kept_for_one_capture_and_all_the_keys_asked() {
        let kept = PointsKept::default();
        let keys = |k: &[&str]| k.iter().map(|k| k.to_string()).collect::<Vec<_>>();
        let points = Points::from([("a".to_string(), None)]);
        kept.put("s", "one", points.clone());
        assert_eq!(kept.get("s", "one", &keys(&["a"])), Some(points));
        assert_eq!(kept.get("s", "one", &keys(&["a", "b"])), None);
        assert_eq!(kept.get("s", "two", &keys(&["a"])), None);
    }
}
