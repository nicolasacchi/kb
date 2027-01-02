//! What the copies of one conversation have in common, so that a sum over
//! several sessions has it ONCE.
//!
//! Claude Code and omp start another way of a conversation by copying it: the
//! new file repeats every message up to the point where the two part. Each
//! session's own stored figures stay what they are, because each of them is a
//! whole conversation. Only where sessions are put together does the common part
//! belong to one of them: the OLDER one, or, when that one is not saved any more,
//! the oldest one that is.
//!
//! Three steps, all pure (no clock, no disk):
//!
//! - [`keys_of`] and [`shared_parts`] compare the transcripts of a family by the
//!   keys of their messages ([`super::links::message_key`]). A point that no file
//!   names does not matter for that: what is equal is counted, nothing is guessed.
//! - [`SharedPart`] is the result for one capture, kept beside its row (V0055):
//!   figures and file paths, no text of a message.
//! - [`Shares`] says what a session repeats of an older one that is saved now.
//!
//! SURFACED, NEVER SCORED (#11): it takes a part out of a sum and says where a
//! session is from; it never moves, scores or hides one.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::links::{is_message, is_person, message_key, LinkKind, LinkRow, Links};
use super::stats::is_synthetic;
use super::usage_time::SessionUsage;
use super::{parse_session_activity, tool_file_action, FileAction};

/// The version `sessions.shared_json` is written in.
const COLUMN_VERSION: u8 = 1;

/// What one capture has in common with one other session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Common {
    /// The other session, by the id of its first part.
    pub with: String,
    /// The time of the last message both have, as the tools wrote it. Empty: they
    /// were compared and have nothing in common.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub until: String,
    /// The time of the first message after it. `None`: this session has nothing
    /// of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    #[serde(default)]
    pub answers: u32,
    #[serde(default)]
    pub tokens: u64,
    #[serde(default)]
    pub active_secs: i64,
    #[serde(default)]
    pub decisions: u32,
    /// `(kind, sha, subject)`, as the rows of the session have them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commits: Vec<(String, Option<String>, Option<String>)>,
    #[serde(default)]
    pub usage: SessionUsage,
}

impl Common {
    /// The commit is in what both have.
    pub fn has_commit(&self, kind: &str, sha: Option<&str>) -> bool {
        let mut commits = self.commits.iter();
        sha.is_some() && commits.any(|(k, s, _)| k == kind && s.as_deref() == sha)
    }
}

// What a session has in common with an older one that is saved: `answers` of it
// are in both. Its own figures count them; a sum over sessions does not.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SharedAnswers {
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub title: Option<String>,
    pub answers: u32,
}

/// A file one capture wrote or changed, and the last time it did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub path: String,
    /// `write` or `edit`, as `session_files.action`.
    pub action: String,
    pub at: String,
}

/// The text of `sessions.shared_json`: what one capture shares, and with whom.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedPart {
    #[serde(default)]
    pub common: Vec<Common>,
    #[serde(default)]
    pub changes: Vec<Change>,
}

impl SharedPart {
    pub fn to_column(&self) -> Option<String> {
        serde_json::to_string(&(COLUMN_VERSION, self)).ok()
    }

    /// `None` for a text of another version, which reads as "not compared".
    pub fn from_column(text: &str) -> Option<Self> {
        let (version, part) = serde_json::from_str::<(u8, SharedPart)>(text).ok()?;
        (version == COLUMN_VERSION).then_some(part)
    }

    /// What it has in common with the session `with`.
    pub fn with(&self, with: &str) -> Option<&Common> {
        self.common.iter().find(|c| c.with == with)
    }
}

/// The unix second of a time as the tools write it.
fn unix(at: &str) -> Option<i64> {
    crate::timeparse::parse_iso_utc(at)
}

// ---------------------------------------------------------------------------
// The files
// ---------------------------------------------------------------------------

