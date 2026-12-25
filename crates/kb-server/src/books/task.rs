//! The task that sends a kept book again after its documents changed.
//!
//! Every minute it looks at the files of each kept book, its pictures too,
//! without reading them.
//! A book whose files changed and were then left alone for a while is made
//! again; one that would read the same is not sent. It never puts a book back
//! that somebody deleted in Folio, and it never asks for the Kindle: a copy
//! there follows Folio by itself, and one that was taken off stays off. What
//! somebody does by hand meanwhile (a send, a stop) always counts more.

use super::ledger::{Problem, SentBook};
use super::source::Job;
use super::{key_of, notes, pages, wants_notes, BookError, BookErrorKind, Desk, Folio, Made};
use crate::state::KbHandles;
use kb_core::config::EbookSection;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio::time::{interval_at, Instant, MissedTickBehavior};

/// How often things happen.
#[derive(Debug, Clone, Copy)]
pub struct Rhythm {
    /// Between two looks at the files.
    pub tick: Duration,
    /// How long the files must have been left alone.
    pub quiet: Duration,
    /// Before the next try when Folio is away. Doubled each time.
    pub rest: Duration,
    pub longest_rest: Duration,
    /// How long a book may wait for its files before a person hears of it.
    pub patience: Duration,
    /// Between two readings of the notes.
    pub notes: Duration,
}

impl Default for Rhythm {
    fn default() -> Self {
        let minutes = |n: u64| Duration::from_secs(n * 60);
        Self {
            tick: minutes(1),
            quiet: minutes(15),
            rest: minutes(2),
            longest_rest: minutes(60),
            patience: minutes(24 * 60),
            notes: minutes(5),
        }
    }
}

/// Start [`run`]. Nothing without a Folio: a change of the configuration
/// restarts the daemon, so there is no need to look again.
pub fn spawn(state: Arc<KbHandles>, ebook: Option<&EbookSection>) -> Option<JoinHandle<()>> {
    ebook?.folio()?;
    Some(tokio::spawn(run(state, Rhythm::default())))
}

/// Until the daemon stops. A send in the middle is given up then: Folio takes
/// a book whole or not at all, and the next start sends it again.
pub async fn run(state: Arc<KbHandles>, rhythm: Rhythm) {
    let mut down = state.shutdown.subscribe();
    let work = async {
        let mut keeper = Keeper::new(rhythm);
        let mut looks = interval_at(Instant::now() + rhythm.tick, rhythm.tick);
        looks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut readings = interval_at(Instant::now() + rhythm.tick, rhythm.notes);
        readings.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = looks.tick() => keeper.tick(&state, Instant::now()).await,
                _ = readings.tick() => {
                    if wants_notes(&state).await {
                        notes::pass(&state).await;
                    }
                }
            }
        }
    };
    tokio::select! {
        _ = down.wait_for(|&down| down) => {}
        () = work => {}
    }
}

/// What the task remembers between two looks. All of it may be lost: after a
/// restart the quiet time starts again.
pub struct Keeper {
    rhythm: Rhythm,
    books: HashMap<String, Memory>,
    /// Since when the files of a book cannot be trusted.
    waiting: HashMap<String, Instant>,
}

/// One book whose files are not those of its last send.
struct Memory {
    stamp: String,
    /// When the files were first seen like this.
    since: Instant,
    /// Not before then, and how long the next rest is.
    rest: Option<(Instant, Duration)>,
    /// A person must act: with these files and this token it failed for good.
    refused: Option<Token>,
}

/// The token file as it was: a new token is a reason to try again.
type Token = Option<(std::time::SystemTime, u64)>;

/// What Folio has, asked once per look and only when a book is due.
type Library = Option<(Folio, HashSet<String>)>;

impl Keeper {
    pub fn new(rhythm: Rhythm) -> Self {
        Self {
            rhythm,
            books: HashMap::new(),
            waiting: HashMap::new(),
        }
    }

    /// One look at every kept book.
    pub async fn tick(&mut self, state: &KbHandles, now: Instant) {
        let mut kept = state.books.all();
        kept.retain(|book| book.keep);
        let is_kept = |key: &String| kept.iter().any(|book| book.key == *key);
        self.books.retain(|key, _| is_kept(key));
        self.waiting.retain(|key, _| is_kept(key));
        let mut library = None;
        for book in kept {
            self.look(state, &book, &mut library, now).await;
        }
    }

