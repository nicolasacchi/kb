//! TURNSLIM - the opt-in `lean` shape of `GET /api/sessions/{id}/view`'s `turns`
//! section, requested with `?fields=...,lean`.
//!
//! The Conversation view reads a window of turns and never reads `raw_lines`,
//! `side_lanes` or a tool call's `input_view`, and it shows a tool result's full
//! text only behind a "show full result" click. The lean shape leaves those off
//! and, for a WINDOWED read, replaces a result body over [`LEAN_RAW_CAP`] bytes
//! with `raw: ""` plus `raw_truncated: true` and `raw_bytes: N`; the full body is
//! one ordinary ranged read away
//! (`turns=A..A`, no token), so nothing is lost, only deferred. A tool call's
//! typed `view` (TOOLVIEW) is kept unchanged: the engine already bounds it.
//!
//! Everything here is a typed, borrowed serialization view over the cached
//! `SessionView`: no `json!`, no clone of the kept turns. The default shape (no
//! `lean` token) is untouched and byte-identical; `turns=all` keeps every
//! result body in full so a whole-session find over tool output stays true.

use kb_core::sessions::view::{
    Conversation, Item, MinimapPoint, OutlineRow, RewoundNote, Role, SubagentSummary, TaskBoardRow,
    ToolClass, ToolView, Turn, ViewHeader, ViewStats,
};
use kb_core::sessions::workflow_agents::WorkflowAgents;
use serde::ser::{Serialize, SerializeSeq, Serializer};

use super::sessions::SessionSegment;

/// A windowed lean read keeps a result body up to and including this many bytes.
pub const LEAN_RAW_CAP: usize = 8 * 1024;

/// The lean response envelope. Key order matches `SessionViewResponse` minus
/// `side_lanes`.
#[derive(serde::Serialize)]
pub struct LeanViewResponse<'a> {
    pub grammar: &'a str,
    pub session_id: &'a str,
    pub kb: &'a str,
    pub artifact_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header: Option<&'a ViewHeader>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turns: Option<LeanTurns<'a>>,
    /// The kept turns the conversation left behind (WAYS-LEFT).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rewound_turns: Option<Vec<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rewound_notes: Option<Vec<&'a RewoundNote>>,
    /// The other left turns of the session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rewound_elsewhere: Option<Vec<&'a str>>,
    /// Where the other ways of the conversation stand in it (WAYS-SEEN).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ways_at: Option<Vec<super::session_ways_at::WayPoint>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outline: Option<&'a [OutlineRow]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tasks: Option<&'a [TaskBoardRow]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagents: Option<&'a [SubagentSummary]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_agents: Option<&'a WorkflowAgents>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minimap: Option<&'a [MinimapPoint]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stats: Option<&'a ViewStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation: Option<Conversation>,
    pub turns_total: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segment: Option<SessionSegment>,
    pub turns_returned: usize,
    pub scrubbed: bool,
    pub redactions: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent: Option<kb_core::sessions::subagent_view::SubagentViewInfo>,
}

/// The kept turns as a lazily serialized sequence (no intermediate allocation).
pub struct LeanTurns<'a> {
    pub turns: Vec<&'a Turn>,
    /// Cap result bodies (a windowed read) or keep them whole (`turns=all`).
    pub cap_raw: bool,
}

impl Serialize for LeanTurns<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(self.turns.len()))?;
        for t in &self.turns {
            seq.serialize_element(&LeanTurn {
                turn: t,
                cap_raw: self.cap_raw,
            })?;
        }
        seq.end()
    }
}

/// One turn in the lean shape (also the base of a terminal tail's turn).
pub(crate) struct LeanTurn<'a> {
    pub(crate) turn: &'a Turn,
    pub(crate) cap_raw: bool,
}

