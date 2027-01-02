//! Keeps the index of all that was said in the captured conversations (`[sessions]
//! everything_said`, [`kb_core::storage::said`]) and asks it who said a text, when and
//! where, so that `crate::routes::past_text` shows the lines without opening the
//! captures. An entry can be a few seconds older than its capture: the session has to
//! be there still, the text is scrubbed again, and of a capture that became smaller
//! the file itself is read.
//!
//! One task fills it. It compares the newest capture of each session with what is in
//! the index and reads those that are not, or not as they are now, the newest first. A
//! first start, a new capture, one that took the place of another, one that was deleted
//! or scrubbed again: all of it is that one comparison, so nothing else has to tell the
//! index, and a start that was cut off goes on where it was.
//!
//! It never holds up a capture: it runs beside the indexer, one capture at a time, and
//! rests as long as it worked. Until an old capture is in, the search says that not
//! everything was looked at.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kb_core::find_words::Asked;
use kb_core::sessions::shared::Shares;
use kb_core::storage::said::{self, SaidAsk, SaidFound, SaidHit, SaidIndex, SaidKind, Stamp};
use kb_core::storage::sqlite::SessionScope;
use kb_core::timeparse::parse_iso_utc_ms;
use kb_core::types::KbName;

use crate::routes::context::{degraded_of, within_deadline, DegradedLane, QueryErrorClass};
use crate::routes::past_text::spoken;
use crate::routes::{buffered_join, CorpusFut};
use crate::state::{KbContext, KbHandles};

/// The lane of this index in `degraded`.
pub(crate) const LANE: &str = "said";

/// How long the index may take to answer.
const FIND_TIME: Duration = Duration::from_secs(2);
/// How much later than that its answer is taken: it looks at the clock between two
/// steps only, and has the phrase first.
const FIND_GRACE: Duration = Duration::from_secs(1);
/// The most captures of each sort it names in one corpus, see [`SaidAsk::most`].
const MOST: usize = 60;

/// After a start the corpora have their own work to do first.
const START_AFTER: Duration = Duration::from_secs(3);
/// How often it looks whether a capture changed.
const TICK: Duration = Duration::from_secs(5);
/// How often it compares although nothing said that one did.
const COMPARE_EVERY: Duration = Duration::from_secs(3600);
/// After this long it looks for newer captures before it goes on with older ones.
const PASS_TIME: Duration = Duration::from_secs(60);
/// The shortest rest between two captures.
const REST: Duration = Duration::from_millis(20);
/// A long conversation that goes on is read again after this many times what reading
/// it took.
const AGAIN_AFTER: u32 = 20;
/// The same for one that could not be read.
const FAILED_AGAIN: Duration = Duration::from_secs(3600);
/// When the index itself takes nothing (the disk is full): the rest before it is tried
/// again. Each try reads a capture.
const HALTED: Duration = Duration::from_secs(600);
/// How often what was taken out is removed from the file at most.
const CLEAN_EVERY: Duration = Duration::from_secs(600);
/// A capture that is newer is only on its way, and is not told as missing.
const ON_ITS_WAY_NS: i64 = 600 * 1_000_000_000;
const PAGE: u32 = 2000;

/// What the search has to know of the filling.
#[derive(Default)]
pub(crate) struct Said {
    /// For each corpus that was compared, how many captures wait to be read, for the
    /// first time or as they are now.
    waiting: Mutex<HashMap<KbName, usize>>,
    /// The corpora whose index could not answer a search: it may be damaged.
    doubted: Mutex<HashSet<KbName>>,
}

impl Said {
    fn set_waiting(&self, kb: &KbName, count: usize) {
        let mut all = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        all.insert(kb.clone(), count);
    }

    /// The index of `kb` does not follow the captures at the moment.
    fn set_unknown(&self, kb: &KbName) {
        let mut all = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        all.remove(kb);
    }

    /// Whether there are conversations in `kb` that the index does not have yet, or
    /// whether that is not known yet.
    fn is_behind(&self, kb: &KbName) -> bool {
        let all = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        all.get(kb).is_none_or(|count| *count > 0)
    }

