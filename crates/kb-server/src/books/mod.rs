//! Books: what one is made from, making it, sending it to Folio, and keeping
//! it up to date there.
//!
//! - [`source`]: a document or a folder, reading lists, or what is new, as
//!   the input of `kb_ebook`.
//! - [`filter`]: what of the new documents goes into a book.
//! - [`folio`]: the client of the Folio in `[ebook]`.
//! - [`ledger`]: the books that were sent, `<state>/ebooks.json`.
//! - [`task`]: sends a kept book again after its documents changed.
//! - [`notes`]: brings the reader's notes back as comments.
//!
//! `routes/ebook.rs` and `routes/ebooks.rs` are the HTTP side. A book leaves
//! kb, so the `[outbound]` rules of the kb of each document apply to every
//! caller, on loopback too.

mod filter;
pub mod folio;
pub mod ledger;
pub mod notes;
mod source;
mod task;

pub use folio::{Folio, FolioNote, FolioNoteKind, FolioNoteWhere, InFolio, InFolioNotes};
pub use ledger::{Ledger, NoteLink, Problem, SentBook, SentPage};
pub use source::{BookSource, ListRef};
pub use task::{run, spawn, Keeper, Rhythm};

use crate::middleware::error_to_problem_json;
use crate::routes::download;
use crate::state::KbHandles;
use axum::{
    body::Body,
    http::{header, HeaderValue, Response, StatusCode},
    response::IntoResponse,
    Json,
};
use kb_core::config::KINDLE_DAYS;
use kb_core::events::EventBus;
use kb_core::ids::ArtifactId;
use kb_ebook::{Ebook, Plan};
use ledger::Books;
use serde::{Deserialize, Serialize};
use source::Job;
use std::sync::Arc;
use tracing::Instrument as _;

/// Why there is no book, or why it did not reach Folio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookError {
    pub kind: BookErrorKind,
    /// A sentence for a person.
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookErrorKind {
    NotFound,
    /// No document is new in the period that was asked for.
    NothingNew,
    BadRequest,
    TooLarge,
    /// The configuration, or what the book is, stands in the way.
    Conflict,
    /// Folio cannot do it now: the same request may work later.
    FolioAway,
    /// Folio will not do it until a person acts.
    FolioRefused,
    Internal,
}

impl BookError {
    pub fn new(kind: BookErrorKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }
}

impl std::fmt::Display for BookError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

impl std::error::Error for BookError {}

impl From<kb_core::Error> for BookError {
    fn from(e: kb_core::Error) -> Self {
        use kb_core::Error;
        match e {
            Error::NotFound(why) => Self::new(BookErrorKind::NotFound, why),
            Error::BadRequest(why) => Self::new(BookErrorKind::BadRequest, why),
            Error::Conflict(why) => Self::new(BookErrorKind::Conflict, why),
            other => Self::new(BookErrorKind::Internal, other.to_string()),
        }
    }
}

impl From<kb_ebook::Error> for BookError {
    fn from(e: kb_ebook::Error) -> Self {
        use kb_ebook::Error as Book;
        match e {
            Book::TooLarge(why) => Self::new(BookErrorKind::TooLarge, why),
            Book::Refused(why) | Book::Manifest(why) => Self::new(BookErrorKind::BadRequest, why),
            // Removed after it was indexed.
            Book::Read { ref source, .. } if source.kind() == std::io::ErrorKind::NotFound => {
                Self::new(BookErrorKind::NotFound, e.to_string())
            }
            Book::Read { .. } | Book::Write(_) => Self::new(BookErrorKind::Internal, e.to_string()),
        }
    }
}

impl IntoResponse for BookError {
    fn into_response(self) -> Response<Body> {
        use kb_core::Error;
        let e = match self.kind {
            BookErrorKind::NotFound => Error::NotFound(self.detail),
            BookErrorKind::BadRequest => Error::BadRequest(self.detail),
            BookErrorKind::Conflict => Error::Conflict(self.detail),
            BookErrorKind::Internal => Error::Internal(anyhow::anyhow!(self.detail)),
            BookErrorKind::TooLarge => return download::too_large(self.detail),
            BookErrorKind::NothingNew => {
                return problem(StatusCode::NOT_FOUND, NOTHING_NEW, self.detail)
            }
            BookErrorKind::FolioAway | BookErrorKind::FolioRefused => {
                return problem(StatusCode::BAD_GATEWAY, "urn:kb:errors:folio", self.detail)
            }
        };
        error_to_problem_json(&e)
    }
}

