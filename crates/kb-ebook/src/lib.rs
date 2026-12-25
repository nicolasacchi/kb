//! Documents in, EPUB out.
//!
//! [`plan`] says what the book of a document or a folder would be; [`build`]
//! makes it. Both read the same files the same way, so what a person sees
//! before sending is what is sent.
//!
//! - [`manifest`]: which documents, in which order, and what the book is
//!   called: the folder's `ebook.toml`, or `<name>.ebook.toml` beside a file.
//!   Without one, the documents directly in the folder in natural order.
//! - [`text`]: one document as clean XHTML sections. An allowlist writes the
//!   markup, so nothing a document carries (scripts, styles, forms, a
//!   generation prompt) can reach the book.
//! - [`pictures`], [`draw`], [`cover`]: raster images only, because Kindles
//!   show nothing else reliably. SVG is drawn here, with the fonts of this
//!   crate and never the machine's, and within the [`limits`].
//! - [`package`]: the EPUB 3 container.
//!
//! The same files give the same bytes: Folio knows a book it has by its
//! checksum, and a Kindle downloads again only what changed.

mod cover;
mod draw;
mod language;
mod limits;
mod manifest;
mod package;
mod pictures;
mod text;

use cover::Cover;
use kb_core::reader_html::redact_text;
use kb_core::scrub::OutboundCache;
use kb_core::strutil::floor_char_boundary;
use manifest::{Found, Style};
use package::{Package, Page};
use pictures::{Picture, Pictures};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use text::{Document, Link, ReadOptions};
use uuid::Uuid;

/// What a book is made from.
pub struct Input<'a> {
    /// The kb's name: with the target it is the book's identity.
    pub kb: &'a str,
    /// The kb's source folder. Nothing outside it is read.
    pub root: &'a Path,
    pub target: Target,
    /// The documents of the kb, in any order. A book holds no other: a file
    /// left out of the index is left out of the book too.
    pub docs: &'a [Doc],
    /// The kb's `[outbound]` rules. A book leaves kb, so they always apply;
    /// the generation prompt is dropped with or without them.
    pub rules: Option<&'a OutboundCache>,
    /// `[ebook] author`, for documents that name none.
    pub author: Option<&'a str>,
    /// `[ebook] language`, for a text whose language cannot be told.
    pub language: Option<&'a str>,
}

/// Paths are relative to the kb's source folder, with forward slashes and no
/// slash at either end; the folder `""` is the source folder itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    File(String),
    Folder(String),
}

/// One document of the kb.
#[derive(Debug, Clone)]
pub struct Doc {
    pub rel: String,
    pub markdown: bool,
}

/// What a book holds, for a person to look at before it is made.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "EbookPlan")
)]
pub struct Plan {
    /// `urn:uuid:` and a name that stays the same while the book's place in
    /// the kb (or the manifest's `id`) does.
    pub identifier: String,
    pub title: String,
    pub author: Option<String>,
    /// BCP 47.
    pub language: String,
    pub description: Option<String>,
    pub series: Option<String>,
    pub number: Option<f32>,
    /// Folio's shelf, as the manifest gives it (`fiction/sf`).
    pub category: Option<String>,
    pub cover: CoverSource,
    /// `<title> - <author>.epub`, safe as a file name anywhere.
    pub file_name: String,
    pub words: u32,
    pub chapters: Vec<PlanChapter>,
    /// The manifest that was read, relative to the source folder.
    pub manifest: Option<String>,
    /// Where a manifest for this target goes.
    pub manifest_path: String,
    /// Things a person should know: sub-folders left out, a picture that is
    /// missing. Plain sentences.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "EbookCoverSource")
)]
#[serde(rename_all = "snake_case")]
pub enum CoverSource {
    /// A picture of the corpus.
    File,
    /// Drawn from the title and the author.
    Drawn,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "EbookChapter")
)]
pub struct PlanChapter {
    pub title: String,
    /// The part it opens or stands in.
    pub part: Option<String>,
    /// Its document, relative to the source folder.
    pub path: String,
    pub words: u32,
}

