//! The guest tier's two session calls (GSESS): `GET /g/v1/sessions` and
//! `GET /g/v1/sessions/{id}`.
//!
//! A child module of `guest` (it shares the one call/answer/access-row
//! plumbing and adds no route of its own). It reuses the operator tier's
//! engines by extraction and adds NO interpretation: `live_rows` (the live
//! registry plus landed captures), `captured_view` (the one `session-view/1`
//! engine) and `bound_tail` (the live terminal tail). What is its own is the
//! visibility rule, the scrubbing and the plain-text presenter
//! (`kb_core::guest::session_text`).
//!
//! VISIBILITY, decided on every call from the live row, never remembered: a
//! session is visible only while
//! - the live registry holds it (a row built from a landed capture alone cannot
//!   tell a session that waits from one that ended minutes ago) and its state
//!   is `working`, `stalled`, `waiting` or `cold`;
//! - its working directory (from the UNREDACTED row) lies under a configured
//!   root by whole path components (`GuestSection::session_project_of`);
//! - the directory most of its captured transcript was written in, when there
//!   is a capture, lies under a root too: a session of another project does not
//!   become readable by changing directory for a while.
//!
//! Anything else - unknown, finished, outside, malformed id - is the ONE
//! `not-found`, and a refused call never names the session in its access row.
//! Parameters are checked only after visibility, so a bad parameter is never
//! an oracle for existence. The directory is what the session's own hook
//! reports: a process that can post beats to the daemon is already inside the
//! operator's trust.
//!
//! Every string that leaves is scrubbed with all three layers (secrets, paths,
//! entropy), per block before it is cut, and the final text once more. The
//! kb-memory floor holds because the presenter never prints a memory
//! injection, a system reminder, thinking or the result of a call that asked
//! kb. No identity is minted and nothing here reads a header.

use super::{Call, Done, Reply};
use crate::routes::sessions::{
    blocked_claim_live, captured_view, derive_project, fallback_name, live_rows,
    redact_for_non_loopback, LiveRowsOpts, LiveStatusRow,
};
use crate::routes::sessions_chain_view;
use crate::routes::terms::{parse_term_items, runner_for};
use crate::routes::{buffered_join, CorpusFut};
use crate::terminal::conv_tail::bound_tail;
use crate::terminal::wire::{RunnerReply, RunnerRequest};
use axum::http::StatusCode;
use kb_core::guest::access::Verb;
use kb_core::guest::render::{
    BackgroundView, Code, Problem, SessionItem, SessionListView, TerminalItem, WaitingFor,
};
use kb_core::guest::session_text::{self, Input, Page, TurnRef};
use kb_core::session_scrub::{scrub_transcript, ScrubOptions};
use kb_core::sessions::live::{LiveState, NameSource};
use kb_core::sessions::view::Turn;
use std::collections::HashSet;
use std::time::Duration;

/// Sessions listed at most.
const LIST_MAX: usize = 100;
/// The runner's whole say in a list.
const TERMINALS_BOUND: Duration = Duration::from_secs(2);
/// The tail read's whole say in a read.
const TAIL_BOUND: Duration = Duration::from_secs(3);
const DEFAULT_LIMIT: usize = 16 * 1024;
const MIN_LIMIT: usize = 1024;

/// Every layer. The one scrub this tier applies to a string.
fn scrub_all(s: &str) -> String {
    scrub_transcript(
        s,
        &ScrubOptions {
            secrets: true,
            paths: true,
            entropy: true,
        },
    )
    .0
}

/// One line, scrubbed, at most `max` chars.
fn scrub_line(s: &str, max: usize) -> String {
    scrub_all(s)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect()
}

/// A session id as the daemons mint them: a short token, nothing else.
fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn state_word(s: LiveState) -> Option<&'static str> {
    match s {
        LiveState::Working => Some("working"),
        LiveState::Stalled => Some("stalled"),
        LiveState::Waiting => Some("waiting"),
        LiveState::Cold => Some("cold"),
        LiveState::Finished | LiveState::PresumedEnded => None,
    }
}

