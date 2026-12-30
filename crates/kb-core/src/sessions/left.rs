//! Which Markdown and HTML files a conversation MADE, read from its transcript
//! alone: no folder is looked at, so a file that is gone since is still named.
//!
//! A file counts as made by a write that worked. Claude Code says of each
//! write whether it created the file. omp does not: there a write counts when
//! the conversation had not read or changed the file before, so a file that omp
//! overwrote without looking at it is taken for a new one. A file that was only
//! edited is never listed, and neither is one a shell command made.
//!
//! A helper of Claude Code has no record in the transcript, only the order in
//! which it first touched each file ([`made_by_helpers`]).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::Value;

use super::handoff::tools::touched_path;
use super::{FileAction, SubagentDigest};

/// A document the conversation made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MadeDocument {
    /// Absolute, without `.` and `..`.
    pub path: String,
    /// When the conversation last wrote or edited it (unix seconds).
    pub at: Option<i64>,
}

/// Markdown or HTML, by the ending of the name.
pub fn is_document(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        ["md", "markdown", "html", "htm"]
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e))
    })
}

/// The documents made in `jsonl`, the newest first.
pub fn made_documents(jsonl: &str) -> Vec<MadeDocument> {
    let mut asked: HashMap<String, (String, FileAction)> = HashMap::new();
    let mut known: HashSet<String> = HashSet::new();
    let mut made: HashMap<String, Option<i64>> = HashMap::new();
    let mut cwd: Option<String> = None;
    for line in jsonl.lines() {
        if !line.contains("\"tool_") {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(folder) = record["cwd"].as_str().filter(|c| c.starts_with('/')) {
            cwd = Some(folder.to_string());
        }
        let Some(blocks) = record["message"]["content"].as_array() else {
            continue;
        };
        let at = record["timestamp"]
            .as_str()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.timestamp());
        let results = blocks.iter().filter(|b| b["type"] == "tool_result").count();
        for block in blocks {
            if block["type"] == "tool_use" {
                let (Some(id), Some(name)) = (block["id"].as_str(), block["name"].as_str()) else {
                    continue;
                };
                let touched = touched_path(name, &block["input"])
                    .filter(|(path, _)| is_document(path))
                    .and_then(|(path, action)| Some((absolute(&path, cwd.as_deref())?, action)));
                if let Some(touched) = touched {
                    asked.insert(id.to_string(), touched);
                }
            } else if block["type"] == "tool_result" {
                let id = block["tool_use_id"].as_str().unwrap_or_default();
                let Some((path, action)) = asked.remove(id) else {
                    continue;
                };
                if block["is_error"].as_bool() == Some(true) {
                    continue;
                }
                let created = match record["toolUseResult"]["type"].as_str() {
                    Some("create") if results == 1 => true,
                    Some("update") if results == 1 => false,
                    _ => !known.contains(&path),
                };
                if action != FileAction::Read {
                    if let Some(last) = made.get_mut(&path) {
                        *last = at.or(*last);
                    } else if action == FileAction::Write && created {
                        made.insert(path.clone(), at);
                    }
                }
                known.insert(path);
            }
        }
    }
    let mut out: Vec<MadeDocument> = made
        .into_iter()
        .map(|(path, at)| MadeDocument { path, at })
        .collect();
    out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.path.cmp(&b.path)));
    out
}

/// The documents the helpers made, as each names them. Claude Code lets nobody
/// write over a file they have not read, so a file that a helper wrote first
/// and never read was new. What the conversation itself did with the file says
/// nothing: it reads what its helpers wrote.
pub fn made_by_helpers(agents: &[SubagentDigest]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for agent in agents {
        let mut known: HashSet<&str> = HashSet::new();
        for file in &agent.files {
            let first = known.insert(&file.path);
            let read = |f: &super::SubagentFileEntry| f.path == file.path && f.action == "read";
            if first
                && file.action == "write"
                && is_document(&file.path)
                && !agent.files.iter().any(read)
                && !out.contains(&file.path)
            {
                out.push(file.path.clone());
            }
        }
    }
    out
}

/// The folder the conversation began in: the first one its transcript names.
pub fn first_folder(jsonl: &str) -> Option<String> {
    jsonl
        .lines()
        .filter(|line| line.contains("\"cwd\""))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find_map(|record| {
            let cwd = record["cwd"].as_str()?;
            cwd.starts_with('/').then(|| cwd.to_string())
        })
}