    async fn look(
        &mut self,
        state: &KbHandles,
        book: &SentBook,
        library: &mut Library,
        now: Instant,
    ) {
        let (job, stamp) = match open(state, book).await {
            Ok((job, Ok(stamp))) => (job, stamp),
            Ok((_, Err(why))) => {
                self.wait(state, book, &why, now).await;
                return;
            }
            Err(e) => {
                tracing::warn!(title = %book.title, error = %e, "ebook: cannot look at the files");
                return;
            }
        };
        self.waiting.remove(&book.key);
        if stamp == book.stamp {
            self.books.remove(&book.key);
            if book.problem.is_some() {
                settle(state, book, None).await;
            }
            return;
        }
        let memory = self
            .books
            .entry(book.key.clone())
            .and_modify(|memory| {
                if memory.stamp != stamp {
                    *memory = Memory::new(stamp.clone(), now);
                }
            })
            .or_insert_with(|| Memory::new(stamp.clone(), now));
        // What went wrong is always in the ledger too. Once it is gone from
        // there, somebody ticked the book again: a wish to try now.
        if book.problem.is_none() {
            (memory.rest, memory.refused) = (None, None);
        }
        let resting = memory.rest.is_some_and(|(until, _)| now < until);
        if resting || now.duration_since(memory.since) < self.rhythm.quiet {
            return;
        }
        let token = token(state).await;
        if memory.refused == Some(token) {
            return;
        }
        let renewed = match job {
            Ok(job) => renew(state, book, job, &stamp, library).await,
            Err(e) => Err(e),
        };
        match renewed {
            Ok(()) => {
                self.books.remove(&book.key);
            }
            Err(e) => {
                let person = !passes(e.kind);
                if person {
                    memory.refused = Some(token);
                } else {
                    let length = memory.rest.map_or(self.rhythm.rest, |(_, last)| {
                        (last * 2).min(self.rhythm.longest_rest)
                    });
                    memory.rest = Some((now + length, length));
                }
                // Not written, so nobody can see it: it starts from anew.
                if !trouble(state, book, e.detail, person).await {
                    self.books.remove(&book.key);
                }
            }
        }
    }

    /// The files cannot be trusted now. That passes by itself, as a rule.
    async fn wait(&mut self, state: &KbHandles, book: &SentBook, why: &str, now: Instant) {
        let since = *self.waiting.entry(book.key.clone()).or_insert(now);
        if now.duration_since(since) <= self.rhythm.patience {
            return;
        }
        // What was wrong before is no longer in the ledger after this.
        self.books.remove(&book.key);
        let text = format!(
            "It has not been kept up to date for more than a day: {why}. It goes on by itself \
             once that is over."
        );
        trouble(state, book, text, true).await;
    }
}

impl Memory {
    fn new(stamp: String, since: Instant) -> Self {
        Self {
            stamp,
            since,
            rest: None,
            refused: None,
        }
    }
}

/// The same work may succeed later, with nobody doing anything.
fn passes(kind: BookErrorKind) -> bool {
    matches!(kind, BookErrorKind::FolioAway | BookErrorKind::Internal)
}

/// The book's input and its stamp, or why its files cannot be trusted now. A
/// source that is gone or refused has a stamp too, so it gets the same quiet
/// time before anybody hears of it: a list may be half rewritten, a folder
/// half moved.
async fn open(
    state: &KbHandles,
    book: &SentBook,
) -> Result<(Result<Job, BookError>, Result<String, String>), BookError> {
    match Job::open(state, &book.source).await {
        Ok(job) => {
            let (job, stamp) = job.look(book.pictures.clone()).await?;
            Ok((Ok(job), stamp))
        }
        Err(e) if passes(e.kind) => Err(e),
        Err(e) => {
            let stamp = format!("none: {}", e.detail);
            Ok((Err(e), Ok(stamp)))
        }
    }
}

