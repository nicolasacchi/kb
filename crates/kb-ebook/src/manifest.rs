//! Which documents a book is made of, in which order, and what it is called.
//!
//! The manifest is `ebook.toml` in a folder, or `<name>.ebook.toml` beside a
//! file. Every key is optional and an unknown one is an error: a typo that
//! went unnoticed would give a wrong book. Without a chapter list the book is
//! the documents directly in the folder, in natural order.
//!
//! A collection has no manifest: it says all of this itself.

use crate::pictures::is_hidden_in;
use crate::{
    changed, find_inside, language, read_inside, seconds, tidy, Collection, Doc, Error, Input,
    Item, Section, Target, MAX_DOCS,
};
use kb_core::reader_html::redact_text;
use kb_core::scrub::OutboundCache;
use serde::Deserialize;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use toml::Spanned;

const MAX_MANIFEST_BYTES: usize = 256 * 1024;
/// Sub-folders named in a message before the rest is only counted.
const NAMED_FOLDERS: usize = 5;

/// The file as it is written.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Keys {
    title: Option<String>,
    author: Option<String>,
    language: Option<Spanned<String>>,
    description: Option<String>,
    year: Option<Spanned<i64>>,
    series: Option<String>,
    number: Option<Spanned<toml::Value>>,
    category: Option<Spanned<String>>,
    cover: Option<Spanned<String>>,
    style: Option<Style>,
    id: Option<String>,
    #[serde(default)]
    stop_before: Vec<String>,
    skip: Option<Spanned<Vec<Spanned<String>>>>,
    chapters: Option<Spanned<Vec<Spanned<String>>>>,
    part: Option<Spanned<Vec<PartKeys>>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PartKeys {
    title: Spanned<String>,
    chapters: Vec<Spanned<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Style {
    Prose,
    Document,
}

/// What the manifest says about the book, checked. All `None` without one.
#[derive(Default)]
pub(crate) struct Manifest {
    pub title: Option<String>,
    pub author: Option<String>,
    pub language: Option<String>,
    pub description: Option<String>,
    pub year: Option<u16>,
    pub series: Option<String>,
    pub number: Option<f32>,
    pub category: Option<String>,
    pub cover: Option<CoverFile>,
    pub style: Option<Style>,
    pub id: Option<String>,
    pub stop_before: Vec<String>,
    pub skip: Vec<String>,
}

pub(crate) struct CoverFile {
    /// As the manifest names it.
    pub name: String,
    pub path: PathBuf,
}

/// A manifest and the documents it chose.
pub(crate) struct Found<'a> {
    pub manifest: Manifest,
    /// Where the manifest is, or would be, relative to the source folder.
    /// `None` for a collection.
    pub path: Option<String>,
    pub exists: bool,
    /// The newest of the manifest and the cover, in Unix seconds.
    pub modified: u64,
    /// In reading order, never empty. Only a collection can have a document
    /// more than once.
    pub docs: Vec<Chosen<'a>>,
    /// In reading order.
    pub parts: Vec<Part>,
    /// The folder's `index.*` or `README.*`, in the book or not.
    pub index: Option<&'a Doc>,
    pub notes: Vec<String>,
}

/// One document of the book, or a section of it.
pub(crate) struct Chosen<'a> {
    pub doc: &'a Doc,
    // The rest is only for the items of a collection, their words as the
    // rules leave them.
    pub section: Option<Section>,
    pub part: Option<String>,
    /// Paragraphs that stand under the title.
    pub note: Vec<String>,
}

impl<'a> Chosen<'a> {
    pub(crate) fn whole(doc: &'a Doc) -> Self {
        Self {
            doc,
            section: None,
            part: None,
            note: Vec::new(),
        }
    }
}

pub(crate) struct Part {
    /// `None` where a part ends and none begins.
    pub title: Option<String>,
    /// Its first document, as a position in [`Found::docs`].
    pub first: usize,
}

/// The text of the manifest, to say where in it something is wrong.
struct Source<'t> {
    path: &'t str,
    text: &'t str,
}

impl Source<'_> {
    fn error<T>(&self, value: &Spanned<T>, message: &str) -> Error {
        self.error_at(value.span().start, message)
    }

    fn error_at(&self, offset: usize, message: &str) -> Error {
        let before = &self.text.as_bytes()[..offset.min(self.text.len())];
        let line = before.iter().filter(|&&b| b == b'\n').count() + 1;
        Error::Manifest(format!("{}: line {line}: {message}", self.path))
    }

    fn parse(&self) -> Result<Keys, Error> {
        toml::from_str(self.text).map_err(|e| {
            let message = e.message().replace('\n', " ");
            match e.span() {
                Some(span) => self.error_at(span.start, &message),
                None => Error::Manifest(format!("{}: {message}", self.path)),
            }
        })
    }
}

