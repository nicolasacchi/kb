//! File store writer for the terminal Files feature.
//!
//! [`store_file`] puts one operator or agent file into the files corpus as
//! two siblings under `<YYYY>/<MM>/<termid>/`:
//!
//! - `<sha12>-<slug>.<ext>.kbblob`: the VERBATIM bytes. The extension map
//!   keys on the final extension only, and `kbblob` is not in it, so the
//!   indexer never picks the original up and the artifact server never
//!   treats it as one.
//! - `<sha12>-<slug>.html`: a stub artifact carrying the metadata
//!   (`kb-category` `upload`, tags, sha256, sniffed mime, size, term id,
//!   original name). It is the ONLY file in the pair the indexer reads.
//!
//! Text-like content up to [`INLINE_MAX_BYTES`] can be inlined into the
//! stub so it is searchable, HTML-escaped inside one `<pre>` (never a
//! markdown fence, never a raw `<`), only when the caller sets
//! `index_content`. A caller may pass a scrub hook that runs on the text
//! before escaping.
//!
//! [`store_document`] is the second door: a Markdown or HTML document a
//! session made is stored as ITSELF, not as a stub, so it reads and is searched
//! like any document. It sits at `kept/<session>/<slug>-<hash8>.<ext>`, one
//! place per session and original path ([`document_rel`]): keeping it again
//! replaces it, and the versions of that document show the change.
//!
//! This module is a pure library: it never indexes, serves or opens a
//! `.kbblob` itself, and it has no routes or runner dependency. Callers own
//! the policy (which kb, which quota, which scrub).

use crate::capture::capture_slug_checked;
use crate::fsx::write_atomic;
use crate::ids::ArtifactId;
use crate::parser::slugify_tag;
use std::path::{Path, PathBuf};

/// Largest content (bytes) that is inlined into a stub.
pub const INLINE_MAX_BYTES: usize = 64 * 1024;
/// Largest `.eml` (bytes) the header/body reader will parse.
pub const EML_PARSE_MAX_BYTES: usize = 8 * 1024 * 1024;
/// Default quota for the files corpus, in bytes (sum of every `.kbblob`).
pub const FILES_QUOTA_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Extension of the verbatim original.
pub const BLOB_EXT: &str = "kbblob";

const SLUG_MAX: usize = 48;
const NAME_DISPLAY_MAX: usize = 200;

#[derive(Debug, thiserror::Error)]
pub enum FileStoreError {
    #[error("bad terminal id")]
    BadTermId,
    #[error("not a document of a session")]
    BadDocument,
    #[error("timestamp {0} is out of range")]
    BadTime(i64),
    #[error("files quota exceeded: {used} bytes used, limit {limit}")]
    Quota { used: u64, limit: u64 },
    #[error("io: {0}")]
    Io(String),
}

impl From<crate::Error> for FileStoreError {
    fn from(e: crate::Error) -> Self {
        FileStoreError::Io(e.to_string())
    }
}

impl From<std::io::Error> for FileStoreError {
    fn from(e: std::io::Error) -> Self {
        FileStoreError::Io(e.to_string())
    }
}

/// Coarse kind of the stored bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Image,
    Pdf,
    Text,
    Binary,
}

impl FileKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FileKind::Image => "image",
            FileKind::Pdf => "pdf",
            FileKind::Text => "text",
            FileKind::Binary => "binary",
        }
    }
}

pub struct StoreInput<'a> {
    /// The files corpus source root (a writable mount).
    pub source_root: &'a Path,
    /// Terminal id, `^[a-z0-9]{1,32}$`.
    pub term_id: &'a str,
    /// The session verified to run in that terminal when the file was kept.
    /// Recorded in the stub only when [`valid_upload_session`] holds.
    pub session_id: Option<&'a str>,
    /// The name the file had on the sender's side. Untrusted.
    pub original_name: &'a str,
    pub bytes: &'a [u8],
    /// Extra caller tags (slugified; `upload` and `ext-<ext>` are always set).
    pub tags: &'a [String],
    /// Inline text-like content (up to [`INLINE_MAX_BYTES`]) into the stub.
    pub index_content: bool,
    /// Optional scrub run on the text BEFORE escaping. `None` = verbatim.
    pub scrub: Option<&'a dyn Fn(&str) -> String>,
    /// Injected clock (unix seconds, UTC) deciding the `YYYY/MM` directory.
    pub now_unix: i64,
    /// Corpus quota in bytes; see [`FILES_QUOTA_BYTES`].
    pub quota_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct StoredFile {
    pub id: ArtifactId,
    pub stub_rel: String,
    pub blob_rel: String,
    pub sha256: String,
    pub mime: String,
    pub kind: FileKind,
    pub size: u64,
    pub inlined: bool,
    /// `false` when both files already existed and nothing was rewritten.
    pub created: bool,
}

