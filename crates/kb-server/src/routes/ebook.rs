//! A document or a folder of a kb as an ebook.
//!
//!   GET  /api/kb/{kb}/ebook/plan?target=      what the book would hold
//!   GET  /api/kb/{kb}/ebook?target=           the EPUB
//!   GET  /api/kb/{kb}/ebook/manifest?target=  an `ebook.toml` to start from
//!   POST /api/kb/{kb}/ebook/send              make it and hand it to Folio
//!
//! `kb_ebook` makes the book. This module finds the target in the index, says
//! which documents the book may hold, and talks to Folio.
//!
//! A book leaves kb, so the `[outbound]` rules of its kb apply to every
//! caller, on loopback too.

use crate::middleware::error_to_problem_json;
use crate::routes::{boundary, docs, download, lookup};
use crate::state::{KbContext, KbHandles};
use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderValue, Response, StatusCode},
    response::IntoResponse,
    Json,
};
use kb_core::docs_query::{folder_matches, DocRow};
use kb_core::extmap::ExtensionMap;
use kb_core::paths::doc_rel_path;
use kb_core::scrub::OutboundCache;
use kb_core::storage::lance::DocSummary;
use kb_core::Error;
use kb_ebook::{Doc, Ebook, Input, Plan, Target};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

/// Books read at the same time. Each holds its text, its pictures and the
/// finished file in memory.
static BOOKS: Semaphore = Semaphore::const_new(2);

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// For the whole request: the upload, and Folio's work on the file.
const SEND_TIMEOUT: Duration = Duration::from_secs(120);

/// Documents an ambiguous file name lists.
const CANDIDATES_SHOWN: usize = 5;

#[derive(Debug, Deserialize)]
pub struct EbookQuery {
    /// Left out reads as empty, which `resolve` refuses in words.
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
}

/// `GET /api/kb/{kb}/ebook/plan` response.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Serialize)]
pub struct EbookPreview {
    pub plan: Plan,
    /// A Folio is configured, so the book can be sent.
    pub folio: bool,
}