fn state_rank(s: &str) -> u8 {
    match s {
        "working" | "stalled" => 0,
        "waiting" => 1,
        _ => 2,
    }
}

/// What a call may know of the live sessions.
struct Seen {
    /// The rows a key may see, each with the project its working directory is
    /// under, UNREDACTED (the caller redacts what it prints).
    rows: Vec<(LiveStatusRow, String)>,
    /// Every terminal some live session holds, a session the key may not see
    /// included: such a terminal is not "a terminal without a session".
    held: HashSet<String>,
}

async fn visible(call: &Call<'_>) -> Seen {
    let live = live_rows(
        call.state,
        &LiveRowsOpts {
            tier0: false,
            ..Default::default()
        },
    )
    .await;
    let held = live.iter().filter_map(|r| r.term.clone()).collect();
    let mut rows: Vec<(LiveStatusRow, String)> = live
        .into_iter()
        .filter_map(|r| {
            state_word(r.state)?;
            if !id_ok(&r.session_id) {
                return None;
            }
            let project = call.rt.cfg.session_project_of(r.cwd.as_deref()?)?;
            Some((r, project))
        })
        .collect();
    if !rows.is_empty() {
        let ids: Vec<String> = rows.iter().map(|(r, _)| r.session_id.clone()).collect();
        match homes_outside(call, ids).await {
            Some(outside) => rows.retain(|(r, _)| !outside.contains(&r.session_id)),
            // Nobody can say where these sessions belong: show none.
            None => rows.clear(),
        }
    }
    Seen { rows, held }
}

/// Which of `ids` have a capture whose main working directory (the one most of
/// its records carry) is under no root. `None` when a store did not answer.
async fn homes_outside(call: &Call<'_>, ids: Vec<String>) -> Option<HashSet<String>> {
    let ids = &ids;
    let mut futs: Vec<CorpusFut<'_, Option<Vec<String>>>> = Vec::new();
    for (kb, ctx) in call.state.session_kbs() {
        futs.push(Box::pin(async move {
            match ctx.storage.sessions_get_many(ids.clone()).await {
                Ok(found) => Some(
                    found
                        .into_iter()
                        .filter(|r| {
                            r.cwd
                                .as_deref()
                                .is_some_and(|c| call.rt.cfg.session_project_of(c).is_none())
                        })
                        .map(|r| r.session_id)
                        .collect(),
                ),
                Err(e) => {
                    tracing::warn!(kb = %kb, error = %e, "guest sessions: home directory lookup failed");
                    None
                }
            }
        }));
    }
    let answers = buffered_join(futs, call.state.fanout_cap).await;
    let mut outside = HashSet::new();
    for a in answers {
        outside.extend(a?);
    }
    Some(outside)
}

fn waiting_for(row: &LiveStatusRow) -> Option<WaitingFor> {
    if !blocked_claim_live(row.blocked, row.state) {
        return None;
    }
    let Some(r) = row.request.as_ref() else {
        // Blocked, and the harness sent no request: say so with what it gave.
        return Some(WaitingFor {
            kind: "unspecified".to_string(),
            tool: row.blocked_tool.as_deref().map(|s| scrub_line(s, 64)),
            summary: row.detail_reason.as_deref().map(|s| scrub_line(s, 300)),
            question: None,
            options: None,
        });
    };
    Some(WaitingFor {
        kind: r.kind.as_str().to_string(),
        tool: r.tool.as_deref().map(|s| scrub_line(s, 64)),
        summary: r.summary.as_deref().map(|s| scrub_line(s, 300)),
        question: r.question.as_deref().map(|s| scrub_line(s, 500)),
        options: r
            .options
            .as_ref()
            .map(|o| o.iter().map(|s| scrub_line(s, 200)).collect()),
    })
}