impl Serialize for LeanTurn<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(serde::Serialize)]
        struct Wire<'a> {
            id: &'a str,
            ordinal: u32,
            role: Role,
            ts: Option<&'a str>,
            sidechain: bool,
            agent_id: Option<&'a str>,
            items: LeanItems<'a>,
        }
        let t = self.turn;
        Wire {
            id: &t.id,
            ordinal: t.ordinal,
            role: t.role,
            ts: t.ts.as_deref(),
            sidechain: t.sidechain,
            agent_id: t.agent_id.as_deref(),
            items: LeanItems {
                items: &t.items,
                cap_raw: self.cap_raw,
            },
        }
        .serialize(s)
    }
}

struct LeanItems<'a> {
    items: &'a [Item],
    cap_raw: bool,
}

impl Serialize for LeanItems<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(self.items.len()))?;
        for it in self.items {
            seq.serialize_element(&LeanItem {
                item: it,
                cap_raw: self.cap_raw,
            })?;
        }
        seq.end()
    }
}

struct LeanItem<'a> {
    item: &'a Item,
    cap_raw: bool,
}

#[derive(serde::Serialize)]
struct LeanToolCall<'a> {
    item: &'static str,
    name: &'a str,
    kind: ToolClass,
    headline: &'a str,
    result: Option<LeanResult<'a>>,
    unpaired: bool,
    path_for_link: Option<&'a str>,
    /// TOOLVIEW - the typed view, borrowed as the engine built it.
    #[serde(skip_serializing_if = "Option::is_none")]
    view: Option<&'a ToolView>,
}

#[derive(serde::Serialize)]
struct LeanResult<'a> {
    preview: &'a str,
    is_error: bool,
    raw: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_truncated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_bytes: Option<usize>,
}

impl Serialize for LeanItem<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.item {
            Item::ToolCall {
                name,
                kind,
                headline,
                result,
                unpaired,
                path_for_link,
                view,
                ..
            } => LeanToolCall {
                item: "ToolCall",
                name,
                kind: *kind,
                headline,
                result: result.as_ref().map(|r| {
                    if self.cap_raw && r.raw.len() > LEAN_RAW_CAP {
                        LeanResult {
                            preview: &r.preview,
                            is_error: r.is_error,
                            raw: "",
                            raw_truncated: Some(true),
                            raw_bytes: Some(r.raw.len()),
                        }
                    } else {
                        LeanResult {
                            preview: &r.preview,
                            is_error: r.is_error,
                            raw: &r.raw,
                            raw_truncated: None,
                            raw_bytes: None,
                        }
                    }
                }),
                unpaired: *unpaired,
                path_for_link: path_for_link.as_deref(),
                view: view.as_ref(),
            }
            .serialize(s),
            other => other.serialize(s),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::sessions::view::{session_view, TailBlocks, ViewOptions};

    /// TOOLVIEW - lean drops `input_view` but carries the typed `view`
    /// exactly as the default shape serializes it.
    #[test]
    fn lean_keeps_the_typed_view() {
        let jsonl = r#"{"type":"assistant","timestamp":"2026-01-01T00:00:00Z","uuid":"11111111-0000-4000-8000-000000000001","requestId":"r1","message":{"role":"assistant","content":[{"type":"tool_use","id":"tu1","name":"Edit","input":{"file_path":"src/a.rs","old_string":"one","new_string":"two"}},{"type":"tool_use","id":"tu2","name":"Read","input":{"file_path":"src/a.rs"}}]}}"#;
        let view = session_view(jsonl, &TailBlocks::default(), &ViewOptions::default());
        let full = serde_json::to_value(&view.turns).unwrap();
        let lean = serde_json::to_value(LeanTurns {
            turns: view.turns.iter().collect(),
            cap_raw: true,
        })
        .unwrap();
        let (f, l) = (&full[0]["items"], &lean[0]["items"]);
        assert_eq!(f[0]["view"]["view"], "diff");
        assert_eq!(f[0]["view"]["hunks"][0]["lines"][1], "+two");
        assert_eq!(l[0]["view"], f[0]["view"]);
        assert!(f[0].get("input_view").is_some() && l[0].get("input_view").is_none());
        // A call with no typed view has no `view` key in either shape.
        assert!(f[1].get("view").is_none() && l[1].get("view").is_none());
    }
}
