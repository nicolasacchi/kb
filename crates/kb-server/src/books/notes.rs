//! What the reader underlined and wrote in a book, as comments on the
//! sentences of the documents it was made from.
//!
//! A typed note becomes an open comment. A bare underline becomes a private
//! one, with the passage in its text: it asks nobody for anything. Both are the
//! reader's own (`[ebook] notes_for`), with the time they were made.
//!
//! The ledger remembers which comment came of which note, and how both were
//! then ([`Mark`]). So only news is written, and a comment that was touched in
//! kb is never changed, removed or made again from here.

use super::folio::BookNotes;
use super::ledger::{NoteLink, SentBook};
use super::{BookError, BookErrorKind, Folio, FolioNote, FolioNoteWhere};
use crate::routes::reader_comments::{clean_quote, clean_text, compose_body, neutralise};
use crate::routes::{boundary, comments};
use crate::state::KbHandles;
use chrono::{DateTime, Utc};
use kb_core::review::{
    self, letters_of, Anchor, Author, Comment, Lookup, NewComment, QuotePage, ReviewFile,
};
use kb_core::types::KbName;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;

/// What was last said to be wrong, by what it is about: the same trouble comes
/// back with every pass, and is worth one line in the log.
static SAID: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

fn say_once(about: &str, title: &str, trouble: &str) {
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.get(about).is_some_and(|before| before == trouble) {
        return;
    }
    tracing::warn!(title, "ebook notes: {trouble}");
    said.insert(about.to_string(), trouble.to_string());
}

fn settled(about: &str) {
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    said.remove(about);
}

/// Bring the notes of every sent book up to date, once. What does not work is
/// logged and left for the next pass.
pub async fn pass(state: &KbHandles) {
    let user = {
        let config = state.config.read().await;
        let user = config.ebook.as_ref().and_then(|e| e.notes_user());
        user.map(str::to_string)
    };
    let Some(user) = user else { return };
    let sent = state.books.all();
    if sent.is_empty() {
        return;
    }
    match read_all(state, &user, sent).await {
        Ok(()) => settled("Folio"),
        Err(e) if e.kind == BookErrorKind::FolioAway => {
            tracing::debug!(error = %e, "ebook notes: later");
        }
        Err(e) => say_once("Folio", "", &e.detail),
    }
}

async fn read_all(state: &KbHandles, user: &str, sent: Vec<SentBook>) -> Result<(), BookError> {
    let folio = Folio::configured(state).await?;
    let library = folio.library().await?;
    for book in sent {
        // A book that was deleted in Folio takes its notes along there. Here
        // they stay.
        let Some(there) = library.iter().find(|b| b.key == book.key) else {
            continue;
        };
        let rev = &there.notes.rev;
        let none = there.notes.count == 0 && book.notes.is_empty();
        if none || rev.is_empty() || book.notes_rev.as_ref() == Some(rev) {
            continue;
        }
        let read = match folio.notes(&book.key).await {
            Ok(notes) => bring(state, user, &book, notes, rev.clone()).await,
            Err(e) => Err(e),
        };
        match read {
            Ok(()) => settled(&book.key),
            Err(e) => {
                say_once(&book.key, &book.title, &e.detail);
                if e.kind == BookErrorKind::FolioAway {
                    // Only this book, or all of Folio? Then this is the end.
                    folio.library().await?;
                }
            }
        }
    }
    Ok(())
}

/// A note as it is to stand in kb.
struct Wanted {
    note: String,
    made: DateTime<Utc>,
    /// What the comment says: the note, or that this was underlined.
    said: String,
    quote: String,
    /// The place in the book, for when the passage may not be quoted.
    place: String,
    private: bool,
    /// `None` leaves the comment where it is.
    anchor: Option<Anchor>,
    /// Everybody who reads the document may read the passage: it is from there.
    /// `None`: as it was.
    quotable: Option<bool>,
    /// Of the passage and of what is said about it.
    marks: [String; 2],
}