/// A finished book.
#[derive(Debug)]
pub struct Ebook {
    pub plan: Plan,
    pub bytes: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The person asked for something that cannot be a book; the text says
    /// what to do about it.
    #[error("{0}")]
    Refused(String),
    /// The manifest cannot be read. The text names the file and the line.
    #[error("{0}")]
    Manifest(String),
    /// Too many documents, or too many bytes.
    #[error("{0}")]
    TooLarge(String),
    #[error("{path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("the ebook could not be written: {0}")]
    Write(String),
}

/// Documents one book may hold.
pub const MAX_DOCS: usize = 1000;
/// Bytes of text, and of pictures, one book may hold.
pub const MAX_TEXT_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_PICTURE_BYTES: usize = 128 * 1024 * 1024;

/// Notes shown one by one; a folder of broken pictures would fill the page.
const MAX_NOTES: usize = 20;
/// The longest opening that stands on the title page instead of on its own.
const EPIGRAPH_WORDS: u32 = 80;
/// Bytes of a file name. Every file system takes 255, a Kindle's tools less.
const MAX_FILE_NAME: usize = 150;

pub fn plan(input: &Input<'_>) -> Result<Plan, Error> {
    Ok(assemble(input, false)?.plan)
}

pub fn build(input: &Input<'_>) -> Result<Ebook, Error> {
    let book = assemble(input, true)?;
    let plan = book.plan;
    let cover = match book.cover {
        Some(cover) => cover,
        None => cover::drawn(&plan.title, plan.author.as_deref(), book.uuid.as_bytes())?,
    };
    let bytes = package::epub(&Package {
        identifier: &plan.identifier,
        title: &plan.title,
        author: plan.author.as_deref(),
        language: &plan.language,
        description: plan.description.as_deref(),
        year: book.found.manifest.year,
        series: plan.series.as_deref(),
        number: plan.number,
        modified: &timestamp(book.newest),
        prose: book.prose,
        cover: &cover,
        epigraph: book.epigraph.as_deref(),
        pages: &book.pages,
        pictures: &book.pictures,
    })?;
    Ok(Ebook { plan, bytes })
}

/// A manifest to start from: the metadata and the chapter list [`plan`]
/// found, written out as TOML for a person to edit.
pub fn starter(input: &Input<'_>) -> Result<String, Error> {
    let Assembled { plan, found, .. } = assemble(input, false)?;
    let manifest = &found.manifest;
    let mut out = format!(
        "# What the book is called and what it holds. This file goes to\n\
         # {}\n\
         # Every line can go: what is left out is decided from the text.\n\n",
        quote(&found.path)
    );
    let mut line = |key: &str, value: Option<String>, example: &str, hint: &str| {
        let _ = match value {
            Some(value) => writeln!(out, "{key} = {value}"),
            None => writeln!(out, "# {key} = {example}  # {hint}"),
        };
    };
    let text = |value: &Option<String>| value.as_deref().map(quote);
    line("title", Some(quote(&plan.title)), "", "");
    line(
        "author",
        text(&plan.author),
        "\"Serena Bianchi\"",
        "who wrote it",
    );
    line("language", Some(quote(&plan.language)), "", "");
    line(
        "description",
        text(&plan.description),
        "\"One or two sentences.\"",
        "shown with the book",
    );
    line(
        "year",
        manifest.year.map(|year| year.to_string()),
        "2026",
        "when it came out",
    );
    line(
        "series",
        text(&plan.series),
        "\"Due mondi\"",
        "the series it belongs to",
    );
    line(
        "number",
        plan.number.map(|number| number.to_string()),
        "1",
        "its place in the series",
    );
    line(
        "category",
        text(&plan.category),
        "\"fiction/sf\"",
        "the shelf in Folio",
    );
    line(
        "cover",
        manifest.cover.as_ref().map(|cover| quote(&cover.name)),
        "\"cover.svg\"",
        "png, jpg or svg, seen from this file; without it one is drawn",
    );
    line(
        "style",
        manifest.style.map(|style| {
            quote(match style {
                Style::Prose => "prose",
                Style::Document => "document",
            })
        }),
        "\"prose\"",
        "or \"document\"; without it the text decides",
    );
    line(
        "id",
        text(&manifest.id),
        "\"my-book\"",
        "keeps it the same book after a move or a new name",
    );
    line(
        "stop_before",
        list(&manifest.stop_before),
        "[\"author's note\"]",
        "a document ends before the first paragraph that starts like this",
    );
    if let Target::Folder(folder) = &input.target {
        line(
            "skip",
            list(&manifest.skip),
            "[\"*_old*\"]",
            "documents that stay out",
        );
        write_chapters(&mut out, folder, &found);
    }
    Ok(out)
}