/// [`redact_for_non_loopback`], and the name a person gave the session stays
/// inside: it was written for that person's own pages. A session without a name is
/// called by its own folder: the main folder of its repository may lie outside
/// what the key sees.
fn redact_for_guest(row: &mut LiveStatusRow) {
    let folder = derive_project(row.cwd.as_deref());
    let own = fallback_name(folder.as_deref(), &row.session_id);
    for (source, name) in &mut row.name_rungs {
        if *source == NameSource::Fallback {
            name.clone_from(&own);
        }
    }
    if row.name_source == Some(NameSource::Fallback) {
        row.name = Some(own);
    }
    row.name_rungs
        .retain(|(source, _)| *source != NameSource::Operator);
    if row.name_source == Some(NameSource::Operator) {
        row.name = None;
        row.name_source = Some(NameSource::Fallback);
    }
    redact_for_non_loopback(row);
}

/// The wire item of one visible row. `row` has been through
/// [`redact_for_guest`] already.
fn item_of(row: &LiveStatusRow, project: &str, state: &str) -> SessionItem {
    SessionItem {
        id: row.session_id.clone(),
        project: project.to_string(),
        harness: scrub_line(&row.harness, 32),
        state: state.to_string(),
        since_secs: row.since_secs,
        name: scrub_line(row.name.as_deref().unwrap_or(project), 200),
        branch: row
            .status
            .as_ref()
            .and_then(|s| s.branch.as_deref())
            .map(|b| scrub_line(b, 120)),
        model: row
            .model
            .as_deref()
            .or_else(|| row.status.as_ref().and_then(|s| s.model.as_deref()))
            .map(|m| scrub_line(m, 80)),
        in_terminal: row.term.is_some(),
        last_line: row.last_line.as_deref().map(|l| scrub_line(l, 300)),
        waiting_for: waiting_for(row),
        background: row.background.map(|b| BackgroundView {
            agent: b.agent,
            shell: b.shell,
            other: b.other,
        }),
    }
}

/// Waiting-for-the-operator first, then working/stalled, waiting, cold; each
/// group most recent first; the id is the last tie-break.
fn order(items: &mut [SessionItem]) {
    items.sort_by(|a, b| {
        (
            a.waiting_for.is_none(),
            state_rank(&a.state),
            a.since_secs,
            &a.id,
        )
            .cmp(&(
                b.waiting_for.is_none(),
                state_rank(&b.state),
                b.since_secs,
                &b.id,
            ))
    });
}

/// `GET /g/v1/sessions`.
pub(super) async fn list_sessions(call: &Call<'_>) -> Done {
    let mut row = call.row(Verb::Sessions);
    let seen = visible(call).await;
    let mut items: Vec<SessionItem> = seen
        .rows
        .into_iter()
        .filter_map(|(mut r, project)| {
            let state = state_word(r.state)?;
            redact_for_guest(&mut r);
            Some(item_of(&r, &project, state))
        })
        .collect();
    order(&mut items);
    items.truncate(LIST_MAX);
    let terminals = terminals(call, &seen.held).await;
    row.hits = Some(items.len() as u64);
    let view = SessionListView::new(chrono::Utc::now().timestamp(), items, terminals);
    Done {
        reply: Reply::json(&view),
        row,
    }
}

/// Terminals under a root that no live session holds, or `None` when terminals
/// are off or the runner did not answer in time.
async fn terminals(call: &Call<'_>, held: &HashSet<String>) -> Option<Vec<TerminalItem>> {
    if !call.state.config.read().await.terminal.enabled() {
        return None;
    }
    let runner = runner_for(call.state).await;
    let reply = tokio::time::timeout(TERMINALS_BOUND, runner.call(&RunnerRequest::List {}))
        .await
        .ok()?
        .ok()?;
    let RunnerReply::Ok { data } = reply else {
        return None;
    };
    let items = parse_term_items(&data)?;
    let mut out: Vec<TerminalItem> = items
        .iter()
        .filter(|t| !held.contains(&t.id))
        .filter_map(|t| {
            // BPH-A2: the runner's facts are typed fields of the row now, not `extra`.
            let cwd = t.cwd.as_deref()?;
            let project = call.rt.cfg.session_project_of(cwd)?;
            Some(TerminalItem {
                project,
                harness: scrub_line(t.harness.as_deref().unwrap_or("unknown"), 32),
                started: t.started_unix.unwrap_or(0),
                ended: t.pane_dead,
            })
        })
        .collect();
    out.sort_by(|a, b| (b.started, &a.project).cmp(&(a.started, &b.project)));
    out.truncate(LIST_MAX);
    Some(out)
}