/// Reads the manifest of the target, if there is one, and chooses the
/// documents.
pub(crate) fn find<'a>(input: &Input<'a>) -> Result<Found<'a>, Error> {
    let Some(path) = manifest_path(&input.target) else {
        return choose(input, &Keys::default(), &Source { path: "", text: "" });
    };
    let (text, modified) = read_manifest(input.sources[0].root, &path)?;
    let exists = modified.is_some();
    let mut modified = modified.unwrap_or(0);
    let source = Source {
        path: &path,
        text: &text,
    };
    let keys = source.parse()?;

    let mut found = choose(input, &keys, &source)?;
    found.manifest = check(input, keys, &source, &mut modified)?;
    found.modified = modified;
    found.exists = exists;
    found.path = Some(path);
    Ok(found)
}

fn choose<'a>(input: &Input<'a>, keys: &Keys, source: &Source<'_>) -> Result<Found<'a>, Error> {
    match &input.target {
        Target::File(rel) => file_docs(input, rel, keys, source),
        Target::Folder(rel) => folder_docs(input, rel, keys, source),
        Target::Collection(collection) => gather(input, collection),
    }
}

/// The text of the manifest and when it changed, `None` when there is none.
fn read_manifest(root: &Path, path: &str) -> Result<(String, Option<u64>), Error> {
    let Some(file) = read_inside(root, path, MAX_MANIFEST_BYTES)? else {
        return Ok((String::new(), None));
    };
    if file.bytes.len() > MAX_MANIFEST_BYTES {
        return Err(Error::Manifest(format!(
            "{path}: larger than {} KB",
            MAX_MANIFEST_BYTES / 1024
        )));
    }
    let text = String::from_utf8(file.bytes)
        .map_err(|_| Error::Manifest(format!("{path}: is not UTF-8 text")))?;
    Ok((text, Some(file.modified)))
}

fn chosen(docs: Vec<&Doc>) -> Found<'_> {
    Found {
        manifest: Manifest::default(),
        path: None,
        exists: false,
        modified: 0,
        docs: docs.into_iter().map(Chosen::whole).collect(),
        parts: Vec::new(),
        index: None,
        notes: Vec::new(),
    }
}

/// `F/ebook.toml` for a folder, `F/name.ebook.toml` for a file.
fn manifest_path(target: &Target) -> Option<String> {
    match target {
        Target::Folder(rel) if rel.is_empty() => Some("ebook.toml".to_string()),
        Target::Folder(rel) => Some(format!("{rel}/ebook.toml")),
        Target::File(rel) => Some(format!("{}.ebook.toml", without_extension(rel))),
        Target::Collection(_) => None,
    }
}

/// Checks the values, one by one, so that a mistake is named where it stands.
fn check(
    input: &Input<'_>,
    keys: Keys,
    source: &Source<'_>,
    modified: &mut u64,
) -> Result<Manifest, Error> {
    let crate::Source { root, rules, .. } = input.sources[0];
    if let Some(tag) = keys
        .language
        .as_ref()
        .filter(|t| !language::is_tag(t.get_ref()))
    {
        return Err(source.error(tag, "`language` must be a code such as `it` or `en-GB`"));
    }
    if let Some(category) = keys.category.as_ref().filter(|c| !is_category(c.get_ref())) {
        return Err(source.error(
            category,
            "`category` must be a shelf of Folio such as `fiction` or `fiction/sf`: small \
             letters, digits and `_`, with one `/` at most",
        ));
    }
    let year = match &keys.year {
        None => None,
        Some(year) => Some(
            u16::try_from(*year.get_ref())
                .ok()
                .filter(|y| *y <= 9999)
                .ok_or_else(|| source.error(year, "`year` must be between 0 and 9999"))?,
        ),
    };
    let number = match &keys.number {
        None => None,
        Some(number) => Some(
            volume(number.get_ref())
                .ok_or_else(|| source.error(number, "`number` must be a number, 0 or more"))?,
        ),
    };
    let cover = match keys.cover {
        None => None,
        Some(name) => {
            let missing = || source.error(&name, "`cover` names a file that is not there");
            let rel = beside(source.path, name.get_ref()).ok_or_else(|| {
                source.error(&name, "`cover` must name a file inside the kb's folder")
            })?;
            let (path, metadata) = find_inside(root, &rel)?.ok_or_else(missing)?;
            // As for the pictures of the text: what is hidden stays out.
            if is_hidden_in(&path, root) || is_hidden_in(rel.as_ref(), root) {
                return Err(source.error(&name, "`cover` names a hidden file"));
            }
            *modified = seconds(&metadata).max(*modified);
            Some(CoverFile {
                name: name.into_inner(),
                path,
            })
        }
    };
    let clean = |text: Option<String>| text.and_then(|t| public_text(&t, rules));
    Ok(Manifest {
        title: clean(keys.title),
        author: clean(keys.author),
        language: keys.language.map(Spanned::into_inner),
        description: clean(keys.description),
        year,
        series: clean(keys.series),
        number,
        category: keys.category.map(Spanned::into_inner),
        cover,
        style: keys.style,
        id: keys.id.and_then(|id| tidy(&id)),
        // An empty beginning would stop every document at its first word.
        stop_before: keys.stop_before.iter().filter_map(|s| tidy(s)).collect(),
        skip: keys
            .skip
            .map(|s| {
                s.into_inner()
                    .into_iter()
                    .map(Spanned::into_inner)
                    .collect()
            })
            .unwrap_or_default(),
    })
}