/// The documents one by one, under their parts when there are some.
fn write_chapters(out: &mut String, folder: &str, found: &Found<'_>) {
    let chapters = |out: &mut String, docs: &[&Doc]| {
        out.push_str("chapters = [\n");
        for doc in docs {
            let name = manifest::inside(&doc.rel, folder).unwrap_or(&doc.rel);
            let _ = writeln!(out, "    {},", quote(name));
        }
        out.push_str("]\n");
    };
    if found.parts.is_empty() {
        out.push_str(
            "\n# In reading order. A pattern such as \"chapter_*\" stands for all it matches.\n",
        );
        chapters(out, &found.docs);
        out.push_str(
            "\n# Or in parts, instead of the list above:\n\
             # [[part]]\n\
             # title = \"Part one\"\n\
             # chapters = [\"chapter_0*\"]\n",
        );
        return;
    }
    let ends = found.parts.iter().skip(1).map(|part| part.first);
    for (part, end) in found.parts.iter().zip(ends.chain([found.docs.len()])) {
        let _ = write!(out, "\n[[part]]\ntitle = {}\n", quote(&part.title));
        chapters(out, &found.docs[part.first..end]);
    }
}

/// A TOML string on one line.
fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn list(values: &[String]) -> Option<String> {
    if values.is_empty() {
        return None;
    }
    let quoted: Vec<String> = values.iter().map(|value| quote(value)).collect();
    Some(format!("[{}]", quoted.join(", ")))
}

/// Everything [`plan`] shows and [`build`] writes, except a drawn cover.
struct Assembled<'a> {
    plan: Plan,
    found: Found<'a>,
    uuid: Uuid,
    /// The picture the manifest names.
    cover: Option<Cover>,
    epigraph: Option<String>,
    pages: Vec<Page>,
    pictures: Vec<Picture>,
    prose: bool,
    /// When the newest of the files changed, in Unix seconds.
    newest: u64,
}

