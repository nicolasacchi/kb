//! `<state>/<kb>/said.db`: what was said in each capture, the whole of a
//! conversation and not the first and last of it. Off unless `[sessions]
//! everything_said` is on.
//!
//! A word index (sqlite FTS5) of the messages, and the messages themselves in
//! compressed blocks: who said it, when, in which turn. So a line is shown without
//! opening the capture, which can have tens of megabytes. It is as private as the
//! conversations are: mode 0600, in no backup, on no other Host.
//!
//! A file of its own and never a part of `index.db`: it is made from the
//! captures, so it can be deleted at any time, and a file this binary does not
//! know is thrown away and made again. There is nothing to migrate.
//!
//! What is put in is scrubbed by the caller, who scrubs it again on the way out. A
//! scrub that comes later reaches it through [`SaidIndex::put`]: a message that is no
//! longer there is taken out. That only hides it: its words stay in the index, and its
//! block in the journal. [`SaidIndex::clean`] then removes them from the bytes of the
//! files.
//!
//! No `Debug`, no log line: a message or a question must not get there by accident.

use std::cmp::Reverse;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::find_words::{fold, Asked, Folded};
use crate::{Error, Result};

/// Another number means another file: what is put in, or how, has changed.
const VERSION: i64 = 2;
/// The id of a message is the id of its capture and its number in it. So is that of
/// a block.
const MESSAGE_BITS: u32 = 20;
const MAX_MESSAGES: i64 = 1 << MESSAGE_BITS;
/// A block is full with so many bytes of text, before they are compressed.
const BLOCK_BYTES: usize = 64 * 1024;
const BLOCK_LEVEL: i32 = 3;
/// How many messages of a capture a hit has: the best, of all of it and of what comes
/// after each part it copied.
const MESSAGES: usize = 3;
/// How many messages of one capture are looked at for the phrase whatever the time is.
/// The word index does not know the signs: for it `c++` is every word with a `c` first.
const PHRASE_TRIES: usize = 12;
/// How many captures are looked at for it whatever the time is.
const PHRASE_CAPTURES: usize = 300;
const BUSY: Duration = Duration::from_millis(500);

/// Of a file, to see that it changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub size: i64,
    pub modified_ns: i64,
    /// The time of the last change of the file itself, which nobody can set.
    pub changed_ns: i64,
}

/// The file, as the one task that fills it has it.
pub struct SaidIndex {
    conn: Connection,
}

/// Whose words a message has, as its own transcript knows it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SaidBy {
    Person,
    Agent,
    Helper,
}

/// A helper whose text lies beside the conversation in its capture.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaidHelper {
    pub agent: String,
    pub name: String,
}

/// What one side said in one turn.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaidMessage {
    pub by: SaidBy,
    /// 0 when the transcript has no time.
    pub at_unix: i64,
    /// The time of the last message of the turn, in milliseconds; `i64::MAX` when it
    /// has none.
    pub end_ms: i64,
    pub turn: String,
    /// The conversation went back from it.
    pub left_behind: bool,
    pub helper: Option<SaidHelper>,
    /// As they were written, after the secrets scrub.
    pub texts: Vec<String>,
}

impl SaidMessage {
    /// Whether everything `before` had is still in it: the turn went on, or the
    /// conversation went back from it.
    fn goes_on_from(&self, before: &Self) -> bool {
        self.turn == before.turn
            && self.by == before.by
            && self.helper == before.helper
            && self.texts.join("\n").starts_with(&before.texts.join("\n"))
    }
}

/// What a capture says of the conversation it is of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SaidKind {
    /// It is of a helper, which has a session of its own.
    pub helper: bool,
    /// [`crate::sessions::transcript_one_shot`].
    pub one_shot: Option<bool>,
    /// How often a person asked for something; more than one is 2.
    pub requests: u8,
    /// The one request it has reads like a brief.
    pub brief: bool,
}

impl SaidKind {
    fn is_run(&self) -> bool {
        self.one_shot == Some(true) && !self.helper
    }

    /// The place of a message among the others, by who said it. What a run was asked
    /// is nobody's own word, and a helper is no side of the conversation.
    fn place_of(&self, by: SaidBy) -> u8 {
        match by {
            _ if self.helper => 3,
            SaidBy::Person if self.is_run() => 2,
            SaidBy::Person => 0,
            SaidBy::Agent => 1,
            SaidBy::Helper => 3,
        }
    }

    /// Each of these has places of its own in an answer, so that many of one sort do
    /// not take those of the others.
    fn sort(&self) -> usize {
        match self {
            _ if self.helper => 3,
            _ if self.is_run() => 2,
            _ if self.requests <= 1 => 1,
            _ => 0,
        }
    }
}

/// How a capture has what was asked, the best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SaidHow {
    /// As it was asked.
    Phrase,
    /// All of its words in one message.
    Message,
    /// All of them, here and there.
    Capture,
}

/// The best first: how, who said it, and when.
pub type SaidOrder = (SaidHow, u8, Reverse<i64>);

pub struct SaidHit {
    pub order: SaidOrder,
    pub session_id: String,
    /// Of the capture when it was read.
    pub size: i64,
    /// Those to show, the best first.
    pub messages: Vec<SaidMessage>,
}

#[derive(Default)]
pub struct SaidFound {
    /// Best first.
    pub hits: Vec<SaidHit>,
    /// There are others.
    pub more: bool,
    /// Of every capture that counts, by its session.
    pub kinds: HashMap<String, SaidKind>,
}

/// What is looked for, and where.
pub struct SaidAsk<'a> {
    pub asked: &'a Asked,
    /// The captures that count, by artifact id. `None`: all.
    pub within: Option<&'a HashSet<String>>,
    /// Unix seconds of a message: the first included, the second not.
    pub period: (Option<i64>, Option<i64>),
    /// For a session that is a copy up to some time, these times in milliseconds: what
    /// it says after each of them is found too.
    pub copied: &'a HashMap<String, Vec<i64>>,
    /// The most captures of each sort: conversations, those with one request, runs,
    /// helpers.
    pub most: usize,
    /// The time is up. The phrase is looked for all the same.
    pub late: &'a dyn Fn() -> bool,
}

/// The three files sqlite makes of one.
fn files(path: &Path) -> [PathBuf; 3] {
    ["", "-wal", "-shm"].map(|end| {
        let mut name = path.as_os_str().to_os_string();
        name.push(end);
        PathBuf::from(name)
    })
}

