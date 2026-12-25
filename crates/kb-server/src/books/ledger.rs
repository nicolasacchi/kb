//! The books kb sent to Folio: `<state>/ebooks.json`, schema `kb-ebooks/1`.
//!
//! Read once at boot and then from memory. Every change is written whole and
//! atomically before anybody sees it, by one writer at a time and off the
//! runtime. A file that cannot be read is never written over: a broken one is
//! put aside under a name of its own, and [`Ledger::lost`] says so.

use super::{BookError, BookErrorKind, BookSource};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, RwLock, Weak};

pub const SCHEMA: &str = "kb-ebooks/1";

/// One book as Folio has it from kb.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SentBook {
    /// The uuid of the book, without `urn:uuid:`. Folio knows it by this.
    pub key: String,
    /// What it is made from, in the form that stays the same: a path instead
    /// of an id, a slash after a folder.
    pub source: BookSource,
    pub title: String,
    /// The book's page in Folio.
    pub url: String,
    /// `kb_ebook::Ebook::digest` of the copy Folio has.
    pub digest: String,
    /// The files and the settings that copy was made from.
    #[serde(default)]
    pub stamp: String,
    /// The picture files of its documents, also those that were missing. Only
    /// a build finds them, and `stamp` counts them.
    #[serde(default)]
    pub pictures: Vec<PathBuf>,
    /// Unix seconds.
    pub first_sent: i64,
    pub last_sent: i64,
    /// Send it again when its documents change.
    #[serde(default)]
    pub keep: bool,
    #[serde(default)]
    pub pages: Vec<SentPage>,
    #[serde(default)]
    pub problem: Option<Problem>,
    /// Folio's `rev` of the notes that were read last.
    #[serde(default)]
    pub notes_rev: Option<String>,
    /// By Folio's id of the note.
    #[serde(default)]
    pub notes: BTreeMap<String, NoteLink>,
}

impl SentBook {
    /// Still kept, and Folio still has the copy it had when `seen` was read.
    /// What was found out about that copy is of no use for a newer one.
    pub(super) fn is_still(&self, seen: &SentBook) -> bool {
        self.keep && self.last_sent == seen.last_sent && self.stamp == seen.stamp
    }
}

/// One page of the book and the document it came from, in reading order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentPage {
    /// The name of the xhtml file in the EPUB.
    pub page: String,
    pub kb: String,
    /// The document's id in that kb.
    pub doc: String,
    /// Its path in the kb's source folder.
    pub rel: String,
    pub words: u32,
}

/// Why the book in Folio is older than its documents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub text: String,
    pub since: i64,
    /// Nothing happens until somebody does something about it.
    pub person: bool,
}

/// A note of Folio and the comment kb made of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteLink {
    pub kb: String,
    pub doc: String,
    /// `None` when the note is left alone for good.
    pub comment: Option<String>,
    pub hash: String,
}

pub(super) type Books = BTreeMap<String, SentBook>;

#[derive(Deserialize)]
struct File {
    schema: String,
    books: Vec<SentBook>,
}

#[derive(Serialize)]
struct FileRef<'a> {
    schema: &'static str,
    books: Vec<&'a SentBook>,
}

pub struct Ledger {
    file: PathBuf,
    books: Arc<RwLock<Arc<Books>>>,
    writing: Arc<tokio::sync::Mutex<()>>,
    /// One for each book that is on its way to Folio.
    turns: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    lost: Option<String>,
    /// The file is there but could not be read or moved: writing would destroy
    /// what it holds.
    closed: bool,
}

/// The ledgers in use, by their file.
static OPEN: LazyLock<Mutex<HashMap<PathBuf, Weak<Ledger>>>> = LazyLock::new(Mutex::default);