fn assemble<'a>(input: &Input<'a>, draw: bool) -> Result<Assembled<'a>, Error> {
    let mut found = manifest::find(input)?;
    let cover = match &found.manifest.cover {
        Some(file) => Some(cover::from_file(&file.path, input.rules, draw)?),
        None => None,
    };
    let mut reader = Reader {
        input,
        split: matches!(input.target, Target::File(_)),
        stop_before: found
            .manifest
            .stop_before
            .iter()
            .map(|beginning| beginning.to_lowercase())
            .collect(),
        left: MAX_TEXT_BYTES,
        newest: found.modified,
    };
    let mut pictures = Pictures::new(input.root, input.rules, draw);
    let mut documents = Vec::with_capacity(found.docs.len());
    for doc in &found.docs {
        documents.push(reader.read(doc, &mut pictures)?);
    }
    let (pictures, picture_notes) = pictures.finish()?;

    let language = found
        .manifest
        .language
        .clone()
        .or_else(|| declared_language(&documents))
        .or_else(|| {
            let texts = documents.iter().flat_map(Document::texts);
            language::detect(texts).map(str::to_string)
        })
        .or_else(|| {
            let own = input.language.filter(|tag| language::is_tag(tag));
            own.map(str::to_string)
        })
        .unwrap_or_else(|| "en".to_string());
    let untitled = language::untitled(&language);
    let title =
        book_title(input, &found, &documents, &mut reader)?.unwrap_or_else(|| untitled.to_string());
    for document in &mut documents {
        document.call(untitled);
    }
    let author = found
        .manifest
        .author
        .clone()
        .or_else(|| common_author(&documents))
        .or_else(|| input.author.and_then(tidy));
    let description = found.manifest.description.clone().or_else(|| {
        let own = documents[0].description.as_deref();
        own.filter(|_| reader.split).and_then(tidy)
    });
    let prose = match found.manifest.style {
        Some(style) => style == Style::Prose,
        None => documents.iter().all(|document| document.prose),
    };

    let names = page_names(input, &found.docs, &documents);
    let bodies = render(&found.docs, &documents, &names);

    let mut notes = std::mem::take(&mut found.notes);
    for (doc, bodies) in found.docs.iter().zip(&bodies) {
        if !bodies.iter().any(|body| has_text(body)) {
            notes.push(format!("`{}` has no text.", doc.rel));
        }
    }
    notes.extend(picture_notes);
    if notes.len() > MAX_NOTES {
        let more = notes.len() - MAX_NOTES;
        notes.truncate(MAX_NOTES);
        notes.push(format!("And {more} more like these."));
    }

    let mut words = 0;
    let mut epigraph = None;
    let mut pages = Vec::new();
    let mut chapters = Vec::new();
    // The part the text is in and the level of the headings under it.
    let mut part: Option<(String, u8)> = None;
    let mut parts = found.parts.iter().enumerate().peekable();
    for (at, ((document, bodies), names)) in
        documents.into_iter().zip(bodies).zip(names).enumerate()
    {
        if let Some((n, opening)) = parts.next_if(|(_, part)| part.first == at) {
            pages.push(Page::Part {
                name: format!("part_{:02}", n + 1),
                title: opening.title.clone(),
            });
            part = Some((opening.title.clone(), 0));
        }
        for ((section, body), name) in document.sections.into_iter().zip(bodies).zip(names) {
            words += section.words;
            if name == package::TITLE_PAGE {
                epigraph = Some(body);
                continue;
            }
            let level = heading_level(&body);
            let opens = section.part.as_deref().and_then(tidy);
            if let Some(title) = &opens {
                part = Some((title.clone(), level.unwrap_or(0)));
            } else if let (Some((_, under)), Some(level)) = (&part, level) {
                // A chapter whose heading ranks as high as the part's own
                // stands beside the part: an epilogue, an appendix.
                if level < *under {
                    part = None;
                }
            }
            let chapter = section
                .title
                .as_deref()
                .and_then(tidy)
                .unwrap_or_else(|| title.clone());
            chapters.push(PlanChapter {
                title: chapter.clone(),
                part: part.as_ref().map(|(title, _)| title.clone()),
                path: found.docs[at].rel.clone(),
                words: section.words,
            });
            pages.push(Page::Chapter {
                name,
                title: chapter,
                opens,
                in_part: part.is_some(),
                headings: section.headings,
                body,
            });
        }
    }

    let uuid = identity(input, found.manifest.id.as_deref());
    let plan = Plan {
        identifier: format!("urn:uuid:{uuid}"),
        file_name: file_name(&title, author.as_deref()),
        title,
        author,
        language,
        description,
        series: found.manifest.series.clone(),
        number: found.manifest.number,
        category: found.manifest.category.clone(),
        cover: if cover.is_some() {
            CoverSource::File
        } else {
            CoverSource::Drawn
        },
        words,
        chapters,
        manifest: found.exists.then(|| found.path.clone()),
        manifest_path: found.path.clone(),
        notes,
    };
    Ok(Assembled {
        plan,
        uuid,
        cover,
        epigraph,
        pages,
        pictures,
        prose,
        newest: reader.newest,
        found,
    })
}

/// Reads documents, up to a number of bytes for the whole book.
struct Reader<'i, 'a> {
    input: &'i Input<'a>,
    split: bool,
    stop_before: Vec<String>,
    left: usize,
    newest: u64,
}

impl Reader<'_, '_> {
    fn read(&mut self, doc: &Doc, pictures: &mut Pictures<'_>) -> Result<Document, Error> {
        let file =
            read_inside(self.input.root, &doc.rel, self.left)?.ok_or_else(|| Error::Read {
                path: doc.rel.clone(),
                source: std::io::ErrorKind::NotFound.into(),
            })?;
        self.left = self.left.checked_sub(file.bytes.len()).ok_or_else(|| {
            Error::TooLarge(format!(
                "The book would hold more than {} MB of text.",
                MAX_TEXT_BYTES / (1024 * 1024)
            ))
        })?;
        self.newest = self.newest.max(file.modified);
        let source = String::from_utf8(file.bytes)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
        text::read(
            &source,
            &ReadOptions {
                rel: &doc.rel,
                markdown: doc.markdown,
                rules: self.input.rules,
                split: self.split,
                stop_before: &self.stop_before,
            },
            pictures,
        )
    }
}

