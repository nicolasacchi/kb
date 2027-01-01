//! `kb inbox` - one answer to "what needs me now", for a shell or an agent.
//!
//! A THIN COMPOSITION of reads that already exist, one lane each: blocked live
//! sessions (`GET /api/sessions/live-status?blocked=1`), dispatch cards
//! waiting for the operator (`GET /api/dispatch?state=pending-operator`),
//! comments waiting for the operator (`GET /api/inbox`), slate asks addressed to the operator
//! (`GET /api/slates` and each board that has one), memory proposals
//! (`GET /api/proposals`) and pending guest drops (`GET /api/guest/drops`).
//! It writes nothing, asks no terminal-tier route and sends no intent header.
//!
//! An open comment waits for the operator when the agent wrote it and nobody
//! has replied (the web inbox's `awaitingReply` rule), or when it came in
//! through a reader link. The other open comments are only counted.
//!
//! A slate ask links to its board and never prints the command that answers as
//! the operator: agents read this output and must not post as the operator.
//! A memory proposal and a guest drop link to their page for the same reason:
//! the decision is the operator's, so no command that makes it is printed.
//!
//! Inside a lane the oldest wait comes first. Lanes are printed in a fixed
//! order; nothing is scored or ranked across them. A lane that is off, refused
//! or failed is named as not checked, never shown as empty.
//!
//! Text from the daemon (comment excerpts, ask lines, titles) may be written
//! by someone else, so every string is flattened to one line with control
//! characters removed. A guest drop's title, note and tags are never read.
//!
//! `kb changes --day` answers a different question (what happened on one day);
//! this is the state right now.

use super::comments::fmt_age;
use super::guest_live::shell_word;
use super::provenance;
use crate::http;
use anyhow::{anyhow, Result};
use kb_core::guest::clean_field;
use serde_json::{json, Value};
use std::fmt::Write as _;

/// Items printed per lane unless `--limit` says otherwise.
pub const DEFAULT_LIMIT: usize = 5;
const REQUEST_SECS: u64 = 10;
/// The largest page each route serves: oldest-first needs as much as there is.
const COMMENTS_PAGE: &str = "500";
const DISPATCH_PAGE: &str = "200";
const DROPS_PAGE: &str = "100";
const TEXT_CHARS: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    /// The id the lane knows the item by.
    id: String,
    /// Unix seconds it has been waiting since (0 = unknown).
    since: i64,
    what: String,
    /// The exact command or link that acts on it.
    next: String,
}

/// Why a lane was not checked.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Miss {
    Off(String),
    Refused(String),
    Failed(String),
}

impl Miss {
    fn parts(&self) -> (&'static str, &str) {
        match self {
            Miss::Off(r) => ("off", r),
            Miss::Refused(r) => ("refused", r),
            Miss::Failed(r) => ("failed", r),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Found {
    items: Vec<Item>,
    /// How many the daemon says there are, when it says more than it served.
    total: usize,
    /// Set when not everything was read: what is missing.
    partial: Option<String>,
    /// `total` is only a floor.
    at_least: bool,
    /// Open entries of the lane that are not waiting for the operator.
    others: usize,
}

struct Lane {
    id: &'static str,
    label: &'static str,
    /// Where the rest of a long lane is listed.
    rest: String,
    answer: Result<Found, Miss>,
}

fn clean(v: &Value) -> Option<String> {
    v.as_str()
        .map(|s| clean_field(s, TEXT_CHARS))
        .filter(|s| !s.is_empty())
}

/// An id or name that goes into a command: cleaned, then quoted if need be.
fn arg(v: &Value) -> String {
    shell_word(&clean(v).unwrap_or_else(|| "?".to_string()))
}

fn rows<'a>(body: &'a Value, key: &str) -> Result<&'a [Value], Miss> {
    body[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| Miss::Failed(format!("the answer has no `{key}` list")))
}

fn found(mut items: Vec<Item>) -> Found {
    items.sort_by(|a, b| (a.since, &a.id).cmp(&(b.since, &b.id)));
    let total = items.len();
    Found {
        items,
        total,
        ..Found::default()
    }
}

/// What a printed `kb` command needs to reach the daemon this run read:
/// empty without `--daemon`.
fn daemon_flag(daemon: Option<&str>, base: &str) -> String {
    match daemon {
        Some(_) => format!(" --daemon {}", shell_word(base)),
        None => String::new(),
    }
}

/// GET one JSON answer. A bodiless 404 is how a switched-off tier answers, so
/// `switch` names the switch for the lanes that have one.
async fn get(
    client: &reqwest::Client,
    url: &str,
    query: &[(&str, &str)],
    switch: Option<&str>,
) -> Result<Value, Miss> {
    let unreachable = |e: reqwest::Error| {
        Miss::Failed(if e.is_timeout() {
            format!("no answer within {REQUEST_SECS}s")
        } else {
            "the request failed".to_string()
        })
    };
    let resp = client
        .get(url)
        .query(query)
        .send()
        .await
        .map_err(unreachable)?;
    let status = resp.status().as_u16();
    let text = resp.text().await.map_err(unreachable)?;
    if (200..300).contains(&status) {
        return serde_json::from_str(&text)
            .map_err(|_| Miss::Failed("the answer is not JSON".to_string()));
    }
    if let Some(switch) = switch.filter(|_| status == 404 && text.trim().is_empty()) {
        return Err(Miss::Off(format!("{switch} is not enabled on this daemon")));
    }
    let detail = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|b| clean(&b["detail"]));
    let reason = match detail {
        Some(d) => format!("HTTP {status}: {d}"),
        None => format!("HTTP {status}"),
    };
    Err(match status {
        408 | 429 => Miss::Failed(reason),
        400..=499 => Miss::Refused(reason),
        _ => Miss::Failed(reason),
    })
}