impl Wanted {
    fn new(note: &FolioNote, book: &SentBook) -> Self {
        let typed = clean_text(note.note.as_deref().unwrap_or_default());
        let private = typed.is_empty();
        let said = match note.place {
            _ if !private => typed,
            FolioNoteWhere::Kindle => "Underlined on the Kindle".to_string(),
            FolioNoteWhere::Web => "Underlined in Folio".to_string(),
        };
        let now = Utc::now();
        let made = DateTime::parse_from_rfc3339(&note.made_at)
            .map_or(now, |made| made.with_timezone(&Utc).min(now));
        let marks = [
            // By its letters: another edition of the book has other quotes.
            fingerprint(letters_of(&note.text).as_bytes()),
            fingerprint(said.as_bytes()),
        ];
        let title = clean_quote(&book.title);
        let place = match note.share {
            Some(share) => {
                let percent = (share.clamp(0.0, 1.0) * 100.0).round();
                format!("In “{title}”, about {percent} % in")
            }
            None => format!("In “{title}”"),
        };
        Self {
            note: note.id.clone(),
            made,
            said,
            quote: clean_quote(&note.text),
            place,
            private,
            anchor: None,
            quotable: None,
            marks,
        }
    }

    /// A private comment always holds the passage: its reader sees it in the
    /// list of comments only. A public one does when it stands on no sentence.
    fn body(&self, anchor: &Anchor, private: bool, quotable: bool) -> String {
        if !private && *anchor != Anchor::File {
            compose_body(&self.said, "")
        } else if private || quotable {
            compose_body(&self.said, &self.quote)
        } else {
            neutralise(&format!("{}\n\n{}", self.place, self.said))
        }
    }

    fn mark(&self, body: &str, private: bool, quotable: bool) -> Mark {
        let [passage, said] = self.marks.clone();
        Mark {
            passage,
            said,
            comment: comment_mark(body, private, None, true, &[], 0),
            quotable,
        }
    }
}

/// [`NoteLink::hash`]: how a note and its comment were when they were last
/// the same.
struct Mark {
    passage: String,
    said: String,
    comment: String,
    /// See [`Wanted::quotable`].
    quotable: bool,
}

impl Mark {
    fn of(hash: &str) -> Self {
        let mut parts = hash.split('.').map(str::to_string);
        let mut next = || parts.next().unwrap_or_default();
        Self {
            passage: next(),
            said: next(),
            comment: next(),
            quotable: next() == "q",
        }
    }

    fn hash(&self) -> String {
        let quotable = if self.quotable { "q" } else { "" };
        format!("{}.{}.{}.{quotable}", self.passage, self.said, self.comment)
    }
}

fn fingerprint(bytes: &[u8]) -> String {
    hex::encode(&Sha256::digest(bytes)[..8])
}

/// Everything the reader can change about a comment, except where it stands:
/// an agent moves an anchor along with the text it edits.
fn comment_mark(
    body: &str,
    private: bool,
    edited: Option<DateTime<Utc>>,
    open: bool,
    tags: &[String],
    attachments: usize,
) -> String {
    let parts = serde_json::json!([body, private, edited, open, tags, attachments]);
    fingerprint(parts.to_string().as_bytes())
}

fn mark_of(c: &Comment) -> String {
    comment_mark(
        &c.body,
        c.private,
        c.edited_at,
        c.is_open(),
        &c.tags,
        c.attachments.len(),
    )
}

/// What happens to one document's comments.
enum Act {
    Add(Wanted),
    Follow(Wanted, NoteLink),
    Remove(String, NoteLink),
}

/// The links of some notes after a write. `None` forgets one.
type Links = BTreeMap<String, Option<NoteLink>>;

