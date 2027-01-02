//! The search in past conversations with the names a person gave them: a
//! conversation is found by its given name also when no message has the words.
//!
//! [`past_text`] reads what was said. This puts those that are called so before
//! them, the one that was at work last first, each once. Automatic names are not
//! looked at: they are made of what was said, and that is found anyway.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kb_core::find_words::Asked;
use kb_core::sessions::ProjectRule;
use kb_core::storage::sqlite::{SessionRow, SessionScope};

use super::context::{classify_query_error, degraded_of, within_deadline};
use super::context::{DegradedLane, QueryErrorClass};
use super::past_text::{self, project_of, title_of, Found};
use super::sessions::SessionOut;
use super::sessions_find::{FoundConversation, FoundHow};
use super::{buffered_join, CorpusFut};
use crate::session_links;
use crate::session_names::GivenNames;
use crate::state::KbHandles;

/// How long a corpus has to say which of its sessions these are.
const ROWS_TIME: Duration = Duration::from_millis(1500);
/// Parts and helpers of the named sessions that are read from one corpus.
const MAX_ROWS: u32 = 1000;

/// [`past_text::find`] and the conversations that are called `asked`. `most`: how many
/// the caller shows.
pub(crate) async fn find(
    state: &Arc<KbHandles>,
    text: &str,
    asked: &Asked,
    scope: &SessionScope,
    rule: &ProjectRule,
    most: usize,
) -> Option<Found> {
    let names = state.session_names.seen();
    let (said, (called, silent)) = tokio::join!(
        past_text::find(state, text, asked, scope, rule, most),
        called(state, &names, asked, scope, rule),
    );
    if called.is_empty() && silent.is_empty() {
        return said;
    }
    // Where the reading broke off, a name still answers.
    let broken = || Found {
        partial: true,
        silent: true,
        ..Found::default()
    };
    let known = session_links::known(state).await;
    let of = |sid: &str| known.shares.conversation(sid);
    Some(join(said.unwrap_or_else(broken), called, silent, of))
}

/// `called` before the rest of `found`, each conversation once and with its lines
/// where it has some. `of`: how the conversation of a session is named.
fn join(
    mut found: Found,
    called: Vec<FoundConversation>,
    silent: Vec<DegradedLane>,
    of: impl Fn(&str) -> String,
) -> Found {
    let mut first = Vec::with_capacity(called.len() + found.sessions.len());
    for mut one in called {
        if let Some(said) = taken(&mut found, &one.session_id) {
            one = said;
        }
        found.unread.retain(|s| s.session_id != one.session_id);
        found.named.insert(of(&one.session_id));
        one.how = Some(FoundHow::Name);
        first.push(one);
    }
    found.silent &= first.is_empty();
    first.append(&mut found.sessions);
    found.sessions = first;
    for lane in silent {
        // The index of what was said knows nothing of names.
        let same = |d: &DegradedLane| d.kb == lane.kb && d.lane != crate::said::LANE;
        if !found.degraded.iter().any(same) {
            found.degraded.push(lane);
        }
    }
    found
}

/// The conversation `sid` out of where it stands: in the list, under another way
/// of the same conversation, or among the runs that worked by themselves.
fn taken(found: &mut Found, sid: &str) -> Option<FoundConversation> {
    let at = |list: &[FoundConversation]| list.iter().position(|s| s.session_id == sid);
    if let Some(at) = at(&found.sessions) {
        return Some(found.sessions.remove(at));
    }
    if let Some(at) = at(&found.runs) {
        return Some(found.runs.remove(at));
    }
    for one in &mut found.sessions {
        let Some(ways) = one.ways.as_mut() else {
            continue;
        };
        if let Some(at) = at(ways.as_slice()) {
            let way = ways.remove(at);
            if ways.is_empty() {
                one.ways = None;
            }
            return Some(way);
        }
    }
    None
}