/// `before` / `after` / `limit`, or the sentence-free `None` of a bad call.
struct Params {
    limit: usize,
    before: Option<String>,
    after: Option<String>,
}

fn params(call: &Call<'_>) -> Option<Params> {
    let max = usize::try_from(call.rt.cfg.max_read_bytes).unwrap_or(usize::MAX);
    let limit = match call.param("limit") {
        None => DEFAULT_LIMIT.min(max).max(MIN_LIMIT.min(max)),
        Some(l) => {
            let n: usize = l.parse().ok()?;
            if !(MIN_LIMIT..=max).contains(&n) {
                return None;
            }
            n
        }
    };
    let cursor = |k: &str| -> Option<Option<String>> {
        match call.param(k) {
            None => Some(None),
            Some(c) => session_text::parse_cursor(c).map(|_| Some(c.to_string())),
        }
    };
    let before = cursor("before")?;
    let after = cursor("after")?;
    if before.is_some() && after.is_some() {
        return None;
    }
    Some(Params {
        limit,
        before,
        after,
    })
}

/// The minute, UTC, as the blocks of the text print it.
fn minute(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|d| d.format("%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "?".to_string())
}

fn span(secs: i64) -> String {
    match secs.max(0) {
        s @ 0..=59 => format!("{s} s"),
        s @ 60..=3_599 => format!("{} min", s / 60),
        s @ 3_600..=86_399 => format!("{} h", s / 3_600),
        s => format!("{} days", s / 86_400),
    }
}

/// A turn id shaped like a capture's (`t-` and 12 lowercase hex).
fn is_turn_id(id: &str) -> bool {
    session_text::parse_cursor(&format!("{id}.0")).is_some()
}

/// The turns the conversation left behind. The capture (`turns`, of which it
/// says `before`) knows what was left before it; the live tail (`since`) knows
/// the rest, and from the turn it judges on it alone says so: the person can
/// have gone back to a branch the capture still calls left.
fn left_turns<'a>(
    turns: &'a [Turn],
    before: &'a [String],
    judged_from: Option<&str>,
    since: &'a [String],
) -> HashSet<&'a str> {
    let mut left: HashSet<&str> = before.iter().map(String::as_str).collect();
    let at = judged_from.and_then(|id| turns.iter().position(|t| t.id == id));
    for t in &turns[at.unwrap_or(turns.len())..] {
        left.remove(t.id.as_str());
    }
    left.extend(since.iter().map(String::as_str));
    left
}