    fn doubt(&self, kb: &KbName) {
        let mut all = self.doubted.lock().unwrap_or_else(PoisonError::into_inner);
        all.insert(kb.clone());
    }

    fn take_doubt(&self, kb: &KbName) -> bool {
        let mut all = self.doubted.lock().unwrap_or_else(PoisonError::into_inner);
        all.remove(kb)
    }
}

/// What the index says.
#[derive(Default)]
pub(crate) struct Heard {
    /// It is switched on.
    pub on: bool,
    /// Best first.
    pub hits: Vec<SaidHit>,
    /// Of every session it has.
    pub kinds: HashMap<String, SaidKind>,
    /// There are others.
    pub more: bool,
    /// The corpora of which not everything was looked at.
    pub missing: Vec<DegradedLane>,
}

/// What the sessions `scope` keeps have of `asked` in what was said. Nothing when the
/// index is switched off. What was asked reaches no log, not even through an error.
pub(crate) async fn find(
    state: &Arc<KbHandles>,
    asked: &Asked,
    scope: &SessionScope,
    ways: &Shares,
) -> Heard {
    let mut heard = Heard::default();
    if !state.config.read().await.sessions.everything_said() {
        return heard;
    }
    heard.on = true;
    let by = Instant::now() + FIND_TIME;
    let corpora: Vec<(&KbName, &KbContext)> = state
        .kbs
        .iter()
        .filter(|(_, ctx)| ctx.storage.has_session_rows())
        .collect();
    let copied: HashMap<String, Vec<i64>> = ways
        .copied_until()
        .into_iter()
        .map(|(id, times)| {
            let times = times.iter().filter_map(|t| parse_iso_utc_ms(t));
            (id, times.collect())
        })
        .collect();
    let copied = Arc::new(copied);
    let mut futs: Vec<CorpusFut<'_, Option<SaidFound>>> = Vec::new();
    for &(kb, ctx) in &corpora {
        let copied = Arc::clone(&copied);
        futs.push(Box::pin(async move {
            let answer = find_in(state, kb, ctx, asked, scope, copied, by);
            let answer = within_deadline(Some(by + FIND_GRACE), answer);
            answer.await.ok().flatten()
        }));
    }
    let answers = buffered_join(futs, state.fanout_cap).await;
    for (answer, (kb, _)) in answers.into_iter().zip(&corpora) {
        if state.said.is_behind(kb) {
            let late = degraded_of(kb.as_str(), LANE, QueryErrorClass::Timeout);
            heard.missing.push(late);
        } else if answer.is_none() {
            let failed = degraded_of(kb.as_str(), LANE, QueryErrorClass::Storage);
            heard.missing.push(failed);
        }
        let Some(found) = answer else {
            continue;
        };
        heard.more |= found.more;
        heard.hits.extend(found.hits);
        heard.kinds.extend(found.kinds);
    }
    heard.hits.sort_by_key(|h| h.order);
    heard
}

async fn find_in(
    state: &Arc<KbHandles>,
    kb: &KbName,
    ctx: &KbContext,
    asked: &Asked,
    scope: &SessionScope,
    copied: Arc<HashMap<String, Vec<i64>>>,
    by: Instant,
) -> Option<SaidFound> {
    let within: Option<HashSet<String>> = if scope.keeps_all() {
        None
    } else {
        let ids = ctx.storage.sessions_in_scope(scope.clone()).await.ok()?;
        Some(ids.into_iter().collect())
    };
    let path = state.paths.kb_said_file(kb);
    let asked = asked.clone();
    let period = (scope.from, scope.until);
    let read = tokio::task::spawn_blocking(move || {
        let ask = SaidAsk {
            asked: &asked,
            within: within.as_ref(),
            period,
            copied: &copied,
            most: MOST,
            late: &|| Instant::now() >= by,
        };
        said::find(&path, &ask)
    });
    let found = read.await.ok()?;
    if found.is_err() {
        state.said.doubt(kb);
    }
    found.ok()
}