/// `^[a-z0-9]{1,32}$` (kb-core must not depend on the terminal crates).
pub fn valid_term_id(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// A session id a stub may record: 1 to 128 of `[A-Za-z0-9._-]`. The writer
/// and every reader of `kb-upload-session` use this one rule.
pub fn valid_upload_session(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Split an untrusted name into `(display, slug, ext)`. Path separators,
/// `..`, NUL/control characters and leading dots can never survive.
pub fn name_parts(original: &str) -> (String, String, String) {
    let base = original.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base.chars().filter(|c| !c.is_control()).collect();
    let display: String = cleaned.chars().take(NAME_DISPLAY_MAX).collect();
    let trimmed = cleaned.trim_start_matches('.');
    let (stem, ext) = match trimmed.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, e.to_ascii_lowercase()),
        _ => (trimmed, String::new()),
    };
    let ext_ok = !ext.is_empty()
        && ext.len() <= 8
        && ext
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    let ext = if ext_ok { ext } else { "bin".to_string() };
    let slug = capture_slug_checked(stem)
        .map(|s| {
            s.chars()
                .take(SLUG_MAX)
                .collect::<String>()
                .trim_matches('-')
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "file".to_string());
    (display, slug, ext)
}

/// Is the whole buffer valid UTF-8 without NUL?
fn text_like(bytes: &[u8]) -> bool {
    !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok()
}

/// Sniff `(kind, mime)`. Never errors.
pub fn sniff(bytes: &[u8], ext: &str) -> (FileKind, &'static str) {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return (FileKind::Image, "image/png");
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return (FileKind::Image, "image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return (FileKind::Image, "image/gif");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return (FileKind::Image, "image/webp");
    }
    if bytes.starts_with(b"%PDF-") {
        return (FileKind::Pdf, "application/pdf");
    }
    // Head check only: a large file's tail may be binary; inlining
    // re-checks the whole buffer.
    let head = &bytes[..bytes.len().min(8192)];
    let head_ok = !head.contains(&0)
        && match std::str::from_utf8(head) {
            Ok(_) => true,
            // A multibyte char cut by the head boundary is not invalid.
            Err(e) => e.error_len().is_none(),
        };
    if head_ok {
        let mime = match ext {
            "json" => "application/json",
            "csv" => "text/csv",
            "md" | "markdown" => "text/markdown",
            "html" | "htm" => "text/html",
            "eml" => "message/rfc822",
            _ => "text/plain",
        };
        return (FileKind::Text, mime);
    }
    (FileKind::Binary, "application/octet-stream")
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

fn keep_char(c: char) -> bool {
    c == '\n' || c == '\t' || !c.is_control()
}

/// Folder of the corpus that holds the documents of [`store_document`].
pub const DOCUMENTS_DIR: &str = "kept";

/// Where the document `rel_path` (below the folder of session `session_id`) is
/// kept, relative to the corpus. `None` for anything but Markdown and HTML, and
/// for a session id that could not be a folder name.
pub fn document_rel(session_id: &str, rel_path: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    if !valid_upload_session(session_id) || session_id.starts_with('.') {
        return None;
    }
    let (_, slug, ext) = name_parts(rel_path);
    let ext = match ext.as_str() {
        "md" | "markdown" => "md",
        "html" | "htm" => "html",
        _ => return None,
    };
    let hash = hex::encode(Sha256::digest(rel_path.as_bytes()));
    Some(format!(
        "{DOCUMENTS_DIR}/{session_id}/{slug}-{}.{ext}",
        &hash[..8]
    ))
}

/// The session whose document is kept at `rel`; `None` for every other file of
/// the corpus.
pub fn session_of_document(rel: &str) -> Option<&str> {
    let mut parts = rel.split('/');
    let (dir, session, file) = (parts.next()?, parts.next()?, parts.next()?);
    let ours = dir == DOCUMENTS_DIR
        && parts.next().is_none()
        && valid_upload_session(session)
        && file.contains('.');
    ours.then_some(session)
}

/// Store the bytes of a document at its [`document_rel`], over what was there,
/// and return that place. The bytes are stored as they are: the caller has
/// looked for secrets.
pub fn store_document(
    source_root: &Path,
    session_id: &str,
    rel_path: &str,
    bytes: &[u8],
    quota_bytes: u64,
) -> Result<String, FileStoreError> {
    let rel = document_rel(session_id, rel_path).ok_or(FileStoreError::BadDocument)?;
    let place = source_root.join(&rel);
    let before = std::fs::metadata(&place).map(|m| m.len()).unwrap_or(0);
    let used = blob_bytes_used(source_root).saturating_sub(before);
    if used.saturating_add(bytes.len() as u64) > quota_bytes {
        return Err(FileStoreError::Quota {
            used,
            limit: quota_bytes,
        });
    }
    write_atomic(&place, bytes)?;
    Ok(rel)
}

/// Sum of every `*.kbblob` under `root` and of every kept document (no symlink
/// follow).
fn blob_bytes_used(root: &Path) -> u64 {
    let mut total = 0u64;
    let documents = root.join(DOCUMENTS_DIR);
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for ent in rd.flatten() {
            let Ok(md) = std::fs::symlink_metadata(ent.path()) else {
                continue;
            };
            if md.is_dir() {
                stack.push(ent.path());
            } else if md.is_file()
                && (ent.path().extension().and_then(|e| e.to_str()) == Some(BLOB_EXT)
                    || dir.starts_with(&documents))
            {
                total += md.len();
            }
        }
    }
    total
}

#[allow(clippy::too_many_arguments)]
fn render_stub(
    display: &str,
    ext: &str,
    tags: &[String],
    sha256: &str,
    mime: &str,
    size: u64,
    term_id: &str,
    session_id: Option<&str>,
    blob_rel: &str,
    inline: Option<&str>,
) -> String {
    let shown = if display.is_empty() { "file" } else { display };
    let mut all_tags = vec!["upload".to_string(), format!("ext-{ext}")];
    for t in tags {
        let s = slugify_tag(t);
        if !s.is_empty() && !all_tags.contains(&s) {
            all_tags.push(s);
        }
    }
    let mut h = String::new();
    h.push_str("<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\n");
    h.push_str(&format!("<title>{}</title>\n", esc(shown)));
    h.push_str("<meta name=\"kb-category\" content=\"upload\">\n");
    h.push_str(&format!(
        "<meta name=\"kb-tags\" content=\"{}\">\n",
        esc(&all_tags.join(", "))
    ));
    h.push_str(&format!(
        "<meta name=\"kb-upload-sha256\" content=\"{}\">\n",
        esc(sha256)
    ));
    h.push_str(&format!(
        "<meta name=\"kb-upload-mime\" content=\"{}\">\n",
        esc(mime)
    ));
    h.push_str(&format!(
        "<meta name=\"kb-upload-size\" content=\"{size}\">\n"
    ));
    h.push_str(&format!(
        "<meta name=\"kb-upload-term\" content=\"{}\">\n",
        esc(term_id)
    ));
    // Not `kb-session`: that name would count the upload as a document the
    // session wrote.
    if let Some(s) = session_id.filter(|s| valid_upload_session(s)) {
        h.push_str(&format!(
            "<meta name=\"kb-upload-session\" content=\"{}\">\n",
            esc(s)
        ));
    }
    h.push_str(&format!(
        "<meta name=\"kb-upload-name\" content=\"{}\">\n",
        esc(shown)
    ));
    h.push_str("</head><body>\n");
    h.push_str(&format!("<h1 id=\"upload\">{}</h1>\n", esc(shown)));
    h.push_str("<dl id=\"meta\">\n");
    for (k, v) in [
        ("name", shown.to_string()),
        ("sha256", sha256.to_string()),
        ("mime", mime.to_string()),
        ("size", size.to_string()),
        ("terminal", term_id.to_string()),
        ("blob", blob_rel.to_string()),
    ] {
        h.push_str(&format!("<dt>{k}</dt><dd>{}</dd>\n", esc(&v)));
    }
    h.push_str("</dl>\n");
    if let Some(text) = inline {
        h.push_str(&format!("<pre id=\"content\">{}</pre>\n", esc(text)));
    }
    h.push_str("</body></html>\n");
    h
}

pub fn store_file(input: StoreInput<'_>) -> Result<StoredFile, FileStoreError> {
    if !valid_term_id(input.term_id) {
        return Err(FileStoreError::BadTermId);
    }
    let when = chrono::DateTime::from_timestamp(input.now_unix, 0)
        .ok_or(FileStoreError::BadTime(input.now_unix))?;
    let (display, slug, ext) = name_parts(input.original_name);

    use sha2::{Digest, Sha256};
    let sha256 = hex::encode(Sha256::digest(input.bytes));
    let sha12 = &sha256[..12];
    let dir_rel = format!("{}/{}", when.format("%Y/%m"), input.term_id);
    let stem = format!("{sha12}-{slug}");
    let blob_rel = format!("{dir_rel}/{stem}.{ext}.{BLOB_EXT}");
    let stub_rel = format!("{dir_rel}/{stem}.html");
    let blob_abs = input.source_root.join(&blob_rel);
    let stub_abs = input.source_root.join(&stub_rel);

    let size = input.bytes.len() as u64;
    let (kind, mime) = sniff(input.bytes, &ext);

    // An opted-in `.eml` inlines its decoded headers + first text/plain part;
    // anything unparseable falls through to the raw-text rule below.
    let eml_inline: Option<String> = if input.index_content
        && kind == FileKind::Text
        && ext == "eml"
        && input.bytes.len() <= EML_PARSE_MAX_BYTES
    {
        crate::eml_text::extract(input.bytes)
    } else {
        None
    };
    let inline_text: Option<String> = if let Some(raw) = eml_inline {
        let scrubbed = match input.scrub {
            Some(f) => f(&raw),
            None => raw,
        };
        Some(scrubbed.chars().filter(|c| keep_char(*c)).collect())
    } else if input.index_content
        && kind == FileKind::Text
        && input.bytes.len() <= INLINE_MAX_BYTES
        && text_like(input.bytes)
    {
        let raw = String::from_utf8_lossy(input.bytes).into_owned();
        let scrubbed = match input.scrub {
            Some(f) => f(&raw),
            None => raw,
        };
        Some(scrubbed.chars().filter(|c| keep_char(*c)).collect())
    } else {
        None
    };

    let blob_exists = blob_abs.is_file();
    let stub_exists = stub_abs.is_file();
    let created = !(blob_exists && stub_exists);
    // An existing stub that already carries inline text (an earlier index=1
    // keep) stays as is; one that lacks it is upgraded when text is requested.
    let existing_inlined = !created
        && std::fs::read_to_string(&stub_abs)
            .map(|t| t.contains("<pre id=\"content\">"))
            .unwrap_or(false);
    let upgrade = !created && inline_text.is_some() && !existing_inlined;

    if created || upgrade {
        if !blob_exists && created {
            let used = blob_bytes_used(input.source_root);
            if used.saturating_add(size) > input.quota_bytes {
                return Err(FileStoreError::Quota {
                    used,
                    limit: input.quota_bytes,
                });
            }
            write_atomic(&blob_abs, input.bytes)?;
        }
        let stub = render_stub(
            &display,
            &ext,
            input.tags,
            &sha256,
            mime,
            size,
            input.term_id,
            input.session_id,
            &blob_rel,
            inline_text.as_deref(),
        );
        write_atomic(&stub_abs, stub.as_bytes())?;
    }

    let rel = crate::paths::doc_rel_path(&stub_abs.to_string_lossy(), input.source_root);
    let rel = if rel.is_empty() {
        stub_rel.clone()
    } else {
        rel
    };
    Ok(StoredFile {
        id: ArtifactId::from_path(&rel),
        stub_rel,
        blob_rel,
        sha256,
        mime: mime.to_string(),
        kind,
        size,
        inlined: if created || upgrade {
            inline_text.is_some()
        } else {
            existing_inlined
        },
        created,
    })
}

/// The copy of one upload in the files corpus, relative to its root: the page
/// and the originals beside it (one, or one per ending the same bytes came with).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadCopy {
    pub stub_rel: String,
    pub blob_rels: Vec<String>,
}

