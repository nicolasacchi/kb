//! What a book is made from: a document or a folder, reading lists, or the
//! documents that are new. [`Job::open`] turns each into the input of
//! `kb_ebook`, owned, so that the book can be made off the runtime.

use super::filter::{reasons, Filter, Reason};
use super::{BookError, BookErrorKind, Made};
use crate::routes::{boundary, buffered_join, docs, lookup, CorpusFut};
use crate::state::{KbContext, KbHandles};
use chrono::{DateTime, Datelike, Days, Local, NaiveDate, Utc};
use kb_core::config::{EbookSection, KbConfig};
use kb_core::docs_query::{folder_matches, DocRow};
use kb_core::extmap::ExtensionMap;
use kb_core::paths::doc_rel_path;
use kb_core::reader_html::redact_text;
use kb_core::review::Anchor;
use kb_core::scrub::OutboundCache;
use kb_core::sessions::MEMORY_SESSION_CATEGORY;
use kb_core::storage::lance::DocSummary;
use kb_core::storage::sqlite::{ListEntryRow, ListRow};
use kb_core::types::KbName;
use kb_ebook::{Collection, Doc, Input, Item, Plan, Section, Source, Target};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Semaphore;

/// Books read at the same time. Each holds its text, its pictures and the
/// finished file in memory.
static BOOKS: Semaphore = Semaphore::const_new(2);

/// Documents an ambiguous file name lists.
const CANDIDATES_SHOWN: usize = 5;
/// Entries or documents that are named when the book leaves them out.
const LEFT_OUT_SHOWN: usize = 10;
/// Documents in a book of what is new. More is no longer read, only carried.
pub const NEW_SHOWN: usize = 40;
/// A picture that changed this shortly before the book was read may have
/// changed again while it was read: file times are not finer than that on
/// every file system.
const UNSURE: Duration = Duration::from_secs(1);
/// Days `--new` may go back.
const NEW_DAYS: std::ops::RangeInclusive<u32> = 1..=366;

/// What a book is made from. The ledger stores it, so the names stay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum BookSource {
    /// A document or a folder, named as in `kb ebook`.
    Target { kb: String, target: String },
    /// One or more reading lists, joined in this order.
    Lists { lists: Vec<ListRef> },
    /// The documents kb saw first in a period, in Unix seconds, both ends
    /// included. No kb = the ones for reading. `all`: also what `[ebook]
    /// new_skip` and `new_only` leave out.
    New {
        kbs: Vec<String>,
        since: i64,
        until: i64,
        #[serde(default)]
        all: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListRef {
    pub kb: String,
    pub id: String,
}

impl BookSource {
    /// What is new in the last `days` days, today included. The days are whole,
    /// so asking twice on one day names the same book.
    pub fn new_in(
        days: u32,
        kbs: Vec<String>,
        all: bool,
        today: NaiveDate,
    ) -> Result<Self, BookError> {
        if !NEW_DAYS.contains(&days) {
            return Err(BookError::new(
                BookErrorKind::BadRequest,
                format!(
                    "the period is {} to {} days, such as `7d`",
                    NEW_DAYS.start(),
                    NEW_DAYS.end()
                ),
            ));
        }
        Ok(Self::New {
            kbs,
            since: midnight(today - Days::new(u64::from(days - 1))),
            until: midnight(today + Days::new(1)) - 1,
            all,
        })
    }

    /// What it is, in the words of a list of books.
    pub fn label(&self) -> String {
        match self {
            Self::Target { target, .. } if target == "/" => "the whole kb".into(),
            Self::Target { target, .. } => target.clone(),
            Self::Lists { lists } if lists.len() > 1 => "Reading lists".into(),
            Self::Lists { .. } => "Reading list".into(),
            Self::New { since, until, .. } => {
                format!(
                    "New documents, {}",
                    period(day(*since), day(*until), Words::English)
                )
            }
        }
    }

    /// The one kb it is made from.
    pub fn kb(&self) -> Option<&str> {
        match self {
            Self::Target { kb, .. } => Some(kb),
            Self::Lists { lists } => the_only(lists.iter().map(|list| list.kb.as_str())),
            Self::New { kbs, .. } => the_only(kbs.iter().map(String::as_str)),
        }
    }
}

fn the_only<'a>(mut kbs: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let first = kbs.next()?;
    kbs.all(|kb| kb == first).then_some(first)
}

/// One kb of a book.
struct Shelf {
    kb: String,
    root: PathBuf,
    rules: Option<Arc<OutboundCache>>,
}

/// The documents a book may hold.
enum Stock {
    /// All of the first kb: the target says which.
    All {
        rows: Arc<Vec<DocRow>>,
        ext_map: ExtensionMap,
    },
    Chosen(Vec<Doc>),
}

/// Everything one book needs, owned, so that it can be made off the runtime.
pub(super) struct Job {
    /// In the form the ledger keeps.
    source: BookSource,
    shelves: Vec<Shelf>,
    stock: Stock,
    target: Target,
    author: Option<String>,
    language: Option<String>,
    /// What was decided here, for the notes of the plan.
    notes: Vec<String>,
    /// The settings that change the book, for its stamp.
    settings: String,
    /// Why a kb of the book does not follow its files at the moment.
    asleep: Option<String>,
}