async fn bring(
    state: &KbHandles,
    user: &str,
    book: &SentBook,
    there: BookNotes,
    rev: String,
) -> Result<(), BookError> {
    let notes = there.notes;
    let mut acts: BTreeMap<(KbName, String), Vec<Act>> = BTreeMap::new();
    let mut unplaced = Vec::new();
    // Whether every note was dealt with. If not, the next pass reads them again.
    let mut complete = true;
    for note in &notes {
        let wanted = Wanted::new(note, book);
        let Some(link) = book.notes.get(&note.id) else {
            unplaced.push((note.clone(), wanted, None));
            continue;
        };
        let Mark { passage, said, .. } = Mark::of(&link.hash);
        if link.comment.is_none() || wanted.marks == [passage.as_str(), said.as_str()] {
            continue;
        }
        let Some(at) = home(state, link).await else {
            complete = false;
            continue;
        };
        if wanted.marks[0] == passage {
            let act = Act::Follow(wanted, link.clone());
            acts.entry(at).or_default().push(act);
        } else {
            unplaced.push((note.clone(), wanted, Some((at, link.clone()))));
        }
    }
    if let Some(withheld) = &there.withheld {
        let given = notes.iter().map(|n| &n.id);
        let still: HashSet<&str> = given.chain(withheld).map(String::as_str).collect();
        for (note, link) in &book.notes {
            if link.comment.is_none() || still.contains(note.as_str()) {
                continue;
            }
            let Some(at) = home(state, link).await else {
                complete = false;
                continue;
            };
            let act = Act::Remove(note.clone(), link.clone());
            acts.entry(at).or_default().push(act);
        }
    }

    if !unplaced.is_empty() {
        let shelf = Shelf::of(state, book).await;
        let (placed, all) = tokio::task::spawn_blocking(move || shelf.place(unplaced))
            .await
            .map_err(|e| BookError::new(BookErrorKind::Internal, e.to_string()))?;
        complete &= all;
        for (at, act) in placed {
            acts.entry(at).or_default().push(act);
        }
    }
    let waiting = format!("{} waits", book.key);
    if complete {
        settled(&waiting);
    } else {
        say_once(
            &waiting,
            &book.title,
            "some notes wait, because a document of this book cannot be read now",
        );
    }

    let mut taken: HashSet<String> = book
        .notes
        .values()
        .filter_map(|link| link.comment.clone())
        .collect();
    let mut links = Links::new();
    for ((kb, doc), acts) in acts {
        let about = format!("{} {kb}/{doc}", book.key);
        match write(state, user, &kb, &doc, acts, &mut taken).await {
            Ok(written) => {
                settled(&about);
                links.extend(written);
            }
            Err(e) => {
                complete = false;
                let trouble = format!("comments of {kb}/{doc} not written: {e}");
                say_once(&about, &book.title, &trouble);
            }
        }
    }
    let change = move |book: &mut SentBook| {
        for (note, link) in links {
            match link {
                Some(link) => book.notes.insert(note, link),
                None => book.notes.remove(&note),
            };
        }
        if complete {
            book.notes_rev = Some(rev);
        }
    };
    state.books.update(&book.key, change).await?;
    Ok(())
}

/// Whether what the index and the folder of `kb` say can be believed now: it is
/// neither paused nor waiting to be sure that missing files are gone.
fn is_awake(state: &KbHandles, kb: &KbName) -> bool {
    state.kbs.get(kb).is_some_and(|ctx| {
        !ctx.ingest.gate().paused() && !state.paths.kb_deletes_held_file(kb).exists()
    })
}

/// The document a comment stands on, under its id of today. `None` when its
/// kb is not there now.
async fn home(state: &KbHandles, link: &NoteLink) -> Option<(KbName, String)> {
    let kb = KbName::new(&link.kb).ok()?;
    if !is_awake(state, &kb) {
        return None;
    }
    let doc = comments::current_id(state, &kb, &link.doc).await;
    Some((kb, doc))
}