impl UploadCopy {
    /// The id of the page.
    pub fn id(&self) -> ArtifactId {
        ArtifactId::from_path(&self.stub_rel)
    }

    /// Whether the copy is of the stored upload `stored_name` too: the same
    /// bytes sent under names that differ only in their ending share one page.
    pub fn is_of(&self, stored_name: &str) -> bool {
        let page = self.stub_rel.rsplit('/').next().unwrap_or("");
        page.strip_suffix(".html")
            .is_some_and(|stem| stem_is_of(stem, stored_name))
    }

    /// Delete it, the originals first: when one cannot go, the page still tells
    /// of what is left. A file that is not there is no failure.
    pub fn remove(&self, source_root: &Path) -> std::io::Result<()> {
        for rel in self.blob_rels.iter().chain([&self.stub_rel]) {
            match std::fs::remove_file(source_root.join(rel)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }
}

/// A stem this long in a stored name may have been cut by the runner, which
/// counts other characters than [`name_parts`] does.
const STORED_STEM_LONG: usize = 40;

/// Whether `stem` (`<sha12>-<slug>`, a page of [`store_file`]) was made from the
/// terminal's stored upload `stored_name` (`<sha12>-<name>.<ext>`, or
/// `<sha256>.<ext>`): the same bytes, and the slug of the name it was sent with
/// or of the stored name itself (a Keep of the stored file).
fn stem_is_of(stem: &str, stored_name: &str) -> bool {
    let (Some(sha12), Some(page_sha12)) = (stored_name.get(..12), stem.get(..12)) else {
        return false;
    };
    let Some(slug) = stem[12..].strip_prefix('-') else {
        return false;
    };
    if page_sha12 != sha12 || !sha12.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    if slug == name_parts(stored_name).1 {
        return true;
    }
    let Some(sent) = stored_name[12..].strip_prefix('-') else {
        return false;
    };
    let sent_slug = name_parts(sent).1;
    let sent_stem = sent.rsplit_once('.').map_or(sent, |(stem, _)| stem);
    slug == sent_slug || (sent_stem.len() >= STORED_STEM_LONG && slug.starts_with(&sent_slug))
}

/// The copies [`store_file`] made for terminal `term_id` of its stored upload
/// `stored_name`, over every month. Only that terminal's own folders are read:
/// the same bytes sent to another terminal have a copy of their own there. No
/// link is followed.
pub fn copies_of_upload(
    source_root: &Path,
    term_id: &str,
    stored_name: &str,
) -> std::io::Result<Vec<UploadCopy>> {
    let mut found: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    if !valid_term_id(term_id) {
        return Ok(Vec::new());
    }
    for year in numbered_dirs(source_root, 4)? {
        for month in numbered_dirs(&source_root.join(&year), 2)? {
            let dir_rel = format!("{year}/{month}/{term_id}");
            let dir = source_root.join(&dir_rel);
            if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
                continue;
            }
            for ent in std::fs::read_dir(&dir)? {
                let ent = ent?;
                let Ok(name) = ent.file_name().into_string() else {
                    continue;
                };
                if !ent.file_type()?.is_file() {
                    continue;
                }
                let blob = name
                    .strip_suffix(&format!(".{BLOB_EXT}"))
                    .and_then(|n| n.rsplit_once('.'))
                    .map(|(stem, _)| stem);
                let Some(stem) = blob.or_else(|| name.strip_suffix(".html")) else {
                    continue;
                };
                if !stem_is_of(stem, stored_name) {
                    continue;
                }
                let blobs = found.entry(format!("{dir_rel}/{stem}.html")).or_default();
                if blob.is_some() {
                    blobs.push(format!("{dir_rel}/{name}"));
                }
            }
        }
    }
    Ok(found
        .into_iter()
        .map(|(stub_rel, mut blob_rels)| {
            blob_rels.sort();
            UploadCopy {
                stub_rel,
                blob_rels,
            }
        })
        .collect())
}

/// The real directories of `dir` whose names are `digits` digits.
fn numbered_dirs(dir: &Path, digits: usize) -> std::io::Result<Vec<String>> {
    let mut out = Vec::new();
    for ent in std::fs::read_dir(dir)? {
        let ent = ent?;
        let Ok(name) = ent.file_name().into_string() else {
            continue;
        };
        if name.len() == digits
            && name.bytes().all(|b| b.is_ascii_digit())
            && ent.file_type()?.is_dir()
        {
            out.push(name);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extmap::ExtensionMap;

    // 2026-11-24T12:00:00Z
    const NOW: i64 = 1_795_521_600;
    const BIG: u64 = 1 << 30;

    fn put(
        root: &Path,
        name: &str,
        bytes: &[u8],
        index: bool,
    ) -> Result<StoredFile, FileStoreError> {
        store_file(StoreInput {
            source_root: root,
            term_id: "ab12",
            session_id: None,
            original_name: name,
            bytes,
            tags: &[],
            index_content: index,
            scrub: None,
            now_unix: NOW,
            quota_bytes: BIG,
        })
    }

    fn read(root: &Path, rel: &str) -> String {
        std::fs::read_to_string(root.join(rel)).unwrap()
    }

    fn all_files(root: &Path) -> Vec<PathBuf> {
        let mut out = vec![];
        let mut st = vec![root.to_path_buf()];
        while let Some(d) = st.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                if e.path().is_dir() {
                    st.push(e.path());
                } else {
                    out.push(e.path());
                }
            }
        }
        out
    }

    #[test]
    fn a_document_has_one_place_per_session_and_path() {
        let place = document_rel("s-1", "docs/My Plan.md").unwrap();
        assert!(place.starts_with("kept/s-1/my-plan-"), "{place}");
        assert!(place.ends_with(".md"), "{place}");
        assert_eq!(document_rel("s-1", "docs/My Plan.md").unwrap(), place);
        assert_ne!(document_rel("s-1", "old/My Plan.md").unwrap(), place);
        assert_ne!(document_rel("s-2", "docs/My Plan.md").unwrap(), place);
        assert!(document_rel("s-1", "r.HTM").unwrap().ends_with(".html"));
        for (session, path) in [
            ("..", "a.md"),
            ("a/b", "a.md"),
            ("", "a.md"),
            ("s-1", "a.rs"),
        ] {
            assert_eq!(document_rel(session, path), None, "{session} {path}");
        }
        assert_eq!(session_of_document(&place), Some("s-1"));
        for other in ["2026/11/ab12/x.html", "kept/x.md", "kept/a/b/c.md", "x.md"] {
            assert_eq!(session_of_document(other), None, "{other}");
        }
    }

    #[test]
    fn a_document_kept_again_replaces_the_first_and_counts_once() {
        let t = tempfile::tempdir().unwrap();
        let keep = |bytes: &[u8], quota| store_document(t.path(), "s-1", "plan.md", bytes, quota);
        let first = keep(b"# One\n", 10).unwrap();
        assert_eq!(read(t.path(), &first), "# One\n");
        // 6 of 10 bytes are the copy that is replaced.
        assert_eq!(keep(b"# Two!!\n", 10).unwrap(), first);
        assert_eq!(read(t.path(), &first), "# Two!!\n");
        assert_eq!(all_files(t.path()).len(), 1);
        assert!(matches!(
            store_document(t.path(), "s-1", "other.md", b"xyz", 10),
            Err(FileStoreError::Quota { used: 8, .. })
        ));
        // The originals of uploads and the documents share one limit.
        assert_eq!(blob_bytes_used(t.path()), 8);
    }

    #[test]
    fn layout_uses_injected_clock_and_sha12() {
        let t = tempfile::tempdir().unwrap();
        let r = put(t.path(), "Notes.TXT", b"hello", false).unwrap();
        let sha = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(b"hello"));
        assert_eq!(r.sha256, sha);
        assert_eq!(
            r.blob_rel,
            format!("2026/11/ab12/{}-notes.txt.kbblob", &sha[..12])
        );
        assert_eq!(
            r.stub_rel,
            format!("2026/11/ab12/{}-notes.html", &sha[..12])
        );
        assert_eq!(std::fs::read(t.path().join(&r.blob_rel)).unwrap(), b"hello");
        assert!(r.created);
        assert_eq!(r.size, 5);
    }