/// Fill the index and keep it, or delete it where it is switched off or where no
/// conversation is left: nobody would take a word out of it any more. Ends with the
/// daemon and is joined in `teardown_tasks` (#13).
pub(crate) fn spawn_feeder(state: Arc<KbHandles>, on: bool) -> tokio::task::JoinHandle<()> {
    let mut shutdown = state.shutdown.subscribe();
    tokio::spawn(async move {
        for (kb, ctx) in &state.kbs {
            if !on || !ctx.storage.has_session_rows() {
                if let Err(e) = said::delete(&state.paths.kb_said_file(kb)) {
                    tracing::warn!(%kb, error = %e, "said: the index could not be deleted");
                }
            }
        }
        if !on {
            return;
        }
        tokio::select! {
            _ = shutdown.wait_for(|&down| down) => {}
            _ = feed(&state) => {}
        }
    })
}

/// What the task remembers of one corpus.
#[derive(Default)]
struct Course {
    /// [`kb_core::storage::actor::StorageHandle::session_epoch`] when it was compared
    /// last.
    epoch: Option<u64>,
    /// When to compare again although that did not change.
    again: Option<Instant>,
    /// Captures that are not read again before then.
    not_before: HashMap<String, Instant>,
    cleaned: Option<Instant>,
    /// Nothing is done before then, see [`HALTED`].
    halted: Option<Instant>,
    /// When it was last looked at because a search had no answer from it.
    examined: Option<Instant>,
}

impl Course {
    fn is_due(&self, epoch: u64) -> bool {
        if self.halted.is_some_and(|until| Instant::now() < until) {
            return false;
        }
        self.epoch != Some(epoch) || self.again.is_none_or(|at| Instant::now() >= at)
    }

    fn sooner(&mut self, at: Instant) {
        self.again = Some(self.again.map_or(at, |before| before.min(at)));
    }
}

async fn feed(state: &Arc<KbHandles>) {
    tokio::time::sleep(START_AFTER).await;
    let mut courses: HashMap<KbName, Course> = HashMap::new();
    loop {
        for (kb, ctx) in &state.kbs {
            let course = courses.entry(kb.clone()).or_default();
            if !ctx.storage.has_session_rows() {
                continue;
            }
            examine_if_doubted(state, kb, course).await;
            // It was damaged, or somebody deleted it: all of it is to be read again.
            if !state.paths.kb_said_file(kb).exists() {
                course.epoch = None;
                course.not_before.clear();
            }
            if course.is_due(ctx.storage.session_epoch()) {
                compare_and_read(state, kb, ctx, course).await;
            }
        }
        tokio::time::sleep(TICK).await;
    }
}

/// A page that only a search comes to can be damaged, and filling would not notice. All of
/// it is read for that, so not at every search.
async fn examine_if_doubted(state: &Arc<KbHandles>, kb: &KbName, course: &mut Course) {
    let lately = course.examined.is_some_and(|at| at.elapsed() < HALTED);
    if lately || !state.said.take_doubt(kb) {
        return;
    }
    course.examined = Some(Instant::now());
    let path = state.paths.kb_said_file(kb);
    let look = tokio::task::spawn_blocking(move || said::delete_if_damaged(&path));
    if matches!(look.await, Ok(Ok(true))) {
        tracing::warn!(%kb, "said: the index was damaged and is made again");
        state.said.set_unknown(kb);
        course.halted = None;
    }
}

/// A capture that is not in the index, or not as it is now.
struct Job {
    artifact_id: String,
    session_id: String,
    path: PathBuf,
    stamp: Stamp,
    /// What was said in it since is in no search yet, and it was captured a while ago.
    missed: bool,
    /// The sessions that have a capture.
    captured: Arc<HashSet<String>>,
}