fn blocked_lane(body: &Value, base: &str) -> Result<Found, Miss> {
    let items = rows(body, "sessions")?
        .iter()
        .filter(|r| r["blocked"].as_bool() == Some(true))
        .map(|r| {
            let id = clean(&r["session_id"]).unwrap_or_default();
            let name = clean(&r["name"])
                .or_else(|| clean(&r["title"]))
                .unwrap_or_else(|| id.chars().take(8).collect());
            let request = &r["request"];
            let asks = clean(&request["question"])
                .or_else(|| clean(&request["summary"]))
                .or_else(|| clean(&r["detail_reason"]))
                .unwrap_or_else(|| "needs an answer".to_string());
            let harness = clean(&r["harness"]).unwrap_or_default();
            let next = match clean(&r["term"]) {
                Some(term) => format!("{base}/terminals/{}", http::encode_path_segment(&term)),
                None => format!("{base}/sessions/{}", http::encode_path_segment(&id)),
            };
            Item {
                since: r["blocked_since_unix"]
                    .as_i64()
                    .or_else(|| r["since_unix"].as_i64())
                    .unwrap_or(0),
                what: format!("{harness} {name}: {asks}"),
                next,
                id,
            }
        })
        .collect();
    let mut f = found(items);
    // After a restart of kb. An older daemon does not say it.
    let after = &body["after_start"];
    f.partial = match (after["looked"].as_bool(), after["not_known"].as_u64()) {
        (Some(false), _) => Some("kb has just started and does not know yet".to_string()),
        (_, Some(n)) if n > 0 => Some(format!("{n} not known since kb started")),
        _ => None,
    };
    f.at_least = f.partial.is_some();
    Ok(f)
}

fn dispatch_lane(body: &Value, base: &str, at_daemon: &str, now: i64) -> Result<Found, Miss> {
    let items = rows(body, "items")?
        .iter()
        // The daemon writes the `expired` row from a loop; until then a card
        // past its window still reads as pending.
        .filter(|r| r["expires_at"].as_i64().is_none_or(|end| now < end))
        .map(|r| {
            let id = clean(&r["id"]).unwrap_or_default();
            Item {
                since: r["at"].as_i64().unwrap_or(0),
                what: clean(&r["text"]).unwrap_or_else(|| id.clone()),
                next: format!(
                    "{base}/dispatch  (read it: kb dispatch show {}{at_daemon})",
                    shell_word(&id)
                ),
                id,
            }
        })
        .collect();
    let mut f = found(items);
    if !body["next_cursor"].is_null() {
        f.partial = Some("older cards were not read".to_string());
        f.at_least = true;
    }
    Ok(f)
}