impl Ledger {
    /// The one ledger of `file` in this process. A restart in the process may
    /// come while a send still goes on: it writes to the ledger the new daemon
    /// reads, not to a second one that would undo what the other wrote.
    pub fn shared(file: PathBuf) -> Arc<Self> {
        let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ledger) = open.get(&file).and_then(Weak::upgrade) {
            return ledger;
        }
        open.retain(|_, ledger| ledger.strong_count() > 0);
        let ledger = Arc::new(Self::open(file.clone()));
        open.insert(file, Arc::downgrade(&ledger));
        ledger
    }

    /// Reads `file`. Never fails: see [`Ledger::lost`].
    fn open(file: PathBuf) -> Self {
        let (books, lost, closed) = match load(&file) {
            Ok(books) => (books, None, false),
            Err(why) => match &why.aside {
                Some(aside) => (Books::new(), Some(why.text(aside)), false),
                None => (Books::new(), Some(why.text(&file)), true),
            },
        };
        if let Some(lost) = &lost {
            tracing::warn!(file = %file.display(), "{lost}");
        }
        Self {
            file,
            books: Arc::new(RwLock::new(Arc::new(books))),
            writing: Arc::default(),
            turns: Mutex::default(),
            lost,
            closed,
        }
    }

    /// A sentence for a person when the file could not be read at boot.
    pub fn lost(&self) -> Option<&str> {
        self.lost.as_deref()
    }

    fn now(&self) -> Arc<Books> {
        self.books.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Every book, by key.
    pub fn all(&self) -> Vec<SentBook> {
        self.now().values().cloned().collect()
    }

    pub fn get(&self, key: &str) -> Option<SentBook> {
        self.now().get(key).cloned()
    }

    /// Wait until no other send of this book is on its way. Held over the
    /// upload and the write after it, so that the ledger tells of the copy
    /// that reached Folio last.
    pub(super) async fn turn(&self, key: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let turn = {
            let mut turns = self.turns.lock().unwrap_or_else(|e| e.into_inner());
            turns.retain(|_, turn| Arc::strong_count(turn) > 1);
            turns.entry(key.to_string()).or_default().clone()
        };
        turn.lock_owned().await
    }

    /// Change one book. `None` when kb never sent it, or forgot it.
    pub async fn update<T: Send + 'static>(
        &self,
        key: &str,
        change: impl FnOnce(&mut SentBook) -> T + Send + 'static,
    ) -> Result<Option<T>, BookError> {
        let key = key.to_string();
        self.write(move |books| books.get_mut(&key).map(change))
            .await
    }

    /// Put in what `change` makes of the book `key`, or of nothing when kb does
    /// not know it. `None` leaves it out. `change` also sees the other books.
    pub(super) async fn record(
        &self,
        key: String,
        change: impl FnOnce(Option<SentBook>, &mut Books) -> Option<SentBook> + Send + 'static,
    ) -> Result<Option<SentBook>, BookError> {
        self.write(move |books| {
            let book = change(books.remove(&key), books)?;
            books.insert(key, book.clone());
            Some(book)
        })
        .await
    }

    /// kb no longer knows the book. `false` when it did not before.
    pub async fn forget(&self, key: &str) -> Result<bool, BookError> {
        let key = key.to_string();
        self.write(move |books| books.remove(&key).is_some()).await
    }

    /// The write belongs to the blocking thread, lock included: a caller that
    /// goes away leaves the file and the memory the same.
    async fn write<T: Send + 'static>(
        &self,
        change: impl FnOnce(&mut Books) -> T + Send + 'static,
    ) -> Result<T, BookError> {
        if self.closed {
            let why = self.lost.clone().unwrap_or_default();
            return Err(BookError::new(BookErrorKind::Internal, why));
        }
        let guard = self.writing.clone().lock_owned().await;
        let (file, books) = (self.file.clone(), self.books.clone());
        let written = tokio::task::spawn_blocking(move || {
            let _one_writer = guard;
            let before = books.read().unwrap_or_else(|e| e.into_inner()).clone();
            let mut after = Books::clone(&before);
            let answer = change(&mut after);
            if after != *before {
                save(&file, &after)?;
                *books.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(after);
            }
            Ok(answer)
        })
        .await;
        match written {
            Ok(written) => written.map_err(|e: kb_core::Error| {
                BookError::new(
                    BookErrorKind::Internal,
                    format!("the list of sent books cannot be written: {e}"),
                )
            }),
            Err(e) => Err(BookError::new(
                BookErrorKind::Internal,
                format!("the list of sent books was not written: {e}"),
            )),
        }
    }
}

struct Unread {
    why: String,
    /// Where the broken file went.
    aside: Option<PathBuf>,
}

impl Unread {
    fn text(&self, file: &Path) -> String {
        let what = if self.aside.is_some() {
            "It was put aside, and kb starts a new list. A book that is sent again is on it"
        } else {
            "Until it can be read, kb sends no book by itself and remembers no new one"
        };
        format!(
            "The list of the books sent to Folio cannot be read ({}). {what}. The file is {}.",
            self.why,
            file.display()
        )
    }
}

fn load(file: &Path) -> Result<Books, Unread> {
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Books::new()),
        Err(e) => {
            return Err(Unread {
                why: e.to_string(),
                aside: None,
            })
        }
    };
    let why = match serde_json::from_slice::<File>(&bytes) {
        Ok(read) if read.schema == SCHEMA => {
            let books = read.books.into_iter();
            return Ok(books.map(|book| (book.key.clone(), book)).collect());
        }
        Ok(read) => format!("its schema is {:?}, not {SCHEMA:?}", read.schema),
        Err(e) => e.to_string(),
    };
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".broken-{}", chrono::Utc::now().timestamp()));
    let aside = file.with_file_name(name);
    let moved = std::fs::rename(file, &aside);
    Err(Unread {
        why,
        aside: moved.is_ok().then_some(aside),
    })
}

