//! Documents in, EPUB out.
//!
//! [`plan`] says what the book of a document, a folder or a collection of
//! documents would be; [`build`] makes it. Both read the same files the same
//! way, so what a person sees before sending is what is sent. [`watched`] names
//! those files, to tell when to make it again.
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
mod sign;
mod text;

pub use manifest::Glob;
pub use sign::Sign;

use cover::Cover;
use kb_core::reader_html::redact_text;
use kb_core::scrub::OutboundCache;
use kb_core::strutil::floor_char_boundary;
use manifest::{Chosen, Found, Style};
use package::{Package, Page};
use pictures::{Picture, Pictures};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::Metadata;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};
use text::{Document, Link, ReadOptions};
use uuid::Uuid;

/// What a book is made from.
pub struct Input<'a> {
    /// The kbs the documents stand in, each once. A file or a folder is one of
    /// the first; a collection takes from all.
    pub sources: &'a [Source<'a>],
    /// The documents of these kbs, in any order. A book holds no other: a file
    /// left out of the index is left out of the book too.
    pub docs: &'a [Doc],
    pub target: Target,
    /// `[ebook] author`, for documents that name none.
    pub author: Option<&'a str>,
    /// `[ebook] language`, for a text whose language cannot be told.
    pub language: Option<&'a str>,
}

/// One kb.
#[derive(Clone, Copy)]
pub struct Source<'a> {
    /// Its name: with the target it is the book's identity.
    pub kb: &'a str,
    /// Its source folder. Nothing outside it is read.
    pub root: &'a Path,
    /// Its `[outbound]` rules. A book leaves kb, so they always apply to the
    /// documents of this kb; the generation prompt is dropped with or without
    /// them.
    pub rules: Option<&'a OutboundCache>,
}

/// Paths are relative to the kb's source folder, with forward slashes and no
/// slash at either end; the folder `""` is the source folder itself.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    File(String),
    Folder(String),
    Collection(Collection),
}

/// Documents and sections of documents, chosen one by one: a reading list, or
/// what is new. Its words (title, description, series, parts, notes) can speak
/// of any of the documents, so the rules of every kb it takes from hold for
/// them.
#[derive(Debug, Clone, PartialEq)]
pub struct Collection {
    pub title: String,
    pub description: Option<String>,
    /// What stays the same while the collection does, such as the id of a
    /// list with its kb. Never the title: that may change. It is never taken
    /// for the path of a document or the `id` of a manifest.
    pub identity: String,
    pub series: Option<String>,
    pub number: Option<f32>,
    /// In reading order.
    pub items: Vec<Item>,
}

/// One chapter of a collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Its position in [`Input::docs`].
    pub doc: usize,
    /// Only this section of it. One that is not found is named in the plan's
    /// notes and stays out; the whole document never takes its place.
    pub section: Option<Section>,
    /// The part it stands in. A new one opens where this changes.
    pub part: Option<String>,
    /// Stands under the title of the chapter, in italics. Every line is a
    /// paragraph.
    pub note: Option<String>,
}

/// A heading with all that belongs to it: up to the next heading of the same
/// or a higher level. Of an element that is no heading, what stands in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Section {
    /// The `id` or `data-kb-id` of an element, also the id the website gives
    /// a heading that has none.
    Id(String),
    /// The text of the headings that lead there: `Tuning > Virtual nodes`.
    Heading(String),
}

/// One document of a kb.
#[derive(Debug, Clone)]
pub struct Doc {
    /// The position of its kb in [`Input::sources`].
    pub source: usize,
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
    /// Where a manifest for this target goes. `None` for a collection, which
    /// has none.
    pub manifest_path: Option<String>,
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
    /// The kb of its document.
    pub kb: String,
    /// Its document, relative to the source folder of that kb.
    pub path: String,
    /// Its file in the book (`capitolo-1.xhtml`), different for every chapter.
    pub page: String,
    pub words: u32,
}