/// The problem type of [`BookErrorKind::NothingNew`]. `kb ebook --new` ends
/// with its own exit code on it.
const NOTHING_NEW: &str = "urn:kb:errors:nothing-new";

/// problem+json for what `kb_core::Error` has no variant for.
fn problem(status: StatusCode, kind: &str, detail: String) -> Response<Body> {
    let body = serde_json::json!({
        "type": kind,
        "title": status.canonical_reason().unwrap_or("Error"),
        "status": status.as_u16(),
        "detail": detail,
    });
    let mut resp = (status, Json(body)).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    resp
}

/// `GET …/ebook/plan` response.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct EbookPreview {
    pub plan: Plan,
    /// A Folio is configured, so the book can be sent.
    pub folio: bool,
    /// kb sends it again by itself when its documents change.
    pub keep: bool,
    /// When it was last sent, in Unix seconds; `null` when it never was.
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub sent: Option<i64>,
}

/// `POST …/ebook/send` response.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct EbookSent {
    #[cfg_attr(
        feature = "ts-export",
        ts(type = "\"created\" | \"updated\" | \"unchanged\"")
    )]
    pub status: SentStatus,
    pub title: String,
    /// The book's page in Folio.
    pub url: String,
    /// `null` when the Kindle was not asked for.
    pub kindle: Option<EbookKindle>,
    /// kb sends it again by itself when its documents change.
    pub keep: bool,
    /// For a person: what of the reading lists or of the new documents is not
    /// in the book, and what this Folio did not do.
    pub notes: Vec<String>,
}

/// What became of the Kindle's copy. `none` = Folio has no Kindle to send to;
/// the book itself is in Folio all the same.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize, Deserialize)]
pub struct EbookKindle {
    #[cfg_attr(
        feature = "ts-export",
        ts(type = "\"queued\" | \"already\" | \"none\"")
    )]
    pub status: KindleStatus,
    pub device: Option<String>,
    /// Days after which Folio takes the book off that Kindle again. Absent
    /// when it stays.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub keep_days: Option<u32>,
}

/// The wish to have the book on the Kindle too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnKindle {
    /// How long it stays there. `None` = until somebody takes it off.
    pub days: Option<u32>,
}

impl OnKindle {
    /// `days` as a caller gave them.
    pub fn asked(kindle: bool, days: Option<u32>) -> Result<Option<Self>, BookError> {
        check_days(days, "`kindle_days`", BookErrorKind::BadRequest)?;
        Ok(kindle.then_some(Self { days }))
    }
}