struct SourceFile {
    bytes: Vec<u8>,
    /// Unix seconds.
    modified: u64,
}

/// Where a file of the source folder really is and when it changed. `None`
/// when it is not there; an error when it leads out of the folder.
fn find_inside(root: &Path, rel: &str) -> Result<Option<(PathBuf, u64)>, Error> {
    let failed = |source| Error::Read {
        path: rel.to_string(),
        source,
    };
    let path = kb_core::paths::resolve_in_root(root, &root.join(rel)).map_err(|e| match e {
        kb_core::Error::BadRequest(_) => {
            Error::Refused(format!("`{rel}` leads out of the kb's folder"))
        }
        e => failed(std::io::Error::other(e.to_string())),
    })?;
    let metadata = match std::fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(failed(e)),
    };
    if !metadata.is_file() {
        return Err(Error::Refused(format!("`{rel}` is not a file")));
    }
    let modified = metadata.modified().map_err(failed)?;
    let seconds = modified
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    Ok(Some((path, seconds)))
}

/// Reads a file of the source folder. Of a file larger than `limit` it gives
/// one byte more than that, so the caller sees it and says what was too large.
fn read_inside(root: &Path, rel: &str, limit: usize) -> Result<Option<SourceFile>, Error> {
    let Some((path, modified)) = find_inside(root, rel)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    std::fs::File::open(&path)
        .and_then(|file| file.take(limit as u64 + 1).read_to_end(&mut bytes))
        .map_err(|source| Error::Read {
            path: rel.to_string(),
            source,
        })?;
    Ok(Some(SourceFile { bytes, modified }))
}