/// A finished book.
#[derive(Debug)]
pub struct Ebook {
    pub plan: Plan,
    pub bytes: Vec<u8>,
    /// SHA-256, in hex, of everything a reader would notice: text, pictures,
    /// cover, styles and metadata, without the date of the newest file. A book
    /// whose files were only touched has other bytes and the same digest. The
    /// shelf counts too, although the file does not name it.
    pub digest: String,
    /// The files its documents show as pictures, absolute, sorted, each once
    /// and [`MAX_PICTURE_FILES`] at most. [`watched`] cannot know them without
    /// reading the documents, so a caller keeps them. One that could not be
    /// drawn is here too, and so is the place of one that is missing: mending
    /// either changes the book. The cover is not: it is among the watched
    /// files.
    pub pictures: Vec<PathBuf>,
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
/// Picture files a finished book names.
pub const MAX_PICTURE_FILES: usize = 500;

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
    let (bytes, digest) = package::epub(&Package {
        identifier: &plan.identifier,
        title: &plan.title,
        author: plan.author.as_deref(),
        language: &plan.language,
        description: plan.description.as_deref(),
        year: book.found.manifest.year,
        series: plan.series.as_deref(),
        number: plan.number,
        category: plan.category.as_deref(),
        modified: &timestamp(book.newest),
        prose: book.prose,
        cover: &cover,
        epigraph: book.epigraph.as_deref(),
        pages: &book.pages,
        pictures: &book.pictures,
    })?;
    Ok(Ebook {
        plan,
        bytes,
        digest,
        pictures: book.picture_files,
    })
}

/// The files whose change can change the book, each with the time of its last
/// change (Unix nanoseconds) and its length: the documents, the manifest and
/// the cover it names. Zeros stand for one that is not there. No document is
/// read, so it can be asked often.
///
/// Pictures are not among them; [`Ebook::pictures`] names those of the book as
/// it was made. A manifest with a mistake is no error: the list then holds all
/// that mending it can touch.
pub fn watched(input: &Input<'_>) -> Result<Vec<(PathBuf, u64, u64)>, Error> {
    manifest::watched(input)
}