    #[test]
    fn name_policy_table() {
        let long = format!("{}.txt", "a".repeat(300));
        let slug48 = "a".repeat(48);
        let cases: Vec<(&str, &str, &str)> = vec![
            ("../../etc/passwd", "passwd", "bin"),
            ("..\\..\\win\\x.PNG", "x", "png"),
            (".bashrc", "bashrc", "bin"),
            ("", "file", "bin"),
            ("..", "file", "bin"),
            ("a\0b.txt", "ab", "txt"),
            ("Ünï cödé.json", "n-c-d", "json"),
            ("report.toolongext1", "report", "bin"),
            ("weird.t-x", "weird", "bin"),
            (&long, &slug48, "txt"),
        ];
        for (name, slug, ext) in cases {
            let (_, s, e) = name_parts(name);
            assert_eq!((s.as_str(), e.as_str()), (slug, ext), "name {name:?}");
            assert!(!s.contains(['/', '\\', '.']) && !s.starts_with('.'));
        }
        let t = tempfile::tempdir().unwrap();
        let r = put(t.path(), "../../etc/passwd", b"x", false).unwrap();
        assert!(r.blob_rel.starts_with("2026/11/ab12/"));
        assert!(!r.blob_rel.contains(".."));
        // Nothing escaped the root.
        for f in all_files(t.path()) {
            assert!(f.starts_with(t.path().join("2026/11/ab12")));
        }
    }