impl Job {
    pub async fn open(state: &KbHandles, source: &BookSource) -> Result<Self, BookError> {
        // The configuration is never held over a question to a store: a save
        // that waits for it would hold up every other reader.
        let (defaults, reading) = {
            let config = state.config.read().await;
            let reading = match source {
                BookSource::New { kbs, .. } if kbs.is_empty() => for_reading(&config),
                _ => Vec::new(),
            };
            (config.ebook.clone().unwrap_or_default(), reading)
        };
        let picked = match source {
            BookSource::Target { kb, target } => of_target(state, kb, target).await?,
            BookSource::Lists { lists } => of_lists(state, lists).await?,
            BookSource::New {
                kbs,
                since,
                until,
                all,
            } => {
                let kbs = if kbs.is_empty() { &reading } else { kbs };
                of_new(state, kbs, &defaults, *since, *until, *all).await?
            }
        };
        let set = |value: Option<String>| value.filter(|v| !v.trim().is_empty());
        let (author, language) = (set(defaults.author), set(defaults.language));
        let mut shelves = Vec::with_capacity(picked.kbs.len());
        let mut asleep = None;
        let mut names = Vec::with_capacity(picked.kbs.len());
        for name in &picked.kbs {
            let (name, ctx) = corpus(state, name)?;
            if ctx.ingest.gate().paused() {
                asleep = Some(format!("the source of {name} is paused"));
            } else if state.paths.kb_deletes_held_file(name).exists() {
                asleep = Some(format!(
                    "many files of {name} are missing, and kb waits to be sure that they are gone"
                ));
            }
            names.push(name);
            shelves.push(Shelf {
                kb: name.as_str().to_string(),
                root: ctx.source_path.clone(),
                rules: ctx.outbound.clone(),
            });
        }
        let settings = {
            let config = state.config.read().await;
            let rules: Vec<_> = names
                .iter()
                .map(|name| {
                    let section = config.kb.get(*name);
                    (name.as_str(), section.and_then(|k| k.outbound.as_ref()))
                })
                .collect();
            serde_json::json!([author, language, rules]).to_string()
        };
        Ok(Self {
            source: picked.source,
            shelves,
            stock: picked.stock,
            target: picked.target,
            author,
            language,
            notes: picked.notes,
            settings,
            asleep,
        })
    }

    pub async fn plan(mut self) -> Result<Plan, BookError> {
        let notes = std::mem::take(&mut self.notes);
        let mut plan = self.run(|job| job.read(kb_ebook::plan)).await?;
        plan.notes.extend(notes);
        Ok(plan)
    }

    pub async fn starter(self) -> Result<String, BookError> {
        self.run(|job| job.read(kb_ebook::starter)).await
    }

    /// `known`: the pictures of the copy before this one.
    ///
    /// The documents are stamped before they are read: one that changes
    /// meanwhile makes the next stamp another one, never this one wrong. The
    /// pictures are known only afterwards, so one that changed just now is
    /// stamped as if it had changed since.
    pub async fn build(mut self, known: Vec<PathBuf>) -> Result<Made, BookError> {
        let notes = std::mem::take(&mut self.notes);
        self.run(move |job| {
            let (documents, _) = job.documents(&job.docs());
            let seen = with_pictures(&documents, &known, None);
            let begun = SystemTime::now() - UNSURE;
            let mut book = job.read(kb_ebook::build)?;
            // The ledger is JSON: a path that is not text has no place in it.
            book.pictures.retain(|path| path.to_str().is_some());
            let stamp = with_pictures(&documents, &book.pictures, Some(begun));
            let (documents, _) = job.documents(&job.docs());
            let after = with_pictures(&documents, &known, None);
            Ok(Made {
                book,
                source: job.source,
                stamp,
                seen: (after == seen).then_some(seen),
                notes,
            })
        })
        .await
    }

    /// The job again, and its stamp: another one as soon as a file, an entry
    /// or a setting of the book changed. No document is read for it. Instead of
    /// the stamp the reason to wait while the files cannot be trusted: the
    /// source is paused, or a document of the book is in the index and not on
    /// the disk, which may be one that went away.
    pub async fn look(
        self,
        pictures: Vec<PathBuf>,
    ) -> Result<(Self, Result<String, String>), BookError> {
        if let Some(why) = &self.asleep {
            let why = why.clone();
            return Ok((self, Err(why)));
        }
        tokio::task::spawn_blocking(move || {
            let (documents, missing) = self.documents(&self.docs());
            let stamp = match missing {
                Some(why) => Err(why),
                None => Ok(with_pictures(&documents, &pictures, None)),
            };
            (self, stamp)
        })
        .await
        .map_err(|e| join_failed(&e))
    }

