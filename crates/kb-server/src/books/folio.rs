//! The Folio of `[ebook]`: take a book, say which books it has, and hand out
//! the notes in one of them.

use super::{BookError, BookErrorKind, EbookKindle, OnKindle, SentStatus};
use crate::state::KbHandles;
use axum::http::{header, HeaderValue, StatusCode};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// For the whole request: the upload, and Folio's work on the file.
const SEND_TIMEOUT: Duration = Duration::from_secs(120);
/// For a list.
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// One Folio with its token, for a few requests in a row.
pub struct Folio {
    url: String,
    /// `Bearer <token>`, marked sensitive: its `Debug` output hides it.
    authorization: HeaderValue,
    client: reqwest::Client,
}

/// What Folio answers when it took the book.
#[derive(Debug, Deserialize)]
pub struct Taken {
    pub status: SentStatus,
    pub book: TakenBook,
    pub kindle: Option<EbookKindle>,
}

#[derive(Debug, Deserialize)]
pub struct TakenBook {
    pub title: String,
    pub url: String,
}

/// One book of kb that Folio has.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct InFolio {
    pub key: String,
    pub title: String,
    pub url: String,
    pub notes: InFolioNotes,
}

/// The notes in it of the reader whose token this is.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct InFolioNotes {
    pub count: u32,
    /// Another one after any of them changed. Empty when Folio could not read
    /// them just now.
    pub rev: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolioNoteKind {
    Highlight,
    Note,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolioNoteWhere {
    Kindle,
    Web,
}

/// An underlined passage, with what was written about it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct FolioNote {
    pub id: String,
    pub kind: FolioNoteKind,
    /// The passage, in the words of the file that was read.
    pub text: String,
    #[serde(default)]
    pub before: String,
    #[serde(default)]
    pub after: String,
    #[serde(default)]
    pub note: Option<String>,
    /// RFC 3339.
    pub made_at: String,
    /// How far into the book, 0 to 1.
    #[serde(default)]
    pub share: Option<f64>,
    #[serde(rename = "where")]
    pub place: FolioNoteWhere,
}

#[derive(Deserialize)]
struct Library {
    books: Vec<InFolio>,
}

/// The notes in one book.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BookNotes {
    /// The oldest first.
    pub notes: Vec<FolioNote>,
    /// The ids of those that are there but cannot be given now. `None`: this
    /// Folio does not say, so a note that is missing is not known to be gone.
    #[serde(default)]
    pub withheld: Option<Vec<String>>,
}

/// What Folio answers when it did not do it.
#[derive(Deserialize)]
struct Refusal {
    error: String,
}

impl Folio {
    /// Reads the token now, so that a new one needs no restart.
    pub async fn configured(state: &KbHandles) -> Result<Self, BookError> {
        let folio = {
            let config = state.config.read().await;
            let folio = config.ebook.as_ref().and_then(|e| e.folio());
            folio.map(|(url, token_file)| (url.to_string(), token_file))
        };
        let conflict = |detail: String| BookError::new(BookErrorKind::Conflict, detail);
        let Some((url, token_file)) = folio else {
            return Err(conflict(
                "no Folio is configured; set `folio_url` and `folio_token_file` under [ebook] \
                 in kb.toml"
                    .into(),
            ));
        };
        let text = tokio::fs::read_to_string(&token_file)
            .await
            .map_err(|e| conflict(format!("[ebook] `folio_token_file` cannot be read: {e}")))?;
        let token = text.lines().next().unwrap_or_default().trim();
        let mut authorization = HeaderValue::from_str(&format!("Bearer {token}"))
            .ok()
            .filter(|_| !token.is_empty())
            .ok_or_else(|| {
                conflict("the first line of [ebook] `folio_token_file` is not a token".into())
            })?;
        authorization.set_sensitive(true);
        // A redirect is an error: following it would hand the token to
        // another address.
        let client = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| BookError::new(BookErrorKind::Internal, e.to_string()))?;
        Ok(Self {
            url,
            authorization,
            client,
        })
    }

    /// The same book goes to the same address, so a second send replaces the
    /// first. With `kindle` Folio also puts it on the Kindle, again if the
    /// reader had taken it off there, and takes it off by itself after its
    /// days. An older Folio does not know about the days and says nothing.
    pub async fn put(
        &self,
        key: &str,
        category: Option<&str>,
        epub: Vec<u8>,
        kindle: Option<OnKindle>,
    ) -> Result<Taken, BookError> {
        let days = kindle.and_then(|k| k.days).map(|days| days.to_string());
        let mut query = Vec::new();
        if let Some(category) = category {
            query.push(("category", category));
        }
        if kindle.is_some() {
            query.push(("kindle", "1"));
        }
        if let Some(days) = days.as_deref() {
            query.push(("keep_days", days));
        }
        let request = self
            .client
            .put(format!("{}/api/v1/library/{key}", self.url))
            .query(&query)
            .header(header::CONTENT_TYPE, "application/epub+zip")
            .timeout(SEND_TIMEOUT)
            .body(epub);
        self.ask(request, "Folio refused the book").await
    }

    /// Every book kb sent that Folio still has.
    pub async fn library(&self) -> Result<Vec<InFolio>, BookError> {
        let request = self
            .client
            .get(format!("{}/api/v1/library", self.url))
            .timeout(READ_TIMEOUT);
        let library: Library = self
            .ask(request, "Folio does not say which books it has")
            .await?;
        Ok(library.books)
    }

    pub async fn notes(&self, key: &str) -> Result<BookNotes, BookError> {
        let request = self
            .client
            .get(format!("{}/api/v1/library/{key}/notes", self.url))
            .timeout(READ_TIMEOUT);
        self.ask(request, "Folio does not give the notes of this book")
            .await
    }

    async fn ask<T: DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
        refused: &str,
    ) -> Result<T, BookError> {
        let answer = request
            .header(header::AUTHORIZATION, self.authorization.clone())
            .send()
            .await
            .map_err(unreachable)?;
        let status = answer.status();
        let body = answer.bytes().await.map_err(unreachable)?;
        let detail = if status.is_success() {
            match serde_json::from_slice(&body) {
                Ok(read) => return Ok(read),
                Err(_) => None,
            }
        } else {
            let refusal = serde_json::from_slice::<Refusal>(&body).ok();
            refusal.map(|r| format!("{refused}: {} (HTTP {})", r.error, status.as_u16()))
        };
        let detail = detail.unwrap_or_else(|| {
            format!(
                "Folio answered HTTP {}, but not as its import does; check [ebook] `folio_url`, \
                 and that this Folio is not older than this kb",
                status.as_u16()
            )
        });
        Err(BookError::new(kind_of(status), detail))
    }
}

/// Whether the same request may work later, or needs somebody to act first.
fn kind_of(status: StatusCode) -> BookErrorKind {
    let passes = matches!(
        status,
        StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_EARLY | StatusCode::TOO_MANY_REQUESTS
    );
    if status.is_server_error() || passes {
        BookErrorKind::FolioAway
    } else {
        BookErrorKind::FolioRefused
    }
}

/// No answer from Folio, in the words of the innermost cause.
fn unreachable(e: reqwest::Error) -> BookError {
    let away = |detail: String| BookError::new(BookErrorKind::FolioAway, detail);
    if e.is_timeout() && !e.is_connect() {
        return away("Folio did not answer in time; it may still have done it".into());
    }
    let e = e.without_url();
    let mut cause: &dyn std::error::Error = &e;
    while let Some(next) = cause.source() {
        cause = next;
    }
    away(format!("Folio cannot be reached: {cause}"))
}