/// A manifest to start from: the metadata and the chapter list [`plan`]
/// found, written out as TOML for a person to edit.
pub fn starter(input: &Input<'_>) -> Result<String, Error> {
    if matches!(input.target, Target::Collection(_)) {
        return Err(Error::Refused(
            "An ebook.toml is for a document or a folder. A collection says itself what it holds."
                .to_string(),
        ));
    }
    let Assembled { plan, found, .. } = assemble(input, false)?;
    let manifest = &found.manifest;
    let mut out = format!(
        "# What the book is called and what it holds. This file goes to\n\
         # {}\n\
         # Every line can go: what is left out is decided from the text.\n\n",
        quote(found.path.as_deref().unwrap_or_default())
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
    let chapters = |out: &mut String, docs: &[Chosen<'_>]| {
        out.push_str("chapters = [\n");
        for Chosen { doc, .. } in docs {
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
        let title = part.title.as_deref().unwrap_or_default();
        let _ = write!(out, "\n[[part]]\ntitle = {}\n", quote(title));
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
    picture_files: Vec<PathBuf>,
    prose: bool,
    /// When the newest of the files changed, in Unix seconds.
    newest: u64,
}

fn assemble<'a>(input: &Input<'a>, draw: bool) -> Result<Assembled<'a>, Error> {
    let mut found = manifest::find(input)?;
    let cover = match &found.manifest.cover {
        Some(file) => Some(cover::from_file(&file.path, input.sources[0].rules, draw)?),
        None => None,
    };
    let several = {
        let first = found.docs[0].doc.source;
        found.docs.iter().any(|chosen| chosen.doc.source != first)
    };
    // With two kbs in the book, the path alone does not name a document.
    let of: Vec<String> = input
        .sources
        .iter()
        .map(|source| {
            if several {
                format!(" ({})", source.kb)
            } else {
                String::new()
            }
        })
        .collect();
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
        kept: repeated(&found.docs),
    };
    let mut pictures = Pictures::new(input.sources[0], draw);
    let mut documents = Vec::with_capacity(found.docs.len());
    if let Target::Collection(_) = input.target {
        let mut docs = Vec::with_capacity(found.docs.len());
        for chosen in std::mem::take(&mut found.docs) {
            let Doc { source, rel, .. } = chosen.doc;
            let of = &of[*source];
            pictures.enter(input.sources[*source], *source, of);
            match reader.read(&chosen, &mut pictures) {
                Ok(Some(document)) => {
                    documents.push(document);
                    docs.push(chosen);
                }
                Ok(None) => {
                    let Some(Section::Id(name) | Section::Heading(name)) = &chosen.section else {
                        continue;
                    };
                    let name = tidy(name).unwrap_or_default();
                    found.notes.push(format!(
                        "Left out: the section \"{name}\" was not found in `{rel}`{of}."
                    ));
                }
                Err(Error::Read { source, .. })
                    if source.kind() == std::io::ErrorKind::NotFound =>
                {
                    found
                        .notes
                        .push(format!("Left out: `{rel}`{of} is not there any more."));
                }
                Err(e) => return Err(e),
            }
        }
        if docs.is_empty() {
            let why = found.notes.first().map_or("", String::as_str);
            return Err(Error::Refused(format!(
                "Nothing is left to make a book of. {why}"
            )));
        }
        found.parts = manifest::parts_of(&docs);
        found.docs = docs;
    } else {
        for chosen in &found.docs {
            documents.extend(reader.read(chosen, &mut pictures)?);
        }
    }
    let picture_files = pictures.files();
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
    for (Chosen { doc, .. }, bodies) in found.docs.iter().zip(&bodies) {
        if !bodies.iter().any(|body| has_text(body)) {
            notes.push(format!("`{}`{} has no text.", doc.rel, of[doc.source]));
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
    let mut parts = found.parts.iter().peekable();
    let mut part_pages = 0;
    for (at, ((document, bodies), names)) in
        documents.into_iter().zip(bodies).zip(names).enumerate()
    {
        if let Some(opening) = parts.next_if(|part| part.first == at) {
            part = opening.title.clone().map(|title| (title, 0));
            if let Some(title) = opening.title.clone() {
                part_pages += 1;
                pages.push(Page::Part {
                    name: format!("part_{part_pages:02}"),
                    title,
                });
            }
        }
        let doc = found.docs[at].doc;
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
                kb: input.sources[doc.source].kb.to_string(),
                path: doc.rel.clone(),
                page: format!("{name}.xhtml"),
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
        manifest: found.path.clone().filter(|_| found.exists),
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
        picture_files,
        prose,
        newest: reader.newest,
        found,
    })
}

/// The documents that come more than once, none of them read yet.
fn repeated(docs: &[Chosen<'_>]) -> HashMap<(usize, String), Option<String>> {
    let mut seen = HashSet::with_capacity(docs.len());
    docs.iter()
        .filter(|Chosen { doc, .. }| !seen.insert((doc.source, doc.rel.as_str())))
        .map(|Chosen { doc, .. }| ((doc.source, doc.rel.clone()), None))
        .collect()
}

/// Reads documents, up to a number of bytes for the whole book.
struct Reader<'i, 'a> {
    input: &'i Input<'a>,
    split: bool,
    stop_before: Vec<String>,
    left: usize,
    newest: u64,
    /// The source of each document that comes more than once, from the first
    /// time on. Together they stay below the limit, because each was counted.
    kept: HashMap<(usize, String), Option<String>>,
}

impl Reader<'_, '_> {
    /// `None` when the document has no such section.
    fn read(
        &mut self,
        chosen: &Chosen<'_>,
        pictures: &mut Pictures<'_>,
    ) -> Result<Option<Document>, Error> {
        let doc = chosen.doc;
        let key = (doc.source, doc.rel.clone());
        let known = self.kept.get_mut(&key).and_then(Option::take);
        let again = known.is_some();
        let source = match known {
            Some(source) => source,
            None => self.load(doc)?,
        };
        let document = text::read(
            &source,
            &ReadOptions {
                rel: &doc.rel,
                markdown: doc.markdown,
                rules: self.input.sources[doc.source].rules,
                split: self.split,
                stop_before: &self.stop_before,
                section: chosen.section.as_ref(),
                note: &chosen.note,
            },
            pictures,
        )?;
        if let Some(kept) = self.kept.get_mut(&key) {
            *kept = Some(source);
        }
        // The file was counted the first time. What the book holds twice still
        // takes its room twice.
        if let Some(document) = document.as_ref().filter(|_| again) {
            let sections = document.sections.iter();
            self.count(sections.map(|section| section.xhtml(&|_| None).len()).sum())?;
        }
        Ok(document)
    }

    fn load(&mut self, doc: &Doc) -> Result<String, Error> {
        let root = self.input.sources[doc.source].root;
        let file = read_inside(root, &doc.rel, self.left)?.ok_or_else(|| Error::Read {
            path: doc.rel.clone(),
            source: std::io::ErrorKind::NotFound.into(),
        })?;
        self.count(file.bytes.len())?;
        self.newest = self.newest.max(file.modified);
        Ok(String::from_utf8(file.bytes)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
    }

    fn count(&mut self, bytes: usize) -> Result<(), Error> {
        self.left = self.left.checked_sub(bytes).ok_or_else(|| {
            Error::TooLarge(format!(
                "The book would hold more than {} MB of text.",
                MAX_TEXT_BYTES / (1024 * 1024)
            ))
        })?;
        Ok(())
    }
}

struct SourceFile {
    bytes: Vec<u8>,
    /// Unix seconds.
    modified: u64,
}

/// Where a file of the source folder really is, and what it is like. `None`
/// when it is not there; an error when it leads out of the folder.
fn find_inside(root: &Path, rel: &str) -> Result<Option<(PathBuf, Metadata)>, Error> {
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
    Ok(Some((path, metadata)))
}

/// When a file changed, since the Unix epoch. A file system that keeps no
/// dates, or one from before it, gives zero.
fn changed(metadata: &Metadata) -> Duration {
    metadata
        .modified()
        .ok()
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .unwrap_or_default()
}

fn seconds(metadata: &Metadata) -> u64 {
    changed(metadata).as_secs()
}

/// Reads a file of the source folder. Of a file larger than `limit` it gives
/// one byte more than that, so the caller sees it and says what was too large.
fn read_inside(root: &Path, rel: &str, limit: usize) -> Result<Option<SourceFile>, Error> {
    let Some((path, metadata)) = find_inside(root, rel)? else {
        return Ok(None);
    };
    let modified = seconds(&metadata);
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
        (Target::Folder(_), None) | (Target::Collection(_), _) => None,
    };
    let Source { kb, rules, .. } = input.sources[0];
    Ok(title
        .as_deref()
        .and_then(tidy)
        .or_else(|| match &input.target {
            // A document without a title is called by its name already.
            Target::File(_) | Target::Collection(_) => None,
            Target::Folder(rel) if rel.is_empty() => tidy(&redact_text(kb, rules)),
            Target::Folder(rel) => readable(last_name(rel), rules),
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
    let held = |chosen: &Chosen<'_>| chosen.doc.rel == index.rel;
    let title = match found.docs.iter().position(held) {
        Some(at) => documents[at].title.clone(),
        None => {
            let mut unused = Pictures::new(input.sources[0], false);
            let index = reader.read(&Chosen::whole(index), &mut unused)?;
            index.and_then(|index| index.title)
        }
    };
    let name = last_name(manifest::without_extension(&index.rel));
    let name = readable(name, input.sources[0].rules).map(|name| name.to_lowercase());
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
    let kb = input.sources[0].kb;
    let name = match (id, &input.target) {
        (Some(id), _) => format!("kb-ebook:{id}"),
        (None, Target::File(rel)) => {
            // With its extension: `faro.md` and `faro.html` are two books.
            format!("kb-ebook:{kb}/{rel}")
        }
        // The slash keeps `faro/` apart from a document `faro`.
        (None, Target::Folder(rel)) => format!("kb-ebook:{kb}/{rel}/"),
        // A name of its own kind: no path and no `id` can be the same.
        (None, Target::Collection(collection)) => {
            format!("kb-ebook-collection:{}", collection.identity)
        }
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

/// The page of every section of every document. Those of a folder and of a
/// collection are named by their files, so that a new chapter leaves the others
/// where they were.
fn page_names(input: &Input<'_>, docs: &[Chosen<'_>], documents: &[Document]) -> Vec<Vec<String>> {
    let folder = match &input.target {
        Target::Folder(folder) => Some(folder.as_str()),
        Target::Collection(_) => None,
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
        .map(|Chosen { doc, section, .. }| {
            let Source { kb, rules, .. } = input.sources[doc.source];
            let place = folder.and_then(|folder| manifest::inside(&doc.rel, folder));
            let place = manifest::without_extension(place.unwrap_or(&doc.rel));
            let (mut name, whole) = slug(&public_name(place, rules).unwrap_or_default());
            if !whole || used.contains(&name) {
                let hash = match (folder, section) {
                    (Some(_), _) => page_hash(&doc.rel),
                    (None, None) => page_hash(&format!("{kb}/{}", doc.rel)),
                    (None, Some(Section::Id(id))) => page_hash(&format!("{kb}/{}#{id}", doc.rel)),
                    (None, Some(Section::Heading(path))) => {
                        page_hash(&format!("{kb}/{}>{path}", doc.rel))
                    }
                };
                let _ = write!(name, "-{hash}");
            }
            // The same document, or the same section of it, once more.
            if used.contains(&name) {
                let free = (2..)
                    .map(|n| format!("{name}-{n}"))
                    .find(|n| !used.contains(n));
                name = free.unwrap_or(name);
            }
            used.insert(name.clone());
            vec![name]
        })
        .collect()
}

fn page_hash(place: &str) -> String {
    let hash = Uuid::new_v5(&Uuid::NAMESPACE_URL, place.as_bytes());
    hash.simple().to_string()[..12].to_string()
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

/// The XHTML of every section, its links turned into places of the book. A
/// link leads to a document of the same kb: a path means another one elsewhere.
fn render(docs: &[Chosen<'_>], documents: &[Document], names: &[Vec<String>]) -> Vec<Vec<String>> {
    // Whole documents before their sections: they hold every place.
    let mut by_path: HashMap<(usize, &str), Vec<usize>> = HashMap::with_capacity(docs.len());
    for whole in [true, false] {
        for (at, chosen) in docs.iter().enumerate() {
            if chosen.section.is_none() == whole {
                let key = (chosen.doc.source, chosen.doc.rel.as_str());
                by_path.entry(key).or_default().push(at);
            }
        }
    }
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
        let source = docs[at].doc.source;
        let sections = document.sections.iter().enumerate();
        bodies.push(
            sections
                .map(|(near, section)| {
                    section.xhtml(&|link| match link {
                        Link::Here(id) => place(at, near, id).or_else(|| {
                            let own = by_path.get(&(source, docs[at].doc.rel.as_str()));
                            own?.iter().find_map(|&copy| place(copy, 0, id))
                        }),
                        Link::There { path, id } => {
                            let copies = by_path.get(&(source, path.as_str()))?;
                            let there = *copies.first()?;
                            let id = id.as_deref();
                            id.and_then(|id| copies.iter().find_map(|&copy| place(copy, 0, id)))
                                .or_else(|| {
                                    // A place outside the sections the book
                                    // has is not in the book.
                                    let held = id.is_none() || docs[there].section.is_none();
                                    held.then(|| format!("{}.xhtml", names[there][0]))
                                })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_counts_once_and_its_further_chapters_with_their_text() {
        let dir = tempfile::tempdir().unwrap();
        let page = format!(
            "<main><h1>Il porto</h1><!--{}--><h2>Rischi</h2><p>Il molo cede.</p>\
             <h2>Costi</h2><p>{}</p></main>",
            "x".repeat(4000),
            "Molti. ".repeat(100)
        );
        std::fs::write(dir.path().join("porto.html"), &page).unwrap();
        let sources = [Source {
            kb: "storie",
            root: dir.path(),
            rules: None,
        }];
        let docs = [Doc {
            source: 0,
            rel: "porto.html".to_string(),
            markdown: false,
        }];
        let input = Input {
            sources: &sources,
            docs: &docs,
            target: Target::Folder(String::new()),
            author: None,
            language: None,
        };
        let part = |name: &str| Chosen {
            section: Some(Section::Heading(name.to_string())),
            ..Chosen::whole(&docs[0])
        };
        let mut reader = Reader {
            input: &input,
            split: false,
            stop_before: Vec::new(),
            left: page.len() + 500,
            newest: 0,
            kept: repeated(&[part("Rischi"), part("Costi")]),
        };
        let mut pictures = Pictures::new(sources[0], false);
        for _ in 0..4 {
            assert!(reader
                .read(&part("Rischi"), &mut pictures)
                .unwrap()
                .is_some());
        }
        // Without this, one document a thousand times would fill the memory.
        let error = reader.read(&part("Costi"), &mut pictures).unwrap_err();
        assert!(matches!(error, Error::TooLarge(_)), "{error}");
    }
}