    /// Run `make` on a blocking thread. The permit goes with the thread, so a
    /// caller that hangs up does not make room for another book while this one
    /// is still being read.
    async fn run<T: Send + 'static>(
        self,
        make: impl FnOnce(Self) -> Result<T, BookError> + Send + 'static,
    ) -> Result<T, BookError> {
        let permit = BOOKS
            .acquire()
            .await
            .expect("the semaphore is never closed");
        tokio::task::spawn_blocking(move || {
            let _held = permit;
            make(self)
        })
        .await
        .map_err(|e| join_failed(&e))?
    }

    fn read<T>(
        &self,
        make: impl FnOnce(&Input<'_>) -> Result<T, kb_ebook::Error>,
    ) -> Result<T, BookError> {
        self.read_of(&self.docs(), make)
    }

    fn read_of<T>(
        &self,
        docs: &[Doc],
        make: impl FnOnce(&Input<'_>) -> Result<T, kb_ebook::Error>,
    ) -> Result<T, BookError> {
        let sources: Vec<Source<'_>> = self
            .shelves
            .iter()
            .map(|shelf| Source {
                kb: &shelf.kb,
                root: &shelf.root,
                rules: shelf.rules.as_deref(),
            })
            .collect();
        Ok(make(&Input {
            sources: &sources,
            docs,
            target: self.target.clone(),
            author: self.author.as_deref(),
            language: self.language.as_deref(),
        })?)
    }

    /// Everything the book is made of but its pictures, as it is now, and which
    /// of its documents is not on the disk. A file that cannot be asked about is
    /// not a missing one: it is part of the stamp, and making the book says
    /// what is wrong with it.
    fn documents(&self, docs: &[Doc]) -> (String, Option<String>) {
        let mut hash = Sha256::new();
        hash.update(&self.settings);
        if let Target::Collection(collection) = &self.target {
            hash.update(format!("{collection:?}"));
            // The items count in this order, and the files below have none.
            for doc in docs {
                hash.update(&self.shelves[doc.source].kb);
                hash.update([0]);
                hash.update(&doc.rel);
                hash.update([0]);
            }
        }
        let mut missing = None;
        match self.read_of(docs, kb_ebook::watched) {
            Ok(mut files) => {
                files.sort();
                for (path, changed, length) in files {
                    hash_file(&mut hash, &path, changed, length);
                    // Zeros also stand for a manifest that is not there.
                    if (changed, length) == (0, 0) && missing.is_none() {
                        missing = self.missing(docs, &path);
                    }
                }
            }
            Err(e) => hash.update(e.detail),
        }
        (hex::encode(hash.finalize()), missing)
    }

    /// The reason to wait when `path` is one of `docs` and not on the disk.
    fn missing(&self, docs: &[Doc], path: &Path) -> Option<String> {
        let doc = docs
            .iter()
            .find(|doc| self.shelves[doc.source].root.join(&doc.rel) == path)?;
        matches!(path.try_exists(), Ok(false)).then(|| {
            let kb = &self.shelves[doc.source].kb;
            format!("{} is in the index of {kb}, but not on the disk", doc.rel)
        })
    }

    /// The documents `kb_ebook` may choose from: those the target names whose
    /// file does not lie outside the source folder. The paths are compared
    /// first: only what is left is looked up on the disk.
    fn docs(&self) -> Cow<'_, [Doc]> {
        let (rows, ext_map) = match &self.stock {
            Stock::Chosen(docs) => return Cow::Borrowed(docs),
            Stock::All { rows, ext_map } => (rows, ext_map),
        };
        let folder = match &self.target {
            Target::File(rel) => return Cow::Owned(vec![doc(0, rel.clone(), ext_map)]),
            Target::Folder(folder) => folder.as_str(),
            Target::Collection(_) => "",
        };
        let root = &self.shelves[0].root;
        let docs = rows
            .iter()
            .filter(|row| folder_matches(&row.folder, folder))
            .filter(|row| boundary::confine_source(root, &row.doc).is_ok())
            .map(|row| doc_rel_path(&row.doc.path, root))
            .filter(|rel| !rel.is_empty())
            .map(|rel| doc(0, rel, ext_map))
            .collect();
        Cow::Owned(docs)
    }
}

/// The stamp of a book: its documents, and the pictures in them. One that
/// changed between `begun` and now counts as changed again. A date to come says
/// nothing about that: it is taken as it is.
fn with_pictures(documents: &str, pictures: &[PathBuf], begun: Option<SystemTime>) -> String {
    let mut hash = Sha256::new();
    hash.update(documents);
    let mut pictures: Vec<&PathBuf> = pictures.iter().collect();
    pictures.sort();
    for path in pictures {
        // Zeros for one that is not there, as `kb_ebook::watched` has it.
        let (changed, length) = std::fs::metadata(path).map_or((0, 0), |file| {
            let changed = file.modified().unwrap_or(UNIX_EPOCH);
            if begun.is_some_and(|begun| begun <= changed && changed <= SystemTime::now()) {
                return (u64::MAX, u64::MAX);
            }
            let nanos = changed.duration_since(UNIX_EPOCH).unwrap_or_default();
            let nanos = u64::try_from(nanos.as_nanos()).unwrap_or(u64::MAX);
            (nanos, file.len())
        });
        hash_file(&mut hash, path, changed, length);
    }
    hex::encode(hash.finalize())
}

fn hash_file(hash: &mut Sha256, path: &Path, changed: u64, length: u64) {
    hash.update(path.as_os_str().as_encoded_bytes());
    hash.update([0]);
    hash.update(changed.to_le_bytes());
    hash.update(length.to_le_bytes());
}