fn rows(jsonl: &str) -> impl Iterator<Item = (&str, Value)> {
    jsonl.lines().filter_map(|line| {
        let line = line.trim();
        serde_json::from_str::<Value>(line).ok().map(|v| (line, v))
    })
}

/// The key of every row of a transcript that a copy would repeat.
pub fn keys_of(harness: &str, jsonl: &str) -> HashSet<String> {
    rows(jsonl)
        .filter_map(|(_, v)| message_key(harness, &v))
        .collect()
}

fn time_of(v: &Value) -> Option<&str> {
    let at = v.get("timestamp").and_then(Value::as_str)?.trim();
    unix(at).map(|_| at)
}

/// Something was said in this row: by the person, or by the agent.
fn is_said(v: &Value) -> bool {
    let role = v.get("message").and_then(|m| m.get("role"));
    let answer = role.and_then(Value::as_str) == Some("assistant") && !is_synthetic(v);
    is_message(v) && (answer || is_person(v))
}

/// What one part says about its own changes and times.
#[derive(Default)]
struct Read {
    changes: Vec<Change>,
    /// The times of what was said.
    said: Vec<String>,
}

fn read(jsonl: &str) -> Read {
    let mut last: BTreeMap<(String, &'static str), String> = BTreeMap::new();
    let mut said = Vec::new();
    for (_, v) in rows(jsonl) {
        let Some(at) = time_of(&v) else { continue };
        if is_said(&v) {
            said.push(at.to_string());
        }
        let content = v.get("message").and_then(|m| m.get("content"));
        for block in content.and_then(Value::as_array).into_iter().flatten() {
            if block.get("type").and_then(Value::as_str) != Some("tool_use") {
                continue;
            }
            let name = block.get("name").and_then(Value::as_str).unwrap_or("");
            let action = match tool_file_action(name) {
                Some(action @ (FileAction::Write | FileAction::Edit)) => action.as_str(),
                _ => continue,
            };
            let input = block.get("input");
            let path = input.and_then(|i| i.get("file_path").or_else(|| i.get("notebook_path")));
            let Some(path) = path.and_then(Value::as_str).filter(|p| !p.is_empty()) else {
                continue;
            };
            let known = last.entry((path.to_string(), action)).or_default();
            if known.as_str() < at {
                *known = at.to_string();
            }
        }
    }
    let changes = last.into_iter().map(|((path, action), at)| Change {
        path,
        action: action.to_string(),
        at,
    });
    Read {
        changes: changes.collect(),
        said,
    }
}

/// The files the transcript wrote or changed at the time `at` or later, by name.
/// What a command did to a file is not in it.
pub fn changed_since(jsonl: &str, at: &str) -> BTreeSet<String> {
    let changes = read(jsonl).changes.into_iter();
    let since = changes.filter(|c| c.at.as_str() >= at);
    since.map(|c| c.path).collect()
}

fn first_after(read: &[Read], until: &str) -> Option<String> {
    let said = read.iter().flat_map(|r| &r.said);
    said.filter(|at| at.as_str() > until).min().cloned()
}

/// Compare one session with the others of its family. `parts` are the
/// transcripts of its stored parts, in their order; the answer has one for each.
/// `others`: the id and the keys ([`keys_of`]) of each other session, all its
/// parts together.
pub fn shared_parts(
    harness: &str,
    parts: &[String],
    others: &[(String, HashSet<String>)],
) -> Vec<SharedPart> {
    let read: Vec<Read> = parts.iter().map(|p| read(p)).collect();
    let mut out: Vec<SharedPart> = Vec::new();
    for part in &read {
        out.push(SharedPart {
            common: Vec::new(),
            changes: part.changes.clone(),
        });
    }
    for (with, theirs) in others {
        let mut until = String::new();
        let mut answers: HashSet<String> = HashSet::new();
        let mut found = Vec::new();
        for part in parts {
            let mut kept = String::new();
            let mut new = 0;
            for (line, v) in rows(part) {
                let Some(key) = message_key(harness, &v).filter(|k| theirs.contains(k)) else {
                    continue;
                };
                kept.push_str(line);
                kept.push('\n');
                if !is_message(&v) {
                    continue;
                }
                if let Some(at) = time_of(&v).filter(|at| *at > until.as_str()) {
                    until = at.to_string();
                }
                let msg = v.get("message");
                let role = msg.and_then(|m| m.get("role")).and_then(Value::as_str);
                if role == Some("assistant") && !is_synthetic(&v) {
                    // One answer is written in several rows.
                    let id = msg.and_then(|m| m.get("id")).and_then(Value::as_str);
                    if answers.insert(id.map_or(key, str::to_string)) {
                        new += 1;
                    }
                }
            }
            let act = parse_session_activity(&kept);
            found.push(Common {
                with: with.clone(),
                answers: new,
                tokens: act.token_total,
                active_secs: act.active_secs,
                decisions: act.decisions.len() as u32,
                commits: act
                    .commits
                    .into_iter()
                    .map(|c| (c.kind, c.sha, c.subject))
                    .collect(),
                usage: act.usage,
                ..Common::default()
            });
        }
        let since = first_after(&read, &until);
        for (part, common) in out.iter_mut().zip(found) {
            part.common.push(Common {
                until: until.clone(),
                since: since.clone(),
                ..common
            });
        }
    }
    out
}

/// The same after a new capture of this session alone: what it repeats is behind
/// it, only its own part grew.
pub fn went_on(parts: &[String], was: &[SharedPart]) -> Vec<SharedPart> {
    let read: Vec<Read> = parts.iter().map(|p| read(p)).collect();
    let mut out = Vec::new();
    for (part, was) in read.iter().zip(was) {
        let common = was.common.iter().map(|c| Common {
            since: first_after(&read, &c.until),
            ..c.clone()
        });
        out.push(SharedPart {
            common: common.collect(),
            changes: part.changes.clone(),
        });
    }
    out
}

// ---------------------------------------------------------------------------
// Who counts what
// ---------------------------------------------------------------------------

/// What a sum over the sessions of a folder or a project has twice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Twice {
    pub files: i64,
    pub tokens: i64,
    pub commits: i64,
    pub active_secs: i64,
}