/// The sessions with such a name that `scope` keeps, and the corpora that did
/// not answer. Nothing is asked when no name fits.
async fn called(
    state: &Arc<KbHandles>,
    names: &GivenNames,
    asked: &Asked,
    scope: &SessionScope,
    rule: &ProjectRule,
) -> (Vec<FoundConversation>, Vec<DegradedLane>) {
    let ids = names.found(asked);
    if ids.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let deadline = Some(Instant::now() + ROWS_TIME);
    let ids = &ids;
    type Rows = Result<(Vec<SessionRow>, Option<HashSet<String>>), QueryErrorClass>;
    let mut futs: Vec<CorpusFut<'_, (String, Rows)>> = Vec::new();
    for (kb, ctx) in state.session_kbs() {
        futs.push(Box::pin(async move {
            let read = async {
                let rows = ctx.storage.sessions_list_of(
                    Some(ids.clone()),
                    MAX_ROWS,
                    None,
                    None,
                    None,
                    None,
                    Vec::new(),
                    Default::default(),
                    Vec::new(),
                    Vec::new(),
                    false,
                    false,
                );
                let rows = rows.await?;
                let kept = if scope.keeps_all() || rows.is_empty() {
                    None
                } else {
                    let kept = ctx.storage.sessions_in_scope(scope.clone()).await?;
                    Some(kept.into_iter().collect())
                };
                Ok::<_, kb_core::Error>((rows, kept))
            };
            let rows = match within_deadline(deadline, read).await {
                Ok(Ok(rows)) => Ok(rows),
                Ok(Err(e)) => Err(classify_query_error(&e.to_string())),
                Err(()) => Err(QueryErrorClass::Timeout),
            };
            (kb.to_string(), rows)
        }));
    }
    let mut out: Vec<FoundConversation> = Vec::new();
    let mut silent = Vec::new();
    for (kb, rows) in buffered_join(futs, state.fanout_cap).await {
        match rows {
            Ok((rows, kept)) => {
                for one in conversations(&kb, rows, kept.as_ref(), ids, names, rule) {
                    if out.iter().all(|o| o.session_id != one.session_id) {
                        out.push(one);
                    }
                }
            }
            Err(class) => {
                tracing::warn!(%kb, ?class, "sessions by their given name: no answer");
                silent.push(degraded_of(&kb, "words", class));
            }
        }
    }
    out.sort_by(|a, b| {
        let newest = b.ended_unix.cmp(&a.ended_unix);
        newest.then_with(|| a.session_id.cmp(&b.session_id))
    });
    (out, silent)
}