fn absolute(path: &str, cwd: Option<&str>) -> Option<String> {
    let path = Path::new(path);
    let whole = if path.is_absolute() {
        super::clean_path(path)
    } else {
        super::clean_path(&Path::new(cwd?).join(path))
    };
    whole.to_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CWD: &str = "/work/demo";

    fn call(id: &str, name: &str, input: Value) -> String {
        json!({"type": "assistant", "cwd": CWD, "timestamp": "2026-12-01T10:00:00Z",
               "message": {"role": "assistant", "content": [
                   {"type": "tool_use", "id": id, "name": name, "input": input}]}})
        .to_string()
    }

    fn done(id: &str, minute: u32, more: Value) -> String {
        let mut record = json!({"type": "user", "cwd": CWD,
            "timestamp": format!("2026-12-01T10:{minute:02}:00Z"),
            "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": id, "content": "ok"}]}});
        if more == json!("failed") {
            record["message"]["content"][0]["is_error"] = json!(true);
        } else if !more.is_null() {
            record["toolUseResult"] = more;
        }
        record.to_string()
    }

    fn paths(lines: &[String]) -> Vec<String> {
        made_documents(&lines.join("\n"))
            .into_iter()
            .map(|d| d.path)
            .collect()
    }

    #[test]
    fn claude_says_which_write_created_the_file() {
        let write = |p: &str| json!({"file_path": p, "content": "x"});
        let made = made_documents(
            &[
                call("1", "Write", write("/work/demo/plan.md")),
                done("1", 1, json!({"type": "create"})),
                // There before: rewritten, not made. No read comes first.
                call("2", "Write", write("/work/demo/README.md")),
                done("2", 2, json!({"type": "update"})),
                call(
                    "3",
                    "Edit",
                    json!({"file_path": "/work/demo/docs/guide.md"}),
                ),
                done("3", 3, Value::Null),
                call("4", "Write", write("report.html")),
                done("4", 4, json!({"type": "create"})),
                // Refused by the person, and one that never got an answer.
                call("5", "Write", write("/work/demo/no.md")),
                done("5", 5, json!("failed")),
                call("6", "Write", write("/work/demo/open.md")),
                call("7", "Write", write("/work/demo/main.rs")),
                done("7", 7, json!({"type": "create"})),
                call("8", "Edit", json!({"file_path": "/work/demo/plan.md"})),
                done("8", 8, Value::Null),
            ]
            .join("\n"),
        );
        let start = 1_796_119_200;
        let doc = |path: &str, minute: i64| MadeDocument {
            path: path.to_string(),
            at: Some(start + minute * 60),
        };
        assert_eq!(
            made,
            [
                doc("/work/demo/plan.md", 8),
                doc("/work/demo/report.html", 4)
            ]
        );
    }

    #[test]
    fn omp_makes_a_file_it_had_not_seen_before() {
        // The shapes of the omp capture: `read` keeps `path` and its lines,
        // and no result says whether the file was there.
        let write = |p: &str| json!({"path": p, "file_path": p, "content": "x"});
        assert_eq!(
            paths(&[
                call("1", "Read", json!({"path": "docs/old.md:1-40"})),
                done("1", 1, Value::Null),
                call("2", "Write", write("docs/old.md")),
                done("2", 2, Value::Null),
                // A look at a file that is not there does not make it known.
                call("3", "Read", json!({"path": "docs/new.md"})),
                done("3", 3, json!("failed")),
                call("4", "Write", write("docs/new.md")),
                done("4", 4, Value::Null),
                call("5", "Write", write("local://PLAN.md")),
                done("5", 5, Value::Null),
            ]),
            ["/work/demo/docs/new.md"]
        );
    }

    #[test]
    fn a_helper_makes_what_it_wrote_first_and_never_read() {
        let agent = |files: &[(&str, &str)]| SubagentDigest {
            files: files
                .iter()
                .map(|(path, action)| super::super::SubagentFileEntry {
                    path: path.to_string(),
                    action: action.to_string(),
                })
                .collect(),
            ..Default::default()
        };
        let agents = [
            agent(&[
                ("/w/report.md", "write"),
                ("/w/report.md", "edit"),
                ("/w/README.md", "read"),
                ("/w/README.md", "write"),
                // Tried without looking, refused, read, written.
                ("/w/guide.md", "write"),
                ("/w/guide.md", "read"),
                ("/w/notes.md", "edit"),
                ("/w/main.rs", "write"),
            ]),
            // Another helper reads the report; that changes nothing.
            agent(&[("/w/report.md", "read"), ("/w/two.html", "write")]),
        ];
        assert_eq!(made_by_helpers(&agents), ["/w/report.md", "/w/two.html"]);
    }

    #[test]
    fn the_first_folder_is_the_one_it_began_in() {
        let lines = [
            json!({"type": "summary"}).to_string(),
            json!({"type": "user", "cwd": "/w/p"}).to_string(),
            json!({"type": "user", "cwd": "/w/p/web"}).to_string(),
        ];
        assert_eq!(first_folder(&lines.join("\n")).as_deref(), Some("/w/p"));
        assert_eq!(first_folder(&lines[0]), None);
    }

    #[test]
    fn a_torn_line_and_a_path_without_a_folder_are_left_out() {
        let bare = json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "1", "name": "Write", "input": {"file_path": "a.md"}}]}});
        let answer = json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "1", "content": "ok"}]}});
        let lines = ["{\"tool_".to_string(), bare.to_string(), answer.to_string()];
        assert!(paths(&lines).is_empty());
    }
}