#[derive(Debug, Clone, Default)]
struct Row {
    /// The session this row is a part of; itself for a whole one.
    whole: String,
    part: SharedPart,
    /// The places in `part.common` of the older sessions that are saved, the one
    /// with the most in common first.
    older: Vec<usize>,
}

/// What each saved session repeats of an older one. A session without a row
/// repeats nothing that is known.
#[derive(Debug, Clone, Default)]
pub struct Shares {
    rows: BTreeMap<String, Row>,
    /// The rows of a session, the first part first.
    parts: BTreeMap<String, Vec<String>>,
    links: Links,
    saved: BTreeSet<String>,
}

impl Shares {
    /// `rows`: every saved session with a link ([`super::links::fold_rows`]).
    /// `parts`: what is stored for them, by session id, the newest capture first.
    pub fn new(
        links: &Links,
        rows: &BTreeMap<String, LinkRow>,
        parts: Vec<(String, SharedPart)>,
    ) -> Shares {
        let whole_of = |id: &str| -> String {
            let row = rows.get(id).and_then(|r| r.segment_of.clone());
            row.unwrap_or_else(|| id.to_string())
        };
        let mut out = Shares {
            links: links.clone(),
            saved: rows.keys().map(|id| whole_of(id)).collect(),
            ..Shares::default()
        };
        for (id, part) in parts {
            if !rows.contains_key(&id) || out.rows.contains_key(&id) {
                continue;
            }
            let whole = whole_of(&id);
            out.parts.entry(whole.clone()).or_default().push(id.clone());
            let row = Row {
                whole,
                part,
                older: Vec::new(),
            };
            out.rows.insert(id, row);
        }
        for ids in out.parts.values_mut() {
            ids.sort_by_key(|id| rows.get(id).and_then(|r| r.segment_idx).unwrap_or(1));
        }
        // The one the others came from first; then the one that went its own way
        // first. The same for everybody, so each message is counted once.
        let mut ages: HashMap<String, (usize, (bool, String), String)> = HashMap::new();
        for whole in out.parts.keys() {
            let mut depth = 0;
            let mut at = whole.as_str();
            while let Some(link) = links.origin(at).filter(|l| l.kind.copies()) {
                depth += 1;
                at = &link.from;
            }
            // When it left the one it came from, saved or not.
            let from = links.origin(whole).map(|l| l.from.as_str());
            let mut left: Option<&Common> = None;
            for common in out.commons_of(whole).filter(|c| !c.until.is_empty()) {
                let came = |c: &Common| Some(c.with.as_str()) == from;
                let nearer =
                    |old: &Common| !came(old) && (came(common) || old.until < common.until);
                if left.is_none_or(nearer) {
                    left = Some(common);
                }
            }
            let own = left.and_then(|c| c.since.clone());
            let own = (own.is_none(), own.unwrap_or_default());
            ages.insert(whole.clone(), (depth, own, whole.clone()));
        }
        let saved = &out.saved;
        for row in out.rows.values_mut() {
            let own = ages.get(&row.whole);
            let common = &row.part.common;
            let mut older: Vec<usize> = (0..common.len())
                .filter(|&i| {
                    let other = &common[i];
                    !other.until.is_empty()
                        && saved.contains(&other.with)
                        && ages.get(&other.with).is_some_and(|age| Some(age) < own)
                })
                .collect();
            older.sort_by(|&a, &b| {
                let (a, b) = (&common[a], &common[b]);
                b.until
                    .cmp(&a.until)
                    .then_with(|| ages.get(&a.with).cmp(&ages.get(&b.with)))
            });
            row.older = older;
        }
        out
    }