fn join_failed(e: &tokio::task::JoinError) -> BookError {
    BookError::new(BookErrorKind::Internal, format!("ebook join failed: {e}"))
}

fn doc(source: usize, rel: String, ext_map: &ExtensionMap) -> Doc {
    Doc {
        source,
        markdown: ext_map.is_markdown(Path::new(&rel)),
        rel,
    }
}

fn corpus<'a>(state: &'a KbHandles, kb: &str) -> Result<(&'a KbName, &'a KbContext), BookError> {
    let name = KbName::new(kb)?;
    state
        .kbs
        .get_key_value(&name)
        .ok_or_else(|| BookError::new(BookErrorKind::NotFound, format!("there is no kb {name}")))
}

/// What one kind of source comes to.
struct Picked {
    source: BookSource,
    /// The kbs of the book, each once. `Doc::source` counts in it.
    kbs: Vec<String>,
    stock: Stock,
    target: Target,
    notes: Vec<String>,
}

// ------------------------------------------------------ a document or a folder

async fn of_target(state: &KbHandles, kb: &str, target: &str) -> Result<Picked, BookError> {
    let (name, ctx) = corpus(state, kb)?;
    let (rows, _edge_counts) = docs::gallery_snapshot(ctx).await?;
    let target = resolve(ctx, &rows, target).await?;
    let again = match &target {
        Target::Folder(folder) => format!("{folder}/"),
        Target::File(rel) => rel.clone(),
        Target::Collection(_) => unreachable!("a target is a file or a folder"),
    };
    let kb = name.as_str().to_string();
    Ok(Picked {
        source: BookSource::Target {
            kb: kb.clone(),
            target: again,
        },
        kbs: vec![kb],
        stock: Stock::All {
            rows,
            ext_map: ctx.ext_map.clone(),
        },
        target,
        notes: Vec::new(),
    })
}

/// What `target` names: a document by its id or its path, then a folder, then
/// a document by a file name that only one has. A slash at the end leaves only
/// the folder; `/` alone is the whole kb.
async fn resolve(ctx: &KbContext, rows: &[DocRow], target: &str) -> Result<Target, BookError> {
    let target = target.trim();
    if target.is_empty() {
        return Err(BookError::new(
            BookErrorKind::BadRequest,
            "target must name a document or a folder; `/` is the whole kb",
        ));
    }
    let only_folder = target.ends_with('/');
    let unknown = || {
        let what = if only_folder {
            "folder"
        } else {
            "document or folder"
        };
        BookError::new(
            BookErrorKind::NotFound,
            format!("no {what} {target:?} in {}", ctx.kb_name),
        )
    };
    if !only_folder {
        if let Some(row) = lookup::exact(ctx, target).await? {
            return document(ctx, &row);
        }
    }
    let path = boundary::normalize(Path::new(target.trim_start_matches('/')))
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
            Err(BookError::new(
                BookErrorKind::BadRequest,
                format!(
                    "{} documents are called {target:?}; give the path of one: {}{more}",
                    many.len(),
                    shown.join(", "),
                ),
            ))
        }
    }
}

/// `row` as a target, unless its file lies outside the corpus folder.
fn document(ctx: &KbContext, row: &DocSummary) -> Result<Target, BookError> {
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

// --------------------------------------------------------------- reading lists

/// One reading list with its documents.
struct Loaded<'a> {
    name: &'a KbName,
    ctx: &'a KbContext,
    row: ListRow,
    entries: Vec<ListEntryRow>,
    docs: HashMap<String, DocSummary>,
}

impl Loaded<'_> {
    /// Words of the list itself, under the rules of its own kb: the other kbs
    /// of the book do not know what must not leave this one.
    fn own(&self, text: &str) -> String {
        redact_text(text.trim(), self.ctx.outbound.as_deref())
    }
}

async fn load_list<'a>(state: &'a KbHandles, list: &ListRef) -> Result<Loaded<'a>, BookError> {
    let (name, ctx) = corpus(state, &list.kb)?;
    let row = ctx.storage.list_get(list.id.clone()).await?;
    let row = row.ok_or_else(|| {
        BookError::new(
            BookErrorKind::NotFound,
            format!("no reading list {:?} in {name}", list.id),
        )
    })?;
    let entries = ctx.storage.list_entries_for_list(row.id.clone()).await?;
    let ids = entries.iter().map(|e| e.artifact_id.clone()).collect();
    let docs = ctx.storage.get_by_ids(ids).await?;
    Ok(Loaded {
        name,
        ctx,
        row,
        entries,
        docs: docs.into_iter().map(|doc| (doc.id.clone(), doc)).collect(),
    })
}

