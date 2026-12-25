//! The books kb sent to Folio.
//!
//!   GET    /api/ebooks        all of them, with what is wrong with one
//!   PATCH  /api/ebooks/{key}  keep it up to date, or no longer
//!   DELETE /api/ebooks/{key}  kb forgets it; Folio keeps the book

use crate::books::{self, BookError, BookErrorKind, SentBook};
use crate::state::KbHandles;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// `GET /api/ebooks` response.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct EbooksKept {
    /// The one sent last comes first.
    pub books: Vec<EbookKept>,
    /// Notes made in Folio and on the Kindle come back as comments
    /// (`[ebook] notes_for`).
    pub notes: bool,
    /// A Folio is configured. Without one nothing is sent or kept up to date.
    pub folio: bool,
    /// A sentence for a person when the list could not be read, so that books
    /// are missing here.
    pub lost: Option<String>,
}

/// One book that kb sent to Folio.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct EbookKept {
    pub key: String,
    pub title: String,
    /// The book's page in Folio.
    pub url: String,
    /// What it is made from: a path, or words such as `Reading list`.
    pub source_label: String,
    /// `null` when it is made from more than one kb.
    pub kb: Option<String>,
    /// kb sends it again by itself when its documents change.
    pub keep: bool,
    /// Unix seconds.
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub last_sent: i64,
    pub problem: Option<EbookProblem>,
    /// Notes of Folio that came back into kb.
    pub notes: u32,
}

/// Why the book in Folio is older than its documents.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct EbookProblem {
    pub text: String,
    /// Unix seconds.
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub since: i64,
    /// `true`: it waits for somebody. `false`: kb tries again by itself.
    pub person: bool,
}

impl From<SentBook> for EbookKept {
    fn from(book: SentBook) -> Self {
        let comments = book.notes.values().filter(|note| note.comment.is_some());
        Self {
            source_label: book.source.label(),
            kb: book.source.kb().map(str::to_string),
            notes: comments.count() as u32,
            key: book.key,
            title: book.title,
            url: book.url,
            keep: book.keep,
            last_sent: book.last_sent,
            problem: book.problem.map(|problem| EbookProblem {
                text: problem.text,
                since: problem.since,
                person: problem.person,
            }),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct KeepBody {
    pub keep: bool,
}

pub async fn list(State(state): State<Arc<KbHandles>>) -> Json<EbooksKept> {
    let mut books = state.books.all();
    books.sort_by(|a, b| {
        let last = b.last_sent.cmp(&a.last_sent);
        last.then_with(|| a.title.cmp(&b.title))
    });
    let folio = books::has_folio(&state).await;
    Json(EbooksKept {
        books: books.into_iter().map(EbookKept::from).collect(),
        notes: folio && books::wants_notes(&state).await,
        folio,
        lost: state.books.lost().map(str::to_string),
    })
}

pub async fn keep(
    State(state): State<Arc<KbHandles>>,
    Path(key): Path<String>,
    Json(body): Json<KeepBody>,
) -> Result<Json<EbookKept>, BookError> {
    let change = move |book: &mut SentBook| {
        book.keep = body.keep;
        // Said about the choice before this one.
        book.problem = None;
        book.clone()
    };
    let book = state.books.update(&key, change).await?;
    Ok(Json(book.ok_or_else(|| never_sent(&key))?.into()))
}

pub async fn forget(
    State(state): State<Arc<KbHandles>>,
    Path(key): Path<String>,
) -> Result<StatusCode, BookError> {
    if state.books.forget(&key).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(never_sent(&key))
    }
}

fn never_sent(key: &str) -> BookError {
    BookError::new(
        BookErrorKind::NotFound,
        format!("kb sent no book {key:?} to Folio"),
    )
}