/// Text of the manifest that is printed in the book: the outbound rules hold
/// for it as for the documents.
fn public_text(text: &str, rules: Option<&OutboundCache>) -> Option<String> {
    tidy(&redact_text(text, rules))
}

fn volume(value: &toml::Value) -> Option<f32> {
    let number = value
        .as_float()
        .or_else(|| value.as_integer().map(|n| n as f64))? as f32;
    (number.is_finite() && number >= 0.0).then_some(number)
}

/// Folio's rule for a shelf: `\A[a-z0-9_]+(/[a-z0-9_]+)?\z`.
fn is_category(text: &str) -> bool {
    text.split('/').count() <= 2
        && text.split('/').all(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
}

/// `name` as seen from the folder of `path`, relative to the source folder.
/// `None` when it leads out of it.
fn beside(path: &str, name: &str) -> Option<String> {
    if name.is_empty() || name.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

fn file_docs<'a>(
    input: &Input<'a>,
    rel: &str,
    keys: &Keys,
    source: &Source<'_>,
) -> Result<Found<'a>, Error> {
    let only_folder = |key: &str| format!("{key} is for the `ebook.toml` of a folder");
    if let Some(chapters) = &keys.chapters {
        return Err(source.error(chapters, &only_folder("`chapters`")));
    }
    if let Some(skip) = &keys.skip {
        return Err(source.error(skip, &only_folder("`skip`")));
    }
    if let Some(part) = &keys.part {
        return Err(source.error(part, &only_folder("`[[part]]`")));
    }
    let doc = input
        .docs
        .iter()
        .find(|d| d.source == 0 && d.rel == rel)
        .ok_or_else(|| Error::Refused(format!("`{rel}` is not a document of this kb")))?;
    Ok(chosen(vec![doc]))
}

/// The documents under a folder, in natural order, by their path inside it.
struct Shelf<'a> {
    docs: Vec<(&'a str, &'a Doc)>,
}

impl Shelf<'_> {
    /// The positions a pattern stands for. The exact name of a document wins,
    /// so that a name with a `[` in it can be written as it is.
    fn matching(
        &self,
        pattern: &Spanned<String>,
        source: &Source<'_>,
    ) -> Result<Vec<usize>, Error> {
        let text = pattern.get_ref().as_str();
        if let Some(at) = self.docs.iter().position(|(name, _)| *name == text) {
            return Ok(vec![at]);
        }
        let glob = Glob::new(text);
        let hits: Vec<usize> = (0..self.docs.len())
            .filter(|&at| glob.matches(self.docs[at].0))
            .collect();
        if hits.is_empty() {
            return Err(source.error(pattern, &format!("`{text}` matches no document")));
        }
        Ok(hits)
    }
}