/// Throw the index away. Nothing happens when there is none.
pub fn delete(path: &Path) -> std::io::Result<()> {
    for file in files(path) {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// Throw the index away when it is damaged: it would refuse every capture from then
/// on, and made again it is whole. `true`: it was. A full disk is no damage.
pub fn delete_if_damaged(path: &Path) -> Result<bool> {
    // Without a file there is nothing to look at.
    if !path.exists() {
        return Ok(false);
    }
    match is_sound(path) {
        Ok(true) => return Ok(false),
        Err(e) if passes(&e) => return Ok(false),
        _ => {}
    }
    delete(path)?;
    Ok(true)
}

/// What sqlite knows of, and each block: what is in one is only bytes to it.
fn is_sound(path: &Path) -> rusqlite::Result<bool> {
    let conn = connect(path)?;
    let says: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    if says != "ok" {
        return Ok(false);
    }
    let mut stmt = conn.prepare("SELECT bytes, data FROM block")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let bytes: i64 = row.get(0)?;
        let text = zstd::decode_all(row.get_ref(1)?.as_blob()?);
        if !text.is_ok_and(|t| t.len() as i64 == bytes) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether the error says nothing of the file itself: to make a whole index again takes
/// long, and would meet the same one.
fn passes(e: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode::*;
    matches!(
        e.sqlite_error_code(),
        Some(
            DatabaseBusy
                | DatabaseLocked
                | DiskFull
                | CannotOpen
                | SystemIoFailure
                | OutOfMemory
                | PermissionDenied
                | ReadOnly
        )
    )
}

impl SaidIndex {
    /// Open the index at `path`, or begin a new one where there is none that
    /// this binary can use.
    pub fn open(path: &Path) -> Result<Self> {
        if path.exists() {
            match Self::open_known(path) {
                Ok(Some(index)) => return Ok(index),
                Err(e) if passes(&e) => return Err(e.into()),
                _ => delete(path)?,
            }
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        drop(options.open(path)?);
        let conn = connect(path)?;
        conn.execute_batch(&format!(
            "BEGIN;
             CREATE TABLE capture(
                 id INTEGER PRIMARY KEY, artifact_id TEXT NOT NULL UNIQUE,
                 session_id TEXT NOT NULL, size INTEGER NOT NULL,
                 modified_ns INTEGER NOT NULL, changed_ns INTEGER NOT NULL,
                 helper INTEGER NOT NULL, one_shot INTEGER,
                 requests INTEGER NOT NULL, brief INTEGER NOT NULL);
             CREATE TABLE message(
                 id INTEGER PRIMARY KEY, hash INTEGER NOT NULL,
                 who INTEGER NOT NULL, at INTEGER NOT NULL, ended INTEGER NOT NULL,
                 block INTEGER NOT NULL, start INTEGER NOT NULL, length INTEGER NOT NULL);
             CREATE TABLE block(
                 id INTEGER PRIMARY KEY, bytes INTEGER NOT NULL, data BLOB NOT NULL);
             CREATE TABLE owed(clean INTEGER PRIMARY KEY);
             CREATE VIRTUAL TABLE words USING fts5(text, content='',
                 contentless_delete=1, tokenize='unicode61 remove_diacritics 0');
             PRAGMA user_version = {VERSION};
             COMMIT;"
        ))?;
        Ok(Self { conn })
    }

    /// `None`: it is of another version.
    fn open_known(path: &Path) -> rusqlite::Result<Option<Self>> {
        let conn = connect(path)?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version != VERSION {
            return Ok(None);
        }
        conn.query_row("SELECT count(*) FROM capture", [], |r| r.get::<_, i64>(0))?;
        Ok(Some(Self { conn }))
    }

    /// What is in it: the file of each capture as it was when it was read.
    pub fn stamps(&self) -> Result<HashMap<String, Stamp>> {
        let mut stmt = self
            .conn
            .prepare("SELECT artifact_id, size, modified_ns, changed_ns FROM capture")?;
        let rows = stmt.query_map([], |r| {
            let stamp = Stamp {
                size: r.get(1)?,
                modified_ns: r.get(2)?,
                changed_ns: r.get(3)?,
            };
            Ok((r.get(0)?, stamp))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// `messages` is all that was said in this capture. What is there already stays,
    /// so a conversation that went on costs what was added to it.
    pub fn put(
        &mut self,
        artifact_id: &str,
        session_id: &str,
        stamp: Stamp,
        kind: SaidKind,
        messages: &[SaidMessage],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO capture(artifact_id, session_id, size, modified_ns, changed_ns,
                 helper, one_shot, requests, brief)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(artifact_id) DO UPDATE SET session_id = ?2, size = ?3,
                 modified_ns = ?4, changed_ns = ?5, helper = ?6, one_shot = ?7,
                 requests = ?8, brief = ?9",
            params![
                artifact_id,
                session_id,
                stamp.size,
                stamp.modified_ns,
                stamp.changed_ns,
                kind.helper,
                kind.one_shot,
                kind.requests,
                kind.brief
            ],
        )?;
        let id: i64 = tx.query_row(
            "SELECT id FROM capture WHERE artifact_id = ?1",
            [artifact_id],
            |r| r.get(0),
        )?;
        let first = id << MESSAGE_BITS;
        // `(id, where its text is)` by hash.
        let there: HashMap<i64, (i64, Spot)> = {
            let mut stmt = tx.prepare(
                "SELECT hash, id, block, start, length FROM message WHERE id BETWEEN ?1 AND ?2",
            )?;
            let rows = stmt.query_map(all_of(id), |r| {
                Ok((r.get(0)?, (r.get(1)?, Spot::of(r, 2)?)))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut seen: HashSet<i64> = HashSet::new();
        let mut written: Vec<(i64, &SaidMessage, String)> = Vec::new();
        for message in messages {
            let json = serde_json::to_string(message)?;
            let hash = hash_of(&json);
            if seen.insert(hash) {
                written.push((hash, message, json));
            }
        }

        // A block with something that is gone is written anew without it, and the last
        // one when there is room in it.
        let mut anew: HashSet<i64> = HashSet::new();
        let mut owed = false;
        for (hash, &(message, spot)) in &there {
            if seen.contains(hash) {
                continue;
            }
            anew.insert(spot.block);
            // A turn that went on says what it said before. Words that are still
            // there need no cleaning.
            if !owed {
                // One that cannot be read any more is to be taken out all the same.
                let before = Blocks::default().message(&tx, spot);
                owed = !before.is_ok_and(|b| messages.iter().any(|m| m.goes_on_from(&b)));
            }
            tx.execute("DELETE FROM message WHERE id = ?1", [message])?;
            tx.execute("DELETE FROM words WHERE rowid = ?1", [message])?;
        }
        if owed {
            tx.execute("INSERT OR IGNORE INTO owed VALUES(1)", [])?;
        }
        let last_block = there.values().map(|(_, spot)| spot.block).max();
        if let Some(last) = last_block.filter(|_| seen.iter().any(|h| !there.contains_key(h))) {
            let bytes: i64 =
                tx.query_row("SELECT bytes FROM block WHERE id = ?1", [last], |r| {
                    r.get(0)
                })?;
            if (bytes as usize) < BLOCK_BYTES {
                anew.insert(last);
            }
        }
        for block in &anew {
            tx.execute("DELETE FROM block WHERE id = ?1", [block])?;
        }

        let mut next = there.values().map(|(id, ..)| id + 1).max().unwrap_or(first);
        let mut block = last_block.map_or(first, |last| last + 1);
        // The messages of a block one after the other.
        let mut filling = String::new();
        for (hash, message, json) in &written {
            let before = there.get(hash);
            if before.is_some_and(|(_, spot)| !anew.contains(&spot.block)) {
                continue;
            }
            // No conversation comes near this.
            if next.max(block) >= first + MAX_MESSAGES {
                break;
            }
            let id = before.map_or(next, |(id, ..)| *id);
            tx.execute(
                "INSERT OR REPLACE INTO message(id, hash, who, at, ended, block, start, length)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    id,
                    hash,
                    message.by as i64,
                    message.at_unix,
                    message.end_ms,
                    block,
                    filling.len() as i64,
                    json.len() as i64
                ],
            )?;
            if before.is_none() {
                tx.execute(
                    "INSERT INTO words(rowid, text) VALUES(?1, ?2)",
                    params![id, fold(&message.texts.join("\n"))],
                )?;
                next += 1;
            }
            filling.push_str(json);
            if filling.len() >= BLOCK_BYTES {
                write_block(&tx, block, &std::mem::take(&mut filling))?;
                block += 1;
            }
        }
        if !filling.is_empty() {
            write_block(&tx, block, &filling)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The capture is gone, or is no longer the newest of its session.
    pub fn remove(&mut self, artifact_id: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        let id: Option<i64> = tx
            .query_row(
                "SELECT id FROM capture WHERE artifact_id = ?1",
                [artifact_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = id {
            let all = all_of(id);
            tx.execute(
                "DELETE FROM words WHERE rowid IN
                     (SELECT id FROM message WHERE id BETWEEN ?1 AND ?2)",
                all,
            )?;
            tx.execute("DELETE FROM message WHERE id BETWEEN ?1 AND ?2", all)?;
            tx.execute("DELETE FROM block WHERE id BETWEEN ?1 AND ?2", all)?;
            tx.execute("DELETE FROM capture WHERE id = ?1", [id])?;
            tx.execute("INSERT OR IGNORE INTO owed VALUES(1)", [])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Whether something was taken out whose words are still in the file.
    pub fn owes_cleaning(&self) -> Result<bool> {
        let owed = self
            .conn
            .query_row("SELECT 1 FROM owed", [], |_| Ok(()))
            .optional()?;
        Ok(owed.is_some())
    }

    /// Write the index anew without what was taken out, so that its words are no
    /// longer in the file either. About a second for a hundred megabytes. `false`:
    /// somebody was reading, and it is still owed.
    pub fn clean(&mut self) -> Result<bool> {
        self.conn
            .execute("INSERT INTO words(words) VALUES('optimize')", [])?;
        // The journal has the old pages until it is emptied.
        let busy: i64 = self
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        if busy != 0 {
            return Ok(false);
        }
        self.conn.execute("DELETE FROM owed", [])?;
        Ok(true)
    }
}

fn connect(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY)?;
    // A page that is given back is overwritten: see `clean`.
    conn.execute_batch(
        "PRAGMA secure_delete = ON; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;",
    )?;
    Ok(conn)
}

/// The ids the messages and the blocks of a capture can have.
fn all_of(capture: i64) -> [i64; 2] {
    let first = capture << MESSAGE_BITS;
    [first, first + MAX_MESSAGES - 1]
}

/// Where the text of a message is.
#[derive(Clone, Copy)]
struct Spot {
    block: i64,
    /// Bytes of the block before it was compressed.
    start: i64,
    length: i64,
}

impl Spot {
    /// The three columns from `first` on.
    fn of(row: &rusqlite::Row<'_>, first: usize) -> rusqlite::Result<Self> {
        Ok(Self {
            block: row.get(first)?,
            start: row.get(first + 1)?,
            length: row.get(first + 2)?,
        })
    }
}

fn write_block(conn: &Connection, id: i64, json: &str) -> Result<()> {
    let data = packed(json.as_bytes()).map_err(no_block)?;
    conn.execute(
        "INSERT INTO block(id, bytes, data) VALUES(?1, ?2, ?3)",
        params![id, json.len() as i64, data],
    )?;
    Ok(())
}

/// With a checksum, so that [`is_sound`] sees one changed byte.
fn packed(json: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut block = zstd::Encoder::new(Vec::new(), BLOCK_LEVEL)?;
    block.include_checksum(true)?;
    block.write_all(json)?;
    block.finish()
}

/// Not the error of a file: that would be taken for one of the capture.
fn no_block(e: std::io::Error) -> Error {
    Error::Internal(anyhow::anyhow!("a block of messages: {}", e.kind()))
}

/// The blocks of one capture that were read. Only the messages that are needed are
/// taken out of them.
#[derive(Default)]
struct Blocks(HashMap<i64, Vec<u8>>);

impl Blocks {
    fn message(&mut self, conn: &Connection, spot: Spot) -> Result<SaidMessage> {
        if let Entry::Vacant(new) = self.0.entry(spot.block) {
            let mut stmt = conn.prepare_cached("SELECT data FROM block WHERE id = ?1")?;
            let data: Vec<u8> = stmt.query_row([spot.block], |r| r.get(0))?;
            new.insert(zstd::decode_all(data.as_slice()).map_err(no_block)?);
        }
        let at = spot.start as usize..(spot.start + spot.length) as usize;
        let json = self.0[&spot.block].get(at);
        // What serde says of text it cannot read can have some of it.
        json.and_then(|json| serde_json::from_slice(json).ok())
            .ok_or_else(|| Error::Internal(anyhow::anyhow!("a message cannot be read")))
    }
}

fn hash_of(json: &str) -> i64 {
    let hash = blake3::hash(json.as_bytes());
    let mut first = [0; 8];
    first.copy_from_slice(&hash.as_bytes()[..8]);
    i64::from_le_bytes(first)
}

/// `text` as one phrase of an FTS5 question; the last word can go on.
fn phrase_of(text: &str) -> String {
    format!("\"{}\"*", text.replace('"', "\"\""))
}

/// As [`Asked::words_in`] compares it: a word of one or two characters is a
/// whole word, every other the beginning of one.
fn word_of(word: &str) -> String {
    let phrase = phrase_of(word);
    if word.chars().count() <= 2 {
        phrase.trim_end_matches('*').to_string()
    } else {
        phrase
    }
}

/// A capture that counts.
struct Capture {
    session_id: String,
    size: i64,
    kind: SaidKind,
}

/// A message that has something of what was asked.
#[derive(Clone, Copy)]
struct Row {
    id: i64,
    who: u8,
    at: i64,
    end: i64,
    spot: Spot,
}

impl Row {
    fn capture(&self) -> i64 {
        self.id >> MESSAGE_BITS
    }

    fn order(&self) -> (u8, Reverse<i64>, Reverse<i64>) {
        (self.who, Reverse(self.at), Reverse(self.id))
    }
}

/// The captures that have what was asked, the best first, each with its best messages.
/// Every capture with the phrase is before every other.
pub fn find(path: &Path, ask: &SaidAsk<'_>) -> Result<SaidFound> {
    if ask.asked.words().is_empty() {
        return Ok(SaidFound::default());
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY)?;
    // All that is read is of one moment, or an id could be of another message.
    conn.execute_batch("BEGIN")?;
    let captures = captures_that_count(&conn, ask.within)?;
    let mut look = Look {
        conn: &conn,
        ask,
        taken: HashSet::new(),
        found: SaidFound {
            kinds: captures
                .values()
                .map(|c| (c.session_id.clone(), c.kind))
                .collect(),
            ..Default::default()
        },
        captures,
    };
    look.phrase()?;
    // One word with signs is a phrase too, and the word alone is less than that.
    if ask.asked.words() != [ask.asked.phrase()] {
        look.words()?;
    }
    Ok(look.found)
}

fn captures_that_count(
    conn: &Connection,
    within: Option<&HashSet<String>>,
) -> Result<HashMap<i64, Capture>> {
    let mut stmt = conn.prepare(
        "SELECT id, artifact_id, session_id, size, helper, one_shot, requests, brief FROM capture",
    )?;
    let mut rows = stmt.query([])?;
    let mut all = HashMap::new();
    while let Some(r) = rows.next()? {
        if let Some(within) = within {
            if !within.contains(r.get_ref(1)?.as_str().unwrap_or_default()) {
                continue;
            }
        }
        let capture = Capture {
            session_id: r.get(2)?,
            size: r.get(3)?,
            kind: SaidKind {
                helper: r.get(4)?,
                one_shot: r.get(5)?,
                requests: r.get(6)?,
                brief: r.get(7)?,
            },
        };
        all.insert(r.get(0)?, capture);
    }
    Ok(all)
}

/// One question to the index.
struct Look<'a> {
    conn: &'a Connection,
    ask: &'a SaidAsk<'a>,
    captures: HashMap<i64, Capture>,
    /// The captures that are in the answer.
    taken: HashSet<i64>,
    found: SaidFound,
}

impl Look<'_> {
    fn phrase(&mut self) -> Result<()> {
        let question = phrase_of(self.ask.asked.phrase());
        let mut ids = Vec::new();
        self.found.more |= !self.matches(&question, &mut ids)?;
        let rows = self.rows(ids.into_iter())?;
        self.take(SaidHow::Phrase, by_capture(rows))
    }

    fn words(&mut self) -> Result<()> {
        // For each word the messages that have it, in order.
        let mut each: Vec<Vec<i64>> = Vec::new();
        let mut all: Option<HashSet<i64>> = None;
        for word in self.ask.asked.words() {
            let mut ids = Vec::new();
            // Half of a list would say of a capture that it does not have the word.
            if (self.ask.late)() || !self.matches(&word_of(word), &mut ids)? {
                self.found.more = true;
                return Ok(());
            }
            let there = ids.iter().map(|id| id >> MESSAGE_BITS);
            let both: HashSet<i64> = match &all {
                Some(all) => there.filter(|c| all.contains(c)).collect(),
                None => there.filter(|c| !self.taken.contains(c)).collect(),
            };
            if both.is_empty() {
                return Ok(());
            }
            all = Some(both);
            each.push(ids);
        }
        let all = all.unwrap_or_default();
        let mut counts: HashMap<i64, usize> = HashMap::new();
        for ids in &mut each {
            ids.retain(|id| all.contains(&(id >> MESSAGE_BITS)));
            for id in ids.iter() {
                *counts.entry(*id).or_default() += 1;
            }
        }
        let full = counts.iter().filter(|(_, n)| **n == each.len());
        let full: Vec<i64> = full.map(|(id, _)| *id).collect();
        let rows = self.rows(full.into_iter())?;
        self.take(SaidHow::Message, by_capture(rows))?;
        if (self.ask.late)() {
            self.found.more = true;
            return Ok(());
        }

        // Here and there: for each word the message that has the most of them.
        let taken = &self.taken;
        let others = counts
            .keys()
            .filter(|id| !taken.contains(&(**id >> MESSAGE_BITS)));
        let others: Vec<i64> = others.copied().collect();
        let rows: HashMap<i64, Row> = self
            .rows(others.into_iter())?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
        // By capture, for each word its messages.
        let mut apart: HashMap<i64, Vec<Vec<Row>>> = HashMap::new();
        for (n, ids) in each.iter().enumerate() {
            for row in ids.iter().filter_map(|id| rows.get(id)) {
                let words = apart.entry(row.capture()).or_default();
                words.resize(each.len(), Vec::new());
                words[n].push(*row);
            }
        }
        // A word can be only in what the period leaves out.
        apart.retain(|_, words| words.iter().all(|rows| !rows.is_empty()));
        let order = |r: &Row| (Reverse(counts[&r.id]), r.order());
        let mut picked: Vec<Vec<Row>> = Vec::new();
        for (capture, words) in apart {
            let mut best: Vec<Row> = Vec::new();
            for after in self.afters(capture) {
                for rows in &words {
                    let rows = rows.iter().filter(|r| after.is_none_or(|t| r.end > t));
                    let row = rows.min_by_key(|r| order(r));
                    best.extend(row.filter(|r| best.iter().all(|b| b.id != r.id)));
                }
            }
            best.sort_unstable_by_key(Row::order);
            picked.push(best);
        }
        picked.sort_unstable_by_key(|rows| rows[0].order());
        self.take(SaidHow::Capture, picked)
    }

    /// The times after which a capture has messages of its own, and `None` for all.
    fn afters(&self, capture: i64) -> Vec<Option<i64>> {
        let session = &self.captures[&capture].session_id;
        let times = self.ask.copied.get(session).into_iter().flatten();
        std::iter::once(None)
            .chain(times.map(|t| Some(*t)))
            .collect()
    }

    /// The messages that match `question`, in order. `false`: not all of them.
    fn matches(&self, question: &str, ids: &mut Vec<i64>) -> Result<bool> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT rowid FROM words WHERE words MATCH ?1")?;
        let mut rows = stmt.query([question])?;
        let mut read = 0u32;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            if self.captures.contains_key(&(id >> MESSAGE_BITS)) {
                ids.push(id);
            }
            read += 1;
            if read.is_multiple_of(4096) && (self.ask.late)() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// What is known of these messages, without those of another time.
    fn rows(&self, ids: impl Iterator<Item = i64>) -> Result<Vec<Row>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT who, at, ended, block, start, length FROM message WHERE id = ?1",
        )?;
        let (from, until) = self.ask.period;
        let mut out = Vec::new();
        for id in ids {
            let kind = self.captures[&(id >> MESSAGE_BITS)].kind;
            let row = stmt
                .query_row([id], |r| {
                    let by = match r.get::<_, i64>(0)? {
                        0 => SaidBy::Person,
                        1 => SaidBy::Agent,
                        _ => SaidBy::Helper,
                    };
                    Ok(Row {
                        id,
                        who: kind.place_of(by),
                        at: r.get(1)?,
                        end: r.get(2)?,
                        spot: Spot::of(r, 3)?,
                    })
                })
                .optional()?;
            let in_time =
                |r: &Row| from.is_none_or(|t| r.at >= t) && until.is_none_or(|t| r.at < t);
            out.extend(row.filter(in_time));
        }
        Ok(out)
    }

    /// Put these captures into the answer, as many as it has room for. `captures`: the
    /// best first, each with its messages, the best first. One that turns out not to
    /// have the phrase is left for the words.
    fn take(&mut self, how: SaidHow, captures: Vec<Vec<Row>>) -> Result<()> {
        let mut kept = [0usize; 4];
        for (tried, rows) in captures.into_iter().enumerate() {
            if tried >= PHRASE_CAPTURES && (self.ask.late)() {
                self.found.more = true;
                break;
            }
            let Some(best) = rows.first() else {
                continue;
            };
            let id = best.capture();
            let sort = self.captures[&id].kind.sort();
            if self.taken.contains(&id) {
                continue;
            }
            if kept[sort] == self.ask.most {
                // Nor behind those that have it less well.
                self.taken.insert(id);
                self.found.more = true;
                continue;
            }
            let (best, messages) = match how {
                SaidHow::Capture => (*best, self.texts(&rows)?),
                _ => match self.best_of(how, id, &rows)? {
                    Some(found) => found,
                    None => continue,
                },
            };
            kept[sort] += 1;
            self.taken.insert(id);
            let capture = &self.captures[&id];
            self.found.hits.push(SaidHit {
                order: (how, best.who, Reverse(best.at)),
                session_id: capture.session_id.clone(),
                size: capture.size,
                messages,
            });
        }
        // The best message of one may not have the phrase.
        self.found.hits.sort_by_key(|h| h.order);
        Ok(())
    }

    fn texts(&self, rows: &[Row]) -> Result<Vec<SaidMessage>> {
        let mut blocks = Blocks::default();
        let all = rows.iter().map(|row| blocks.message(self.conn, row.spot));
        all.collect()
    }

    /// The best of `rows` and the messages to show. `None`: the phrase is in none.
    fn best_of(
        &mut self,
        how: SaidHow,
        capture: i64,
        rows: &[Row],
    ) -> Result<Option<(Row, Vec<SaidMessage>)>> {
        let mut blocks = Blocks::default();
        // By id, those that do not have it.
        let mut without: HashSet<i64> = HashSet::new();
        let mut picked: Vec<(Row, SaidMessage)> = Vec::new();
        for after in self.afters(capture) {
            let rows = rows.iter().filter(|r| after.is_none_or(|t| r.end > t));
            let mut room = MESSAGES;
            for (tried, row) in rows.enumerate() {
                if tried >= PHRASE_TRIES && (self.ask.late)() {
                    self.found.more = true;
                    break;
                }
                if without.contains(&row.id) {
                    continue;
                }
                if picked.iter().all(|(p, _)| p.id != row.id) {
                    let message = blocks.message(self.conn, row.spot)?;
                    if how == SaidHow::Phrase && !has_phrase(&message, self.ask.asked) {
                        without.insert(row.id);
                        continue;
                    }
                    picked.push((*row, message));
                }
                room -= 1;
                if room == 0 {
                    break;
                }
            }
        }
        picked.sort_unstable_by_key(|(row, _)| row.order());
        let best = picked.first().map(|(row, _)| *row);
        Ok(best.map(|best| (best, picked.into_iter().map(|(_, m)| m).collect())))
    }
}

fn has_phrase(message: &SaidMessage, asked: &Asked) -> bool {
    let mut texts = message.texts.iter();
    texts.any(|t| asked.phrase_in(&Folded::new(t)).is_some())
}

/// `rows` by their capture: the best first, and of the captures the one with the best.
fn by_capture(mut rows: Vec<Row>) -> Vec<Vec<Row>> {
    rows.sort_unstable_by_key(Row::order);
    let mut at: HashMap<i64, usize> = HashMap::new();
    let mut out: Vec<Vec<Row>> = Vec::new();
    for row in rows {
        let i = *at.entry(row.capture()).or_insert_with(|| {
            out.push(Vec::new());
            out.len() - 1
        });
        out[i].push(row);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(n: i64) -> Stamp {
        Stamp {
            size: n,
            modified_ns: n,
            changed_ns: n,
        }
    }

    fn says(turn: &str, by: SaidBy, at: i64, text: &str) -> SaidMessage {
        SaidMessage {
            by,
            at_unix: at,
            end_ms: at * 1000,
            turn: turn.to_string(),
            left_behind: false,
            helper: None,
            texts: vec![text.to_string()],
        }
    }

    /// A person's, as of a conversation with more than one request.
    fn talk() -> SaidKind {
        SaidKind {
            requests: 2,
            ..Default::default()
        }
    }

    fn put_all(index: &mut SaidIndex, name: &str, n: i64, kind: SaidKind, all: &[SaidMessage]) {
        let id = format!("a-{name}");
        index.put(&id, name, at(n), kind, all).unwrap();
    }

    /// Each text typed by the person at the time `n`.
    fn put(index: &mut SaidIndex, name: &str, n: i64, texts: &[&str]) {
        let turn = |(i, t): (usize, &&str)| says(&format!("t{i}"), SaidBy::Person, n, t);
        let all: Vec<SaidMessage> = texts.iter().enumerate().map(turn).collect();
        put_all(index, name, n, talk(), &all);
    }

    /// The question lives on, so that `change` can lend it something of the test.
    fn look<'a>(path: &Path, text: &str, change: impl FnOnce(&mut SaidAsk<'a>)) -> SaidFound {
        let mut ask = SaidAsk {
            asked: Box::leak(Box::new(Asked::new(text).unwrap())),
            within: None,
            period: (None, None),
            copied: Box::leak(Box::default()),
            most: 50,
            late: &|| false,
        };
        change(&mut ask);
        find(path, &ask).unwrap()
    }

    fn ask(path: &Path, text: &str) -> Vec<(SaidHow, String)> {
        let found = look(path, text, |_| {});
        assert!(!found.more);
        let hits = found.hits.into_iter();
        hits.map(|h| (h.order.0, h.session_id)).collect()
    }

    fn names(path: &Path, text: &str) -> Vec<String> {
        ask(path, text).into_iter().map(|(_, name)| name).collect()
    }

    fn texts(found: &SaidFound) -> Vec<&str> {
        let messages = found.hits.iter().flat_map(|h| &h.messages);
        messages
            .flat_map(|m| &m.texts)
            .map(String::as_str)
            .collect()
    }

    /// Whether the bytes of the index have `what`.
    fn holds(path: &Path, what: &[u8]) -> bool {
        let all = files(path).into_iter();
        all.filter_map(|f| std::fs::read(f).ok())
            .any(|bytes| bytes.windows(what.len()).any(|w| w == what))
    }

    fn count(index: &SaidIndex, table: &str) -> i64 {
        let sql = format!("SELECT count(*) FROM {table}");
        index.conn.query_row(&sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn the_phrase_comes_first_then_one_message_then_the_whole_capture() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("said.db");
        let mut index = SaidIndex::open(&path).unwrap();
        put(&mut index, "apart", 9, &["a mirror", "two disks"]);
        put(&mut index, "one", 8, &["the disks of the mirror", "x"]);
        put(&mut index, "phrase", 1, &["x", "due Mirror   disks, sì"]);
        put(&mut index, "newer", 2, &["mirror disks"]);
        // The index does not know the comma.
        put(&mut index, "comma", 9, &["a mirror, disks"]);
        put(&mut index, "half", 9, &["only a mirror"]);
        put(&mut index, "signs", 3, &["Perché l’acqua dell’Arno, così"]);
        let want = [
            (SaidHow::Phrase, "newer"),
            (SaidHow::Phrase, "phrase"),
            (SaidHow::Message, "comma"),
            (SaidHow::Message, "one"),
            (SaidHow::Capture, "apart"),
        ];
        assert_eq!(
            ask(&path, "mirror disks"),
            want.map(|(how, name)| (how, name.to_string()))
        );
        // The last word can go on, a short one is a whole word.
        assert_eq!(names(&path, "mirror dis"), names(&path, "mirror disks"));
        assert!(names(&path, "mirror di").len() < 5);
        assert_eq!(names(&path, "DISKS si"), ["phrase"]);
        for typed in [
            "perche l'acqua dell'arno",
            "PERCHÉ L’ACQUA",
            "dell'Arno, cosi",
        ] {
            let want = [(SaidHow::Phrase, "signs".to_string())];
            assert_eq!(ask(&path, typed), want, "{typed}");
        }
        for odd in ["\"mirror disks\"", "mirror AND disks*", "NEAR(", "a\"b"] {
            look(&path, odd, |_| {});
        }
    }

    /// The text is as it was written, with who said it, when and where.
    #[test]
    fn a_hit_has_the_best_messages_as_they_were_written() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("said.db");
        let mut index = SaidIndex::open(&path).unwrap();
        let helper = SaidMessage {
            helper: Some(SaidHelper {
                agent: "a1".into(),
                name: "Digger".into(),
            }),
            left_behind: true,
            ..says("t0", SaidBy::Helper, 9, "a Needle of a helper")
        };
        let all = [
            helper,
            says("t1", SaidBy::Agent, 8, "the needle, late"),
            says("t2", SaidBy::Person, 1, "Perché a needle?"),
            says("t3", SaidBy::Agent, 2, "the needle, early"),
            says("t4", SaidBy::Person, 3, "nothing"),
        ];
        put_all(&mut index, "s", 1, talk(), &all);
        let found = look(&path, "needle", |_| {});
        let want = ["Perché a needle?", "the needle, late", "the needle, early"];
        assert_eq!(texts(&found), want);
        assert_eq!(found.hits[0].size, 1);
        assert!(found.hits[0].messages[0] == all[2]);
        assert_eq!(
            texts(&look(&path, "of a helper", |_| {})),
            [all[0].texts[0].as_str()]
        );
        assert!(look(&path, "helper", |_| {}).hits[0].messages[0] == all[0]);

        // A period is about the message.
        let found = look(&path, "needle", |a| a.period = (Some(2), Some(9)));
        assert_eq!(texts(&found), ["the needle, late", "the needle, early"]);
        // Of a copy also what comes after the part it copied.
        let copied = HashMap::from([("s".to_string(), vec![8000])]);
        let found = look(&path, "needle", |a| a.copied = &copied);
        assert_eq!(texts(&found).len(), 4);
        assert_eq!(texts(&found)[3], "a Needle of a helper");
        // Here and there: for each word the one that has the most.
        let found = look(&path, "late perche early", |_| {});
        assert_eq!(found.hits[0].order.0, SaidHow::Capture);
        assert_eq!(texts(&found), want);
    }

    /// What the person said is first, and neither runs nor helpers take its place.
    #[test]
    fn each_sort_has_places_of_its_own_and_the_phrase_needs_no_time() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("said.db");
        let mut index = SaidIndex::open(&path).unwrap();
        let kinds = [
            (
                "helper",
                SaidKind {
                    helper: true,
                    ..talk()
                },
            ),
            (
                "run",
                SaidKind {
                    one_shot: Some(true),
                    ..talk()
                },
            ),
            (
                "short",
                SaidKind {
                    requests: 1,
                    ..talk()
                },
            ),
        ];
        for n in 10..40 {
            for (name, kind) in kinds {
                let said = [says("t", SaidBy::Person, n, "a red needle")];
                put_all(&mut index, &format!("{name}{n}"), n, kind, &said);
            }
        }
        let said = [
            says("t", SaidBy::Agent, 1, "one red needle"),
            says("u", SaidBy::Agent, 1, "x"),
        ];
        put_all(&mut index, "own", 1, talk(), &said);
        for late in [false, true] {
            let found = look(&path, "red needle", |a| {
                a.most = 2;
                a.late = if late { &|| true } else { &|| false };
            });
            assert!(found.more);
            let got: Vec<&str> = found.hits.iter().map(|h| h.session_id.as_str()).collect();
            let want = [
                "short39", "short38", "own", "run39", "run38", "helper39", "helper38",
            ];
            assert_eq!(got, want);
            assert_eq!(found.kinds.len(), 91);
            assert!(found.kinds["helper10"].helper);
        }
    }

    #[test]
    fn only_what_counts_is_answered_and_what_is_left_out_is_said() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("said.db");
        let mut index = SaidIndex::open(&path).unwrap();
        for n in 1..=5 {
            put(&mut index, &format!("s{n}"), n, &["a needle", "a pin"]);
        }
        let of = |f: SaidFound| {
            let hits: Vec<String> = f.hits.into_iter().map(|h| h.session_id).collect();
            (hits, f.more)
        };
        let within = HashSet::from(["a-s1".to_string(), "a-s3".to_string()]);
        let found = look(&path, "needle", |a| a.within = Some(&within));
        assert_eq!(of(found), (vec!["s3".into(), "s1".into()], false));
        let found = look(&path, "needle", |a| a.most = 2);
        assert_eq!(of(found), (vec!["s5".into(), "s4".into()], true));
        // Words here and there are not looked for when the time is up.
        let found = look(&path, "pin needle", |a| a.late = &|| true);
        assert_eq!(of(found), (Vec::new(), true));
        assert_eq!(names(&path, "pin needle").len(), 5);
    }

    #[test]
    fn a_capture_that_goes_on_keeps_what_it_had() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("said.db");
        let mut index = SaidIndex::open(&path).unwrap();
        put(&mut index, "s", 1, &["one thing"]);
        put(&mut index, "s", 2, &["one thing", "another thing"]);
        // The turn went on, and the conversation went back from the first.
        let mut first = says("t0", SaidBy::Person, 1, "one thing");
        first.left_behind = true;
        let mut second = says("t1", SaidBy::Person, 2, "another thing");
        second.texts.push("and more".to_string());
        put_all(&mut index, "s", 3, talk(), &[first, second]);
        assert!(!index.owes_cleaning().unwrap());
        for (text, want) in [("one thing", "one thing"), ("and more", "another thing")] {
            assert_eq!(texts(&look(&path, text, |_| {}))[0], want);
        }
        assert!(look(&path, "one thing", |_| {}).hits[0].messages[0].left_behind);
        assert_eq!(index.stamps().unwrap()["a-s"], at(3));
        assert_eq!((count(&index, "message"), count(&index, "block")), (2, 1));
    }

    #[test]
    fn many_messages_are_in_several_blocks_and_each_is_found() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("said.db");
        let mut index = SaidIndex::open(&path).unwrap();
        let text = |n: usize| format!("word{n} {}", "hay ".repeat(5000));
        let all = |n: usize| -> Vec<String> { (0..n).map(text).collect() };
        let put_n = |index: &mut SaidIndex, n: usize| {
            let all = all(n);
            let all: Vec<&str> = all.iter().map(String::as_str).collect();
            put(index, "s", 1, &all);
        };
        for n in [3, 10, 20] {
            put_n(&mut index, n);
            for i in 0..n {
                let found = look(&path, &format!("word{i} hay"), |_| {});
                assert_eq!(texts(&found), [text(i)], "{i} of {n}");
            }
        }
        assert!(!index.owes_cleaning().unwrap());
        assert!((3..=8).contains(&count(&index, "block")));
        put_n(&mut index, 2);
        assert!(index.owes_cleaning().unwrap());
        assert_eq!((count(&index, "message"), count(&index, "block")), (2, 1));
        assert_eq!(texts(&look(&path, "word1 hay", |_| {})), [text(1)]);
    }

    /// A word that is only taken out of the list is still in the file.
    #[test]
    fn what_was_taken_out_is_not_in_the_bytes_of_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("said.db");
        let mut index = SaidIndex::open(&path).unwrap();
        put(
            &mut index,
            "s",
            1,
            &["the word is yyplantedyy now", "stays"],
        );
        put(&mut index, "gone", 1, &["zzdeletedzz"]);
        assert!(holds(&path, b"yyplantedyy") && holds(&path, b"zzdeletedzz"));
        // The text itself is compressed.
        let blocks: Vec<Vec<u8>> = {
            let mut stmt = index.conn.prepare("SELECT data FROM block").unwrap();
            let rows = stmt.query_map([], |r| r.get(0)).unwrap();
            rows.map(|r| r.unwrap()).collect()
        };
        assert_eq!(blocks.len(), 2);
        assert!(blocks.iter().all(|b| holds(&path, b)));

        put(&mut index, "s", 2, &["the word is redacted now", "stays"]);
        index.remove("a-gone").unwrap();
        index.remove("a-never-there").unwrap();
        assert!(names(&path, "yyplantedyy").is_empty());
        assert!(names(&path, "zzdeletedzz").is_empty());
        assert!(index.owes_cleaning().unwrap());
        assert!(index.clean().unwrap());
        assert!(!index.owes_cleaning().unwrap());
        assert!(!holds(&path, b"yyplanted") && !holds(&path, b"zzdeleted"));
        assert!(blocks.iter().all(|b| !holds(&path, b)));
        assert_eq!(names(&path, "redacted"), ["s"]);
        assert_eq!(names(&path, "stays"), ["s"]);
        // The name of a helper is only in a block, so that is in the journal.
        let named = |name: &str| SaidMessage {
            helper: Some(SaidHelper {
                agent: "a1".into(),
                name: name.into(),
            }),
            ..says("t", SaidBy::Helper, 1, "stays")
        };
        put_all(&mut index, "s", 3, talk(), &[named("one")]);
        assert!(index.clean().unwrap());
        put_all(&mut index, "s", 4, talk(), &[named("two")]);
        assert!(index.owes_cleaning().unwrap());
        // Once more, now that there is one segment with nothing beside it.
        index.remove("a-s").unwrap();
        assert!(index.clean().unwrap());
        assert!(!holds(&path, b"redacted"));
        assert_eq!((count(&index, "message"), count(&index, "block")), (0, 0));
    }

    #[test]
    fn a_damaged_index_is_thrown_away_and_a_sound_one_is_not() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("said.db");
        assert!(!delete_if_damaged(&path).unwrap());
        let mut index = SaidIndex::open(&path).unwrap();
        for n in 0..50 {
            put(&mut index, &format!("s{n}"), n, &["a needle"]);
        }
        index.remove("a-s7").unwrap();
        assert!(!delete_if_damaged(&path).unwrap());
        assert_eq!(names(&path, "needle").len(), 49);

        // The list of captures is whole, so the file still opens.
        index
            .conn
            .execute_batch("UPDATE words_data SET block = zeroblob(length(block)) WHERE id > 100")
            .unwrap();
        drop(index);
        assert!(SaidIndex::open(&path).is_ok());
        assert!(delete_if_damaged(&path).unwrap());
        assert!(!path.exists());
    }

    /// What is in a block is only bytes to sqlite.
    #[test]
    fn a_damaged_block_is_seen_and_the_capture_can_still_be_put() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("said.db");
        let mut index = SaidIndex::open(&path).unwrap();
        put(&mut index, "s", 1, &["a needle"]);
        assert!(!delete_if_damaged(&path).unwrap());
        let mut data: Vec<u8> = index
            .conn
            .query_row("SELECT data FROM block", [], |r| r.get(0))
            .unwrap();
        let middle = data.len() / 2;
        data[middle] ^= 1;
        index
            .conn
            .execute("UPDATE block SET data = ?1", [data])
            .unwrap();
        assert!(find_error(&path));
        put(&mut index, "s", 2, &["a pin"]);
        assert!(index.owes_cleaning().unwrap());
        assert_eq!(names(&path, "pin"), ["s"]);
        index
            .conn
            .execute("UPDATE block SET data = zeroblob(9)", [])
            .unwrap();
        drop(index);
        assert!(delete_if_damaged(&path).unwrap());
        assert!(!path.exists());
    }

    /// To make it again takes long, so it is not thrown away for what will pass.
    #[test]
    fn an_index_that_somebody_holds_is_not_thrown_away() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("said.db");
        put(&mut SaidIndex::open(&path).unwrap(), "s", 1, &["a needle"]);
        let other = Connection::open(&path).unwrap();
        other
            .execute_batch(
                "PRAGMA locking_mode = EXCLUSIVE; BEGIN IMMEDIATE;
                 INSERT INTO owed VALUES(7); COMMIT;",
            )
            .unwrap();
        assert!(SaidIndex::open(&path).is_err());
        assert!(!delete_if_damaged(&path).unwrap());
        drop(other);
        assert_eq!(SaidIndex::open(&path).unwrap().stamps().unwrap().len(), 1);
    }

    /// For the word index `c++` is the beginning of a word, and a mark is nothing.
    #[test]
    fn signs_neither_hide_the_phrase_nor_the_word_without_them() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("said.db");
        let mut index = SaidIndex::open(&path).unwrap();
        let mut all = vec!["in c++ then".to_string()];
        all.extend((0..30).map(|n| format!("common cats {n}")));
        let all: Vec<SaidMessage> = (0..)
            .zip(&all)
            .map(|(n, text)| says(&format!("t{n}"), SaidBy::Person, n, text))
            .collect();
        put_all(&mut index, "deep", 1, talk(), &all);
        put(&mut index, "plain", 9, &["a C compiler"]);
        put(&mut index, "marks", 2, &["The **red** `needle` is here"]);
        put(&mut index, "apart", 9, &["is the needle red"]);
        assert_eq!(
            ask(&path, "c++"),
            [
                (SaidHow::Phrase, "deep".to_string()),
                (SaidHow::Message, "plain".to_string())
            ]
        );
        assert_eq!(names(&path, "compiler?"), ["plain"]);
        assert_eq!(
            ask(&path, "the red needle is"),
            [
                (SaidHow::Phrase, "marks".to_string()),
                (SaidHow::Message, "apart".to_string())
            ]
        );
        // Not all of them were looked at, and that is said.
        let found = look(&path, "c++", |a| a.late = &|| true);
        assert!(found.more && found.hits.is_empty());
    }

    #[test]
    fn a_file_it_cannot_use_is_made_again_and_nobody_else_reads_it() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("said.db");
        put(&mut SaidIndex::open(&path).unwrap(), "s", 1, &["a needle"]);
        assert_eq!(SaidIndex::open(&path).unwrap().stamps().unwrap().len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        delete(&path).unwrap();
        // As the version before this one left it: words, and no text.
        let other = Connection::open(&path).unwrap();
        other
            .execute_batch(
                "CREATE TABLE capture(
                     id INTEGER PRIMARY KEY, artifact_id TEXT NOT NULL UNIQUE,
                     session_id TEXT NOT NULL, size INTEGER NOT NULL,
                     modified_ns INTEGER NOT NULL, changed_ns INTEGER NOT NULL);
                 CREATE TABLE piece(id INTEGER PRIMARY KEY, hash INTEGER NOT NULL);
                 INSERT INTO capture VALUES(1, 'a-s', 's', 1, 1, 1);
                 PRAGMA user_version = 1",
            )
            .unwrap();
        drop(other);
        assert!(find_error(&path), "it is not answered from");
        assert!(SaidIndex::open(&path).unwrap().stamps().unwrap().is_empty());
        delete(&path).unwrap();
        std::fs::write(&path, b"this is no database, whatever its name says").unwrap();
        assert!(SaidIndex::open(&path).unwrap().stamps().unwrap().is_empty());
        delete(&path).unwrap();
        delete(&path).unwrap();
        assert!(!path.exists());
    }

    fn find_error(path: &Path) -> bool {
        let (asked, copied) = (Asked::new("needle").unwrap(), HashMap::new());
        let ask = SaidAsk {
            asked: &asked,
            within: None,
            period: (None, None),
            copied: &copied,
            most: 9,
            late: &|| false,
        };
        find(path, &ask).is_err()
    }
}