    fn commons_of(&self, whole: &str) -> impl Iterator<Item = &Common> {
        let ids = self.parts.get(whole).into_iter().flatten();
        ids.filter_map(move |id| self.rows.get(id))
            .flat_map(|row| &row.part.common)
    }

    /// The older sessions that hold a part of `session`, the one that holds the
    /// most first. For a reader that has only some of them at hand.
    pub fn older(&self, session: &str) -> impl Iterator<Item = &Common> {
        let row = self.rows.get(session).into_iter();
        row.flat_map(|row| row.older.iter().map(move |&i| &row.part.common[i]))
    }

    /// For each stored part that is copied from older sessions, the times until which
    /// it is, as [`Self::older`] has them.
    pub fn copied_until(&self) -> HashMap<String, Vec<String>> {
        let rows = self.rows.iter().filter(|(_, row)| !row.older.is_empty());
        rows.map(|(id, _)| {
            (
                id.clone(),
                self.older(id).map(|c| c.until.clone()).collect(),
            )
        })
        .collect()
    }

    /// What `session` (one stored part) repeats of an older one. In a tree of
    /// copies the most is all of it.
    pub fn repeats(&self, session: &str) -> Option<&Common> {
        self.older(session).next()
    }

    /// How many answers a whole session repeats, over all its parts, and of which
    /// other one.
    pub fn repeated_answers(&self, whole: &str) -> Option<(u32, &str)> {
        let ids = self.parts.get(whole)?;
        let with = ids.iter().find_map(|id| self.repeats(id))?.with.as_str();
        let all = self.commons_of(whole).filter(|c| c.with == with);
        let answers = all.map(|c| c.answers).sum();
        (answers > 0).then_some((answers, with))
    }

    /// The last second of what `session` repeats: what it did up to it, the older
    /// one did.
    pub fn repeats_until(&self, session: &str) -> Option<i64> {
        self.repeats(session).and_then(|c| unix(&c.until))
    }

