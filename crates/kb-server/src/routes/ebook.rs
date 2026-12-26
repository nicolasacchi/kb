//! A document or a folder of a kb, reading lists, or what is new, as an ebook.
//!
//!   GET  /api/kb/{kb}/ebook/plan?target=      what the book would hold
//!   GET  /api/kb/{kb}/ebook?target=           the EPUB
//!   GET  /api/kb/{kb}/ebook/manifest?target=  an `ebook.toml` to start from
//!   POST /api/kb/{kb}/ebook/send              make it and hand it to Folio
//!   GET  /api/ebook/plan, /api/ebook, POST /api/ebook/send
//!        the same with `list=<kb>/<id>` (more than one) or
//!        `new=7d&kb=a,b&all=1`
//!
//! The work is in [`crate::books`].

use crate::books::{
    self, BookError, BookErrorKind, BookSource, EbookPreview, EbookSent, ListRef, OnKindle,
};
use crate::routes::docs;
use crate::state::KbHandles;
use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderValue, Response},
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use std::sync::Arc;

#[derive(Debug, Deserialize)]
pub struct EbookQuery {
    /// Left out reads as empty, which is refused in words.
    #[serde(default)]
    pub target: String,
}

#[derive(Debug, Deserialize)]
pub struct SendBody {
    #[serde(default)]
    pub target: String,
    /// Also put the book on the Kindle.
    #[serde(default)]
    pub kindle: bool,
    /// With `kindle`: it leaves the Kindle again after so many days.
    #[serde(default)]
    pub kindle_days: Option<u32>,
    /// Send it again when its documents change. Left out leaves that as it is.
    #[serde(default)]
    pub keep: Option<bool>,
}

/// A book from reading lists, or of what is new.
#[derive(Debug, Default, Deserialize)]
pub struct CollectionBody {
    /// Each `<kb>/<id>`.
    #[serde(default)]
    pub list: Vec<String>,
    /// The last days, such as `7d`.
    #[serde(default)]
    pub new: Option<String>,
    /// The kbs of `new`, separated by commas.
    #[serde(default)]
    pub kb: Option<String>,
    /// With `new`: also what the configuration leaves out.
    #[serde(default)]
    pub all: bool,
    #[serde(default)]
    pub kindle: bool,
    #[serde(default)]
    pub kindle_days: Option<u32>,
    #[serde(default)]
    pub keep: Option<bool>,
}

fn target(kb: String, target: String) -> BookSource {
    BookSource::Target { kb, target }
}

/// The same from a query, where `list` and `kb` can come more than once.
fn asked(query: Vec<(String, String)>) -> Result<BookSource, BookError> {
    let mut body = CollectionBody::default();
    let mut kbs = Vec::new();
    for (key, value) in query {
        match key.as_str() {
            "list" => body.list.push(value),
            "new" => body.new = Some(value),
            "kb" => kbs.push(value),
            "all" => body.all = matches!(value.as_str(), "1" | "true"),
            _ => {}
        }
    }
    body.kb = (!kbs.is_empty()).then(|| kbs.join(","));
    body.source()
}