fn folder_docs<'a>(
    input: &Input<'a>,
    folder: &str,
    keys: &Keys,
    source: &Source<'_>,
) -> Result<Found<'a>, Error> {
    if let (Some(chapters), Some(_)) = (&keys.chapters, &keys.part) {
        return Err(source.error(
            chapters,
            "`chapters` and `[[part]]` cannot stand together: give each part its own `chapters`",
        ));
    }
    let docs: &'a [Doc] = input.docs;
    let mut shelf = Shelf {
        docs: docs
            .iter()
            .filter(|doc| doc.source == 0)
            .filter_map(|doc| Some((inside(&doc.rel, folder)?, doc)))
            .collect(),
    };
    shelf.docs.sort_by(|a, b| natural_path(a.0, b.0));

    let mut skipped = vec![false; shelf.docs.len()];
    for pattern in keys.skip.iter().flat_map(|s| s.get_ref()) {
        for at in shelf.matching(pattern, source)? {
            skipped[at] = true;
        }
    }
    let mut skipped = skipped.into_iter();
    shelf.docs.retain(|_| !skipped.next().unwrap_or(false));

    let mut direct: Vec<(&str, &'a Doc)> = shelf
        .docs
        .iter()
        .filter(|(name, _)| !name.contains('/'))
        .copied()
        .collect();
    direct.sort_by_key(|(name, _)| opening_rank(name));
    let index = direct
        .first()
        .filter(|(name, _)| opening_rank(name) < NOT_OPENING)
        .map(|&(_, doc)| doc);

    let mut found = if let Some(chapters) = &keys.chapters {
        let mut picker = Picker::new(&shelf);
        picker.take(chapters.get_ref(), source)?;
        if picker.docs.is_empty() {
            return Err(source.error(chapters, "`chapters` names no document"));
        }
        chosen(picker.docs)
    } else if let Some(parts) = &keys.part {
        let mut picker = Picker::new(&shelf);
        let mut titles = Vec::with_capacity(parts.get_ref().len());
        for part in parts.get_ref() {
            let title = public_text(part.title.get_ref(), input.sources[0].rules)
                .ok_or_else(|| source.error(&part.title, "a part needs a title"))?;
            let first = picker.docs.len();
            picker.take(&part.chapters, source)?;
            if picker.docs.len() == first {
                return Err(source.error(
                    &part.title,
                    &format!("the part \"{title}\" has no document that no earlier part took"),
                ));
            }
            titles.push(Part {
                title: Some(title),
                first,
            });
        }
        if titles.is_empty() {
            return Err(source.error(parts, "`part` names no document"));
        }
        let mut found = chosen(picker.docs);
        found.parts = titles;
        found
    } else {
        let folders = sub_folders(&shelf);
        if direct.is_empty() {
            return Err(nothing_direct(folder, &folders));
        }
        let mut found = chosen(direct.into_iter().map(|(_, doc)| doc).collect());
        if !folders.is_empty() {
            found.notes.push(format!(
                "Left out: the documents in the sub-folders {}. An ebook.toml can name them.",
                name_some(&folders)
            ));
        }
        found
    };
    check_number(found.docs.len())?;
    found.index = index;
    Ok(found)
}

fn check_number(docs: usize) -> Result<(), Error> {
    if docs > MAX_DOCS {
        return Err(Error::TooLarge(format!(
            "The book would hold {docs} documents; {MAX_DOCS} is the most."
        )));
    }
    Ok(())
}

/// The items of a collection. Its own words can speak of any of the documents,
/// so the rules of every kb it takes from hold for them.
fn gather<'a>(input: &Input<'a>, collection: &Collection) -> Result<Found<'a>, Error> {
    if collection.items.is_empty() {
        return Err(Error::Refused(
            "There is no document in it to make a book of.".to_string(),
        ));
    }
    check_number(collection.items.len())?;
    let docs: &'a [Doc] = input.docs;
    let known = |item: &Item| {
        let doc = docs.get(item.doc)?;
        (doc.source < input.sources.len()).then_some(doc)
    };
    let docs: Option<Vec<&'a Doc>> = collection.items.iter().map(known).collect();
    let docs = docs.ok_or_else(|| {
        Error::Refused("The book names a document that is not among those of its kbs.".to_string())
    })?;
    let used: HashSet<usize> = docs.iter().map(|doc| doc.source).collect();
    let rules: Vec<&OutboundCache> = input
        .sources
        .iter()
        .enumerate()
        .filter(|(at, _)| used.contains(at))
        .filter_map(|(_, source)| source.rules)
        .collect();
    let redacted = |text: &str| {
        let hide = |text: String, rules: &&OutboundCache| redact_text(&text, Some(*rules));
        rules.iter().fold(text.to_owned(), hide)
    };
    // Again on the one line that is printed: a rule is written for words, and
    // a line break may have stood between them.
    let clean = |text: &str| tidy(&redacted(text)).and_then(|line| tidy(&redacted(&line)));
    let docs = collection
        .items
        .iter()
        .zip(docs)
        .map(|(item, doc)| Chosen {
            doc,
            section: item.section.clone(),
            part: item.part.as_deref().and_then(clean),
            note: match item.note.as_deref() {
                Some(note) => redacted(note).lines().filter_map(clean).collect(),
                None => Vec::new(),
            },
        })
        .collect();
    Ok(Found {
        manifest: Manifest {
            title: clean(&collection.title),
            description: collection.description.as_deref().and_then(clean),
            series: collection.series.as_deref().and_then(clean),
            number: collection.number,
            ..Manifest::default()
        },
        docs,
        ..chosen(Vec::new())
    })
}