/// The index took nothing, or could not be opened: say that it is not whole, and begin
/// again, at once when it was damaged.
async fn halt(state: &Arc<KbHandles>, kb: &KbName, course: &mut Course, e: kb_core::Error) {
    tracing::warn!(%kb, error = %e, "said: the index cannot be used");
    state.said.set_unknown(kb);
    course.epoch = None;
    let path = state.paths.kb_said_file(kb);
    let look = tokio::task::spawn_blocking(move || said::delete_if_damaged(&path));
    if !matches!(look.await, Ok(Ok(true))) {
        course.halted = Some(Instant::now() + HALTED);
    }
}

/// One comparison, and as much reading as [`PASS_TIME`] has room for.
async fn compare_and_read(
    state: &Arc<KbHandles>,
    kb: &KbName,
    ctx: &KbContext,
    course: &mut Course,
) {
    let started = Instant::now();
    course.epoch = Some(ctx.storage.session_epoch());
    course.again = Some(started + COMPARE_EVERY);
    let Some(captures) = newest_captures(ctx).await else {
        tracing::warn!(%kb, "said: the captures could not be listed");
        course.sooner(started + PASS_TIME);
        return;
    };
    let (path, root) = (state.paths.kb_said_file(kb), ctx.source_path.clone());
    let compared = tokio::task::spawn_blocking(move || {
        let mut index = SaidIndex::open(&path)?;
        let jobs = compare(&mut index, &root, captures)?;
        kb_core::Result::Ok((index, jobs))
    });
    let (mut index, jobs) = match compared.await {
        Ok(Ok(compared)) => compared,
        Ok(Err(e)) => return halt(state, kb, course, e).await,
        Err(_) => return,
    };
    let mut waiting = jobs.iter().filter(|j| j.missed).count();
    state.said.set_waiting(kb, waiting);

    course.not_before.retain(|_, at| *at > started);
    let mut count = 0u32;
    for job in jobs {
        if let Some(at) = course.not_before.get(&job.artifact_id).copied() {
            course.sooner(at);
            continue;
        }
        if started.elapsed() >= PASS_TIME {
            course.sooner(Instant::now());
            break;
        }
        let begun = Instant::now();
        let (id, missed) = (job.artifact_id.clone(), job.missed);
        let read = tokio::task::spawn_blocking(move || {
            let done = job.read_into(&mut index);
            (index, done)
        });
        let Ok((back, done)) = read.await else {
            // It broke off in this one. The next comparison goes past it.
            tracing::warn!(%kb, capture = %id, "said: a capture could not be read");
            course.not_before.insert(id, begun + FAILED_AGAIN);
            course.sooner(begun);
            return;
        };
        index = back;
        let took = begun.elapsed();
        if let Err(e) = done {
            // Not this capture but the index: no other one would fare better.
            if !matches!(e, kb_core::Error::Io(_)) {
                drop(index);
                return halt(state, kb, course, e).await;
            }
            tracing::warn!(%kb, capture = %id, error = %e, "said: a capture could not be read");
            course.not_before.insert(id, begun + FAILED_AGAIN);
        } else {
            count += 1;
            if missed {
                waiting -= 1;
                state.said.set_waiting(kb, waiting);
            }
            if took > REST {
                course.not_before.insert(id, begun + took * AGAIN_AFTER);
            }
        }
        tokio::time::sleep(took.max(REST)).await;
    }
    if count >= 100 {
        tracing::info!(%kb, captures = count, waiting, "said: captures were read");
    }

    let may = course.cleaned.is_none_or(|at| at.elapsed() >= CLEAN_EVERY);
    let cleaned = tokio::task::spawn_blocking(move || {
        kb_core::Result::Ok(match index.owes_cleaning()? {
            true if may => Some(index.clean()?),
            true => Some(false),
            false => None,
        })
    });
    match cleaned.await {
        Ok(Ok(None)) => {}
        Ok(Ok(Some(true))) => course.cleaned = Some(Instant::now()),
        // Not now, or somebody was reading.
        Ok(Ok(Some(false))) => {
            let at = course.cleaned.filter(|_| !may);
            course.sooner(at.map_or_else(|| Instant::now() + PASS_TIME, |at| at + CLEAN_EVERY));
        }
        Ok(Err(e)) => halt(state, kb, course, e).await,
        Err(_) => course.sooner(Instant::now() + PASS_TIME),
    }
}