fn comments_lane(body: &Value, at_daemon: &str) -> Result<Found, Miss> {
    let rows = rows(body, "items")?;
    let served = rows.len();
    let items = rows
        .iter()
        .filter_map(|r| {
            let link = r["user"].as_str().filter(|u| provenance::is_link(Some(u)));
            let unanswered =
                r["author"].as_str() == Some("claude") && r["reply_count"].as_u64() == Some(0);
            if link.is_none() && !unanswered {
                return None;
            }
            let title = clean(&r["title"])
                .or_else(|| clean(&r["source_relative"]))
                .unwrap_or_default();
            let excerpt = clean(&r["excerpt"]).unwrap_or_default();
            let from = match link {
                Some(u) => format!(
                    " ({})",
                    clean_field(&provenance::who("you", Some(u)), TEXT_CHARS)
                ),
                None => String::new(),
            };
            Some(Item {
                id: clean(&r["comment_id"]).unwrap_or_default(),
                since: r["updated_at"].as_i64().unwrap_or(0),
                what: format!("{title}{from}: {excerpt}"),
                next: format!(
                    "kb comments show {} {}{at_daemon}",
                    arg(&r["kb"]),
                    arg(&r["artifact_id"])
                ),
            })
        })
        .collect();
    let mut f = found(items);
    // `total_open` counts every open comment, waiting for the operator or not.
    let total = (body["total_open"].as_u64().unwrap_or(0) as usize).max(served);
    f.others = total - f.total;
    if total > served {
        f.at_least = true;
        f.partial = Some(format!(
            "only the {served} most recent of {total} open comments were read, so older ones \
             waiting for you may be missing"
        ));
    }
    Ok(f)
}

fn proposals_lane(body: &Value, base: &str) -> Result<Found, Miss> {
    let rows = rows(body, "items")?;
    let served = rows.len();
    let items = rows
        .iter()
        .map(|r| {
            let id = clean(&r["id"]).unwrap_or_default();
            Item {
                since: r["created_at"].as_i64().unwrap_or(0),
                what: clean(&r["title"]).unwrap_or_else(|| id.clone()),
                next: format!("{base}/inbox"),
                id,
            }
        })
        .collect();
    let mut f = found(items);
    let total = body["total"].as_u64().unwrap_or(0) as usize;
    if total > served {
        f.total = total;
        f.partial = Some(format!(
            "the daemon serves the {served} newest of {total}, so older ones are not shown"
        ));
    }
    Ok(f)
}

/// Whether a question waits for the operator. The daemon says it
/// (`waits_for_you`, left out when it does not); one from before that field
/// sends it on no card at all, and then a question nobody answered waits.
fn waits(ask: &Value, daemon_says: bool) -> bool {
    if daemon_says {
        return ask["waits_for_you"].as_bool() == Some(true);
    }
    ask["to"].as_str() == Some("you") && ask["answers"].as_u64().unwrap_or(0) == 0
}

/// The asks of one board that wait for the operator, one per question (two
/// live edits of one post are one question).
fn board_asks(board: &Value, base: &str, slug: &str, now: i64) -> Result<Vec<Item>, Miss> {
    let asks = board["sections"]["ask"]
        .as_array()
        .ok_or_else(|| Miss::Failed("the board has no `ask` section".to_string()))?;
    let mut seen = std::collections::HashSet::new();
    let says = asks.iter().any(|a| a.get("waits_for_you").is_some());
    Ok(asks
        .iter()
        .filter(|a| waits(a, says))
        .filter_map(|a| {
            let seq = a["seq"].as_u64()?;
            if !seen.insert(a["supersedes"].as_u64().unwrap_or(seq)) {
                return None;
            }
            let who = clean(&a["who"]["tag"]).unwrap_or_default();
            let line = clean(&a["line"]).unwrap_or_default();
            Some(Item {
                id: format!("{slug}#{seq}"),
                since: now - a["age_secs"].as_i64().unwrap_or(0),
                what: format!("{slug} #{seq} from {who}: {line}"),
                next: format!("{base}/slates/{}", http::encode_path_segment(slug)),
            })
        })
        .collect())
}

async fn asks_lane(client: &reqwest::Client, base: &str, now: i64) -> Result<Found, Miss> {
    let list = get(client, &format!("{base}/api/slates"), &[], None).await?;
    let slates = list
        .as_array()
        .ok_or_else(|| Miss::Failed("the answer is not a list".to_string()))?;
    let mut items = Vec::new();
    let mut unread = Vec::new();
    let mut unread_asks = 0;
    let mut first_miss = None;
    let mut read = 0;
    for s in slates {
        let waiting = s["ask_for_you"].as_u64().unwrap_or(0) as usize;
        if waiting == 0 {
            continue;
        }
        let Some(slug) = clean(&s["slug"]) else {
            continue;
        };
        let url = format!("{base}/api/slates/{}", http::encode_path_segment(&slug));
        let board = get(client, &url, &[("view", "board")], None).await;
        match board.and_then(|b| board_asks(&b, base, &slug, now)) {
            Ok(mut asks) => {
                read += 1;
                items.append(&mut asks);
            }
            Err(miss) => {
                unread.push(slug);
                unread_asks += waiting;
                first_miss.get_or_insert(miss);
            }
        }
    }
    // Not one board could be read: the lane was not checked at all.
    if let Some(miss) = first_miss.filter(|_| read == 0) {
        return Err(miss);
    }
    let mut f = found(items);
    if !unread.is_empty() {
        f.total += unread_asks;
        f.partial = Some(format!("slate(s) not read: {}", unread.join(", ")));
    }
    Ok(f)
}