    /// The files whose every change is in the repeated part.
    pub fn repeated_files(&self, session: &str) -> u32 {
        let Some((row, common)) = self.rows.get(session).zip(self.repeats(session)) else {
            return 0;
        };
        let changes = &row.part.changes;
        let own = changes.iter().filter(|c| c.at > common.until);
        let own: HashSet<&str> = own.map(|c| c.path.as_str()).collect();
        let old = changes.iter().map(|c| c.path.as_str());
        let old: HashSet<&str> = old.filter(|p| !own.contains(p)).collect();
        old.len() as u32
    }

    /// What every session (each stored part) has only because it copied it.
    pub fn twice(&self) -> HashMap<String, Twice> {
        let mut out = HashMap::new();
        for id in self.rows.keys() {
            let Some(common) = self.repeats(id) else {
                continue;
            };
            let commits = common.commits.iter().filter(|c| c.0 == "commit");
            let twice = Twice {
                files: i64::from(self.repeated_files(id)),
                tokens: i64::try_from(common.tokens).unwrap_or(i64::MAX),
                commits: commits.count() as i64,
                active_secs: common.active_secs,
            };
            out.insert(id.clone(), twice);
        }
        out
    }

    /// `session` has this change only because it copied it.
    pub fn repeats_change(&self, session: &str, path: &str, action: &str) -> bool {
        let Some((row, common)) = self.rows.get(session).zip(self.repeats(session)) else {
            return false;
        };
        let mut changes = row.part.changes.iter();
        let one = changes.find(|c| c.path == path && c.action == action);
        one.is_some_and(|c| c.at <= common.until)
    }

    /// The commits of `session` that are not in its repeated part. What has no
    /// number of its own is taken once for each time it was copied.
    pub fn own_commits<T>(
        &self,
        session: &str,
        commits: Vec<T>,
        name: impl Fn(&T) -> (&str, Option<&str>, Option<&str>),
    ) -> Vec<T> {
        let Some(common) = self.repeats(session) else {
            return commits;
        };
        let mut old: Vec<(&str, Option<&str>, Option<&str>)> = common
            .commits
            .iter()
            .map(|(kind, sha, subject)| (kind.as_str(), sha.as_deref(), subject.as_deref()))
            .collect();
        let mut own = Vec::new();
        for commit in commits {
            let is = name(&commit);
            // The subject can be filled in later from the repository.
            let same = |c: &(&str, Option<&str>, Option<&str>)| {
                c.0 == is.0 && c.1 == is.1 && (is.1.is_some() || c.2.is_none() || c.2 == is.2)
            };
            match old.iter().position(same) {
                Some(i) => {
                    old.remove(i);
                }
                None => own.push(commit),
            }
        }
        own
    }

    /// A way that was opened and in which nothing was said yet.
    pub fn is_empty_way(&self, session: &str) -> bool {
        let way = |k: LinkKind| matches!(k, LinkKind::Way | LinkKind::Back | LinkKind::Same);
        let Some(link) = self.links.origin(session).filter(|l| way(l.kind)) else {
            return false;
        };
        self.common(session, &link.from)
            .is_some_and(|c| !c.until.is_empty() && c.since.is_none())
    }

    /// A side question, or a way in which nothing was said yet: no session of its
    /// own where a page lists what was done.
    pub fn is_aside(&self, session: &str) -> bool {
        let origin = self.links.origin(session);
        origin.is_some_and(|l| l.kind == LinkKind::Question) || self.is_empty_way(session)
    }

    /// The name of its conversation ([`Shares::conversation`]) for a session that
    /// is linked to another one of it.
    pub fn family(&self, session: &str) -> Option<String> {
        let whole = self.whole(session);
        let one = self.conversation(whole);
        let ways = self.links.ways(whole);
        let leads = ways.iter().any(|l| l.kind.is_family() || l.kind.copies());
        (one != whole || leads).then_some(one)
    }

