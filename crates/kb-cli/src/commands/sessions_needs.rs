//! `kb sessions needs`: one status line for a bar, a prompt or a script. How
//! many sessions wait for the person, how many work, and since when the longest
//! one waits.
//!
//! It counts the rows of `GET /api/sessions/live-status`, with that route's own
//! login and scrub. There is no counting route in the daemon: the rows already
//! say everything, `session.state` says when to read them again, and so an older
//! daemon can be asked too. What a daemon cannot know yet after its start is in the
//! same answer (`after_start`): then this never says that nobody waits. Of a row only the fields of [`Row`] are read, so no
//! title, question or path can get into the output.
//!
//! The document is `kb-needs/1` (`schemas/kb-needs-1.schema.json`). A reader
//! outside kb depends on it: a new key is fine, a changed one is `/2`.

use crate::sse::{open_events_stream, FrameReader};
use anyhow::Result;
use chrono::{DateTime, Datelike, TimeZone};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::time::Duration;
use tokio::time::{sleep, timeout, timeout_at, Instant};

pub const SCHEMA: &str = "kb-needs/1";

/// Somebody waits. 0 is "nobody waits", 2 is clap's usage error.
pub const EXIT_WAITING: i32 = 3;
/// kb was not reached, refused, answered something else, or cannot know it yet:
/// nobody knows.
pub const EXIT_NOT_REACHED: i32 = 1;

/// How long after its start a kb that does not say `after_start` may not know every
/// session again (docs/live-sessions.md, "After a restart of the daemon").
const JUST_STARTED_SECS: i64 = 300;
/// A question that is old enough ends without an event, so look anyway. It is
/// also four of the stream's keep-alives.
const LOOK_ANYWAY: Duration = Duration::from_secs(60);
/// Without an event stream.
const POLL: Duration = Duration::from_secs(10);
/// One turn can change several rows at once: one look for all of them.
const SETTLE: Duration = Duration::from_millis(400);
const STREAM_CONNECT: Duration = Duration::from_secs(10);
/// A stream that ended sooner was no real one.
const STABLE_STREAM: Duration = Duration::from_secs(5);

/// What is read of a live-status row, and nothing else of it.
#[derive(Debug, Clone, Default, Deserialize)]
struct Row {
    state: String,
    #[serde(default)]
    blocked: bool,
    #[serde(default)]
    blocked_since_unix: Option<i64>,
    #[serde(default)]
    since_unix: Option<i64>,
    #[serde(default)]
    project: Option<String>,
    /// Only to ask in which named group it stands; never printed.
    #[serde(default)]
    session_id: String,
    /// The kb terminal it runs in, if any.
    #[serde(default)]
    term: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LiveStatus {
    sessions: Vec<Row>,
    /// Missing in an older daemon.
    #[serde(default)]
    after_start: Option<AfterStart>,
}

/// What the daemon says it cannot know yet.
#[derive(Debug, Clone, Copy, Deserialize)]
struct AfterStart {
    looked: bool,
    not_known: u64,
}

/// `kb-needs/1`. The three numbers are null when kb was not reached, and
/// `waiting` also when kb knows of nobody and cannot be sure: that is not zero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Needs {
    schema: &'static str,
    reached: bool,
    waiting: Option<u64>,
    working: Option<u64>,
    /// Unix seconds; null when nobody waits.
    waiting_since: Option<i64>,
    just_started: bool,
    /// Sessions that may wait besides `waiting`; null when nobody can say.
    not_known: Option<u64>,
    /// Only with `--projects`, and only those where somebody waits, the longest
    /// wait first.
    #[serde(skip_serializing_if = "Option::is_none")]
    projects: Option<Vec<ProjectNeeds>>,
    /// Only with `--groups`: the named groups where somebody waits, the longest
    /// wait first. Absent also when kb could not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    groups: Option<Vec<GroupNeeds>>,
}

/// A named group of terminals where somebody waits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct GroupNeeds {
    id: String,
    name: String,
    waiting: u64,
    waiting_since: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct ProjectNeeds {
    /// Null for sessions that run in no project.
    project: Option<String>,
    waiting: u64,
    waiting_since: Option<i64>,
}