fn save(file: &Path, books: &Books) -> kb_core::Result<()> {
    let bytes = serde_json::to_vec_pretty(&FileRef {
        schema: SCHEMA,
        books: books.values().collect(),
    })
    .map_err(|e| kb_core::Error::Serde(e.to_string()))?;
    kb_core::fsx::write_atomic_private(file, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(key: &str) -> SentBook {
        SentBook {
            key: key.into(),
            source: BookSource::Target {
                kb: "libri".into(),
                target: "faro/".into(),
            },
            title: "Il faro spento".into(),
            url: "https://folio.example.com/books/abc".into(),
            digest: "d".into(),
            stamp: "s".into(),
            pictures: Vec::new(),
            first_sent: 1,
            last_sent: 2,
            keep: true,
            pages: Vec::new(),
            problem: None,
            notes_rev: None,
            notes: BTreeMap::new(),
        }
    }

    #[tokio::test]
    async fn a_book_is_there_after_a_restart_and_gone_once_forgotten() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("ebooks.json");
        let ledger = Ledger::open(file.clone());
        ledger
            .record("k".into(), |_, _| Some(book("k")))
            .await
            .unwrap();
        ledger.update("k", |b| b.last_sent = 9).await.unwrap();
        let again = Ledger::open(file.clone());
        assert_eq!(again.get("k").unwrap().last_sent, 9);
        assert_eq!(again.lost(), None);
        assert!(again.forget("k").await.unwrap());
        assert!(!again.forget("k").await.unwrap());
        assert!(Ledger::open(file).all().is_empty());
    }

    /// A send that began before a restart in the process ends after it.
    #[tokio::test]
    async fn two_daemons_on_one_file_write_to_one_ledger() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("ebooks.json");
        let old = Ledger::shared(file.clone());
        let new = Ledger::shared(file.clone());
        new.record("a".into(), |_, _| Some(book("a")))
            .await
            .unwrap();
        old.record("b".into(), |_, _| Some(book("b")))
            .await
            .unwrap();
        new.update("a", |b| b.last_sent = 9).await.unwrap();
        assert_eq!(new.all().len(), 2);
        drop((old, new));
        // From the file again, once nobody holds it.
        let later = Ledger::shared(file);
        assert_eq!(later.get("a").unwrap().last_sent, 9);
        assert!(later.get("b").is_some());
    }

    #[tokio::test]
    async fn changes_at_the_same_time_are_all_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let ledger = Arc::new(Ledger::open(tmp.path().join("ebooks.json")));
        ledger
            .record("k".into(), |_, _| Some(book("k")))
            .await
            .unwrap();
        let all = (0..20).map(|_| {
            let ledger = ledger.clone();
            tokio::spawn(async move { ledger.update("k", |b| b.last_sent += 1).await.unwrap() })
        });
        for one in all.collect::<Vec<_>>() {
            one.await.unwrap();
        }
        assert_eq!(ledger.get("k").unwrap().last_sent, 22);
    }

    #[tokio::test]
    async fn a_broken_file_is_put_aside_with_all_it_holds_and_named() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("ebooks.json");
        for broken in [
            "{\"schema\":\"kb-eb",
            "{\"schema\":\"kb-ebooks/9\",\"books\":[]}",
        ] {
            std::fs::write(&file, broken).unwrap();
            let ledger = Ledger::open(file.clone());
            let lost = ledger.lost().expect("it is said").to_string();
            let aside = std::fs::read_dir(tmp.path())
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| *path != file)
                .expect("the old file is still there");
            assert!(lost.contains(aside.to_str().unwrap()), "{lost}");
            assert_eq!(std::fs::read_to_string(&aside).unwrap(), broken);
            // The new list works.
            ledger
                .record("k".into(), |_, _| Some(book("k")))
                .await
                .unwrap();
            assert_eq!(Ledger::open(file.clone()).all().len(), 1);
            std::fs::remove_file(aside).unwrap();
        }
    }

    /// A folder in its place stands for a file that is there and cannot be read.
    #[tokio::test]
    async fn a_file_that_cannot_be_read_is_not_written_over() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("ebooks.json");
        std::fs::create_dir(&file).unwrap();
        let ledger = Ledger::open(file.clone());
        assert!(ledger.lost().is_some());
        assert!(ledger
            .record("k".into(), |_, _| Some(book("k")))
            .await
            .is_err());
        assert!(file.is_dir() && ledger.all().is_empty());
    }
}