    /// The saved ways of the conversation `session` belongs to, each by its own
    /// sessions: the same conversation under a new id, or handed over, is no way
    /// of its own. Side questions and empty ways are none.
    fn lines(&self, session: &str) -> BTreeMap<String, Vec<String>> {
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for id in self.links.family(session) {
            if !self.saved.contains(&id) || self.is_empty_way(&id) {
                continue;
            }
            let mut head = id.as_str();
            while let Some(link) = self.links.origin(head) {
                use LinkKind::{Continued, Handover, Part};
                if !matches!(link.kind, Continued | Handover | Part) {
                    break;
                }
                head = &link.from;
            }
            out.entry(head.to_string()).or_default().push(id);
        }
        out
    }

    /// How many ways the conversation has; `None` when it has one, and for a
    /// session that is none of them.
    pub fn way_count(&self, session: &str) -> Option<u32> {
        let lines = self.lines(session);
        let counted = lines.values().flatten().any(|id| id == session);
        (counted && lines.len() > 1).then_some(lines.len() as u32)
    }

    fn changed_after(&self, whole: &str, until: &str) -> BTreeSet<&str> {
        let ids = self.parts.get(whole).into_iter().flatten();
        ids.filter_map(|id| self.rows.get(id))
            .flat_map(|row| &row.part.changes)
            .filter(|c| c.at.as_str() > until)
            .map(|c| c.path.as_str())
            .collect()
    }

    /// The files this session and another way of it both changed after the two
    /// parted, by name. From the recorded changes alone.
    pub fn changed_in_both(&self, session: &str) -> Vec<String> {
        let mut out: BTreeSet<&str> = BTreeSet::new();
        let lines = self.lines(session);
        let mine = lines
            .iter()
            .find(|(_, ids)| ids.iter().any(|id| id == session));
        let Some((mine, _)) = mine else {
            return Vec::new();
        };
        for (_, ids) in lines.iter().filter(|(head, _)| *head != mine) {
            for other in ids {
                let common = self.common(session, other);
                let Some(common) = common.filter(|c| !c.until.is_empty()) else {
                    continue;
                };
                let own = self.changed_after(session, &common.until);
                let theirs = self.changed_after(other, &common.until);
                out.extend(own.intersection(&theirs));
            }
        }
        out.into_iter().map(str::to_string).collect()
    }

    /// The whole session of a stored part.
    pub fn whole<'a>(&'a self, session: &'a str) -> &'a str {
        self.rows.get(session).map_or(session, |r| r.whole.as_str())
    }

    /// One name for a conversation with all its ways, what it was handed over to
    /// and its side questions: for putting together what was found in them.
    pub fn conversation(&self, session: &str) -> String {
        let mut at = self.whole(session);
        while let Some(link) = self.links.origin(at) {
            if !link.kind.is_family() && !link.kind.copies() {
                break;
            }
            at = &link.from;
        }
        at.to_string()
    }

    /// What the whole session `session` has in common with `with`.
    pub fn common(&self, session: &str, with: &str) -> Option<&Common> {
        self.commons_of(session).find(|c| c.with == with)
    }

    /// Nothing is stored for any part of it.
    pub fn is_empty(&self, whole: &str) -> bool {
        !self.parts.contains_key(whole)
    }

    /// Every stored part of `session` was compared with `with`.
    pub fn compared(&self, session: &str, with: &str) -> bool {
        self.parts.get(session).is_some_and(|ids| {
            let mut rows = ids.iter().filter_map(|id| self.rows.get(id));
            rows.all(|row| row.part.with(with).is_some())
        })
    }

    /// What is stored for one part.
    pub fn part(&self, session: &str) -> Option<&SharedPart> {
        self.rows.get(session).map(|r| &r.part)
    }
}

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;