impl CollectionBody {
    fn source(&self) -> Result<BookSource, BookError> {
        let refuse = |why: String| Err(BookError::new(BookErrorKind::BadRequest, why));
        match (&self.new, self.list.as_slice()) {
            (Some(_), [_, ..]) => refuse("give either `list` or `new`, not both".into()),
            (None, []) => refuse(
                "say what goes into the book: `list=<kb>/<id>` for a reading list, or `new=7d` \
                 for what is new in the last days"
                    .into(),
            ),
            (None, lists) => {
                let lists = lists.iter().map(|list| match list.split_once('/') {
                    Some((kb, id)) if !kb.is_empty() && !id.is_empty() => Ok(ListRef {
                        kb: kb.to_string(),
                        id: id.to_string(),
                    }),
                    _ => Err(BookError::new(
                        BookErrorKind::BadRequest,
                        format!("a reading list is named `<kb>/<id>`, not {list:?}"),
                    )),
                });
                Ok(BookSource::Lists {
                    lists: lists.collect::<Result<_, _>>()?,
                })
            }
            (Some(days), []) => {
                let number = days.trim().strip_suffix('d').unwrap_or(days.trim());
                let Ok(number) = number.parse() else {
                    return refuse(format!(
                        "the period is a number of days such as `7d`, not {days:?}"
                    ));
                };
                let kbs = self.kb.as_deref().unwrap_or_default().split(',');
                let kbs = kbs.map(str::trim).filter(|kb| !kb.is_empty());
                BookSource::new_in(
                    number,
                    kbs.map(str::to_string).collect(),
                    self.all,
                    chrono::Local::now().date_naive(),
                )
            }
        }
    }
}

pub async fn plan(
    State(state): State<Arc<KbHandles>>,
    Path(kb): Path<String>,
    Query(q): Query<EbookQuery>,
) -> Result<Json<EbookPreview>, BookError> {
    preview(&state, &target(kb, q.target)).await
}

pub async fn plan_collection(
    State(state): State<Arc<KbHandles>>,
    Query(q): Query<Vec<(String, String)>>,
) -> Result<Json<EbookPreview>, BookError> {
    preview(&state, &asked(q)?).await
}

async fn preview(state: &KbHandles, source: &BookSource) -> Result<Json<EbookPreview>, BookError> {
    let plan = books::plan(state, source).await?;
    let folio = books::has_folio(state).await;
    let sent = state.books.get(books::key_of(&plan));
    Ok(Json(EbookPreview {
        plan,
        folio,
        keep: sent.as_ref().is_some_and(|book| book.keep),
        sent: sent.map(|book| book.last_sent),
    }))
}

pub async fn get(
    State(state): State<Arc<KbHandles>>,
    Path(kb): Path<String>,
    Query(q): Query<EbookQuery>,
) -> Result<Response<Body>, BookError> {
    epub(&state, &target(kb, q.target)).await
}

pub async fn get_collection(
    State(state): State<Arc<KbHandles>>,
    Query(q): Query<Vec<(String, String)>>,
) -> Result<Response<Body>, BookError> {
    epub(&state, &asked(q)?).await
}

async fn epub(state: &KbHandles, source: &BookSource) -> Result<Response<Body>, BookError> {
    let book = books::make(state, source).await?;
    let mut resp = book.bytes.into_response();
    let headers = resp.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/epub+zip"),
    );
    // The next edit makes another book at the same address.
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(v) = HeaderValue::from_str(&docs::attachment_disposition(&book.plan.file_name)) {
        headers.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(resp)
}

pub async fn manifest(
    State(state): State<Arc<KbHandles>>,
    Path(kb): Path<String>,
    Query(q): Query<EbookQuery>,
) -> Result<Response<Body>, BookError> {
    let text = books::starter(&state, &target(kb, q.target)).await?;
    let kind = [(header::CONTENT_TYPE, "application/toml; charset=utf-8")];
    Ok((kind, text).into_response())
}

pub async fn send(
    State(state): State<Arc<KbHandles>>,
    Path(kb): Path<String>,
    Json(body): Json<SendBody>,
) -> Result<Json<EbookSent>, BookError> {
    let kindle = OnKindle::asked(body.kindle, body.kindle_days)?;
    let source = target(kb, body.target);
    let sent = books::send(&state, &source, kindle, body.keep).await?;
    Ok(Json(sent))
}

pub async fn send_collection(
    State(state): State<Arc<KbHandles>>,
    Json(body): Json<CollectionBody>,
) -> Result<Json<EbookSent>, BookError> {
    let kindle = OnKindle::asked(body.kindle, body.kindle_days)?;
    let sent = books::send(&state, &body.source()?, kindle, body.keep).await?;
    Ok(Json(sent))
}