/// One line of text without control characters; `None` when nothing is left.
fn tidy(text: &str) -> Option<String> {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// The name of a file or a folder as the outbound rules leave it, with spaces
/// between its words: a rule is written for words, and `project-falcon` are
/// two. `None` when nothing is left.
fn public_name(name: &str, rules: Option<&OutboundCache>) -> Option<String> {
    let words = redact_text(name, rules).replace(['-', '_'], " ");
    tidy(&redact_text(&words, rules))
}

/// `la-diga_vecchia` as a person would write it.
fn readable(name: &str, rules: Option<&OutboundCache>) -> Option<String> {
    let text = public_name(name, rules)?;
    let mut chars = text.chars();
    let first = chars.next()?;
    Some(first.to_uppercase().chain(chars).collect())
}

fn last_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// `None` when the rules leave nothing of any title there is.
fn book_title(
    input: &Input<'_>,
    found: &Found<'_>,
    documents: &[Document],
    reader: &mut Reader<'_, '_>,
) -> Result<Option<String>, Error> {
    if let Some(title) = &found.manifest.title {
        return Ok(Some(title.clone()));
    }
    let title = match (&input.target, found.index) {
        (Target::File(_), _) => documents[0].title.clone(),
        (Target::Folder(_), Some(index)) => index_title(input, index, found, documents, reader)?,
        (Target::Folder(_), None) => None,
    };
    Ok(title
        .as_deref()
        .and_then(tidy)
        .or_else(|| match &input.target {
            // A document without a title is called by its name already.
            Target::File(_) => None,
            Target::Folder(rel) if rel.is_empty() => tidy(&redact_text(input.kb, input.rules)),
            Target::Folder(rel) => readable(last_name(rel), input.rules),
        }))
}

/// The title of the folder's `index` or `README`, which may stand outside the
/// book. A document without a title is called by its file name, and "Index" is
/// no title for a book.
fn index_title(
    input: &Input<'_>,
    index: &Doc,
    found: &Found<'_>,
    documents: &[Document],
    reader: &mut Reader<'_, '_>,
) -> Result<Option<String>, Error> {
    let title = match found.docs.iter().position(|doc| doc.rel == index.rel) {
        Some(at) => documents[at].title.clone(),
        None => {
            let mut unused = Pictures::new(input.root, input.rules, false);
            reader.read(index, &mut unused)?.title
        }
    };
    let name = last_name(manifest::without_extension(&index.rel));
    let name = readable(name, input.rules).map(|name| name.to_lowercase());
    Ok(title.filter(|title| Some(title.to_lowercase()) != name))
}

/// The author every document names.
fn common_author(documents: &[Document]) -> Option<String> {
    let first = tidy(documents[0].author.as_deref()?)?;
    documents
        .iter()
        .all(|document| document.author.as_deref().and_then(tidy).as_ref() == Some(&first))
        .then_some(first)
}

/// The language more than half of the documents declare.
fn declared_language(documents: &[Document]) -> Option<String> {
    let tags: Vec<&str> = documents
        .iter()
        .filter_map(|document| document.language.as_deref().map(str::trim))
        .filter(|tag| language::is_tag(tag))
        .collect();
    let same = |tag: &str| tags.iter().filter(|t| t.eq_ignore_ascii_case(tag)).count();
    tags.iter()
        .find(|tag| same(tag) * 2 > documents.len())
        .map(|tag| tag.to_string())
}

/// The name in the kb is the identity, not the title: a book may be given a
/// new title and must replace the old one.
fn identity(input: &Input<'_>, id: Option<&str>) -> Uuid {
    let name = match (id, &input.target) {
        (Some(id), _) => format!("kb-ebook:{id}"),
        (None, Target::File(rel)) => {
            // With its extension: `faro.md` and `faro.html` are two books.
            format!("kb-ebook:{}/{rel}", input.kb)
        }
        // The slash keeps `faro/` apart from a document `faro`.
        (None, Target::Folder(rel)) => format!("kb-ebook:{}/{rel}/", input.kb),
    };
    Uuid::new_v5(&Uuid::NAMESPACE_URL, name.as_bytes())
}

/// A short opening without a title (a dedication, a motto) stands on the title
/// page.
fn opens_with_epigraph(document: &Document) -> bool {
    let first = &document.sections[0];
    document.sections.len() > 1
        && first.title.is_none()
        && first.part.is_none()
        && (1..=EPIGRAPH_WORDS).contains(&first.words)
}

/// The page of every section of every document. A folder's pages are named by
/// their files, so that a new chapter leaves the others where they were.
fn page_names(input: &Input<'_>, docs: &[&Doc], documents: &[Document]) -> Vec<Vec<String>> {
    let folder = match &input.target {
        Target::Folder(folder) => folder,
        Target::File(_) => {
            let epigraph = opens_with_epigraph(&documents[0]);
            let first = if epigraph { 0 } else { 1 };
            let names = (first..first + documents[0].sections.len()).map(|number| match number {
                0 => package::TITLE_PAGE.to_string(),
                number => format!("section-{number:02}"),
            });
            return vec![names.collect()];
        }
    };
    let mut used: HashSet<String> = package::RESERVED.map(str::to_string).into();
    docs.iter()
        .map(|doc| {
            let place = manifest::inside(&doc.rel, folder).unwrap_or(&doc.rel);
            let place = public_name(manifest::without_extension(place), input.rules);
            let (mut name, whole) = slug(&place.unwrap_or_default());
            if !whole || used.contains(&name) {
                let hash = Uuid::new_v5(&Uuid::NAMESPACE_URL, doc.rel.as_bytes());
                let _ = write!(name, "-{}", &hash.simple().to_string()[..12]);
            }
            used.insert(name.clone());
            vec![name]
        })
        .collect()
}

/// A page name that is an XML name too: small letters, digits and dashes, a
/// letter first. `false` when letters of the original are missing in it.
fn slug(text: &str) -> (String, bool) {
    const MAX: usize = 60;
    let mut out = String::with_capacity(text.len());
    let mut whole = true;
    for c in text.chars().flat_map(char::to_lowercase) {
        match c {
            'a'..='z' | '0'..='9' => out.push(c),
            // An accent written as a character of its own.
            '\u{300}'..='\u{36f}' => {}
            c => match without_accent(c) {
                Some(letters) => out.push_str(letters),
                None => {
                    whole &= !c.is_alphanumeric();
                    if !out.is_empty() && !out.ends_with('-') {
                        out.push('-');
                    }
                }
            },
        }
    }
    if out.len() > MAX {
        out.truncate(MAX);
        whole = false;
    }
    out.truncate(out.trim_end_matches('-').len());
    if out.is_empty() {
        return ("text".to_string(), false);
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert_str(0, "text-");
    }
    (out, whole)
}

fn without_accent(c: char) -> Option<&'static str> {
    Some(match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'ç' | 'ć' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => "e",
        'ğ' => "g",
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ı' => "i",
        'ł' => "l",
        'ñ' | 'ń' | 'ň' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => "o",
        'ř' => "r",
        'ś' | 'ş' | 'š' => "s",
        'ť' => "t",
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => "u",
        'ý' | 'ÿ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        'æ' => "ae",
        'œ' => "oe",
        'ß' => "ss",
        'þ' => "th",
        _ => return None,
    })
}