impl Needs {
    fn not_reached() -> Self {
        Self {
            schema: SCHEMA,
            reached: false,
            waiting: None,
            working: None,
            waiting_since: None,
            just_started: false,
            not_known: None,
            projects: None,
            groups: None,
        }
    }

    /// With what the daemon says it cannot know yet.
    fn after_start(mut self, at: Option<AfterStart>) -> Self {
        let Some(at) = at else {
            return self;
        };
        self.just_started = !at.looked;
        self.not_known = at.looked.then_some(at.not_known);
        if self.waiting == Some(0) && self.not_known != Some(0) {
            self.waiting = None;
        }
        self
    }

    /// kb said that somebody may wait whom it does not know.
    fn unsure(&self) -> bool {
        self.just_started || self.not_known.is_some_and(|n| n > 0)
    }

    fn exit_code(&self) -> i32 {
        match self.waiting {
            None => EXIT_NOT_REACHED,
            Some(0) => 0,
            Some(_) => EXIT_WAITING,
        }
    }
}

fn earlier(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

impl Row {
    fn waits(&self) -> bool {
        self.blocked && !matches!(self.state.as_str(), "presumed_ended" | "finished")
    }

    fn asked_unix(&self) -> Option<i64> {
        self.blocked_since_unix.or(self.since_unix)
    }
}

/// One entry for each group, from each waiting row and the group it stands in.
fn by_group(placed: &[(&Row, String, String)]) -> Vec<GroupNeeds> {
    let mut groups: Vec<GroupNeeds> = Vec::new();
    for (row, id, name) in placed {
        let asked = row.asked_unix();
        match groups.iter_mut().find(|g| &g.id == id) {
            Some(g) => {
                g.waiting += 1;
                g.waiting_since = earlier(g.waiting_since, asked);
            }
            None => groups.push(GroupNeeds {
                id: id.clone(),
                name: name.clone(),
                waiting: 1,
                waiting_since: asked,
            }),
        }
    }
    groups.sort_by_cached_key(|g| (g.waiting_since.unwrap_or(i64::MAX), g.name.clone()));
    groups
}

/// A row waits while it asks and is not presumed ended (the rule of
/// `live-status?blocked=1`), and works while the daemon says `working`. One that
/// has been silent for long (`stalled`) is in neither number: nobody knows.
fn count(rows: &[Row], just_started: bool, with_projects: bool) -> Needs {
    let mut projects: Vec<ProjectNeeds> = Vec::new();
    let mut waiting = 0;
    let mut working = 0;
    let mut since = None;
    for row in rows {
        if row.waits() {
            waiting += 1;
            let asked = row.asked_unix();
            since = earlier(since, asked);
            match projects.iter_mut().find(|p| p.project == row.project) {
                Some(p) => {
                    p.waiting += 1;
                    p.waiting_since = earlier(p.waiting_since, asked);
                }
                None => projects.push(ProjectNeeds {
                    project: row.project.clone(),
                    waiting: 1,
                    waiting_since: asked,
                }),
            }
        } else if row.state == "working" {
            working += 1;
        }
    }
    // The name settles a tie, so the same state always prints the same line.
    projects.sort_by_cached_key(|p| (p.waiting_since.unwrap_or(i64::MAX), p.project.clone()));
    Needs {
        schema: SCHEMA,
        reached: true,
        waiting: Some(waiting),
        working: Some(working),
        waiting_since: since,
        just_started,
        not_known: None,
        projects: with_projects.then_some(projects),
        groups: None,
    }
}

/// `14:05`, with the day in front when it was another one.
fn clock<Tz: TimeZone>(unix: i64, now: &DateTime<Tz>) -> Option<String>
where
    Tz::Offset: std::fmt::Display,
{
    let at = DateTime::from_timestamp(unix, 0)?.with_timezone(&now.timezone());
    let today = (at.year(), at.ordinal()) == (now.year(), now.ordinal());
    let form = if today { "%H:%M" } else { "%-d %b %H:%M" };
    Some(at.format(form).to_string())
}

/// The plain form: one line, a time and never "12 minutes", so it stays true
/// while it stands on a screen.
fn text<Tz: TimeZone>(needs: &Needs, now: &DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let Some(working) = needs.working else {
        return "kb does not answer".to_string();
    };
    let since = needs.waiting_since.and_then(|at| clock(at, now));
    let mut line = match (needs.waiting, since) {
        (None, _) => match needs.not_known {
            None => "kb has just started and does not know yet who waits for you".to_string(),
            Some(1) => "kb does not know of 1 session whether it waits for you".to_string(),
            Some(n) => format!("kb does not know of {n} sessions whether they wait for you"),
        },
        (Some(0), _) => "nobody waits for you".to_string(),
        (Some(1), None) => "1 waits for you".to_string(),
        (Some(1), Some(at)) => format!("1 waits for you since {at}"),
        (Some(n), None) => format!("{n} wait for you"),
        (Some(n), Some(at)) => format!("{n} wait for you, the longest since {at}"),
    };
    let names: Vec<String> = needs
        .projects
        .iter()
        .flatten()
        .map(|p| {
            let name = p.project.as_deref().unwrap_or("no project");
            let name: String = name
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            if p.waiting > 1 {
                format!("{name} {}", p.waiting)
            } else {
                name
            }
        })
        .collect();
    if !names.is_empty() {
        line.push_str(&format!(" ({})", names.join(", ")));
    }
    let groups: Vec<String> = needs
        .groups
        .iter()
        .flatten()
        .map(|g| {
            g.name
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect()
        })
        .collect();
    match groups.len() {
        0 => {}
        1 => line.push_str(&format!(", in the group {}", groups[0])),
        _ => line.push_str(&format!(", in the groups {}", groups.join(", "))),
    }
    if working > 0 {
        line.push_str(&format!(", {working} working"));
    }
    if needs.waiting.is_none() {
        return line;
    }
    if let Some(n) = needs.not_known.filter(|n| *n > 0) {
        line.push_str(&format!(", {n} not known"));
    }
    if needs.just_started {
        line.push_str(", kb has just started and may not know everyone yet");
    }
    line
}

fn say(needs: &Needs, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string(needs)?);
    } else {
        println!("{}", text(needs, &chrono::Local::now()));
    }
    // A bar reads a pipe: each line has to leave at once.
    kb_core::stdio::stdout().flush()?;
    Ok(())
}