    #[test]
    fn bad_term_ids_write_nothing() {
        let t = tempfile::tempdir().unwrap();
        let long33 = "a".repeat(33);
        for id in ["../x", "A", long33.as_str(), "", "a-b", "a/b"] {
            let r = store_file(StoreInput {
                source_root: t.path(),
                term_id: id,
                session_id: None,
                original_name: "f.txt",
                bytes: b"x",
                tags: &[],
                index_content: false,
                scrub: None,
                now_unix: NOW,
                quota_bytes: BIG,
            });
            assert!(matches!(r, Err(FileStoreError::BadTermId)), "{id:?}");
        }
        assert!(all_files(t.path()).is_empty());
    }

    #[test]
    fn restore_is_idempotent_and_blob_precedes_stub() {
        let t = tempfile::tempdir().unwrap();
        let a = put(t.path(), "f.txt", b"same", true).unwrap();
        assert!(t.path().join(&a.blob_rel).is_file() && t.path().join(&a.stub_rel).is_file());
        let m1 = std::fs::metadata(t.path().join(&a.stub_rel))
            .unwrap()
            .modified()
            .unwrap();
        let b1 = std::fs::metadata(t.path().join(&a.blob_rel))
            .unwrap()
            .modified()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let b = put(t.path(), "f.txt", b"same", true).unwrap();
        assert!(!b.created);
        assert_eq!(a.id, b.id);
        assert_eq!(
            m1,
            std::fs::metadata(t.path().join(&a.stub_rel))
                .unwrap()
                .modified()
                .unwrap()
        );
        assert_eq!(
            b1,
            std::fs::metadata(t.path().join(&a.blob_rel))
                .unwrap()
                .modified()
                .unwrap()
        );
    }