/// Reads ids, key, time and size only: a drop's title, note and tags were
/// written by an outside agent.
fn drops_lane(body: &Value, base: &str) -> Result<Found, Miss> {
    let items = rows(body, "drops")?
        .iter()
        .map(|d| {
            let id = clean(&d["id"]).unwrap_or_default();
            let key = clean(&d["grant"]).unwrap_or_default();
            let dead = match d["grant_state"].as_str() {
                Some("live") | None => String::new(),
                Some(s) => format!(", key {}", clean_field(s, 20)),
            };
            Item {
                since: d["created"].as_i64().unwrap_or(0),
                what: format!(
                    "drop {id} from key {key}, {} bytes{dead}",
                    d["bytes"].as_u64().unwrap_or(0)
                ),
                next: format!("{base}/guests"),
                id,
            }
        })
        .collect();
    let mut f = found(items);
    if !body["next_cursor"].is_null() {
        f.partial = Some("older drops were not read".to_string());
        f.at_least = true;
    }
    Ok(f)
}

async fn gather(client: &reqwest::Client, base: &str, at_daemon: &str, now: i64) -> Vec<Lane> {
    let blocked = async {
        let url = format!("{base}/api/sessions/live-status");
        let body = get(client, &url, &[("blocked", "1")], None).await?;
        blocked_lane(&body, base)
    };
    let dispatch = async {
        let url = format!("{base}/api/dispatch");
        let query = [("state", "pending-operator"), ("limit", DISPATCH_PAGE)];
        let body = get(client, &url, &query, Some("[dispatch]")).await?;
        dispatch_lane(&body, base, at_daemon, now)
    };
    let comments = async {
        let url = format!("{base}/api/inbox");
        let body = get(client, &url, &[("limit", COMMENTS_PAGE)], None).await?;
        comments_lane(&body, at_daemon)
    };
    let asks = asks_lane(client, base, now);
    let proposals = async {
        let body = get(client, &format!("{base}/api/proposals"), &[], None).await?;
        proposals_lane(&body, base)
    };
    let drops = async {
        let url = format!("{base}/api/guest/drops");
        let query = [("state", "pending"), ("limit", DROPS_PAGE)];
        let body = get(client, &url, &query, Some("[guest]")).await?;
        drops_lane(&body, base)
    };
    let (blocked, dispatch, comments, asks, proposals, drops) =
        tokio::join!(blocked, dispatch, comments, asks, proposals, drops);
    let lane = |id, label, rest: String, answer| Lane {
        id,
        label,
        rest,
        answer,
    };
    vec![
        lane(
            "blocked",
            "blocked sessions",
            format!("{base}/sessions"),
            blocked,
        ),
        lane(
            "dispatch",
            "dispatch cards",
            format!("kb dispatch ls --pending{at_daemon}"),
            dispatch,
        ),
        lane(
            "comments",
            "comments for you",
            format!("kb comments inbox --limit 500{at_daemon}"),
            comments,
        ),
        lane("asks", "slate asks for you", format!("{base}/slates"), asks),
        lane(
            "proposals",
            "memory proposals",
            format!("kb proposals list{at_daemon}"),
            proposals,
        ),
        lane(
            "drops",
            "guest drops",
            format!("kb guest drops{at_daemon}"),
            drops,
        ),
    ]
}

/// Ids of the lanes that were not checked.
fn not_checked(lanes: &[Lane]) -> Vec<&'static str> {
    lanes
        .iter()
        .filter(|l| l.answer.is_err())
        .map(|l| l.id)
        .collect()
}