/// Do `acts` to the comments of one document, in one write.
async fn write(
    state: &KbHandles,
    user: &str,
    kb: &KbName,
    doc: &str,
    acts: Vec<Act>,
    taken: &mut HashSet<String>,
) -> kb_core::Result<Links> {
    let Some(ctx) = state.kbs.get(kb) else {
        return Err(kb_core::Error::NotFound(format!("kb {kb}")));
    };
    let lock = state.review_lock_for(kb);
    let guard = lock.lock().await;
    let doc = comments::current_id(state, kb, doc).await;
    let path = state.paths.kb_review_file(kb, &doc);
    let mut file = match review::load(&path)? {
        Some(file) => file,
        None => {
            let row = ctx.storage.get_by_id(doc.clone()).await?;
            let title = row.map(|row| row.title).unwrap_or_default();
            ReviewFile::empty_skeleton(kb, &doc, &title)
        }
    };
    let before = comments::public_fingerprint(&file);
    let mut done = Done::default();
    let link = |comment: Option<String>, mark: &Mark| NoteLink {
        kb: kb.to_string(),
        doc: doc.clone(),
        comment,
        hash: mark.hash(),
    };
    let mut links = Links::new();
    for act in acts {
        let (note, link) = match act {
            Act::Add(wanted) => {
                let (id, mark) = add(&mut file, &doc, user, &wanted, taken, &mut done);
                taken.insert(id.clone());
                (wanted.note, Some(link(Some(id), &mark)))
            }
            Act::Follow(wanted, old) => {
                let (comment, mark) = follow(&mut file, &wanted, &old, &mut done);
                (wanted.note, Some(link(comment, &mark)))
            }
            Act::Remove(note, old) => {
                let gone = remove(&mut file, &old, &mut done);
                let kept = (!gone).then(|| link(None, &Mark::of(&old.hash)));
                (note, kept)
            }
        };
        links.insert(note, link);
    }
    if done.changed {
        review::save_atomic(&path, &file, None)?;
    }
    let stale = kb_core::anchors::sidecar_path(&state.paths.kb_review_dir(kb));
    for comment in &done.moved {
        if let Err(e) = kb_core::anchors::prune_if_resolved(&stale, &doc, comment, true) {
            tracing::warn!(kb = %kb, error = %e, "ebook notes: stale-anchor list not updated");
        }
    }
    drop(guard);
    comments::emit_updated_gated(state, kb, &doc, &before, &file, Some(user));
    for comment in &done.published {
        comments::record_comment_history(ctx, kb, &doc, comment, user).await;
    }
    // The history has no private rows. When one stays, the links are not
    // written down, so the next pass comes here again.
    for comment in done.hidden {
        ctx.storage
            .history_forget_comment(doc.clone(), comment)
            .await?;
    }
    Ok(links)
}

/// What a write did, by comment id.
#[derive(Default)]
struct Done {
    changed: bool,
    /// New for everybody.
    published: Vec<String>,
    /// Private, and perhaps public before.
    hidden: Vec<String>,
    /// Stand somewhere else now, or nowhere.
    moved: Vec<String>,
}

/// The comment of a note that has none yet. One that is there already is taken
/// over: it was written when the ledger was not, or the ledger was lost.
fn add(
    file: &mut ReviewFile,
    doc: &str,
    user: &str,
    wanted: &Wanted,
    taken: &HashSet<String>,
    done: &mut Done,
) -> (String, Mark) {
    let anchor = wanted.anchor.clone().unwrap_or(Anchor::File);
    let quotable = wanted.quotable.unwrap_or_default();
    let body = wanted.body(&anchor, wanted.private, quotable);
    let mark = wanted.mark(&body, wanted.private, quotable);
    let on_document = anchor == Anchor::File;
    let mut there = file.comments.iter().filter(|c| {
        c.user.as_deref() == Some(user)
            && c.author == Author::You
            && c.created_at == wanted.made
            && c.anchor == anchor
            // Many comments stand on the whole document, and an import gives
            // one time to all the notes that come without. The text holds the
            // passage or the place in the book.
            && (!on_document || c.body == body)
            && !taken.contains(&c.id)
    });
    let same_words = there.clone().find(|c| c.body == body);
    if let Some(there) = same_words.or_else(|| there.next()) {
        return (there.id.clone(), mark);
    }
    let id = file
        .add_comment(NewComment {
            file: doc.to_string(),
            file_label: "main".to_string(),
            anchor,
            author: Author::You,
            body,
            choices: Vec::new(),
            attachments: Vec::new(),
            user: Some(user.to_string()),
            tags: Vec::new(),
            private: wanted.private,
        })
        .id
        .clone();
    if let Some(c) = file.comments.last_mut() {
        c.created_at = wanted.made;
    }
    done.changed = true;
    if !wanted.private {
        done.published.push(id.clone());
    }
    (id, mark)
}