/// `GET /g/v1/sessions/{id}`.
pub(super) async fn read_session(call: &Call<'_>, id: &str) -> Done {
    let mut row = call.row(Verb::Session);
    let not_found = || Problem::new(Code::NotFound, None);
    if !id_ok(id) {
        return call.refuse(row, not_found());
    }
    let Some((live, project)) = visible(call)
        .await
        .rows
        .into_iter()
        .find(|(r, _)| r.session_id == id)
    else {
        return call.refuse(row, not_found());
    };
    // From here the session is known to exist and to be visible.
    row.doc = Some(id.to_string());
    row.rel = Some(project.clone());
    let Some(p) = params(call) else {
        return call.refuse(row, Problem::new(Code::BadRequest, None));
    };

    // The landed capture, through the one engine (secrets first, then
    // interpreted; every layer is applied by the presenter per block).
    let captured = match sessions_chain_view::place(call.state, id).await {
        Some(place) => captured_view(call.state, id, &place, ScrubOptions::secrets_only(), "s")
            .await
            .ok(),
        None => None,
    };
    let after_turn = captured
        .as_ref()
        .and_then(|c| c.view.turns.last())
        .map(|t| t.id.clone())
        .filter(|t| is_turn_id(t));
    // The live tail, only through the verified binding of the live row.
    let tail = match live.term.as_deref() {
        Some(term) => {
            tokio::time::timeout(TAIL_BOUND, bound_tail(call.state, term, after_turn, None))
                .await
                .ok()
                .map(|(answer, _)| answer)
                .filter(|a| a.available && a.session_id.as_deref() == Some(id))
        }
        None => None,
    };

    // The header, scrubbed.
    let mut redacted = live.clone();
    redact_for_guest(&mut redacted);
    let state = state_word(live.state).unwrap_or("working");
    let mut head = vec![format!(
        "session {id} · {project} · {} · {state}, {}{}",
        scrub_line(&live.harness, 32),
        span(live.since_secs),
        if live.term.is_some() {
            " · in a terminal"
        } else {
            ""
        }
    )];
    head.push(format!(
        "name: {}",
        scrub_line(redacted.name.as_deref().unwrap_or(&project), 200)
    ));
    if let Some(w) = waiting_for(&redacted) {
        let what = w
            .question
            .or(w.summary)
            .or(w.tool)
            .unwrap_or_else(|| "a decision".to_string());
        head.push(format!("waiting for the operator: {} · {what}", w.kind));
    }
    let gap = tail.as_ref().is_some_and(|t| t.gap) && captured.is_some();
    // Says exactly what the text is made of: without the live terminal the
    // text can be hours old while the session works.
    let not_live = if live.term.is_some() {
        "the live terminal cannot be read now"
    } else {
        "what came after is not shown"
    };
    let source = match (&captured, &tail) {
        (None, None) => format!("nothing captured yet; {not_live}"),
        (Some(c), None) => format!("captured {} UTC; {not_live}", minute(c.mtime_unix)),
        (Some(c), Some(_)) => {
            format!(
                "captured {} UTC, plus the live terminal",
                minute(c.mtime_unix)
            )
        }
        (None, Some(_)) => "the live terminal (nothing captured yet)".to_string(),
    };
    head.push(format!("source: {source}. Times are UTC."));

    let limit = p.limit;
    let page_before = p.before;
    let page_after = p.after;
    let built = tokio::task::spawn_blocking(move || {
        let mut turns: Vec<TurnRef<'_>> = Vec::new();
        let (seen, before): (&[Turn], &[String]) = match &captured {
            Some(c) => (&c.view.turns, &c.view.rewound),
            None => (&[], &[]),
        };
        let (from, since): (Option<&str>, &[String]) = match &tail {
            Some(t) => (t.judged_from.as_deref(), &t.rewound_turns),
            None => (None, &[]),
        };
        let left = left_turns(seen, before, from, since);
        let tail_turns: Vec<&Turn> = tail
            .as_ref()
            .map(|t| t.turns.iter().map(|x| &x.turn).collect())
            .unwrap_or_default();
        if let Some(c) = &captured {
            let replaced = tail_turns
                .first()
                .map(|f| f.id.as_str())
                .filter(|id| c.view.turns.last().is_some_and(|l| l.id == *id));
            let keep = c.view.turns.len() - usize::from(replaced.is_some());
            for t in &c.view.turns[..keep] {
                turns.push(TurnRef {
                    turn: t,
                    stable: true,
                    gap_before: false,
                    left: left.contains(t.id.as_str()),
                });
            }
        }
        if let Some(a) = &tail {
            for (i, t) in a.turns.iter().enumerate() {
                turns.push(TurnRef {
                    turn: &t.turn,
                    stable: t.stable,
                    gap_before: i == 0 && gap,
                    left: left.contains(t.turn.id.as_str()),
                });
            }
        }
        let page = match (&page_before, &page_after) {
            (Some(b), _) => Page::Before(b),
            (_, Some(a)) => Page::After(a),
            _ => Page::Newest,
        };
        let rendered = session_text::render(&Input {
            turns: &turns,
            head: &head,
            page,
            limit,
            scrub: &scrub_all,
        });
        let text = scrub_all(&rendered.text);
        (text, rendered.first, rendered.last)
    })
    .await;
    let Ok((text, first, last)) = built else {
        return call.refuse(row, Problem::new(Code::Unavailable, None));
    };
    let mut headers = vec![("x-kb-session", id.to_string())];
    if let Some(f) = first {
        headers.push(("x-kb-first", f));
    }
    if let Some(l) = last {
        headers.push(("x-kb-last", l));
    }
    Done {
        reply: Reply {
            status: StatusCode::OK,
            content_type: "text/plain; charset=utf-8",
            headers,
            body: text.into_bytes(),
            code: None,
        },
        row,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branch_the_person_went_back_to_is_not_called_left() {
        let turns: Vec<Turn> = ["t1", "t2", "t3", "t4"]
            .iter()
            .map(|id| Turn {
                id: id.to_string(),
                ordinal: 0,
                role: kb_core::sessions::view::Role::Human,
                ts: None,
                sidechain: false,
                agent_id: None,
                items: Vec::new(),
                raw_lines: Vec::new(),
            })
            .collect();
        let ids = |v: &[&str]| -> Vec<String> { v.iter().map(|s| s.to_string()).collect() };
        // The capture: t1 and t2 were left. The tail, from t2 on: t3 was.
        let (before, since) = (ids(&["t1", "t2"]), ids(&["t3"]));
        let left = left_turns(&turns, &before, Some("t2"), &since);
        assert_eq!(left, HashSet::from(["t1", "t3"]));
        // A tail that cannot tell takes nothing back.
        let left = left_turns(&turns, &before, None, &[]);
        assert_eq!(left, HashSet::from(["t1", "t2"]));
    }

    fn item(id: &str, state: &str, since: i64, waiting: bool) -> SessionItem {
        SessionItem {
            id: id.into(),
            project: "alpha".into(),
            harness: "claude".into(),
            state: state.into(),
            since_secs: since,
            name: "n".into(),
            branch: None,
            model: None,
            in_terminal: false,
            last_line: None,
            waiting_for: waiting.then(|| WaitingFor {
                kind: "question".into(),
                tool: None,
                summary: None,
                question: None,
                options: None,
            }),
            background: None,
        }
    }

    #[test]
    fn the_list_order_is_waiting_first_then_working_waiting_cold_recent_first() {
        let mut v = vec![
            item("c", "cold", 5, false),
            item("w2", "waiting", 5, false),
            item("k2", "working", 50, false),
            item("k1", "stalled", 10, false),
            item("q", "cold", 900, true),
        ];
        order(&mut v);
        let ids: Vec<&str> = v.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["q", "k1", "k2", "w2", "c"]);
    }

    #[test]
    fn only_a_plain_short_token_is_a_session_id() {
        for ok in ["abc", "a-b_c.1", "0123456789abcdef"] {
            assert!(id_ok(ok), "{ok}");
        }
        for bad in ["", "a/b", "a b", "..%2f", "é", "a\n"] {
            assert!(!id_ok(bad), "{bad:?}");
        }
        assert!(!id_ok(&"x".repeat(129)));
    }

    #[test]
    fn a_span_is_told_in_its_largest_unit() {
        for (secs, want) in [
            (-5, "0 s"),
            (59, "59 s"),
            (60, "1 min"),
            (7_260, "2 h"),
            (200_000, "2 days"),
        ] {
            assert_eq!(span(secs), want);
        }
    }

    #[test]
    fn only_the_four_live_states_have_a_word() {
        assert!(state_word(LiveState::Finished).is_none());
        assert!(state_word(LiveState::PresumedEnded).is_none());
        for s in [
            LiveState::Working,
            LiveState::Stalled,
            LiveState::Waiting,
            LiveState::Cold,
        ] {
            assert!(state_word(s).is_some());
        }
    }
}