/// A part wherever the items of a collection change theirs.
pub(crate) fn parts_of(docs: &[Chosen<'_>]) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    for (first, chosen) in docs.iter().enumerate() {
        let now = parts.last().and_then(|part| part.title.as_deref());
        if chosen.part.as_deref() != now {
            parts.push(Part {
                title: chosen.part.clone(),
                first,
            });
        }
    }
    parts
}

/// The files whose change can change the book, as [`crate::watched`] lists
/// them. A manifest with a mistake in it is none here: the list then holds all
/// that mending it can touch.
pub(crate) fn watched(input: &Input<'_>) -> Result<Vec<Stamp>, Error> {
    let Some(path) = manifest_path(&input.target) else {
        let mut seen = HashSet::new();
        return choose(input, &Keys::default(), &Source { path: "", text: "" })?
            .docs
            .iter()
            .map(|chosen| chosen.doc)
            .filter(|doc| seen.insert((doc.source, doc.rel.as_str())))
            .map(|doc| stamp(input.sources[doc.source].root, &doc.rel))
            .collect();
    };
    let root = input.sources[0].root;
    let mut stamps = vec![stamp(root, &path)?];
    let text = match read_manifest(root, &path) {
        Ok((text, _)) => Some(text),
        Err(e @ Error::Read { .. }) => return Err(e),
        Err(_) => None,
    };
    let source = Source {
        path: &path,
        text: text.as_deref().unwrap_or_default(),
    };
    let keys = text.is_some().then(|| source.parse().ok()).flatten();
    let found = keys
        .as_ref()
        .and_then(|keys| choose(input, keys, &source).ok());
    match found {
        Some(found) => {
            // The index names the book, also from outside it.
            let index = found.index.filter(|index| {
                let same = |chosen: &Chosen<'_>| std::ptr::eq(chosen.doc, *index);
                !found.docs.iter().any(same)
            });
            for doc in found.docs.iter().map(|chosen| chosen.doc).chain(index) {
                stamps.push(stamp(root, &doc.rel)?);
            }
        }
        None => {
            for doc in input.docs.iter().filter(|doc| doc.source == 0) {
                let held = match &input.target {
                    Target::Folder(folder) => inside(&doc.rel, folder).is_some(),
                    Target::File(rel) => doc.rel == *rel,
                    Target::Collection(_) => false,
                };
                if held {
                    stamps.push(stamp(root, &doc.rel)?);
                }
            }
        }
    }
    let cover = keys.as_ref().and_then(|keys| keys.cover.as_ref());
    if let Some(rel) = cover.and_then(|name| beside(&path, name.get_ref())) {
        stamps.push(stamp(root, &rel)?);
    }
    Ok(stamps)
}

/// A file, when it changed (Unix nanoseconds) and its length.
pub(crate) type Stamp = (PathBuf, u64, u64);

/// Zeros for a file that is not there, or that no book would take.
fn stamp(root: &Path, rel: &str) -> Result<Stamp, Error> {
    match find_inside(root, rel) {
        Ok(Some((path, metadata))) => {
            let nanos = u64::try_from(changed(&metadata).as_nanos()).unwrap_or(u64::MAX);
            Ok((path, nanos, metadata.len()))
        }
        Ok(None) | Err(Error::Refused(_)) => Ok((root.join(rel), 0, 0)),
        Err(e) => Err(e),
    }
}

/// Takes documents by pattern, each only once.
struct Picker<'s, 'a> {
    shelf: &'s Shelf<'a>,
    taken: Vec<bool>,
    docs: Vec<&'a Doc>,
}