/// The comment after its note changed, unless it was touched in kb: then it
/// is let go, with no id in the link.
fn follow(
    file: &mut ReviewFile,
    wanted: &Wanted,
    old: &NoteLink,
    done: &mut Done,
) -> (Option<String>, Mark) {
    let before = Mark::of(&old.hash);
    let quotable = wanted.quotable.unwrap_or(before.quotable);
    let there = file
        .comments
        .iter_mut()
        .find(|c| old.comment.as_ref() == Some(&c.id));
    let Some(c) = there else {
        return (None, wanted.mark("", wanted.private, quotable));
    };
    let anchor = wanted.anchor.clone().unwrap_or_else(|| c.anchor.clone());
    // Making a comment public shows what was answered to it in private. That is
    // for its reader to decide.
    let private = wanted.private || (c.private && !c.replies.is_empty());
    let body = wanted.body(&anchor, private, quotable);
    let mark = wanted.mark(&body, private, quotable);
    let now = mark_of(c);
    if now != before.comment && now != mark.comment {
        return (None, mark);
    }
    // Also when the comment is private already: the pass that made it so may
    // have ended before it came to the history.
    if private && before.comment != mark.comment {
        done.hidden.push(c.id.clone());
    }
    let moved = c.anchor != anchor;
    if now != mark.comment || moved {
        c.body = body;
        c.anchor = anchor;
        let was_private = std::mem::replace(&mut c.private, private);
        done.changed = true;
        if moved {
            done.moved.push(c.id.clone());
        }
        if was_private && !private {
            done.published.push(c.id.clone());
        }
    }
    (Some(c.id.clone()), mark)
}

/// Take out the comment of a note that is gone. `false` when it was touched,
/// answered or deleted in kb: that stays as it is, should the note come back.
fn remove(file: &mut ReviewFile, old: &NoteLink, done: &mut Done) -> bool {
    let at = file
        .comments
        .iter()
        .position(|c| old.comment.as_ref() == Some(&c.id));
    let Some(at) = at else { return false };
    let c = &file.comments[at];
    if !c.replies.is_empty() || mark_of(c) != Mark::of(&old.hash).comment {
        return false;
    }
    let c = file.comments.remove(at);
    done.changed = true;
    done.moved.push(c.id);
    true
}

/// The documents of one book, to look a passage up in.
struct Shelf {
    docs: Vec<Volume>,
    /// Everything in the book is of one kb.
    one_kb: bool,
}

struct Volume {
    kb: KbName,
    id: String,
    path: PathBuf,
    markdown: bool,
    /// The parts of the book it takes up, each from and to, 0 to 1.
    parts: Vec<(f64, f64)>,
    /// Read when it is first needed. `Some(None)` cannot be read now, which
    /// says nothing about what is in it.
    page: Option<Option<QuotePage>>,
}

/// A note, how it is to stand in kb, and its comment if it has one.
type Unplaced = (FolioNote, Wanted, Option<((KbName, String), NoteLink)>);

/// Where a new note belongs: the document, the place in it, and whether the
/// passage may be quoted there.
type Place = (usize, Anchor, bool);