fn check_days(days: Option<u32>, name: &str, kind: BookErrorKind) -> Result<(), BookError> {
    match days {
        Some(days) if !KINDLE_DAYS.contains(&days) => Err(BookError::new(
            kind,
            format!(
                "{name} must be {} to {} days, not {days}",
                KINDLE_DAYS.start(),
                KINDLE_DAYS.end()
            ),
        )),
        _ => Ok(()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SentStatus {
    Created,
    Updated,
    Unchanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KindleStatus {
    Queued,
    Already,
    None,
}

/// What the book of `source` would hold. Nothing is made.
pub async fn plan(state: &KbHandles, source: &BookSource) -> Result<Plan, BookError> {
    Job::open(state, source).await?.plan().await
}

/// An `ebook.toml` to start from.
pub async fn starter(state: &KbHandles, source: &BookSource) -> Result<String, BookError> {
    Job::open(state, source).await?.starter().await
}

/// The book.
pub async fn make(state: &KbHandles, source: &BookSource) -> Result<Ebook, BookError> {
    Ok(Job::open(state, source)
        .await?
        .build(Vec::new())
        .await?
        .book)
}

/// Make the book and hand it to Folio. `keep`: whether kb sends it again by
/// itself from now on; `None` leaves that as it is. A book of what is new that
/// goes to the Kindle without a number of days has that of the configuration.
///
/// It runs in a task of its own: a caller that hangs up does not stop it, so
/// a book that reached Folio is always written down.
pub async fn send(
    state: &Arc<KbHandles>,
    source: &BookSource,
    mut kindle: Option<OnKindle>,
    keep: Option<bool>,
) -> Result<EbookSent, BookError> {
    let (state, source) = (state.clone(), source.clone());
    let work = async move {
        if let (Some(OnKindle { days: days @ None }), BookSource::New { .. }) =
            (&mut kindle, &source)
        {
            let config = state.config.read().await;
            *days = config.ebook.as_ref().and_then(|e| e.new_kindle_days);
            // Validation does not stop a daemon from starting.
            check_days(*days, "[ebook] new_kindle_days", BookErrorKind::Conflict)?;
        }
        let job = Job::open(&state, &source).await?;
        // Before the book is made: without a Folio the work would be for
        // nothing.
        let folio = Folio::configured(&state).await?;
        let desk = Desk::of(&state);
        // The rest may outlast a restart in the process. It must not hold the
        // old daemon's stores open.
        drop(state);
        let made = job.build(Vec::new()).await?;
        desk.hand_over(&folio, made, kindle, keep, None).await
    };
    match tokio::spawn(work.in_current_span()).await {
        Ok(sent) => sent.map(|sent| sent.expect("a send by hand is not called off")),
        Err(e) => Err(BookError::new(
            BookErrorKind::Internal,
            format!("the send broke off: {e}"),
        )),
    }
}

/// A finished book, with what the ledger remembers of how it was made.
struct Made {
    book: Ebook,
    source: BookSource,
    stamp: String,
    /// The stamp with the pictures of the copy before this one, when it was
    /// the same before and after the documents were read.
    seen: Option<String>,
    /// What was decided when the documents were chosen.
    notes: Vec<String>,
}

/// Whether books can be sent at all.
pub async fn has_folio(state: &KbHandles) -> bool {
    let config = state.config.read().await;
    config.ebook.as_ref().and_then(|e| e.folio()).is_some()
}

/// Whether the reader's notes come back (`[ebook] notes_for`).
pub async fn wants_notes(state: &KbHandles) -> bool {
    let config = state.config.read().await;
    config.ebook.as_ref().and_then(|e| e.notes_user()).is_some()
}

/// The name Folio and the ledger know the book by.
pub fn key_of(plan: &Plan) -> &str {
    plan.identifier.trim_start_matches("urn:uuid:")
}

/// Where a finished book goes out: what a send needs of the daemon.
struct Desk {
    books: Arc<Ledger>,
    bus: Arc<EventBus>,
}

impl Desk {
    fn of(state: &KbHandles) -> Self {
        Self {
            books: state.books.clone(),
            bus: state.bus.clone(),
        }
    }

    /// Send a finished book, write it down, and say so. `again`: kb sends it
    /// by itself, in the place of the copy known as this. Then `None` means
    /// that somebody sent a newer one, or no longer wants it, meanwhile.
    async fn hand_over(
        &self,
        folio: &Folio,
        made: Made,
        kindle: Option<OnKindle>,
        keep: Option<bool>,
        again: Option<&SentBook>,
    ) -> Result<Option<EbookSent>, BookError> {
        let Made {
            book,
            source,
            stamp,
            mut notes,
            ..
        } = made;
        let key = key_of(&book.plan).to_string();
        let by_itself = again.is_some();
        let _turn = self.books.turn(&key).await;
        if let Some(seen) = again {
            let now = self.books.get(&key);
            if !now.is_some_and(|now| now.is_still(seen)) {
                return Ok(None);
            }
        }
        let taken = folio
            .put(&key, book.plan.category.as_deref(), book.bytes, kindle)
            .await?;
        notes.extend(stays(kindle, taken.kindle.as_ref()));
        let now = chrono::Utc::now().timestamp();
        let pages = pages(&book.plan);
        let (title, url) = (taken.book.title, taken.book.url);
        let (digest, pictures) = (book.digest, book.pictures);
        let record = {
            let (key, title, url) = (key.clone(), title.clone(), url.clone());
            move |before: Option<SentBook>, others: &mut Books| {
                // The same documents under another key: they were another book
                // before their `id` changed. The wish to keep them up to date
                // goes over to this one.
                let mut kept_as_other = false;
                if !by_itself {
                    for other in others.values_mut().filter(|b| b.source == source) {
                        kept_as_other |= other.keep;
                        other.keep = false;
                        other.problem = None;
                    }
                }
                let (first_sent, kept, notes_rev, links) = match before {
                    Some(b) => (b.first_sent, b.keep || kept_as_other, b.notes_rev, b.notes),
                    // Forgotten during the upload: it stays forgotten.
                    None if by_itself => return None,
                    None => (now, kept_as_other, None, Default::default()),
                };
                Some(SentBook {
                    key,
                    source,
                    title,
                    url,
                    digest,
                    stamp,
                    pictures,
                    first_sent,
                    last_sent: now,
                    keep: keep.unwrap_or(kept),
                    pages,
                    problem: None,
                    notes_rev,
                    notes: links,
                })
            }
        };
        let written = self.books.record(key.clone(), record).await.map_err(|e| {
            BookError::new(e.kind, format!("The book is in Folio, but {}", e.detail))
        })?;
        let Some(written) = written else {
            return Ok(None);
        };
        self.bus.emit(
            "ebook.sent",
            serde_json::json!({
                "key": key,
                "title": title,
                "status": taken.status,
                "by_itself": by_itself,
            }),
        );
        Ok(Some(EbookSent {
            status: taken.status,
            title,
            url,
            kindle: taken.kindle,
            keep: written.keep,
            notes,
        }))
    }
}

/// What to say when the book was to leave the Kindle again and Folio does not
/// answer that it will: one that does not know the wish says nothing about it.
fn stays(asked: Option<OnKindle>, copy: Option<&EbookKindle>) -> Option<String> {
    let days = asked?.days?;
    let copy = copy.filter(|copy| copy.status != KindleStatus::None)?;
    copy.keep_days.is_none().then(|| {
        format!(
            "The book stays on the Kindle: this Folio does not know how to take it off after \
             {days} {}. A newer one does.",
            if days == 1 { "day" } else { "days" }
        )
    })
}

/// The pages of the EPUB with the document each came from.
fn pages(plan: &Plan) -> Vec<SentPage> {
    let page = |chapter: &kb_ebook::PlanChapter| SentPage {
        page: chapter.page.clone(),
        kb: chapter.kb.clone(),
        doc: ArtifactId::from_path(&chapter.path).as_str().to_string(),
        rel: chapter.path.clone(),
        words: chapter.words,
    };
    plan.chapters.iter().map(page).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn each_failure_of_a_book_has_its_status() {
        let read = |kind: std::io::ErrorKind| kb_ebook::Error::Read {
            path: "faro/uno.md".into(),
            source: kind.into(),
        };
        for (e, status) in [
            (kb_ebook::Error::Refused("no document here".into()), 400),
            (kb_ebook::Error::Manifest("ebook.toml:3: titel".into()), 400),
            (kb_ebook::Error::TooLarge("1200 documents".into()), 413),
            (read(std::io::ErrorKind::NotFound), 404),
            (read(std::io::ErrorKind::PermissionDenied), 500),
            (kb_ebook::Error::Write("zip".into()), 500),
        ] {
            let why = e.to_string();
            let resp = BookError::from(e).into_response();
            assert_eq!(resp.status().as_u16(), status, "{why}");
            assert_eq!(
                resp.headers()[header::CONTENT_TYPE],
                "application/problem+json",
                "{why}"
            );
            let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let detail = body["detail"].as_str().unwrap();
            assert!(detail.contains(&why), "{detail}");
        }
    }
}