struct Asker<'a> {
    client: reqwest::Client,
    base: &'a str,
    bearer: Option<&'a str>,
    projects: bool,
    groups: bool,
}

impl Asker<'_> {
    /// One look, or one plain sentence on why there is none.
    async fn look(&self) -> Result<Needs, String> {
        let status = self.status().await?;
        let started = match status.after_start {
            Some(_) => None,
            None => self.started_unix().await,
        };
        let age = started.map(|at| chrono::Utc::now().timestamp() - at);
        let just_started = age.is_some_and(|secs| secs < JUST_STARTED_SECS);
        let mut needs = count(&status.sessions, just_started, self.projects);
        if self.groups {
            needs.groups = self.waiting_groups(&status.sessions).await;
        }
        Ok(needs.after_start(status.after_start))
    }

    /// The named groups of the waiting sessions that run in a kb terminal: only
    /// those show in the window of a group. A kb without groups has none;
    /// `None` when kb could not say.
    async fn waiting_groups(&self, rows: &[Row]) -> Option<Vec<GroupNeeds>> {
        let url = format!("{}/api/groups", self.base);
        let mut placed = Vec::new();
        for row in rows.iter().filter(|r| r.waits() && r.term.is_some()) {
            let query = [("session", row.session_id.as_str())];
            let answer = self.client.get(&url).query(&query).send().await.ok()?;
            if answer.status().as_u16() == 404 {
                return Some(Vec::new());
            }
            if !answer.status().is_success() {
                return None;
            }
            let body: serde_json::Value = answer.json().await.ok()?;
            body["groups"].as_array()?;
            let place = &body["of_session"];
            if let (Some(id), Some(name)) = (place["group"].as_str(), place["name"].as_str()) {
                placed.push((row, id.to_string(), name.to_string()));
            }
        }
        Some(by_group(&placed))
    }

    async fn status(&self) -> Result<LiveStatus, String> {
        let base = self.base;
        let answer = self
            .client
            .get(format!("{base}/api/sessions/live-status"))
            .send()
            .await
            .map_err(|_| format!("kb does not answer at {base}"))?;
        match answer.status().as_u16() {
            200 => {}
            401 | 403 => return Err(format!("kb at {base} refused the token")),
            code => return Err(format!("kb at {base} answered HTTP {code}")),
        }
        answer
            .json()
            .await
            .map_err(|_| format!("the answer at {base} is not kb's"))
    }

    /// When this run of kb began. `None` only costs the "just started" note.
    async fn started_unix(&self) -> Option<i64> {
        let url = format!("{}/api/identity", self.base);
        let answer = self.client.get(url).send().await.ok()?;
        let body: serde_json::Value = answer.json().await.ok()?;
        let at = DateTime::parse_from_rfc3339(body["started_at"].as_str()?).ok()?;
        Some(at.timestamp())
    }

    async fn stream(&self) -> Option<FrameReader> {
        // A terminal moved to another group changes what `--groups` says.
        let types = if self.groups {
            "types=session.state,groups.changed"
        } else {
            "types=session.state"
        };
        let open = open_events_stream(self.base, self.bearer, None, types);
        let answer = timeout(STREAM_CONNECT, open).await.ok()?.ok()?;
        Some(FrameReader::from_response(answer))
    }

    /// Print a line now and then one for each change, for as long as somebody
    /// reads. kb may stop and start in between.
    async fn follow(&self, json: bool) -> Result<()> {
        let mut said: Option<Needs> = None;
        let mut missed: u64 = 0;
        let mut short_streams = 0;
        let mut stream: Option<FrameReader> = None;
        loop {
            // The stream before the look: a change in between is then heard.
            if stream.is_none() {
                stream = self.stream().await;
            }
            let opened = Instant::now();
            let seen = match self.look().await {
                Ok(needs) => {
                    missed = 0;
                    Some(needs)
                }
                Err(why) => {
                    stream = None;
                    missed += 1;
                    // One miss is a quick restart, not news.
                    let news = missed > 1 || said.is_none();
                    let known = said.as_ref().is_some_and(|s| !s.reached);
                    if news && !known {
                        eprintln!("{why}");
                    }
                    news.then(Needs::not_reached)
                }
            };
            if let Some(needs) = seen.filter(|n| said.as_ref() != Some(n)) {
                say(&needs, json)?;
                said = Some(needs);
            }
            let Some(open) = stream.as_mut() else {
                let wait = match missed {
                    0 => POLL,
                    n => Duration::from_secs((2 * n).min(15)),
                };
                sleep(wait).await;
                continue;
            };
            // No event says that kb has found out that nobody waits.
            let unsure = said.as_ref().is_some_and(Needs::unsure);
            let goes_on = tokio::select! {
                goes_on = news(open, LOOK_ANYWAY) => goes_on,
                _ = sleep(POLL), if unsure => true,
            };
            if !goes_on {
                stream = None;
                short_streams = if opened.elapsed() < STABLE_STREAM {
                    short_streams + 1
                } else {
                    0
                };
                let wait = if short_streams > 1 {
                    POLL
                } else {
                    Duration::from_secs(1)
                };
                sleep(wait).await;
            }
        }
    }
}