impl Shelf {
    async fn of(state: &KbHandles, book: &SentBook) -> Self {
        let total: u64 = book.pages.iter().map(|p| u64::from(p.words)).sum();
        let mut parts: BTreeMap<(&str, &str), Vec<(f64, f64)>> = BTreeMap::new();
        let mut order = Vec::new();
        let mut words = 0;
        for page in &book.pages {
            let share = |words: u64| words as f64 / total.max(1) as f64;
            let from = share(words);
            words += u64::from(page.words);
            let of_doc = parts
                .entry((page.kb.as_str(), page.doc.as_str()))
                .or_default();
            if of_doc.is_empty() {
                order.push((page.kb.as_str(), page.doc.as_str()));
            }
            of_doc.push((from, share(words)));
        }
        let kbs: BTreeSet<&str> = order.iter().map(|(kb, _)| *kb).collect();
        let mut docs = Vec::new();
        let mut seen = BTreeSet::new();
        for (kb, doc) in order {
            let Ok(kb_name) = KbName::new(kb) else {
                continue;
            };
            let mut volume = Volume {
                kb: kb_name,
                id: doc.to_string(),
                path: PathBuf::new(),
                markdown: false,
                parts: parts.remove(&(kb, doc)).unwrap_or_default(),
                page: Some(None),
            };
            let ctx = state.kbs.get(&volume.kb);
            if let Some(ctx) = ctx.filter(|_| is_awake(state, &volume.kb)) {
                volume.id = comments::current_id(state, &volume.kb, doc).await;
                match ctx.storage.get_by_id(volume.id.clone()).await {
                    Ok(Some(row)) => {
                        if boundary::confine_source(&ctx.source_path, &row).is_err() {
                            continue;
                        }
                        volume.path = PathBuf::from(row.path);
                        volume.markdown = ctx.ext_map.is_markdown(&volume.path);
                        volume.page = None;
                    }
                    // It was deleted.
                    Ok(None) => continue,
                    Err(_) => {}
                }
            }
            if seen.insert((volume.kb.clone(), volume.id.clone())) {
                docs.push(volume);
            }
        }
        Self {
            docs,
            one_kb: kbs.len() == 1,
        }
    }

    /// What to do with each note, and whether that is all of them: one whose
    /// document cannot be read now is left out. Blocking: it reads and parses
    /// the documents.
    fn place(mut self, notes: Vec<Unplaced>) -> (Vec<((KbName, String), Act)>, bool) {
        let mut placed = Vec::new();
        let mut all = true;
        for (note, mut wanted, old) in notes {
            let Some((at, link)) = old else {
                match self.find(&note) {
                    Some((doc, anchor, quotable)) => {
                        wanted.anchor = Some(anchor);
                        wanted.quotable = Some(quotable);
                        let doc = &self.docs[doc];
                        placed.push(((doc.kb.clone(), doc.id.clone()), Act::Add(wanted)));
                    }
                    None => all = false,
                }
                continue;
            };
            // Its comment stays on its document, and where it is when the new
            // words are not there: that place was found once, or somebody chose
            // it.
            let mut quotable = self.one_kb;
            let mut docs = self.docs.iter_mut();
            if let Some(doc) = docs.find(|d| d.kb == at.0 && d.id == at.1) {
                let Some(page) = doc.page() else {
                    all = false;
                    continue;
                };
                match page.locate(&note.text, &note.before, &note.after) {
                    Lookup::Found { anchor, .. } => {
                        wanted.anchor = Some(anchor);
                        quotable = true;
                    }
                    Lookup::Repeated { .. } => quotable = true,
                    Lookup::Missing => quotable |= page.surrounds(&note.before, &note.after),
                }
            }
            wanted.quotable = Some(quotable);
            placed.push((at, Act::Follow(wanted, link)));
        }
        (placed, all)
    }