impl<'s, 'a> Picker<'s, 'a> {
    fn new(shelf: &'s Shelf<'a>) -> Self {
        Self {
            shelf,
            taken: vec![false; shelf.docs.len()],
            docs: Vec::new(),
        }
    }

    fn take(&mut self, patterns: &[Spanned<String>], source: &Source<'_>) -> Result<(), Error> {
        for pattern in patterns {
            for at in self.shelf.matching(pattern, source)? {
                if !std::mem::replace(&mut self.taken[at], true) {
                    self.docs.push(self.shelf.docs[at].1);
                }
            }
        }
        Ok(())
    }
}

/// The path of a document inside `folder`; `None` when it is elsewhere.
pub(crate) fn inside<'r>(rel: &'r str, folder: &str) -> Option<&'r str> {
    if folder.is_empty() {
        return Some(rel);
    }
    rel.strip_prefix(folder)?.strip_prefix('/')
}

/// The path without the extension of its last name.
pub(crate) fn without_extension(rel: &str) -> &str {
    let name_at = rel.rfind('/').map_or(0, |slash| slash + 1);
    match rel[name_at..].rfind('.') {
        // A name that only starts with a dot has no extension.
        Some(dot) if dot > 0 => &rel[..name_at + dot],
        _ => rel,
    }
}

const NOT_OPENING: u8 = 2;

/// `index.*` opens a folder, then `README.*`, then the rest.
fn opening_rank(name: &str) -> u8 {
    match without_extension(name).to_ascii_lowercase().as_str() {
        "index" => 0,
        "readme" => 1,
        _ => NOT_OPENING,
    }
}

/// The first-level sub-folders that hold documents.
fn sub_folders<'a>(shelf: &Shelf<'a>) -> Vec<&'a str> {
    let mut folders: Vec<&str> = shelf
        .docs
        .iter()
        .filter_map(|(name, _)| Some(name.split_once('/')?.0))
        .collect();
    // Sorted by path, so the documents of one folder stand together.
    folders.dedup();
    folders
}

fn name_some(folders: &[&str]) -> String {
    let named: Vec<String> = folders
        .iter()
        .take(NAMED_FOLDERS)
        .map(|f| format!("`{f}`"))
        .collect();
    match folders.len().saturating_sub(NAMED_FOLDERS) {
        0 => named.join(", "),
        more => format!("{} and {more} more", named.join(", ")),
    }
}

fn nothing_direct(folder: &str, folders: &[&str]) -> Error {
    let place = if folder.is_empty() {
        "the kb's own folder".to_string()
    } else {
        format!("`{folder}`")
    };
    Error::Refused(if folders.is_empty() {
        format!("There is no document in {place} to make a book of.")
    } else {
        format!(
            "No document stands directly in {place}, only in its sub-folders: {}. Choose one of \
             them, or name the documents in an ebook.toml.",
            name_some(folders)
        )
    })
}

/// Paths in the order a person expects: folder by folder, the last name
/// without its extension.
fn natural_path(a: &str, b: &str) -> Ordering {
    let (mut a_rest, mut b_rest) = (a, b);
    loop {
        let (a_split, b_split) = (a_rest.split_once('/'), b_rest.split_once('/'));
        let a_name = a_split.map_or_else(|| without_extension(a_rest), |(name, _)| name);
        let b_name = b_split.map_or_else(|| without_extension(b_rest), |(name, _)| name);
        let order = natural(a_name, b_name);
        if order != Ordering::Equal {
            return order;
        }
        match (a_split, b_split) {
            (Some((_, a_next)), Some((_, b_next))) => (a_rest, b_rest) = (a_next, b_next),
            // A document before the folder of the same name.
            (a_split, b_split) => {
                return a_split
                    .is_some()
                    .cmp(&b_split.is_some())
                    .then_with(|| a_rest.cmp(b_rest));
            }
        }
    }
}