async fn of_lists(state: &KbHandles, lists: &[ListRef]) -> Result<Picked, BookError> {
    let mut seen: Vec<&ListRef> = Vec::with_capacity(lists.len());
    for list in lists {
        if !seen.contains(&list) {
            seen.push(list);
        }
    }
    let mut asked: Vec<CorpusFut<'_, Result<Loaded<'_>, BookError>>> = Vec::new();
    for list in &seen {
        asked.push(Box::pin(load_list(state, list)));
    }
    // A list that cannot be read ends it: without it the book would be another.
    let loaded = buffered_join(asked, state.fanout_cap)
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
    let Some(first) = loaded.first() else {
        return Err(BookError::new(
            BookErrorKind::BadRequest,
            "`list` must name a reading list as `<kb>/<id>`",
        ));
    };

    let mut stock = Stockroom::default();
    let mut items: Vec<Item> = Vec::new();
    // For each item its list, and the lists that gave something.
    let mut list_of = Vec::new();
    let mut useful: Vec<usize> = Vec::new();
    // A document that is in the book whole, with its item: a second passage of
    // it adds only its note.
    let mut whole: HashMap<usize, usize> = HashMap::new();
    let mut left_out = Vec::new();
    let mut widened = Vec::new();
    for (at, list) in loaded.iter().enumerate() {
        let Loaded {
            name,
            ctx,
            row,
            entries,
            docs,
        } = list;
        for (i, entry) in entries.iter().enumerate() {
            let which = format!("entry {} of “{}”", i + 1, row.title);
            let Some(found) = docs.get(&entry.artifact_id) else {
                left_out.push(format!("{which} (its document is no longer in {name})"));
                continue;
            };
            if found.kb_category.as_deref() == Some(MEMORY_SESSION_CATEGORY) {
                left_out.push(format!("{which} (“{}” is a recorded session)", found.title));
                continue;
            }
            if boundary::confine_source(&ctx.source_path, found).is_err() {
                left_out.push(format!("{which} (its file is not in {name})"));
                continue;
            }
            let anchor = entry
                .anchor_json
                .as_deref()
                .and_then(|json| serde_json::from_str::<Anchor>(json).ok());
            let section = match anchor {
                Some(Anchor::Section { id, .. }) => Some(Section::Id(id)),
                Some(Anchor::Chapter { path }) => Some(Section::Heading(path)),
                Some(Anchor::Selection { .. }) => {
                    widened.push(found.title.clone());
                    None
                }
                Some(Anchor::File) | None => None,
            };
            let doc = stock.add(name, ctx, found);
            if useful.last() != Some(&at) {
                useful.push(at);
            }
            let note = entry
                .note
                .as_deref()
                .map(str::trim)
                .filter(|note| !note.is_empty())
                .map(str::to_string);
            if section.is_none() {
                if let Some(&there) = whole.get(&doc) {
                    let there = &mut items[there].note;
                    *there = match (there.take(), note) {
                        (Some(a), Some(b)) if a != b => Some(format!("{a} — {b}")),
                        (a, b) => a.or(b),
                    };
                    continue;
                }
                whole.insert(doc, items.len());
            }
            items.push(Item {
                doc,
                section,
                part: None,
                note,
            });
            list_of.push(at);
        }
    }
    if items.is_empty() {
        let title = &first.row.title;
        let why = if left_out.is_empty() {
            format!("the reading list “{title}” has no entries yet")
        } else {
            format!(
                "nothing in the reading list “{title}” can go into a book: {}",
                some_of(&left_out)
            )
        };
        return Err(BookError::new(BookErrorKind::BadRequest, why));
    }
    // A list that gave nothing does not speak for the book either.
    let useful: Vec<&Loaded<'_>> = useful.iter().map(|&at| &loaded[at]).collect();
    let title = &useful[0].row.title;
    let same_title = useful
        .iter()
        .all(|list| list.row.title.to_lowercase() == title.to_lowercase());
    if useful.len() > 1 {
        for (item, &at) in items.iter_mut().zip(&list_of) {
            let list = &loaded[at];
            item.part = Some(if same_title {
                list.name.as_str().to_string()
            } else {
                list.own(&list.row.title)
            });
        }
    }
    let title = useful[0].own(title);
    let description = useful
        .iter()
        .filter_map(|list| Some(list.own(list.row.description.as_deref()?)))
        .find(|text| !text.is_empty());
    let mut notes = Vec::new();
    if !left_out.is_empty() {
        notes.push(format!("Left out: {}.", some_of(&left_out)));
    }
    widened.sort();
    widened.dedup();
    if !widened.is_empty() {
        notes.push(format!(
            "The list marks only a passage, and the book has the whole document: {}.",
            some_of(&widened)
        ));
    }
    let lists: Vec<ListRef> = seen.into_iter().cloned().collect();
    let names: Vec<String> = lists.iter().map(|l| format!("{}/{}", l.kb, l.id)).collect();
    Ok(Picked {
        source: BookSource::Lists { lists },
        kbs: stock.kbs,
        stock: Stock::Chosen(stock.docs),
        target: Target::Collection(Collection {
            title,
            description,
            identity: format!("list:{}", names.join("+")),
            series: None,
            number: None,
            items,
        }),
        notes,
    })
}

/// The first ones by name, the others by number.
fn some_of(all: &[String]) -> String {
    let shown = &all[..all.len().min(LEFT_OUT_SHOWN)];
    let mut text = shown.join(", ");
    if all.len() > shown.len() {
        text.push_str(&format!(" and {} more", all.len() - shown.len()));
    }
    text
}