    #[test]
    fn sniff_table() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n....", "png").1, "image/png");
        assert_eq!(sniff(b"\xff\xd8\xff\xe0", "jpg").1, "image/jpeg");
        assert_eq!(sniff(b"GIF89a..", "gif").1, "image/gif");
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 ", "webp").1, "image/webp");
        assert_eq!(
            sniff(b"%PDF-1.7", "pdf"),
            (FileKind::Pdf, "application/pdf")
        );
        assert_eq!(sniff(b"{}", "json").1, "application/json");
        assert_eq!(sniff(b"a,b", "csv").1, "text/csv");
        assert_eq!(sniff(b"hi", "xyz").1, "text/plain");
        assert_eq!(
            sniff(b"a\0b", "bin"),
            (FileKind::Binary, "application/octet-stream")
        );
        assert_eq!(sniff(&[0xff, 0xfe, 0xfd], "bin").0, FileKind::Binary);
        assert_eq!(sniff(b"", "txt").0, FileKind::Text);
    }

    #[test]
    fn hostile_content_cannot_break_out_of_the_stub() {
        let hostile = "```\n</pre><script>alert(1)</script>\n<template id=\"kb-prompt\">x</template>\n---\ntitle: pwned\n---\n&amp; ``` ````\nneedle-token-42\n";
        let t = tempfile::tempdir().unwrap();
        let r = put(t.path(), "evil.md", hostile.as_bytes(), true).unwrap();
        assert!(r.inlined);
        let stub = read(t.path(), &r.stub_rel);
        assert_eq!(stub.matches("<pre").count(), 1, "{stub}");
        assert!(stub.contains("&lt;/pre&gt;"));
        assert!(!stub.contains("<script"));
        assert!(!stub.contains("<template"));
        assert!(stub.contains("&amp;amp;"));
        let f = crate::parser::extract(&stub);
        assert_eq!(f.prompt, None);
        assert_eq!(f.kb_category.as_deref(), Some("upload"));
        assert!(!f.has_script);
        assert!(
            f.code.contains("needle-token-42")
                && f.code.contains("</pre><script>alert(1)</script>"),
            "hostile text must be plain text: {:?}",
            f.code
        );
        assert_eq!(
            std::fs::read(t.path().join(&r.blob_rel)).unwrap(),
            hostile.as_bytes()
        );
    }

    #[test]
    fn hostile_name_and_tags_are_escaped() {
        let t = tempfile::tempdir().unwrap();
        let tags = vec!["<b>x\"y".to_string()];
        let r = store_file(StoreInput {
            source_root: t.path(),
            term_id: "t1",
            session_id: None,
            original_name: "\"><script>x</script>.txt",
            bytes: b"hi",
            tags: &tags,
            index_content: false,
            scrub: None,
            now_unix: NOW,
            quota_bytes: BIG,
        })
        .unwrap();
        let stub = read(t.path(), &r.stub_rel);
        assert!(!stub.contains("<script"));
        let f = crate::parser::extract(&stub);
        assert_eq!(f.kb_category.as_deref(), Some("upload"));
        assert!(f.tags.contains(&"upload".to_string()));
        assert!(f.tags.contains(&"ext-txt".to_string()));
        assert!(f.tags.contains(&"b-x-y".to_string()), "{:?}", f.tags);
    }

    #[test]
    fn kbblob_is_not_indexable() {
        let m = ExtensionMap::default();
        assert!(!m.is_indexable(Path::new("a/x.json.kbblob")));
        assert!(!m.is_indexable(Path::new("a/x.html.kbblob")));
        assert!(!m.is_indexable(Path::new("a/x.md.kbblob")));
        assert!(m.is_indexable(Path::new("a/x.html")));
    }

    #[test]
    fn inlining_rules() {
        let t = tempfile::tempdir().unwrap();
        let off = put(t.path(), "a.txt", b"findme", false).unwrap();
        assert!(!off.inlined);
        assert!(!read(t.path(), &off.stub_rel).contains("<pre"));

        let exact = vec![b'a'; INLINE_MAX_BYTES];
        assert!(put(t.path(), "b.txt", &exact, true).unwrap().inlined);
        let over = vec![b'a'; INLINE_MAX_BYTES + 1];
        let o = put(t.path(), "c.txt", &over, true).unwrap();
        assert!(!o.inlined);
        assert!(!read(t.path(), &o.stub_rel).contains("<pre"));

        let nul = put(t.path(), "d.txt", b"ab\0cd", true).unwrap();
        assert!(!nul.inlined);
        let bin = put(t.path(), "e.bin", &[0xff, 0xfe, 0x00, 0x01], true).unwrap();
        assert!(!bin.inlined);
        // Binary tail past the sniffed head is still refused.
        let mut tail = vec![b'a'; 9000];
        tail.push(0xff);
        assert!(!put(t.path(), "f.txt", &tail, true).unwrap().inlined);

        let ctl = put(t.path(), "g.txt", b"a\x07b\x1b[0m\tc\nd", true).unwrap();
        let stub = read(t.path(), &ctl.stub_rel);
        assert!(
            stub.contains("<pre id=\"content\">ab[0m\tc\nd</pre>"),
            "{stub}"
        );
    }

    #[test]
    fn scrub_hook_runs_once_before_escaping() {
        let t = tempfile::tempdir().unwrap();
        let calls = std::cell::Cell::new(0);
        let scrub = |s: &str| {
            calls.set(calls.get() + 1);
            s.replace("SECRET", "<redacted>")
        };
        let r = store_file(StoreInput {
            source_root: t.path(),
            term_id: "t1",
            session_id: None,
            original_name: "k.txt",
            bytes: b"token SECRET here",
            tags: &[],
            index_content: true,
            scrub: Some(&scrub),
            now_unix: NOW,
            quota_bytes: BIG,
        })
        .unwrap();
        assert_eq!(calls.get(), 1);
        let stub = read(t.path(), &r.stub_rel);
        assert!(stub.contains("token &lt;redacted&gt; here"));
        assert!(!stub.contains("SECRET"));
        // The blob stays verbatim; scrubbing only shapes the stub.
        assert_eq!(
            std::fs::read(t.path().join(&r.blob_rel)).unwrap(),
            b"token SECRET here"
        );

        let none = put(t.path(), "k2.txt", b"token SECRET here", true).unwrap();
        assert!(read(t.path(), &none.stub_rel).contains("token SECRET here"));
    }

    #[test]
    fn quota_refuses_without_writing_and_allows_restore() {
        let t = tempfile::tempdir().unwrap();
        let mk = |root: &Path, name: &str, b: &[u8], q: u64| {
            store_file(StoreInput {
                source_root: root,
                term_id: "t1",
                session_id: None,
                original_name: name,
                bytes: b,
                tags: &[],
                index_content: false,
                scrub: None,
                now_unix: NOW,
                quota_bytes: q,
            })
        };
        let e = mk(t.path(), "a.bin", b"0123456789", 5).unwrap_err();
        assert!(matches!(e, FileStoreError::Quota { used: 0, limit: 5 }));
        assert!(all_files(t.path()).is_empty());

        mk(t.path(), "a.bin", b"0123456789", 10).unwrap();
        let e = mk(t.path(), "b.bin", b"x", 10).unwrap_err();
        assert!(matches!(
            e,
            FileStoreError::Quota {
                used: 10,
                limit: 10
            }
        ));
        let n = all_files(t.path()).len();
        assert_eq!(n, 2);
        // Re-storing the same blob does not count twice.
        let again = mk(t.path(), "a.bin", b"0123456789", 10).unwrap();
        assert!(!again.created);
    }

    #[test]
    fn index_requested_after_a_metadata_only_keep_upgrades_the_stub() {
        let t = tempfile::tempdir().unwrap();
        let a = put(t.path(), "a.txt", b"hello needle", false).unwrap();
        assert!(a.created && !a.inlined);
        assert!(!read(t.path(), &a.stub_rel).contains("id=\"content\""));
        let b = put(t.path(), "a.txt", b"hello needle", true).unwrap();
        assert!(!b.created && b.inlined);
        assert_eq!(a.id, b.id);
        assert!(read(t.path(), &b.stub_rel).contains("<pre id=\"content\">hello needle"));
        // index=0 over an inlined stub leaves the text, and says so.
        let c = put(t.path(), "a.txt", b"hello needle", false).unwrap();
        assert!(!c.created && c.inlined);
        assert!(read(t.path(), &c.stub_rel).contains("hello needle"));
    }

    const EML: &[u8] = b"From: a@example.com\nSubject: =?UTF-8?B?Y2Fmw6k=?=\nContent-Transfer-Encoding: quoted-printable\n\nzebra caf=C3=A9 body\n";

    #[test]
    fn eml_indexed_inlines_decoded_headers_and_body() {
        let t = tempfile::tempdir().unwrap();
        let r = put(t.path(), "m.eml", EML, true).unwrap();
        let stub = read(t.path(), &r.stub_rel);
        assert!(r.inlined);
        assert!(stub.contains("Subject: café"), "{stub}");
        assert!(stub.contains("zebra café body"), "{stub}");
        assert_eq!(stub.matches("<pre").count(), 1);
        assert_eq!(std::fs::read(t.path().join(&r.blob_rel)).unwrap(), EML);
    }

    #[test]
    fn eml_not_indexed_has_no_pre_and_txt_is_untouched() {
        let t = tempfile::tempdir().unwrap();
        let r = put(t.path(), "m.eml", EML, false).unwrap();
        assert!(!read(t.path(), &r.stub_rel).contains("<pre"));
        let r = put(t.path(), "m.txt", EML, true).unwrap();
        let stub = read(t.path(), &r.stub_rel);
        assert!(stub.contains("=C3=A9"), "{stub}");
        assert!(!stub.contains("Subject: café"));
    }

    #[test]
    fn eml_hostile_markup_stays_escaped() {
        let t = tempfile::tempdir().unwrap();
        let m = b"From: </pre><script>x</script>\nSubject: s\n\n</pre><script>y</script>\n";
        let r = put(t.path(), "h.eml", m, true).unwrap();
        let stub = read(t.path(), &r.stub_rel);
        assert_eq!(stub.matches("<pre").count(), 1, "{stub}");
        assert!(!stub.contains("<script"), "{stub}");
        assert!(stub.contains("&lt;script&gt;y"));
    }

    #[test]
    fn eml_malformed_falls_back_to_raw_inline() {
        let t = tempfile::tempdir().unwrap();
        let r = put(t.path(), "p.eml", b"plain prose, not a mail\n", true).unwrap();
        assert!(r.inlined);
        assert!(read(t.path(), &r.stub_rel).contains("plain prose, not a mail"));
    }

    #[test]
    fn eml_known_header_undecodable_part_falls_back_to_raw() {
        let t = tempfile::tempdir().unwrap();
        let m = b"From: a@example.com\nContent-Transfer-Encoding: base64\n\n!!!\n";
        let r = put(t.path(), "bad.eml", m, true).unwrap();
        assert!(r.inlined);
        let stub = read(t.path(), &r.stub_rel);
        assert!(stub.contains("Content-Transfer-Encoding: base64"), "{stub}");
        let m = b"From: a@example.com\nContent-Type: multipart/mixed\n\n--B\n\nx\n";
        let r = put(t.path(), "nob.eml", m, true).unwrap();
        assert!(r.inlined);
    }

    #[test]
    fn eml_over_parse_cap_is_not_parsed() {
        let t = tempfile::tempdir().unwrap();
        let mut m = b"From: a@example.com\n\n".to_vec();
        m.resize(EML_PARSE_MAX_BYTES + 1, b'x');
        let r = put(t.path(), "huge.eml", &m, true).unwrap();
        // Raw inline is capped at INLINE_MAX_BYTES, so a parsed extract would
        // have inlined; the size gate leaves it a metadata-only stub.
        assert!(!r.inlined);
    }

    #[test]
    fn eml_large_with_attachment_inlines_text_and_keeps_blob() {
        let t = tempfile::tempdir().unwrap();
        let mut m = String::from("From: a@example.com\nSubject: big\nContent-Type: multipart/mixed; boundary=B\n\n--B\nContent-Type: text/plain\n\nneedleword here\n--B\nContent-Type: application/pdf\nContent-Transfer-Encoding: base64\nContent-Disposition: attachment\n\n");
        for _ in 0..3000 {
            m.push_str("QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVphYmNkZWZnaGlqa2xtbm9w\n");
        }
        m.push_str("--B--\n");
        assert!(m.len() > 150_000);
        let r = put(t.path(), "big.eml", m.as_bytes(), true).unwrap();
        let stub = read(t.path(), &r.stub_rel);
        assert!(r.inlined);
        assert!(stub.contains("needleword here"));
        assert!(!stub.contains("QUJDREVG"));
        assert_eq!(
            std::fs::read(t.path().join(&r.blob_rel)).unwrap(),
            m.as_bytes()
        );
    }

    #[test]
    fn eml_scrub_sees_extracted_text_once() {
        let t = tempfile::tempdir().unwrap();
        let seen = std::cell::RefCell::new(Vec::<String>::new());
        let scrub = |s: &str| {
            seen.borrow_mut().push(s.to_string());
            s.to_string()
        };
        store_file(StoreInput {
            source_root: t.path(),
            term_id: "t1",
            session_id: None,
            original_name: "k.eml",
            bytes: EML,
            tags: &[],
            index_content: true,
            scrub: Some(&scrub),
            now_unix: NOW,
            quota_bytes: BIG,
        })
        .unwrap();
        let seen = seen.borrow();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].starts_with("From: a@example.com\n"));
        assert!(seen[0].contains("zebra café body"));
    }

    fn put_as(root: &Path, session: Option<&str>) -> StoredFile {
        store_file(StoreInput {
            source_root: root,
            term_id: "ab12",
            session_id: session,
            original_name: "a.txt",
            bytes: b"same bytes",
            tags: &[],
            index_content: false,
            scrub: None,
            now_unix: NOW,
            quota_bytes: BIG,
        })
        .unwrap()
    }

    #[test]
    fn a_session_is_one_meta_after_the_terminal_and_changes_nothing_else() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let plain = put_as(a.path(), None);
        let with = put_as(b.path(), Some("0a1b2c3d-4e.F_9"));
        assert_eq!(plain.id, with.id);
        assert_eq!(plain.stub_rel, with.stub_rel);
        assert_eq!(plain.blob_rel, with.blob_rel);
        let old = read(a.path(), &plain.stub_rel);
        let new = read(b.path(), &with.stub_rel);
        let meta = "<meta name=\"kb-upload-session\" content=\"0a1b2c3d-4e.F_9\">\n";
        assert_eq!(new.matches("kb-upload-session").count(), 1, "{new}");
        assert!(
            new.contains(&format!(
                "<meta name=\"kb-upload-term\" content=\"ab12\">\n{meta}"
            )),
            "{new}"
        );
        // Without that one line it is the page of before, and the session is
        // not in the visible list.
        assert_eq!(new.replace(meta, ""), old);
        assert!(!new.contains("\"kb-session\""));
    }

    #[test]
    fn an_invalid_session_leaves_the_page_as_without_one() {
        let base = tempfile::tempdir().unwrap();
        let plain = put_as(base.path(), None);
        let old = read(base.path(), &plain.stub_rel);
        let long = "a".repeat(129);
        for bad in ["", "a b", "a\"b", "a<b", "a/b", "caff\u{e8}", long.as_str()] {
            assert!(!valid_upload_session(bad), "{bad:?}");
            let t = tempfile::tempdir().unwrap();
            let r = put_as(t.path(), Some(bad));
            assert_eq!(read(t.path(), &r.stub_rel), old, "{bad:?}");
        }
        assert!(valid_upload_session(&"a".repeat(128)));
    }

    #[test]
    fn keeping_the_same_file_from_another_session_keeps_the_first() {
        let t = tempfile::tempdir().unwrap();
        let a = put_as(t.path(), Some("first-session"));
        let page = read(t.path(), &a.stub_rel);
        for again in [Some("second-session"), None] {
            let b = put_as(t.path(), again);
            assert!(!b.created);
            assert_eq!(read(t.path(), &b.stub_rel), page);
        }
        assert!(page.contains("content=\"first-session\""), "{page}");
    }

    #[test]
    fn a_page_written_again_takes_the_session_of_that_call() {
        let t = tempfile::tempdir().unwrap();
        let a = put_as(t.path(), Some("first-session"));
        // The original was lost and is kept again: the page is written anew.
        std::fs::remove_file(t.path().join(&a.blob_rel)).unwrap();
        let b = put_as(t.path(), Some("second-session"));
        assert!(b.created);
        assert_eq!(a.id, b.id);
        let page = read(t.path(), &b.stub_rel);
        assert!(page.contains("content=\"second-session\""), "{page}");
        assert!(!page.contains("first-session"), "{page}");
    }

    /// The name the runner gives an upload of `bytes` sent as `slug`.
    fn stored_as(bytes: &[u8], slug: &str) -> String {
        use sha2::{Digest, Sha256};
        format!("{}-{slug}", &hex::encode(Sha256::digest(bytes))[..12])
    }

    #[test]
    fn the_copy_of_an_upload_is_found_by_its_bytes_and_name_and_removed_whole() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let copy = put(root, "My Notes_v2.MD", b"notes", true).unwrap();
        let other_name = put(root, "else.md", b"notes", false).unwrap();
        let other_bytes = put(root, "My Notes_v2.md", b"others", false).unwrap();
        let found = copies_of_upload(root, "ab12", &stored_as(b"notes", "my-notes_v2.md")).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].stub_rel, copy.stub_rel);
        assert_eq!(
            found[0].blob_rels.as_slice(),
            std::slice::from_ref(&copy.blob_rel)
        );
        assert_eq!(found[0].id().as_str(), copy.id.as_str());
        found[0].remove(root).unwrap();
        assert!(!root.join(&copy.stub_rel).exists() && !root.join(&copy.blob_rel).exists());
        for left in [&other_name, &other_bytes] {
            assert!(root.join(&left.stub_rel).exists() && root.join(&left.blob_rel).exists());
        }
        // Gone already: no failure, and nothing is found any more.
        found[0].remove(root).unwrap();
        let again = copies_of_upload(root, "ab12", &stored_as(b"notes", "my-notes_v2.md"));
        assert!(again.unwrap().is_empty());
    }

    #[test]
    fn the_copy_of_another_terminal_is_never_this_uploads() {
        let t = tempfile::tempdir().unwrap();
        let mine = put(t.path(), "a.md", b"same", false).unwrap();
        let store = |term_id: &str, now_unix: i64| {
            store_file(StoreInput {
                source_root: t.path(),
                term_id,
                session_id: None,
                original_name: "a.md",
                bytes: b"same",
                tags: &[],
                index_content: false,
                scrub: None,
                now_unix,
                quota_bytes: BIG,
            })
            .unwrap()
        };
        store("zz99", NOW);
        store("share", NOW);
        // The same upload in the month before is this terminal's too.
        let before = store("ab12", NOW - 40 * 86_400);
        let found = copies_of_upload(t.path(), "ab12", &stored_as(b"same", "a.md")).unwrap();
        let stubs: Vec<_> = found.iter().map(|c| c.stub_rel.clone()).collect();
        assert_eq!(stubs, [before.stub_rel, mine.stub_rel]);
        for bad in ["", "../x", "nobody"] {
            let found = copies_of_upload(t.path(), bad, &stored_as(b"same", "a.md")).unwrap();
            assert!(found.is_empty(), "{bad}");
        }
    }

    #[test]
    fn two_endings_of_the_same_bytes_share_a_copy_and_a_kept_upload_is_found() {
        let t = tempfile::tempdir().unwrap();
        put(t.path(), "a.md", b"same", false).unwrap();
        put(t.path(), "a.txt", b"same", false).unwrap();
        let md = stored_as(b"same", "a.md");
        let found = copies_of_upload(t.path(), "ab12", &md).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].blob_rels.len(), 2);
        assert!(found[0].is_of(&stored_as(b"same", "a.txt")));
        assert!(!found[0].is_of(&stored_as(b"same", "b.txt")));
        assert!(!found[0].is_of(&stored_as(b"diff", "a.txt")));

        // Kept from the upload folder, under the name it has there.
        let kept = put(t.path(), &md, b"same", false).unwrap();
        let found = copies_of_upload(t.path(), "ab12", &md).unwrap();
        assert!(found.iter().any(|c| c.stub_rel == kept.stub_rel));
        assert_eq!(found.len(), 2);

        // A picture stored under its whole hash.
        use sha2::{Digest, Sha256};
        let whole = format!("{}.png", hex::encode(Sha256::digest(b"pic")));
        let pic = put(t.path(), &whole, b"pic", false).unwrap();
        let found = copies_of_upload(t.path(), "ab12", &whole).unwrap();
        assert_eq!(found[0].stub_rel, pic.stub_rel);
    }

    #[test]
    fn a_long_name_the_runner_cut_is_still_found() {
        let t = tempfile::tempdir().unwrap();
        // The runner counts `_`, the store does not: its cut comes earlier.
        let name = format!("{}{}.md", "a_-".repeat(10), "b".repeat(40));
        let kept = put(t.path(), &name, b"long", false).unwrap();
        let cut = format!("{}{}.md", "a_-".repeat(10), "b".repeat(18));
        let found = copies_of_upload(t.path(), "ab12", &stored_as(b"long", &cut)).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].stub_rel, kept.stub_rel);
        // A short one is taken whole.
        let found = copies_of_upload(t.path(), "ab12", &stored_as(b"long", "a.md")).unwrap();
        assert!(found.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_corpus_is_not_followed_to_a_copy() {
        let (t, out) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let real = put(out.path(), "a.md", b"same", false).unwrap();
        std::fs::create_dir_all(t.path().join("2026/11")).unwrap();
        let dir = Path::new(&real.stub_rel).parent().unwrap();
        std::os::unix::fs::symlink(out.path().join(dir), t.path().join("2026/11/ab12")).unwrap();
        let found = copies_of_upload(t.path(), "ab12", &stored_as(b"same", "a.md")).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }
}