fn to_json(lanes: &[Lane], limit: usize) -> Value {
    let out: Vec<Value> = lanes
        .iter()
        .map(|l| match &l.answer {
            Ok(f) => {
                let items: Vec<Value> = f
                    .items
                    .iter()
                    .take(limit)
                    .map(|i| {
                        json!({
                            "id": i.id,
                            "since_unix": i.since,
                            "what": i.what,
                            "next": i.next,
                        })
                    })
                    .collect();
                json!({
                    "id": l.id,
                    "status": "ok",
                    "total": f.total,
                    "total_is_floor": f.at_least,
                    "more": f.total.saturating_sub(items.len()),
                    "partial": f.partial,
                    "others": f.others,
                    "rest": l.rest,
                    "items": items,
                })
            }
            Err(miss) => {
                let (status, reason) = miss.parts();
                json!({"id": l.id, "status": status, "reason": reason})
            }
        })
        .collect();
    json!({"lanes": out, "not_checked": not_checked(lanes)})
}

fn render(lanes: &[Lane], limit: usize) -> String {
    let mut o = String::new();
    for l in lanes {
        let f = match &l.answer {
            Ok(f) => f,
            Err(miss) => {
                let (status, reason) = miss.parts();
                let _ = writeln!(o, "{}: not checked ({status}: {reason})", l.label);
                continue;
            }
        };
        let floor = if f.at_least { "+" } else { "" };
        let note = f
            .partial
            .as_ref()
            .map(|p| format!(" ({p})"))
            .unwrap_or_default();
        if f.total == 0 && f.partial.is_none() {
            let _ = writeln!(o, "{}: nothing waiting", l.label);
        } else {
            let _ = writeln!(o, "{}: {}{floor}{note}", l.label, f.total);
            let shown = f.items.len().min(limit);
            for i in f.items.iter().take(limit) {
                let _ = writeln!(o, "  {:>4}  {}  → {}", fmt_age(i.since), i.what, i.next);
            }
            let more = f.total.saturating_sub(shown);
            if more > 0 {
                let _ = writeln!(o, "        {more}{floor} more → {}", l.rest);
            }
        }
        // Only the comments lane has entries that wait for someone else.
        if f.others > 0 {
            let unread = if f.at_least { " or unread" } else { "" };
            let _ = writeln!(
                o,
                "        {} other{unread} open comments → {}",
                f.others, l.rest
            );
        }
    }
    let missed = not_checked(lanes);
    if !missed.is_empty() {
        let _ = writeln!(o, "\nnot checked: {}", missed.join(", "));
    }
    o
}