/// `(artifact, session, file)` of the newest capture of every session.
async fn newest_captures(ctx: &KbContext) -> Option<Vec<(String, String, String)>> {
    let mut all: Vec<(String, String, String)> = Vec::new();
    loop {
        let after = all.last().map(|c| c.0.clone()).unwrap_or_default();
        let page = ctx.storage.sessions_link_captures(after, PAGE).await.ok()?;
        let last = page.len() < PAGE as usize;
        all.extend(page);
        if last {
            return Some(all);
        }
    }
}

/// Blocking: take out of the index what is no longer among `captures`, and say which
/// of these have to be read, the newest first. A file that is not there says nothing:
/// its folder may only be away.
fn compare(
    index: &mut SaidIndex,
    root: &Path,
    captures: Vec<(String, String, String)>,
) -> kb_core::Result<Vec<Job>> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |d| d.as_nanos() as i64);
    let captured: HashSet<String> = captures.iter().map(|c| c.1.clone()).collect();
    let captured = Arc::new(captured);
    let mut there = index.stamps()?;
    let mut jobs: Vec<Job> = Vec::new();
    for (artifact_id, session_id, file) in captures {
        let before = there.remove(&artifact_id);
        let path = root.join(file);
        let Some(stamp) = stamp_of(&path) else {
            continue;
        };
        if before != Some(stamp) {
            jobs.push(Job {
                artifact_id,
                session_id,
                path,
                stamp,
                missed: before.is_none_or(|b| b.modified_ns != stamp.modified_ns)
                    && now - stamp.modified_ns > ON_ITS_WAY_NS,
                captured: Arc::clone(&captured),
            });
        }
    }
    for gone in there.keys() {
        index.remove(gone)?;
    }
    jobs.sort_unstable_by_key(|j| Reverse(j.stamp.modified_ns));
    Ok(jobs)
}

fn stamp_of(path: &Path) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let of = std::fs::metadata(path).ok()?;
    Some(Stamp {
        size: of.size() as i64,
        modified_ns: of.mtime() * 1_000_000_000 + of.mtime_nsec(),
        changed_ns: of.ctime() * 1_000_000_000 + of.ctime_nsec(),
    })
}