/// `POST /api/kb/{kb}/ebook/send` response.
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
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SentStatus {
    Created,
    Updated,
    Unchanged,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KindleStatus {
    Queued,
    Already,
    None,
}

pub async fn plan(
    State(state): State<Arc<KbHandles>>,
    Path(kb): Path<String>,
    Query(q): Query<EbookQuery>,
) -> Result<Json<EbookPreview>, Response<Body>> {
    let plan = prepare(&state, &kb, &q.target)
        .await?
        .run(kb_ebook::plan)
        .await?;
    let config = state.config.read().await;
    let folio = config.ebook.as_ref().and_then(|e| e.folio()).is_some();
    Ok(Json(EbookPreview { plan, folio }))
}

pub async fn get(
    State(state): State<Arc<KbHandles>>,
    Path(kb): Path<String>,
    Query(q): Query<EbookQuery>,
) -> Result<Response<Body>, Response<Body>> {
    let book = prepare(&state, &kb, &q.target)
        .await?
        .run(kb_ebook::build)
        .await?;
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
) -> Result<Response<Body>, Response<Body>> {
    let text = prepare(&state, &kb, &q.target)
        .await?
        .run(kb_ebook::starter)
        .await?;
    let kind = [(header::CONTENT_TYPE, "application/toml; charset=utf-8")];
    Ok((kind, text).into_response())
}

pub async fn send(
    State(state): State<Arc<KbHandles>>,
    Path(kb): Path<String>,
    Json(body): Json<SendBody>,
) -> Result<Json<EbookSent>, Response<Body>> {
    let job = prepare(&state, &kb, &body.target).await?;
    // Before the book is made: without a Folio the work would be for nothing.
    let folio = Folio::configured(&state)
        .await
        .map_err(|e| error_to_problem_json(&e))?;
    let book = job.run(kb_ebook::build).await?;
    folio.send(book, body.kindle).await.map(Json)
}

/// Everything one book needs, owned, so that it can be made off the runtime.
struct Job {
    kb: String,
    root: PathBuf,
    target: Target,
    rows: Arc<Vec<DocRow>>,
    ext_map: ExtensionMap,
    rules: Option<Arc<OutboundCache>>,
    author: Option<String>,
    language: Option<String>,
}

async fn prepare(state: &KbHandles, kb: &str, target: &str) -> Result<Job, Response<Body>> {
    let (kb_name, ctx) = crate::routes::resolve_kb(state, kb)?;
    let (rows, _edge_counts) = docs::gallery_snapshot(ctx)
        .await
        .map_err(|e| error_to_problem_json(&e))?;
    let target = resolve(ctx, &rows, target)
        .await
        .map_err(|e| error_to_problem_json(&e))?;
    let defaults = state.config.read().await.ebook.clone().unwrap_or_default();
    let set = |value: Option<String>| value.filter(|v| !v.trim().is_empty());
    Ok(Job {
        kb: kb_name.as_str().to_string(),
        root: ctx.source_path.clone(),
        target,
        rows,
        ext_map: ctx.ext_map.clone(),
        rules: ctx.outbound.clone(),
        author: set(defaults.author),
        language: set(defaults.language),
    })
}

impl Job {
    /// Run one function of `kb_ebook` on a blocking thread. The permit goes
    /// with the thread, so a caller that hangs up does not make room for
    /// another book while this one is still being read.
    async fn run<T: Send + 'static>(
        self,
        make: fn(&Input<'_>) -> Result<T, kb_ebook::Error>,
    ) -> Result<T, Response<Body>> {
        let permit = BOOKS
            .acquire()
            .await
            .expect("the semaphore is never closed");
        let made = tokio::task::spawn_blocking(move || {
            let _held = permit;
            let docs = self.docs();
            make(&Input {
                kb: &self.kb,
                root: &self.root,
                target: self.target.clone(),
                docs: &docs,
                rules: self.rules.as_deref(),
                author: self.author.as_deref(),
                language: self.language.as_deref(),
            })
        })
        .await;
        match made {
            Ok(made) => made.map_err(|e| failure(&e)),
            Err(e) => Err(error_to_problem_json(&Error::Internal(anyhow::anyhow!(
                "ebook join failed: {e}"
            )))),
        }
    }

    /// Every document of the kb whose file lies inside its source folder, and
    /// the target, should the snapshot not have it.
    fn docs(&self) -> Vec<Doc> {
        let mut docs: Vec<Doc> = self
            .rows
            .iter()
            .filter(|row| boundary::confine_source(&self.root, &row.doc).is_ok())
            .map(|row| doc_rel_path(&row.doc.path, &self.root))
            .filter(|rel| !rel.is_empty())
            .map(|rel| self.doc(rel))
            .collect();
        if let Target::File(target) = &self.target {
            if !docs.iter().any(|doc| doc.rel == *target) {
                docs.push(self.doc(target.clone()));
            }
        }
        docs
    }

    fn doc(&self, rel: String) -> Doc {
        Doc {
            markdown: self.ext_map.is_markdown(std::path::Path::new(&rel)),
            rel,
        }
    }
}

/// What `target` names: a document by its id or its path, then a folder, then
/// a document by a file name that only one has. A slash at the end leaves only
/// the folder; `/` alone is the whole kb.
async fn resolve(ctx: &KbContext, rows: &[DocRow], target: &str) -> kb_core::Result<Target> {
    let target = target.trim();
    if target.is_empty() {
        return Err(Error::BadRequest(
            "target must name a document or a folder; `/` is the whole kb".into(),
        ));
    }
    let only_folder = target.ends_with('/');
    let unknown = || {
        let what = if only_folder {
            "folder"
        } else {
            "document or folder"
        };
        Error::NotFound(format!("no {what} {target:?} in {}", ctx.kb_name))
    };
    if !only_folder {
        if let Some(row) = lookup::exact(ctx, target).await? {
            return document(ctx, &row);
        }
    }
    let path = boundary::normalize(std::path::Path::new(target.trim_start_matches('/')))
        .ok_or_else(unknown)?
        .to_string_lossy()
        .into_owned();
    if is_folder(ctx, rows, &path).await {
        return Ok(Target::Folder(path));
    }
    if only_folder {
        return Err(unknown());
    }
    let named = ctx.storage.list_docs_by_path_suffix(path).await?;
    match named.as_slice() {
        [] => Err(unknown()),
        [row] => document(ctx, row),
        many => {
            let shown: Vec<String> = many
                .iter()
                .take(CANDIDATES_SHOWN)
                .map(|row| doc_rel_path(&row.path, &ctx.source_path))
                .collect();
            let more = if many.len() > shown.len() {
                ", …"
            } else {
                ""
            };
            Err(Error::BadRequest(format!(
                "{} documents are called {target:?}; give the path of one: {}{more}",
                many.len(),
                shown.join(", "),
            )))
        }
    }
}

/// `row` as a target, unless its file lies outside the corpus folder.
fn document(ctx: &KbContext, row: &DocSummary) -> kb_core::Result<Target> {
    boundary::confine_source(&ctx.source_path, row)?;
    Ok(Target::File(doc_rel_path(&row.path, &ctx.source_path)))
}

/// A folder is known by the documents under it, or by its `ebook.toml`.
async fn is_folder(ctx: &KbContext, rows: &[DocRow], path: &str) -> bool {
    if rows.iter().any(|row| folder_matches(&row.folder, path)) {
        return true;
    }
    let manifest = ctx.source_path.join(path).join("ebook.toml");
    boundary::confine(&ctx.source_path, &manifest.to_string_lossy())
        .await
        .is_ok()
}

fn failure(e: &kb_ebook::Error) -> Response<Body> {
    use kb_ebook::Error as Book;
    let e = match e {
        Book::TooLarge(why) => return download::too_large(why.clone()),
        Book::Refused(why) | Book::Manifest(why) => Error::BadRequest(why.clone()),
        // Removed after it was indexed.
        Book::Read { source, .. } if source.kind() == std::io::ErrorKind::NotFound => {
            Error::NotFound(e.to_string())
        }
        Book::Read { .. } | Book::Write(_) => Error::Internal(anyhow::anyhow!("{e}")),
    };
    error_to_problem_json(&e)
}

/// The Folio of `[ebook]`, ready for one send.
struct Folio {
    url: String,
    /// `Bearer <token>`, marked sensitive: its `Debug` output hides it.
    authorization: HeaderValue,
}

/// What Folio answers when it took the book.
#[derive(Deserialize)]
struct Taken {
    status: SentStatus,
    book: TakenBook,
    kindle: Option<EbookKindle>,
}

#[derive(Deserialize)]
struct TakenBook {
    title: String,
    url: String,
}

/// What Folio answers when it did not.
#[derive(Deserialize)]
struct NotTaken {
    error: String,
}

impl Folio {
    /// Reads the token now, so that a new one needs no restart.
    async fn configured(state: &KbHandles) -> kb_core::Result<Self> {
        let folio = {
            let config = state.config.read().await;
            let folio = config.ebook.as_ref().and_then(|e| e.folio());
            folio.map(|(url, token_file)| (url.to_string(), token_file))
        };
        let Some((url, token_file)) = folio else {
            return Err(Error::Conflict(
                "no Folio is configured; set `folio_url` and `folio_token_file` under [ebook] \
                 in kb.toml"
                    .into(),
            ));
        };
        let text = tokio::fs::read_to_string(&token_file).await.map_err(|e| {
            Error::Conflict(format!("[ebook] `folio_token_file` cannot be read: {e}"))
        })?;
        let token = text.lines().next().unwrap_or_default().trim();
        match HeaderValue::from_str(&format!("Bearer {token}")) {
            Ok(mut authorization) if !token.is_empty() => {
                authorization.set_sensitive(true);
                Ok(Self { url, authorization })
            }
            _ => Err(Error::Conflict(
                "the first line of [ebook] `folio_token_file` is not a token".into(),
            )),
        }
    }

    /// The same book goes to the same address, so a second send replaces the
    /// first. A redirect is an error: following it would hand the token to
    /// another address.
    async fn send(self, book: Ebook, kindle: bool) -> Result<EbookSent, Response<Body>> {
        let client = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(SEND_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| error_to_problem_json(&Error::Internal(e.into())))?;
        let key = book.plan.identifier.trim_start_matches("urn:uuid:");
        let mut query = Vec::new();
        if let Some(category) = &book.plan.category {
            query.push(("category", category.as_str()));
        }
        if kindle {
            query.push(("kindle", "1"));
        }
        let answer = client
            .put(format!("{}/api/v1/library/{key}", self.url))
            .query(&query)
            .header(header::AUTHORIZATION, self.authorization)
            .header(header::CONTENT_TYPE, "application/epub+zip")
            .body(book.bytes)
            .send()
            .await
            .map_err(unreachable)?;
        let status = answer.status();
        let body = answer.bytes().await.map_err(unreachable)?;
        if status.is_success() {
            if let Ok(taken) = serde_json::from_slice::<Taken>(&body) {
                return Ok(EbookSent {
                    status: taken.status,
                    title: taken.book.title,
                    url: taken.book.url,
                    kindle: taken.kindle,
                });
            }
        } else if let Ok(refusal) = serde_json::from_slice::<NotTaken>(&body) {
            return Err(folio_failed(format!(
                "Folio refused the book: {} (HTTP {})",
                refusal.error,
                status.as_u16()
            )));
        }
        Err(folio_failed(format!(
            "Folio answered HTTP {}, but not as its import does; check [ebook] `folio_url`",
            status.as_u16()
        )))
    }
}

/// No answer from Folio, in the words of the innermost cause.
fn unreachable(e: reqwest::Error) -> Response<Body> {
    if e.is_timeout() && !e.is_connect() {
        return folio_failed("Folio did not answer in time; it may still take the book".into());
    }
    let e = e.without_url();
    let mut cause: &dyn std::error::Error = &e;
    while let Some(next) = cause.source() {
        cause = next;
    }
    folio_failed(format!("Folio cannot be reached: {cause}"))
}

/// 502 problem+json: `kb_core::Error` has no variant for Folio.
fn folio_failed(detail: String) -> Response<Body> {
    let body = serde_json::json!({
        "type": "urn:kb:errors:folio",
        "title": "Bad Gateway",
        "status": 502,
        "detail": detail,
    });
    let mut resp = (StatusCode::BAD_GATEWAY, Json(body)).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    resp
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
            let resp = failure(&e);
            assert_eq!(resp.status().as_u16(), status, "{e}");
            assert_eq!(
                resp.headers()[header::CONTENT_TYPE],
                "application/problem+json",
                "{e}"
            );
            let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let detail = body["detail"].as_str().unwrap();
            assert!(detail.contains(&e.to_string()), "{detail}");
        }
    }
}