/// The documents of a collection, each once, with the kbs they come from.
#[derive(Default)]
struct Stockroom {
    kbs: Vec<String>,
    docs: Vec<Doc>,
    places: HashMap<(usize, String), usize>,
}

impl Stockroom {
    fn add(&mut self, kb: &KbName, ctx: &KbContext, row: &DocSummary) -> usize {
        let known = self.kbs.iter().position(|name| name == kb.as_str());
        let source = known.unwrap_or_else(|| {
            self.kbs.push(kb.as_str().to_string());
            self.kbs.len() - 1
        });
        let rel = doc_rel_path(&row.path, &ctx.source_path);
        let docs = &mut self.docs;
        *self.places.entry((source, rel.clone())).or_insert_with(|| {
            docs.push(doc(source, rel, &ctx.ext_map));
            docs.len() - 1
        })
    }
}

// ----------------------------------------------------------------- what is new

/// When kb saw it first, the place of its kb in the book, and the document.
type NewDoc<'a> = (i64, usize, &'a KbName, &'a KbContext, DocSummary);

async fn new_in<'a>(
    state: &'a KbHandles,
    kb: &str,
    place: usize,
    since: i64,
    until: i64,
) -> Result<Vec<NewDoc<'a>>, BookError> {
    let (name, ctx) = corpus(state, kb)?;
    let (rows, _edge_counts) = docs::gallery_snapshot(ctx).await?;
    // A row is indexed at or after its first time, so this keeps the question
    // to the store small.
    let rows: Vec<&DocSummary> = rows
        .iter()
        .map(|row| &row.doc)
        .filter(|doc| doc.indexed_at_unix.is_some_and(|t| t >= since))
        .filter(|doc| is_reading(doc))
        .collect();
    let ids = rows.iter().map(|doc| doc.id.clone()).collect();
    let first = ctx.storage.first_seen_for_ids(ids).await?;
    let mut found = Vec::new();
    for doc in rows {
        let Some(&seen) = first.get(&doc.id) else {
            continue;
        };
        if (since..=until).contains(&seen)
            && boundary::confine_source(&ctx.source_path, doc).is_ok()
        {
            found.push((seen, place, name, ctx, doc.clone()));
        }
    }
    Ok(found)
}

async fn of_new(
    state: &KbHandles,
    kbs: &[String],
    ebook: &EbookSection,
    since: i64,
    until: i64,
    all: bool,
) -> Result<Picked, BookError> {
    let filter = if all {
        Filter::default()
    } else {
        Filter::of(ebook)?
    };
    let mut names: Vec<String> = Vec::new();
    for kb in kbs {
        let (name, _) = corpus(state, kb)?;
        if !names.iter().any(|n| n == name.as_str()) {
            names.push(name.as_str().to_string());
        }
    }
    if names.is_empty() {
        return Err(BookError::new(
            BookErrorKind::BadRequest,
            "no kb here is for reading; name the ones to look into with `kb`",
        ));
    }
    let mut asked: Vec<CorpusFut<'_, Result<Vec<NewDoc<'_>>, BookError>>> = Vec::new();
    for (place, kb) in names.iter().enumerate() {
        asked.push(Box::pin(new_in(state, kb, place, since, until)));
    }
    // A kb that cannot be read ends it: a book without it would look whole.
    let mut found = Vec::new();
    for of_kb in buffered_join(asked, state.fanout_cap).await {
        found.extend(of_kb?);
    }
    let mut left_out = Vec::new();
    found.retain(|(_, _, name, ctx, doc)| {
        let path = format!(
            "{}/{}",
            name.as_str(),
            doc_rel_path(&doc.path, &ctx.source_path)
        );
        let reason = filter.leaves_out(&path, doc);
        left_out.extend(reason.map(|reason| (path, reason)));
        reason.is_none()
    });
    let mut notes = Vec::new();
    if !left_out.is_empty() {
        left_out.sort();
        notes.push(left_out_note(&left_out));
    }
    let (from, to) = (day(since), day(until));
    if found.is_empty() {
        let mut why = format!(
            "Nothing new {}in {} in this period ({}).",
            if left_out.is_empty() {
                ""
            } else {
                "for a book "
            },
            names.join(", "),
            period(from, to, Words::English)
        );
        for note in &notes {
            why.push(' ');
            why.push_str(note);
        }
        return Err(BookError::new(BookErrorKind::NothingNew, why));
    }
    // The newest stay when there are too many; then the order of reading.
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.4.path.cmp(&b.4.path)));
    let too_many = found.len().saturating_sub(NEW_SHOWN);
    found.truncate(NEW_SHOWN);
    found.sort_by(|a, b| (a.1, a.0, &a.4.path).cmp(&(b.1, b.0, &b.4.path)));

    let several = found.iter().any(|f| f.1 != found[0].1);
    let mut stock = Stockroom::default();
    let items = found
        .iter()
        .map(|(_, _, name, ctx, doc)| Item {
            doc: stock.add(name, ctx, doc),
            section: None,
            part: several.then(|| name.as_str().to_string()),
            note: None,
        })
        .collect();
    if too_many > 0 {
        notes.push(format!(
            "{too_many} more {} new in this period; the book has the newest {NEW_SHOWN}.",
            if too_many == 1 {
                "document is"
            } else {
                "documents are"
            }
        ));
    }
    let words = Words::of(ebook.language.as_deref());
    let mut identity = names.clone();
    identity.sort();
    Ok(Picked {
        source: BookSource::New {
            kbs: names,
            since,
            until,
            all,
        },
        kbs: stock.kbs,
        stock: Stock::Chosen(stock.docs),
        target: Target::Collection(Collection {
            title: format!("{}, {}", words.whats_new(), period(from, to, words)),
            description: None,
            identity: format!("new:{}:{from}/{to}", identity.join("+")),
            series: Some(words.whats_new().to_string()),
            number: Some(to.iso_week().week() as f32),
            items,
        }),
        notes,
    })
}