/// The XHTML of every section, its links turned into places of the book.
fn render(docs: &[&Doc], documents: &[Document], names: &[Vec<String>]) -> Vec<Vec<String>> {
    let by_path: HashMap<&str, usize> = docs
        .iter()
        .enumerate()
        .map(|(at, doc)| (doc.rel.as_str(), at))
        .collect();
    // Most links stay in their section, so that one is asked first.
    let place = |doc: usize, near: usize, id: &str| {
        let sections = &documents[doc].sections;
        let section = if sections[near].has_id(id) {
            near
        } else {
            sections.iter().position(|section| section.has_id(id))?
        };
        Some(format!("{}.xhtml#{id}", names[doc][section]))
    };
    let mut bodies = Vec::with_capacity(documents.len());
    for (at, document) in documents.iter().enumerate() {
        let sections = document.sections.iter().enumerate();
        bodies.push(
            sections
                .map(|(near, section)| {
                    section.xhtml(&|link| match link {
                        Link::Here(id) => place(at, near, id),
                        Link::There { path, id } => {
                            let there = *by_path.get(path.as_str())?;
                            id.as_deref()
                                .and_then(|id| place(there, 0, id))
                                .or_else(|| Some(format!("{}.xhtml", names[there][0])))
                        }
                    })
                })
                .collect(),
        );
    }
    bodies
}

/// The level of the first heading in a page.
fn heading_level(xhtml: &str) -> Option<u8> {
    xhtml.match_indices("<h").find_map(|(at, tag)| {
        let level = *xhtml.as_bytes().get(at + tag.len())?;
        (b'1'..=b'6').contains(&level).then(|| level - b'0')
    })
}

/// Is there any text besides the title?
fn has_text(xhtml: &str) -> bool {
    let after_title = xhtml.split_once("</h1>").map_or(xhtml, |(_, rest)| rest);
    after_title
        .split('<')
        .map(|piece| piece.split_once('>').map_or(piece, |(_, text)| text))
        .any(|text| !text.trim().is_empty())
}

/// `<title> - <author>.epub`, without what Windows, a Kindle or a shell gives
/// a meaning to.
fn file_name(title: &str, author: Option<&str>) -> String {
    const EXTENSION: &str = ".epub";
    let whole = match author {
        Some(author) => format!("{title} - {author}"),
        None => title.to_string(),
    };
    let safe: String = whole
        .chars()
        .map(|c| match c {
            '\'' => '\u{2019}',
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '$' | '`' | '!' | '&' | ';'
            | '#' | '%' | '(' | ')' | '[' | ']' | '{' | '}' | '~' | '^' | '=' => ' ',
            // Marks that turn the direction of text would hide the extension.
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' => ' ',
            c => c,
        })
        .collect();
    let safe = tidy(&safe).unwrap_or_default();
    // A dot in front hides a file, a dash in front is an option.
    let edge = |c: char| c == '.' || c == '-' || c == ' ';
    let safe = safe.trim_matches(edge);
    let cut = floor_char_boundary(safe, MAX_FILE_NAME - EXTENSION.len());
    let safe = safe[..cut].trim_end_matches(edge);
    let stem = if safe.is_empty() { "book" } else { safe };
    format!("{stem}{EXTENSION}")
}

/// EPUB's date: UTC, whole seconds.
fn timestamp(seconds: u64) -> String {
    // The end of the year 9999, the last one the format can write.
    const LAST: i64 = 253_402_300_799;
    let seconds = i64::try_from(seconds).map_or(LAST, |s| s.min(LAST));
    chrono::DateTime::from_timestamp(seconds, 0)
        .unwrap_or_default()
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}