/// Numbers by their value, letters without case, and a name before the longer
/// one that starts with it: 2 < 10, 13 < 13_5 < 14.
fn natural(a: &str, b: &str) -> Ordering {
    let digits = |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (mut x, mut y) = (a, b);
    while let (Some(cx), Some(cy)) = (x.chars().next(), y.chars().next()) {
        let (dx, dy) = (digits(x), digits(y));
        let order = if dx > 0 && dy > 0 {
            let nx = x[..dx].trim_start_matches('0');
            let ny = y[..dy].trim_start_matches('0');
            (x, y) = (&x[dx..], &y[dy..]);
            // Compared as text, so a number of any length has a value.
            nx.len().cmp(&ny.len()).then_with(|| nx.cmp(ny))
        } else {
            (x, y) = (&x[cx.len_utf8()..], &y[cy.len_utf8()..]);
            cx.to_lowercase().cmp(cy.to_lowercase())
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    x.len().cmp(&y.len()).then_with(|| a.cmp(b))
}

/// `*`, `?` and `[..]` inside one name, `**` across folders.
///
/// All possible positions in the pattern are followed at the same time, so no
/// pattern takes longer than its length times that of the path.
pub struct Glob {
    tokens: Vec<Token>,
}

enum Token {
    Char(char),
    /// `?`
    One,
    /// `*`
    Star,
    /// `**`
    Deep,
    /// `**/`: no folder, or any number of them. Always followed by
    /// `InFolder`, the state inside a folder's name.
    Folders,
    InFolder,
    Set {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

impl Glob {
    pub fn new(pattern: &str) -> Self {
        let chars: Vec<char> = pattern.chars().collect();
        let mut tokens = Vec::with_capacity(chars.len());
        let mut at = 0;
        while let Some(&c) = chars.get(at) {
            let (token, length) = match c {
                '*' if chars.get(at + 1) == Some(&'*') => {
                    let opens_name = at == 0 || chars[at - 1] == '/';
                    if opens_name && chars.get(at + 2) == Some(&'/') {
                        tokens.push(Token::Folders);
                        (Token::InFolder, 3)
                    } else {
                        (Token::Deep, 2)
                    }
                }
                '*' => (Token::Star, 1),
                '?' => (Token::One, 1),
                // A bracket that never closes is only a bracket.
                '[' => set(&chars[at..]).unwrap_or((Token::Char('['), 1)),
                c => (Token::Char(c), 1),
            };
            tokens.push(token);
            at += length;
        }
        Self { tokens }
    }

    pub fn matches(&self, path: &str) -> bool {
        let mut now = vec![false; self.tokens.len() + 1];
        let mut next = now.clone();
        now[0] = true;
        self.pass_empty(&mut now);
        for c in path.chars() {
            next.fill(false);
            for (at, token) in self.tokens.iter().enumerate().filter(|(at, _)| now[*at]) {
                let to = match token {
                    Token::Char(own) => (*own == c).then_some(at + 1),
                    Token::One => (c != '/').then_some(at + 1),
                    Token::Star => (c != '/').then_some(at),
                    Token::Deep => Some(at),
                    Token::Folders => (c != '/').then_some(at + 1),
                    Token::InFolder if c == '/' => Some(at - 1),
                    Token::InFolder => Some(at),
                    Token::Set { negated, ranges } => {
                        let listed = ranges.iter().any(|&(from, to)| (from..=to).contains(&c));
                        (c != '/' && listed != *negated).then_some(at + 1)
                    }
                };
                if let Some(to) = to {
                    next[to] = true;
                }
            }
            if !next.contains(&true) {
                return false;
            }
            self.pass_empty(&mut next);
            std::mem::swap(&mut now, &mut next);
        }
        now[self.tokens.len()]
    }

    /// Goes past the tokens that may stand for nothing.
    fn pass_empty(&self, states: &mut [bool]) {
        for (at, token) in self.tokens.iter().enumerate() {
            if states[at] {
                match token {
                    Token::Star | Token::Deep => states[at + 1] = true,
                    Token::Folders => states[at + 2] = true,
                    _ => {}
                }
            }
        }
    }
}

/// The `[..]` at the start of `chars` and its length. `None` when it does not
/// close.
fn set(chars: &[char]) -> Option<(Token, usize)> {
    let negated = matches!(chars.get(1), Some('!' | '^'));
    let start = if negated { 2 } else { 1 };
    let mut at = start;
    let mut ranges = Vec::new();
    loop {
        let from = *chars.get(at)?;
        // A `]` in the first place stands for itself.
        if from == ']' && at > start {
            return Some((Token::Set { negated, ranges }, at + 1));
        }
        match (chars.get(at + 1), chars.get(at + 2)) {
            (Some('-'), Some(&to)) if to != ']' => {
                ranges.push((from, to));
                at += 3;
            }
            _ => {
                ranges.push((from, from));
                at += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matched<'p>(pattern: &str, paths: &[&'p str]) -> Vec<&'p str> {
        let glob = Glob::new(pattern);
        paths.iter().copied().filter(|p| glob.matches(p)).collect()
    }

    #[test]
    fn a_star_stays_inside_one_folder() {
        let paths = ["cap_1.md", "cap_10.md", "bozze/cap_1.md", "nota.md"];
        assert_eq!(matched("cap_*", &paths), ["cap_1.md", "cap_10.md"]);
        assert_eq!(matched("cap_?.md", &paths), ["cap_1.md"]);
        assert_eq!(matched("*/cap*", &paths), ["bozze/cap_1.md"]);
        assert_eq!(matched("*", &paths), ["cap_1.md", "cap_10.md", "nota.md"]);
        assert!(matched("cap_1", &paths).is_empty());
    }

    #[test]
    fn two_stars_cross_folders() {
        let paths = ["a.md", "x/a.md", "x/y/a.md", "x/y/b.md", "x/ya.md"];
        assert_eq!(matched("**/a.md", &paths), ["a.md", "x/a.md", "x/y/a.md"]);
        assert_eq!(matched("x/**/a.md", &paths), ["x/a.md", "x/y/a.md"]);
        assert_eq!(
            matched("x/**", &paths),
            ["x/a.md", "x/y/a.md", "x/y/b.md", "x/ya.md"]
        );
        assert_eq!(matched("**", &paths), paths);
    }

    #[test]
    fn brackets_name_the_characters() {
        let paths = ["c0.md", "c5.md", "c9.md", "cx.md", "c].md", "c/.md"];
        assert_eq!(matched("c[0-5].md", &paths), ["c0.md", "c5.md"]);
        assert_eq!(matched("c[!0-9].md", &paths), ["cx.md", "c].md"]);
        assert_eq!(matched("c[]x].md", &paths), ["cx.md", "c].md"]);
        assert_eq!(matched("[c.md", &["[c.md", "c.md"]), ["[c.md"]);
    }

    #[test]
    fn a_pattern_of_many_stars_ends() {
        let pattern = "*a".repeat(200);
        assert!(!Glob::new(&pattern).matches(&"a".repeat(199)));
        assert!(Glob::new(&pattern).matches(&"a".repeat(400)));
    }

    #[test]
    fn natural_order_counts_and_puts_the_half_chapter_between() {
        let mut names = [
            "cap_14.md",
            "cap_10.md",
            "cap_13_5.md",
            "Cap_2.md",
            "cap_13.md",
            "cap_1.md",
            "appendice/2.md",
            "appendice/01.md",
            "appendice.md",
        ];
        names.sort_by(|a, b| natural_path(a, b));
        assert_eq!(
            names,
            [
                "appendice.md",
                "appendice/01.md",
                "appendice/2.md",
                "cap_1.md",
                "Cap_2.md",
                "cap_10.md",
                "cap_13.md",
                "cap_13_5.md",
                "cap_14.md",
            ]
        );
    }

    #[test]
    fn numbers_longer_than_any_integer_have_an_order() {
        let long = "9".repeat(60);
        assert_eq!(natural(&long, &format!("1{long}")), Ordering::Less);
        assert_eq!(natural("007", "8"), Ordering::Less);
        assert_ne!(natural("007", "7"), Ordering::Equal);
    }

    #[test]
    fn a_shelf_is_what_folio_takes() {
        for good in ["fiction", "fiction/sf", "saggi_2"] {
            assert!(is_category(good), "{good}");
        }
        for bad in ["", "Fiction", "a/b/c", "/sf", "sf/", "à", "a b"] {
            assert!(!is_category(bad), "{bad}");
        }
    }

    #[test]
    fn a_cover_is_found_from_the_manifest_and_never_outside() {
        assert_eq!(beside("a/b/ebook.toml", "c.svg").unwrap(), "a/b/c.svg");
        assert_eq!(
            beside("a/b/ebook.toml", "../img/c.svg").unwrap(),
            "a/img/c.svg"
        );
        assert_eq!(beside("ebook.toml", "./c.svg").unwrap(), "c.svg");
        assert_eq!(beside("ebook.toml", "../c.svg"), None);
        assert_eq!(beside("a/ebook.toml", "/etc/c.svg"), None);
    }

    #[test]
    fn the_manifest_of_a_file_stands_beside_it() {
        let path = |rel: &str| manifest_path(&Target::File(rel.into())).unwrap();
        assert_eq!(path("storie/diga.md"), "storie/diga.ebook.toml");
        assert_eq!(path("v1.2/diga"), "v1.2/diga.ebook.toml");
        assert_eq!(
            manifest_path(&Target::Folder(String::new())).unwrap(),
            "ebook.toml"
        );
    }
}