/// `Left out by [ebook] new_skip: 20 documents (libri/a.md, libri/b.md, …).`
fn left_out_note(left_out: &[(String, Reason)]) -> String {
    let shown = left_out.iter().take(LEFT_OUT_SHOWN);
    let mut names: Vec<&str> = shown.map(|(path, _)| path.as_str()).collect();
    if left_out.len() > names.len() {
        names.push("…");
    }
    format!(
        "Left out by {}: {} {} ({}).",
        reasons(left_out),
        left_out.len(),
        if left_out.len() == 1 {
            "document"
        } else {
            "documents"
        },
        names.join(", ")
    )
}

/// The kbs a person reads: those of the reader when it has some, else all but
/// the ones that hold memories, sessions or the terminal's uploads.
fn for_reading(config: &KbConfig) -> Vec<String> {
    let of_reader = &config.reader.corpora;
    let kbs = config.kb.iter().filter(|(name, section)| {
        if !of_reader.is_empty() {
            return of_reader.iter().any(|kb| kb == name.as_str());
        }
        let category = section.default_search_category.as_deref();
        section.memory_scope.is_none()
            && !name.as_str().starts_with("memory")
            && !name.as_str().starts_with("sessions")
            && !category.is_some_and(|c| c.starts_with("memory"))
            && config.terminal.files_kb() != Some(name.as_str())
    });
    kbs.map(|(name, _)| name.as_str().to_string()).collect()
}

fn is_reading(doc: &DocSummary) -> bool {
    let category = doc.kb_category.as_deref();
    !category.is_some_and(|c| c.starts_with("memory"))
        && !kb_core::notes::is_note(&doc.path, category)
}

/// When a day begins on this machine. Where the clocks skip midnight, the
/// first hour there is.
fn midnight(day: NaiveDate) -> i64 {
    (0..3)
        .filter_map(|hour| day.and_hms_opt(hour, 0, 0))
        .find_map(|time| time.and_local_timezone(Local).earliest())
        .map_or_else(
            || day.and_time(Default::default()).and_utc().timestamp(),
            |time| time.timestamp(),
        )
}

fn day(unix: i64) -> NaiveDate {
    DateTime::<Utc>::from_timestamp(unix, 0)
        .unwrap_or_default()
        .with_timezone(&Local)
        .date_naive()
}

/// The languages a book of new documents has a title in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Words {
    English,
    Italian,
}

impl Words {
    fn of(language: Option<&str>) -> Self {
        let primary = language.and_then(|tag| tag.trim().split(['-', '_']).next());
        if primary.is_some_and(|p| p.eq_ignore_ascii_case("it")) {
            Self::Italian
        } else {
            Self::English
        }
    }

    fn whats_new(self) -> &'static str {
        match self {
            Self::English => "What's new",
            Self::Italian => "Novità",
        }
    }

    fn month(self, day: NaiveDate) -> &'static str {
        let names = match self {
            Self::English => [
                "January",
                "February",
                "March",
                "April",
                "May",
                "June",
                "July",
                "August",
                "September",
                "October",
                "November",
                "December",
            ],
            Self::Italian => [
                "gennaio",
                "febbraio",
                "marzo",
                "aprile",
                "maggio",
                "giugno",
                "luglio",
                "agosto",
                "settembre",
                "ottobre",
                "novembre",
                "dicembre",
            ],
        };
        names[day.month0() as usize]
    }
}