/// `kb inbox [--limit N] [--json]`.
pub async fn run(
    limit: usize,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let base = http::detect_daemon(daemon, bearer).await.ok_or_else(|| {
        anyhow!(
            "daemon not reachable{} — start it with `kb daemon`",
            daemon.map(|d| format!(" at {d}")).unwrap_or_default()
        )
    })?;
    let base = base.trim_end_matches('/');
    let client = http::client_with_timeout_and_bearer(REQUEST_SECS, bearer)?;
    let at_daemon = daemon_flag(daemon, base);
    let lanes = gather(&client, base, &at_daemon, chrono::Utc::now().timestamp()).await;
    if json_out {
        println!("{}", serde_json::to_string_pretty(&to_json(&lanes, limit))?);
    } else {
        print!("{}", render(&lanes, limit));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_past_its_window_is_not_waiting() {
        let body = json!({"items": [
            {"id": "d-2", "at": 500, "expires_at": 800, "text": "new"},
            {"id": "d-1", "at": 100, "expires_at": 400, "text": "old"},
        ], "next_cursor": null});
        let f = dispatch_lane(&body, "http://d", "", 400).unwrap();
        assert_eq!(f.total, 1);
        assert_eq!(f.items[0].id, "d-2");
        assert!(f.items[0].next.contains("kb dispatch show d-2"));
    }

    #[test]
    fn only_unanswered_asks_to_you_count_and_an_edit_is_one_question() {
        let board = json!({"sections": {"ask": [
            {"seq": 4, "to": "you", "answers": 0, "supersedes": 2, "age_secs": 10, "line": "a?"},
            {"seq": 5, "to": "you", "answers": 0, "supersedes": 2, "age_secs": 10, "line": "b?"},
            {"seq": 6, "to": "you", "answers": 1, "age_secs": 10, "line": "answered?"},
            {"seq": 7, "to": "any", "answers": 0, "age_secs": 10, "line": "anyone?"},
            {"seq": 8, "answers": 0, "age_secs": 10, "line": "no addressee?"},
        ]}});
        let ids: Vec<String> = board_asks(&board, "http://d", "p", 100)
            .unwrap()
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(ids, ["p#4"]);
    }

    #[test]
    fn the_daemon_says_which_question_waits_and_an_agents_answer_does_not_take_it() {
        let board = json!({"sections": {"ask": [
            {"seq": 4, "to": "you", "answers": 1, "waits_for_you": true, "age_secs": 9, "line": "a?"},
            {"seq": 5, "to": "you", "answers": 1, "age_secs": 9, "line": "you answered?"},
        ]}});
        let items = board_asks(&board, "http://d", "p", 100).unwrap();
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["p#4"]);
    }

    #[test]
    fn text_from_others_cannot_carry_escapes_or_a_second_line() {
        let body = json!({"total_open": 1, "items": [{
            "kb": "a b", "artifact_id": "abc", "comment_id": "c",
            "title": "t\u{1b}[31m", "excerpt": "one\ntwo", "updated_at": 1,
            "author": "claude", "reply_count": 0,
        }]});
        let f = comments_lane(&body, "").unwrap();
        assert_eq!(f.items[0].what, "t[31m: one two");
        assert_eq!(f.items[0].next, "kb comments show 'a b' abc");
    }

    #[test]
    fn what_a_restarted_daemon_cannot_know_is_said() {
        let lane = |after: Value| {
            let body = json!({ "sessions": [], "after_start": after });
            blocked_lane(&body, "http://kb").unwrap()
        };
        for after in [Value::Null, json!({ "looked": true, "not_known": 0 })] {
            assert_eq!(lane(after).partial, None);
        }
        let f = lane(json!({ "looked": true, "not_known": 2 }));
        assert_eq!(f.partial.as_deref(), Some("2 not known since kb started"));
        assert!(f.at_least);
        assert!(lane(json!({ "looked": false, "not_known": 0 })).at_least);
    }

    #[test]
    fn a_list_the_daemon_cut_is_said_to_be_partial() {
        let body = json!({"total": 9, "items": [{"id": "p1", "kb": "k", "created_at": 1}]});
        let f = proposals_lane(&body, "http://d").unwrap();
        assert_eq!(f.total, 9);
        assert!(f.partial.unwrap().contains("1 newest of 9"));
    }

    #[test]
    fn only_unanswered_agent_comments_and_reader_link_comments_wait() {
        let row = |id: &str, author: &str, replies: u64, user: Option<&str>| {
            json!({"kb": "k", "artifact_id": "a", "comment_id": id, "updated_at": 1,
                "author": author, "reply_count": replies, "user": user})
        };
        let body = json!({"total_open": 4, "items": [
            row("asked", "claude", 0, None),
            row("answered", "claude", 1, None),
            row("mine", "you", 0, Some("sam")),
            row("link", "you", 2, Some("kindle.0a0a0a0a@reader")),
        ]});
        let f = comments_lane(&body, "").unwrap();
        let ids: Vec<&str> = f.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["asked", "link"]);
        assert_eq!((f.total, f.others, f.at_least), (2, 2, false));
        assert!(f.partial.is_none());
    }

    #[test]
    fn a_cut_comment_page_or_cursor_makes_the_count_a_floor() {
        let comments = json!({"total_open": 9, "items": [{"comment_id": "c", "author": "you"}]});
        let f = comments_lane(&comments, "").unwrap();
        assert_eq!((f.total, f.others, f.at_least), (0, 9, true));
        assert!(f.partial.unwrap().contains("1 most recent of 9"));

        let cards = json!({"items": [], "next_cursor": "n"});
        let f = dispatch_lane(&cards, "http://d", "", 0).unwrap();
        assert!(f.at_least);
        assert_eq!(f.partial.as_deref(), Some("older cards were not read"));

        let drops = json!({"drops": [], "next_cursor": "n"});
        let f = drops_lane(&drops, "http://d").unwrap();
        assert!(f.at_least);
        assert_eq!(f.partial.as_deref(), Some("older drops were not read"));
    }

    #[test]
    fn commands_name_the_daemon_only_when_one_was_given() {
        assert_eq!(daemon_flag(None, "http://d:1"), "");
        assert_eq!(
            daemon_flag(Some("http://d:1/"), "http://d:1"),
            " --daemon 'http://d:1'"
        );
    }

    #[test]
    fn an_answer_of_another_shape_is_a_failed_lane_not_an_empty_one() {
        assert!(matches!(
            comments_lane(&json!({}), ""),
            Err(Miss::Failed(_))
        ));
    }
}