async fn token(state: &KbHandles) -> Token {
    let file = {
        let config = state.config.read().await;
        let folio = config.ebook.as_ref().and_then(|e| e.folio());
        folio.map(|(_, file)| file)
    }?;
    let meta = tokio::fs::metadata(file).await.ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Make the book again and send it, unless it would read the same.
async fn renew(
    state: &KbHandles,
    book: &SentBook,
    job: Job,
    stamp: &str,
    library: &mut Library,
) -> Result<(), BookError> {
    if library.is_none() {
        let folio = Folio::configured(state).await?;
        let books = folio.library().await?.into_iter().map(|b| b.key).collect();
        *library = Some((folio, books));
    }
    let Some((folio, there)) = library else {
        unreachable!("filled above")
    };
    if !there.contains(&book.key) {
        let text = "It was deleted in Folio, so kb no longer keeps it up to date. \
                    Send it again to have it back.";
        let problem = problem(book, text.to_string(), true);
        let ended = move |b: &mut SentBook| {
            b.keep = false;
            b.problem = Some(problem);
        };
        // Only then: when it is not written, this is tried again.
        if note_down(state, book, ended).await {
            say_failed(state, book, text, true);
        }
        return Ok(());
    }
    let made = job.build(book.pictures.clone()).await?;
    if made.seen.as_deref() != Some(stamp) {
        // Changed again just now, or gone: the next look starts its quiet time.
        return Ok(());
    }
    if key_of(&made.book.plan) != book.key {
        return Err(BookError::new(
            BookErrorKind::Conflict,
            "It is another book now: it was moved, or the `id` in its ebook.toml changed. \
             Send it once by hand; the copy in Folio stays as it is. If this one is then \
             still kept up to date, untick it, or let kb forget it.",
        ));
    }
    if made.book.digest == book.digest {
        settle(state, book, Some(made)).await;
        return Ok(());
    }
    let desk = Desk::of(state);
    if let Some(sent) = desk.hand_over(folio, made, false, None, Some(book)).await? {
        tracing::info!(title = %sent.title, status = ?sent.status, "ebook: sent again by itself");
    }
    Ok(())
}

/// Write into the ledger what was found out about the copy known as `seen`.
/// Not when it is another copy by now, or no longer kept. Whether it was
/// written.
async fn note_down(
    state: &KbHandles,
    seen: &SentBook,
    change: impl FnOnce(&mut SentBook) + Send + 'static,
) -> bool {
    let before = seen.clone();
    let change = move |now: &mut SentBook| {
        let same = now.is_still(&before);
        if same {
            change(now);
        }
        same
    };
    match state.books.update(&seen.key, change).await {
        Ok(written) => written.unwrap_or(false),
        Err(e) => {
            tracing::warn!(error = %e, "ebook: not written down");
            false
        }
    }
}

/// Nothing is wrong with the copy in Folio. With `made`: it says the same as
/// these files.
async fn settle(state: &KbHandles, book: &SentBook, made: Option<Made>) {
    let change = move |book: &mut SentBook| {
        book.problem = None;
        if let Some(made) = made {
            book.pages = pages(&made.book.plan);
            book.pictures = made.book.pictures;
            book.stamp = made.stamp;
        }
    };
    note_down(state, book, change).await;
}

/// The same trouble keeps the time it began.
fn problem(book: &SentBook, text: String, person: bool) -> Problem {
    let before = book.problem.as_ref().filter(|p| p.person == person);
    let since = before.map_or_else(|| chrono::Utc::now().timestamp(), |p| p.since);
    Problem {
        text,
        since,
        person,
    }
}

/// Write the trouble down, and say it once: not again at each try. Whether it
/// was written.
async fn trouble(state: &KbHandles, book: &SentBook, text: String, person: bool) -> bool {
    let news = match &book.problem {
        None => true,
        Some(before) => person && (!before.person || before.text != text),
    };
    let problem = problem(book, text.clone(), person);
    let written = note_down(state, book, move |book| book.problem = Some(problem)).await;
    if written && news {
        tracing::warn!(title = %book.title, person, "ebook: not sent again: {text}");
        say_failed(state, book, &text, person);
    }
    written
}

fn say_failed(state: &KbHandles, book: &SentBook, text: &str, person: bool) {
    state.bus.emit(
        "ebook.failed",
        serde_json::json!({
            "key": book.key,
            "title": book.title,
            "detail": text,
            "person": person,
        }),
    );
}