    /// The place of a new note. The documents nearest to where it was in the
    /// book come first. `None` when it may belong to one that cannot be read
    /// now, or when no document is left.
    fn find(&mut self, note: &FolioNote) -> Option<Place> {
        let mut order: Vec<usize> = (0..self.docs.len()).collect();
        let mut its_kb = None;
        if let Some(share) = note.share {
            let away = |doc: usize| self.docs[doc].away_from(share);
            let near = |a: &usize, b: &usize| away(*a).total_cmp(&away(*b));
            let nearest = *order.iter().min_by(|a, b| near(a, b))?;
            let kb = &self.docs[nearest].kb;
            let other = |doc: &usize| self.docs[*doc].kb != *kb;
            order.sort_by(|a, b| other(a).cmp(&other(b)).then_with(|| near(a, b)));
            its_kb = Some(kb.clone());
        }
        let mut unread = false;
        let mut likely: Option<(usize, Anchor)> = None;
        let mut neighbours = None;
        for &doc in &order {
            let volume = &mut self.docs[doc];
            let Some(page) = volume.page() else {
                unread = true;
                continue;
            };
            let anchor = match page.locate(&note.text, &note.before, &note.after) {
                Lookup::Found { anchor, sure: true } => return Some((doc, anchor, true)),
                Lookup::Repeated { sure: true } => return Some((doc, Anchor::File, true)),
                Lookup::Found { anchor, .. } => anchor,
                Lookup::Repeated { .. } => Anchor::File,
                Lookup::Missing => {
                    if neighbours.is_none() && page.surrounds(&note.before, &note.after) {
                        neighbours = Some(doc);
                    }
                    continue;
                }
            };
            // A few words that nothing confirms say nothing about another kb.
            if its_kb.as_ref().is_some_and(|kb| *kb != volume.kb) {
                continue;
            }
            likely = match likely {
                None => Some((doc, anchor)),
                // Two documents have them, and nothing says how far into the
                // book it was.
                Some((first, _)) if note.share.is_none() => Some((first, Anchor::File)),
                first => first,
            };
        }
        if unread {
            return None;
        }
        if let Some((doc, anchor)) = likely {
            return Some((doc, anchor, true));
        }
        if let Some(doc) = neighbours {
            return Some((doc, Anchor::File, true));
        }
        Some((*order.first()?, Anchor::File, self.one_kb))
    }
}

impl Volume {
    fn away_from(&self, share: f64) -> f64 {
        let away = |&(from, to): &(f64, f64)| (from - share).max(share - to).max(0.0);
        self.parts.iter().map(away).fold(f64::INFINITY, f64::min)
    }

    /// `None` when it cannot be read now.
    fn page(&mut self) -> Option<&QuotePage> {
        let page = self.page.get_or_insert_with(|| {
            let text = std::fs::read_to_string(&self.path).ok()?;
            Some(if self.markdown {
                QuotePage::new(&kb_core::markdown::render_page(&text))
            } else {
                QuotePage::new(&text)
            })
        });
        page.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(text: &str) -> FolioNote {
        serde_json::from_value(serde_json::json!({
            "id": "n1", "kind": "note", "text": text, "note": "Why?",
            "made_at": "2026-12-01T10:00:00Z", "share": 0.9, "where": "kindle",
        }))
        .unwrap()
    }

    /// A note waits for a document that cannot be read now, unless it stands
    /// for sure in another one.
    #[test]
    fn a_document_that_cannot_be_read_is_not_one_without_the_words() {
        let long = "Serena keeps the old map in a drawer that nobody has opened for years.";
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("there.html"), format!("<p>{long}</p>")).unwrap();
        let shelf = || {
            let volume = |id: &str, parts| Volume {
                kb: KbName::new("libri").unwrap(),
                id: id.to_string(),
                path: dir.path().join(id),
                markdown: false,
                parts: vec![parts],
                page: None,
            };
            Shelf {
                docs: vec![
                    volume("there.html", (0.0, 0.5)),
                    volume("gone.html", (0.5, 1.0)),
                ],
                one_kb: true,
            }
        };
        assert_eq!(shelf().find(&note("the old map")), None);
        assert_eq!(shelf().find(&note("words of no document")), None);
        let (doc, anchor, _) = shelf().find(&note(long)).expect("there for sure");
        assert_eq!(doc, 0);
        assert_ne!(anchor, Anchor::File);

        // Neither is a comment changed whose document cannot be read.
        let book: SentBook = serde_json::from_value(serde_json::json!({
            "key": "k", "source": { "from": "target", "kb": "libri", "target": "/" },
            "title": "Faro", "url": "", "digest": "", "first_sent": 0, "last_sent": 0,
        }))
        .unwrap();
        let link = NoteLink {
            kb: "libri".into(),
            doc: "gone.html".into(),
            comment: Some("c_1".into()),
            hash: String::new(),
        };
        let at = (KbName::new("libri").unwrap(), link.doc.clone());
        let note = note(long);
        let wanted = Wanted::new(&note, &book);
        let (placed, all) = shelf().place(vec![(note, wanted, Some((at, link)))]);
        assert!(placed.is_empty() && !all);
    }
}