/// One row for each session of `ids`, out of the parts and helpers in `rows`.
/// `kept`: the captures the question is about; `None` is all.
fn conversations(
    kb: &str,
    rows: Vec<SessionRow>,
    kept: Option<&HashSet<String>>,
    ids: &[String],
    names: &GivenNames,
    rule: &ProjectRule,
) -> Vec<FoundConversation> {
    let there: HashSet<String> = rows.iter().map(|r| r.session_id.clone()).collect();
    let mut last: HashMap<String, SessionOut> = HashMap::new();
    for row in rows {
        if kept.is_some_and(|kept| !kept.contains(&row.artifact_id)) {
            continue;
        }
        let row = SessionOut::named(kb, row, names);
        let whole = row.logical_key().to_string();
        // A helper of a named session is there too, and has no name.
        if ids.contains(&whole) && last.get(&whole).is_none_or(|o| o.ended_at < row.ended_at) {
            last.insert(whole, row);
        }
    }
    let found = last.into_iter().map(|(whole, row)| {
        // The page of the whole, unless its first part was never captured.
        let session_id = if there.contains(&whole) {
            whole
        } else {
            row.session_id.clone()
        };
        let ended = row.ended_at.max(row.started_at);
        FoundConversation {
            title: title_of(&row, &session_id),
            project: project_of(&row, rule),
            harness: row.harness,
            helper_of: row.root_session_id,
            run: None,
            started_by: None,
            at_unix: ended,
            ended_unix: ended,
            kb: row.kb,
            session_id,
            how: None,
            lines: Vec::new(),
            ways: None,
            origin: None,
        }
    });
    found.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(sid: &str, part_of: Option<&str>, root: Option<&str>, ended: i64) -> SessionRow {
        SessionRow {
            session_id: sid.into(),
            artifact_id: format!("cap-{sid}"),
            segment_of: part_of.map(str::to_string),
            root_session_id: root.map(str::to_string),
            title: Some("what the program called it".into()),
            harness: "omp".into(),
            started_at: ended - 10,
            ended_at: ended,
            ..SessionRow::default()
        }
    }

    fn of(rows: Vec<SessionRow>, kept: Option<&[&str]>) -> Vec<(String, String, i64)> {
        let names = GivenNames::test(&[("long", "Garden plan"), ("tail", "Garden walls")]);
        let ids = names.found(&Asked::new("garden").unwrap());
        let kept: Option<HashSet<String>> =
            kept.map(|k| k.iter().map(|s| format!("cap-{s}")).collect());
        let rule = ProjectRule::default();
        let mut found: Vec<_> = conversations("mem", rows, kept.as_ref(), &ids, &names, &rule)
            .into_iter()
            .map(|f| (f.session_id, f.title, f.ended_unix))
            .collect();
        found.sort();
        found
    }

    fn one(sid: &str, title: &str, ended: i64) -> (String, String, i64) {
        (sid.into(), title.into(), ended)
    }

    #[test]
    fn a_long_conversation_is_one_and_its_helpers_are_not_named() {
        let rows = || {
            vec![
                row("long", None, None, 100),
                row("long-p02", Some("long"), None, 200),
                row("kid", None, Some("long"), 300),
                // The first part of this one was never captured.
                row("tail-p02", Some("tail"), None, 50),
            ]
        };
        let long = |ended| one("long", "Garden plan", ended);
        let tail = one("tail-p02", "Garden walls", 50);
        assert_eq!(of(rows(), None), [long(200), tail]);
        // Only a part of it is in the period that was asked for.
        assert_eq!(of(rows(), Some(&["long", "kid"])), [long(100)]);
        assert!(of(rows(), Some(&["kid"])).is_empty());
    }

    fn found(sid: &str, how: Option<FoundHow>) -> FoundConversation {
        FoundConversation {
            session_id: sid.into(),
            kb: "mem".into(),
            title: sid.into(),
            project: None,
            harness: "claude".into(),
            helper_of: None,
            run: None,
            started_by: None,
            at_unix: 1,
            ended_unix: 1,
            how,
            lines: Vec::new(),
            ways: None,
            origin: None,
        }
    }

    #[test]
    fn a_way_and_a_run_that_are_called_so_stand_in_the_list_once() {
        let mut first = found("a", Some(FoundHow::Phrase));
        first.ways = Some(vec![found("b", Some(FoundHow::Message))]);
        let said = Found {
            sessions: vec![first],
            runs: vec![found("r", Some(FoundHow::Phrase)), found("s", None)],
            ..Found::default()
        };
        let got = join(
            said,
            vec![found("b", None), found("r", None)],
            Vec::new(),
            str::to_string,
        );
        let ids: Vec<&str> = got.sessions.iter().map(|s| s.session_id.as_str()).collect();
        assert_eq!(ids, ["b", "r", "a"]);
        assert!(got.sessions[2].ways.is_none());
        assert_eq!(got.runs.len(), 1);
    }

    #[test]
    fn what_is_called_so_comes_first_and_once() {
        let said = Found {
            sessions: vec![
                found("a", Some(FoundHow::Phrase)),
                found("b", Some(FoundHow::Message)),
            ],
            unread: vec![found("c", None), found("d", None)],
            silent: true,
            ..Found::default()
        };
        let called = vec![found("b", None), found("c", None), found("e", None)];
        let got = join(said, called, Vec::new(), str::to_string);
        let ids = |l: &[FoundConversation]| -> Vec<String> {
            l.iter().map(|s| s.session_id.clone()).collect()
        };
        assert_eq!(ids(&got.sessions), ["b", "c", "e", "a"]);
        assert_eq!(ids(&got.unread), ["d"]);
        assert_eq!(got.sessions[0].how, Some(FoundHow::Name));
        assert_eq!(got.sessions[3].how, Some(FoundHow::Phrase));
        assert!(got.named.contains("e") && !got.silent);
    }
}