/// Wait until it is worth looking again, at most `look_anyway`. `false` when the
/// stream is over. One that said nothing at all in that time is over too: after a
/// laptop slept, or behind a network that forgot it, nobody closes it.
async fn news(stream: &mut FrameReader, look_anyway: Duration) -> bool {
    let anyway = Instant::now() + look_anyway;
    let mut alive = false;
    loop {
        match timeout_at(anyway, stream.next_frame()).await {
            Err(_) => return alive,
            // A keep-alive has no event name.
            Ok(Ok(Some(frame))) if frame.event.is_none() => alive = true,
            Ok(Ok(Some(_))) => break,
            Ok(_) => return false,
        }
    }
    let settled = Instant::now() + SETTLE;
    loop {
        match timeout_at(settled, stream.next_frame()).await {
            Err(_) => return true,
            Ok(Ok(Some(_))) => {}
            Ok(_) => return false,
        }
    }
}

pub async fn run(
    projects: bool,
    groups: bool,
    follow: bool,
    json: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let asker = Asker {
        client: crate::http::client_with_timeout_and_bearer(10, bearer)?,
        base: daemon
            .unwrap_or("http://127.0.0.1:4000")
            .trim_end_matches('/'),
        bearer,
        projects,
        groups,
    };
    if follow {
        return asker.follow(json).await;
    }
    let needs = asker.look().await.unwrap_or_else(|why| {
        eprintln!("{why}");
        Needs::not_reached()
    });
    say(&needs, json)?;
    match needs.exit_code() {
        0 => Ok(()),
        code => std::process::exit(code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn row(state: &str, asked: Option<i64>, project: Option<&str>) -> Row {
        Row {
            state: state.to_string(),
            blocked: asked.is_some(),
            blocked_since_unix: asked,
            since_unix: Some(9_999),
            project: project.map(str::to_string),
            ..Row::default()
        }
    }

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn golden(needs: &Needs) -> String {
        serde_json::to_string(needs).unwrap()
    }

    /// The bytes a program outside kb reads. A change here is `kb-needs/2`,
    /// unless it only adds a key.
    #[test]
    fn the_format_is_pinned() {
        let rows = [
            row("working", None, Some("kb")),
            row("working", Some(300), Some("kb")),
            row("stalled", Some(200), Some("shop")),
            row("working", Some(400), Some("shop")),
            row("waiting", None, Some("shop")),
        ];
        assert_eq!(
            golden(&count(&rows, false, false)),
            r#"{"schema":"kb-needs/1","reached":true,"waiting":3,"working":1,"waiting_since":200,"just_started":false,"not_known":null}"#
        );
        assert_eq!(
            golden(&count(&rows, true, true)),
            r#"{"schema":"kb-needs/1","reached":true,"waiting":3,"working":1,"waiting_since":200,"just_started":true,"not_known":null,"projects":[{"project":"shop","waiting":2,"waiting_since":200},{"project":"kb","waiting":1,"waiting_since":300}]}"#
        );
        assert_eq!(
            golden(&count(&[], false, true)),
            r#"{"schema":"kb-needs/1","reached":true,"waiting":0,"working":0,"waiting_since":null,"just_started":false,"not_known":null,"projects":[]}"#
        );
        assert_eq!(
            golden(&Needs::not_reached()),
            r#"{"schema":"kb-needs/1","reached":false,"waiting":null,"working":null,"waiting_since":null,"just_started":false,"not_known":null}"#
        );
        let at = |looked, not_known| Some(AfterStart { looked, not_known });
        assert_eq!(
            golden(&count(&rows, false, false).after_start(at(true, 1))),
            r#"{"schema":"kb-needs/1","reached":true,"waiting":3,"working":1,"waiting_since":200,"just_started":false,"not_known":1}"#
        );
        assert_eq!(
            golden(&count(&[], false, false).after_start(at(true, 2))),
            r#"{"schema":"kb-needs/1","reached":true,"waiting":null,"working":0,"waiting_since":null,"just_started":false,"not_known":2}"#
        );
        assert_eq!(
            golden(&count(&[], false, false).after_start(at(false, 0))),
            r#"{"schema":"kb-needs/1","reached":true,"waiting":null,"working":0,"waiting_since":null,"just_started":true,"not_known":null}"#
        );
    }

    /// `--groups` adds its own key, by the longest wait, and names the group.
    #[test]
    fn the_groups_are_counted_like_the_projects() {
        let rows = [
            row("working", Some(300), Some("kb")),
            row("working", Some(200), Some("shop")),
            row("working", Some(400), None),
        ];
        let placed = [
            (&rows[0], "g1".to_string(), "Release".to_string()),
            (&rows[1], "g2".to_string(), "Docs".to_string()),
            (&rows[2], "g1".to_string(), "Release".to_string()),
        ];
        let mut needs = count(&rows, false, false);
        needs.groups = Some(by_group(&placed));
        assert!(golden(&needs).ends_with(
            r#""groups":[{"id":"g2","name":"Docs","waiting":1,"waiting_since":200},{"id":"g1","name":"Release","waiting":2,"waiting_since":300}]}"#
        ));
        let says = text(&needs, &at("2026-03-02T15:00:00Z"));
        assert!(says.contains(", in the groups Docs, Release"), "{says}");
    }

    #[test]
    fn what_kb_cannot_know_yet_is_never_zero() {
        let now = at("2026-03-02T15:00:00Z");
        let asks = [row("working", Some(5), None)];
        let after = |rows: &[Row], looked, not_known| {
            let needs = count(rows, false, false);
            let needs = needs.after_start(Some(AfterStart { looked, not_known }));
            (needs.exit_code(), text(&needs, &now))
        };
        assert_eq!(after(&[], true, 0), (0, "nobody waits for you".to_string()));
        for (looked, not_known, says) in [
            (
                false,
                0,
                "kb has just started and does not know yet who waits for you",
            ),
            (
                true,
                1,
                "kb does not know of 1 session whether it waits for you",
            ),
            (
                true,
                2,
                "kb does not know of 2 sessions whether they wait for you",
            ),
        ] {
            assert_eq!(after(&[], looked, not_known), (1, says.to_string()));
        }
        let (code, says) = after(&asks, true, 2);
        assert!(says.ends_with(", 2 not known"), "{says}");
        assert_eq!(code, 3);
        let (code, says) = after(&asks, false, 0);
        assert!(says.ends_with("may not know everyone yet"), "{says}");
        assert_eq!(code, 3);
    }

    #[test]
    fn only_a_live_question_waits_and_only_a_turn_in_progress_works() {
        let rows = [
            row("presumed_ended", Some(1), None),
            row("finished", Some(1), None),
            row("stalled", None, None),
            row("waiting", None, None),
            row("cold", None, None),
            row("a state of a later kb", None, None),
        ];
        let needs = count(&rows, false, false);
        assert_eq!((needs.waiting, needs.working), (Some(0), Some(0)));
        assert_eq!(needs.waiting_since, None);
    }

    #[test]
    fn an_older_daemon_without_the_time_of_the_question_still_has_a_since() {
        let mut asks = row("working", Some(5), None);
        asks.blocked_since_unix = None;
        let needs = count(&[asks], false, true);
        assert_eq!(needs.waiting_since, Some(9_999));
        assert_eq!(needs.projects.unwrap()[0].project, None);
    }

    #[test]
    fn the_three_answers_have_three_exit_codes() {
        let asks = count(&[row("working", Some(5), None)], false, false);
        assert_eq!(count(&[], false, false).exit_code(), 0);
        assert_eq!(asks.exit_code(), 3);
        assert_eq!(Needs::not_reached().exit_code(), 1);
    }

    #[tokio::test]
    async fn a_stream_that_has_gone_dumb_is_over_and_one_with_keep_alives_is_not() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for (says, goes_on) in [("", false), (":keep-alive\n\n", true)] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let kb = tokio::spawn(async move {
                let (mut conn, _) = listener.accept().await.unwrap();
                let mut asked = [0u8; 4096];
                let _ = conn.read(&mut asked).await;
                let answer =
                    format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n{says}");
                conn.write_all(answer.as_bytes()).await.unwrap();
                // The connection stays open, and nobody speaks any more.
                std::future::pending::<()>().await;
            });
            let answer = open_events_stream(&url, None, None, "").await.unwrap();
            let mut stream = FrameReader::from_response(answer);
            let waited = news(&mut stream, Duration::from_secs(1)).await;
            assert_eq!(waited, goes_on, "{says:?}");
            kb.abort();
        }
    }

    #[test]
    fn the_plain_form_is_one_line_of_words() {
        let now = at("2026-03-02T15:00:00Z");
        let today = at("2026-03-02T14:05:00Z").timestamp();
        let before = at("2026-03-01T09:30:00Z").timestamp();
        let say = |rows: &[Row], fresh, projects| text(&count(rows, fresh, projects), &now);
        assert_eq!(say(&[], false, false), "nobody waits for you");
        assert_eq!(
            say(&[row("working", None, None)], false, true),
            "nobody waits for you, 1 working"
        );
        assert_eq!(
            say(&[row("working", Some(today), None)], false, false),
            "1 waits for you since 14:05"
        );
        assert_eq!(
            say(
                &[
                    row("working", Some(today), Some("a\nb")),
                    row("working", Some(today), Some("a\nb")),
                    row("working", Some(before), None),
                ],
                false,
                true
            ),
            "3 wait for you, the longest since 1 Mar 09:30 (no project, a b 2)"
        );
        assert_eq!(
            say(&[], true, false),
            "nobody waits for you, kb has just started and may not know everyone yet"
        );
        assert_eq!(text(&Needs::not_reached(), &now), "kb does not answer");
    }
}