impl Job {
    /// Blocking. A file without a transcript is in the index with nothing in it, so it
    /// is not read again.
    fn read_into(&self, index: &mut SaidIndex) -> kb_core::Result<()> {
        let bytes = std::fs::read(&self.path)?;
        let page = String::from_utf8_lossy(&bytes);
        let (kind, messages) = spoken(&page, |session| self.captured.contains(session));
        index.put(
            &self.artifact_id,
            &self.session_id,
            self.stamp,
            kind,
            &messages,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capture(text: &str) -> String {
        let record = serde_json::json!({
            "type": "user", "sessionId": "s", "promptSource": "typed",
            "uuid": "00000001-0000-4000-8000-000000000000",
            "timestamp": "2026-06-01T10:00:00Z",
            "message": {"role": "user", "content": text},
        });
        format!("<html><body><pre>{record}</pre></body></html>")
    }

    /// One comparison and the reading it asks for. The names of what was read.
    fn pass(index: &mut SaidIndex, root: &Path, names: &[&str]) -> Vec<String> {
        let of = |n: &&str| (format!("a-{n}"), n.to_string(), format!("{n}.html"));
        let jobs = compare(index, root, names.iter().map(of).collect()).unwrap();
        for job in &jobs {
            job.read_into(index).unwrap();
        }
        jobs.into_iter().map(|j| j.session_id).collect()
    }

    fn names(path: &Path, text: &str) -> Vec<String> {
        let (asked, copied) = (Asked::new(text).unwrap(), HashMap::new());
        let ask = SaidAsk {
            asked: &asked,
            within: None,
            period: (None, None),
            copied: &copied,
            most: 9,
            late: &|| false,
        };
        let found = said::find(path, &ask).unwrap();
        found.hits.into_iter().map(|h| h.session_id).collect()
    }

    #[test]
    fn one_comparison_sees_what_is_new_changed_and_gone() {
        let tmp = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            std::fs::write(tmp.path().join(format!("{name}.html")), capture(text)).unwrap();
        };
        write("one", "a needle");
        write("two", "a needle and the word swordfish");
        let path = tmp.path().join("said.db");
        let mut index = SaidIndex::open(&path).unwrap();
        assert_eq!(pass(&mut index, tmp.path(), &["one", "two"]).len(), 2);
        assert!(pass(&mut index, tmp.path(), &["one", "two"]).is_empty());
        assert_eq!(names(&path, "needle").len(), 2);

        // Scrubbed again.
        write("two", "a needle and the word [redacted]");
        assert_eq!(pass(&mut index, tmp.path(), &["one", "two"]), ["two"]);
        assert!(names(&path, "swordfish").is_empty());
        assert!(index.clean().unwrap());

        // The folder is away: nothing is taken out. The capture is deleted: it is.
        std::fs::remove_file(tmp.path().join("one.html")).unwrap();
        assert!(pass(&mut index, tmp.path(), &["one", "two"]).is_empty());
        assert_eq!(names(&path, "needle").len(), 2);
        assert!(pass(&mut index, tmp.path(), &["two"]).is_empty());
        assert_eq!(names(&path, "needle"), ["two"]);

        // No transcript: read once.
        std::fs::write(tmp.path().join("odd.html"), b"\xff no page").unwrap();
        assert_eq!(pass(&mut index, tmp.path(), &["two", "odd"]), ["odd"]);
        assert!(pass(&mut index, tmp.path(), &["two", "odd"]).is_empty());
    }

    #[test]
    fn a_corpus_is_behind_until_it_was_compared_and_read() {
        let (said, kb) = (Said::default(), KbName::new("talks").unwrap());
        assert!(said.is_behind(&kb));
        said.set_waiting(&kb, 2);
        assert!(said.is_behind(&kb));
        said.set_waiting(&kb, 0);
        assert!(!said.is_behind(&kb));
        said.set_unknown(&kb);
        assert!(said.is_behind(&kb));
    }

    #[test]
    fn a_capture_that_went_on_a_while_ago_is_missed_until_it_is_read() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("one.html");
        let written = |text: &str, minutes_ago: u64| {
            std::fs::write(&file, capture(text)).unwrap();
            let at = SystemTime::now() - Duration::from_secs(minutes_ago * 60);
            let open = std::fs::File::options().write(true).open(&file).unwrap();
            open.set_modified(at).unwrap();
        };
        let mut index = SaidIndex::open(&tmp.path().join("said.db")).unwrap();
        let mut look = |read: bool| {
            let one = ("a-one".into(), "one".into(), "one.html".into());
            let jobs = compare(&mut index, tmp.path(), vec![one]).unwrap();
            if read {
                jobs.iter().for_each(|j| j.read_into(&mut index).unwrap());
            }
            jobs.iter().map(|j| j.missed).collect::<Vec<_>>()
        };
        written("first", 60);
        assert_eq!(look(true), [true]);
        assert!(look(false).is_empty());
        written("first and more", 30);
        assert_eq!(look(true), [true]);
        written("first and more, just now", 0);
        assert_eq!(look(true), [false], "it is only on its way");
    }

    #[test]
    fn a_doubt_is_about_one_corpus_and_taken_once() {
        let (said, kb) = (Said::default(), KbName::new("talks").unwrap());
        said.doubt(&kb);
        assert!(!said.take_doubt(&KbName::new("others").unwrap()));
        assert!(said.take_doubt(&kb));
        assert!(!said.take_doubt(&kb));
    }

    #[test]
    fn a_halted_index_is_left_alone_for_a_while() {
        let mut course = Course::default();
        assert!(course.is_due(1));
        course.halted = Some(Instant::now() + HALTED);
        assert!(!course.is_due(1));
        course.halted = Some(Instant::now());
        assert!(course.is_due(1));
    }
}