/// `19–25 December 2026`, with only what differs said twice.
fn period(from: NaiveDate, to: NaiveDate, words: Words) -> String {
    let end = format!("{} {} {}", to.day(), words.month(to), to.year());
    if from == to {
        end
    } else if from.year() != to.year() {
        let start = format!("{} {} {}", from.day(), words.month(from), from.year());
        format!("{start} – {end}")
    } else if from.month() != to.month() {
        format!("{} {} – {end}", from.day(), words.month(from))
    } else {
        format!("{}–{end}", from.day())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn a_period_says_only_once_what_is_the_same() {
        let say = |from, to| period(from, to, Words::Italian);
        assert_eq!(
            say(date(2026, 12, 19), date(2026, 12, 25)),
            "19–25 dicembre 2026"
        );
        assert_eq!(
            say(date(2026, 11, 28), date(2026, 12, 4)),
            "28 novembre – 4 dicembre 2026"
        );
        assert_eq!(
            say(date(2026, 12, 28), date(2027, 1, 3)),
            "28 dicembre 2026 – 3 gennaio 2027"
        );
        let one = date(2026, 5, 1);
        assert_eq!(period(one, one, Words::of(Some("en-GB"))), "1 May 2026");
        assert_eq!(Words::of(Some("it-IT")), Words::Italian);
    }

    #[test]
    fn seven_days_are_today_and_the_six_before_it() {
        let today = date(2026, 12, 25);
        let source = BookSource::new_in(7, Vec::new(), false, today).unwrap();
        let BookSource::New { since, until, .. } = source else {
            unreachable!()
        };
        assert_eq!((day(since), day(until)), (date(2026, 12, 19), today));
        assert_eq!(day(since - 1), date(2026, 12, 18), "from its first second");
        assert_eq!(day(until + 1), date(2026, 12, 26), "to its last");
        for days in [0, 367] {
            let refused = BookSource::new_in(days, Vec::new(), false, today).unwrap_err();
            assert_eq!(refused.kind, BookErrorKind::BadRequest);
        }
    }

    /// The ledger of a kb that knew no filter is read as before.
    #[test]
    fn a_book_that_was_sent_before_there_were_filters_has_them_now() {
        let stored = r#"{"from":"new","kbs":["libri"],"since":1,"until":2}"#;
        let source: BookSource = serde_json::from_str(stored).unwrap();
        assert!(matches!(source, BookSource::New { all: false, .. }));
    }

    fn list_of(root: &Path, rels: &[&str]) -> Job {
        let docs = rels.iter().map(|rel| Doc {
            source: 0,
            rel: rel.to_string(),
            markdown: true,
        });
        let items = (0..rels.len()).map(|doc| Item {
            doc,
            section: None,
            part: None,
            note: None,
        });
        Job {
            source: BookSource::Lists { lists: Vec::new() },
            shelves: vec![Shelf {
                kb: "libri".into(),
                root: root.to_path_buf(),
                rules: None,
            }],
            stock: Stock::Chosen(docs.collect()),
            target: Target::Collection(Collection {
                title: "Da leggere".into(),
                description: None,
                identity: "list:libri/l_1".into(),
                series: None,
                number: None,
                items: items.collect(),
            }),
            author: None,
            language: None,
            notes: Vec::new(),
            settings: String::new(),
            asleep: None,
        }
    }

    /// A list keeps its order in the documents alone, and a disk that went
    /// away takes files that the index still has.
    #[tokio::test]
    async fn a_stamp_knows_the_order_and_waits_for_a_missing_document() {
        let tmp = tempfile::tempdir().unwrap();
        for rel in ["a.md", "b.md"] {
            std::fs::write(tmp.path().join(rel), "# Uno\n\nTesto.\n").unwrap();
        }
        let look = |rels: &[&str]| {
            let job = list_of(tmp.path(), rels);
            async move { job.look(Vec::new()).await.unwrap().1 }
        };
        let stamp = look(&["a.md", "b.md"]).await;
        assert!(stamp.is_ok());
        assert_eq!(look(&["a.md", "b.md"]).await, stamp);
        assert_ne!(look(&["b.md", "a.md"]).await, stamp);
        std::fs::remove_file(tmp.path().join("b.md")).unwrap();
        let why = look(&["a.md", "b.md"]).await.unwrap_err();
        assert!(why.contains("b.md") && why.contains("libri"), "{why}");
    }

    #[tokio::test]
    async fn a_missing_document_that_the_book_leaves_out_holds_nothing_up() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("novella")).unwrap();
        std::fs::write(root.join("novella/a.md"), "# Uno\n\nTesto.\n").unwrap();
        let row = |folder: &str, name: &str| DocRow {
            doc: DocSummary {
                path: root.join(folder).join(name).to_string_lossy().into_owned(),
                ..Default::default()
            },
            folder: folder.into(),
        };
        let look = || {
            let rows = vec![row("novella", "a.md"), row("novella/privato", "b.md")];
            let job = Job {
                stock: Stock::All {
                    rows: Arc::new(rows),
                    ext_map: ExtensionMap::default(),
                },
                target: Target::Folder("novella".into()),
                ..list_of(&root, &[])
            };
            async move { job.look(Vec::new()).await.unwrap().1 }
        };
        assert!(look().await.is_ok());
        std::fs::remove_file(root.join("novella/a.md")).unwrap();
        assert!(look().await.unwrap_err().contains("novella/a.md"));
    }

    #[test]
    fn what_is_for_reading_is_what_the_reader_shows_or_no_memory() {
        let kbs = |reader: &str| {
            let config = KbConfig::from_toml_str(&format!(
                "[kb.canon]\npath = \"/tmp/a\"\n[kb.libri]\npath = \"/tmp/b\"\n\
                 [kb.ricordi]\npath = \"/tmp/c\"\nmemory_scope = \"global\"\n\
                 [kb.sessions]\npath = \"/tmp/d\"\n{reader}"
            ))
            .unwrap();
            for_reading(&config)
        };
        assert_eq!(kbs(""), ["canon", "libri"]);
        assert_eq!(kbs("[reader]\ncorpora = [\"libri\"]\n"), ["libri"]);
    }
}
