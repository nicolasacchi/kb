//! `<state>/<kb>/said.db`: which words were said in which capture, the whole of
//! a conversation and not the first and last of it. Off unless `[sessions]
//! everything_said` is on.
//!
//! A word index (sqlite FTS5) and nothing else. It names captures; what was
//! said, by whom and where is always read in the capture itself. It holds no
//! text that could be shown, but it has every word and its place, so it is as
//! private as the conversations are: mode 0600, in no backup, on no other Host.
//!
//! A file of its own and never a part of `index.db`: it is made from the
//! captures, so it can be deleted at any time, and a file this binary does not
//! know is thrown away and made again. There is nothing to migrate.
//!
//! What is put in is scrubbed by the caller. A scrub that comes later reaches it
//! through [`SaidIndex::put`]: a piece that is no longer there is taken out. Taking
//! it out only hides it, and [`SaidIndex::clean`] then removes its words from the
//! bytes of the file.
//!
//! No `Debug`, no log line: a piece or a question must not get there by accident.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};

use crate::find_words::Asked;
use crate::{Error, Result};

/// Another number means another file: what is put in, or how, has changed.
const VERSION: i64 = 1;
/// The id of a piece is the id of its capture and its number in it.
const PIECE_BITS: u32 = 20;
const MAX_PIECES: i64 = 1 << PIECE_BITS;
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

/// How a capture has what was asked, the best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SaidHow {
    /// The words one after the other.
    Phrase,
    /// All of them in one piece.
    Piece,
    /// All of them, here and there.
    Capture,
}

pub struct SaidHit {
    pub how: SaidHow,
    pub session_id: String,
}

#[derive(Default)]
pub struct SaidFound {
    /// Best first, then the newest capture first.
    pub hits: Vec<SaidHit>,
    /// There are others.
    pub more: bool,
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
    let sound = connect(path).and_then(|conn| {
        let says: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        Ok(says == "ok")
    });
    // Without a file there is nothing to look at.
    if matches!(sound, Ok(true)) || !path.exists() {
        return Ok(false);
    }
    delete(path)?;
    Ok(true)
}

impl SaidIndex {
    /// Open the index at `path`, or begin a new one where there is none that
    /// this binary can use.
    pub fn open(path: &Path) -> Result<Self> {
        if path.exists() {
            if let Ok(index) = Self::open_known(path) {
                return Ok(index);
            }
            delete(path)?;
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
                 modified_ns INTEGER NOT NULL, changed_ns INTEGER NOT NULL);
             CREATE TABLE piece(id INTEGER PRIMARY KEY, hash INTEGER NOT NULL);
             CREATE TABLE owed(clean INTEGER PRIMARY KEY);
             CREATE VIRTUAL TABLE words USING fts5(text, content='',
                 contentless_delete=1, tokenize='unicode61 remove_diacritics 0');
             PRAGMA user_version = {VERSION};
             COMMIT;"
        ))?;
        Ok(Self { conn })
    }

    fn open_known(path: &Path) -> Result<Self> {
        let conn = connect(path)?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version != VERSION {
            return Err(Error::Internal(anyhow::anyhow!("another version")));
        }
        conn.query_row("SELECT count(*) FROM capture", [], |r| r.get::<_, i64>(0))?;
        Ok(Self { conn })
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

    /// `pieces` is all that was said in this capture, each as
    /// [`crate::find_words::fold`] has it. What is there already stays, so a
    /// conversation that went on costs what was added to it.
    pub fn put(
        &mut self,
        artifact_id: &str,
        session_id: &str,
        stamp: Stamp,
        pieces: &[String],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO capture(artifact_id, session_id, size, modified_ns, changed_ns)
             VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(artifact_id) DO UPDATE SET session_id = ?2, size = ?3,
                 modified_ns = ?4, changed_ns = ?5",
            params![
                artifact_id,
                session_id,
                stamp.size,
                stamp.modified_ns,
                stamp.changed_ns
            ],
        )?;
        let id: i64 = tx.query_row(
            "SELECT id FROM capture WHERE artifact_id = ?1",
            [artifact_id],
            |r| r.get(0),
        )?;
        let first = id << PIECE_BITS;
        let mut gone: HashMap<i64, i64> = {
            let mut stmt = tx.prepare("SELECT hash, id FROM piece WHERE id BETWEEN ?1 AND ?2")?;
            let rows = stmt.query_map([first, first + MAX_PIECES - 1], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut next = gone.values().max().map_or(first, |last| last + 1);
        let mut seen: HashSet<i64> = HashSet::new();
        for piece in pieces {
            let hash = hash_of(piece);
            if !seen.insert(hash) || gone.remove(&hash).is_some() {
                continue;
            }
            // No conversation comes near this.
            if next == first + MAX_PIECES {
                break;
            }
            tx.execute(
                "INSERT INTO piece(id, hash) VALUES(?1, ?2)",
                params![next, hash],
            )?;
            tx.execute(
                "INSERT INTO words(rowid, text) VALUES(?1, ?2)",
                params![next, piece],
            )?;
            next += 1;
        }
        for id in gone.values() {
            tx.execute("DELETE FROM piece WHERE id = ?1", [id])?;
            tx.execute("DELETE FROM words WHERE rowid = ?1", [id])?;
        }
        if !gone.is_empty() {
            tx.execute("INSERT OR IGNORE INTO owed VALUES(1)", [])?;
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
            let first = id << PIECE_BITS;
            let all = [first, first + MAX_PIECES - 1];
            tx.execute(
                "DELETE FROM words WHERE rowid IN
                     (SELECT id FROM piece WHERE id BETWEEN ?1 AND ?2)",
                all,
            )?;
            tx.execute("DELETE FROM piece WHERE id BETWEEN ?1 AND ?2", all)?;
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

fn connect(path: &Path) -> Result<Connection> {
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

fn hash_of(piece: &str) -> i64 {
    let hash = blake3::hash(piece.as_bytes());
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

/// The captures that have what was asked, `most` of them, the newest when there
/// are more. `within`: the captures that count, by artifact id. `late` says that
/// the time is up; what was found until then is the answer.
pub fn find(
    path: &Path,
    asked: &Asked,
    within: Option<&HashSet<String>>,
    most: usize,
    late: &dyn Fn() -> bool,
) -> Result<SaidFound> {
    let mut found = SaidFound::default();
    if asked.words().is_empty() {
        return Ok(found);
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY)?;
    let words: Vec<String> = asked.words().iter().map(|w| word_of(w)).collect();
    let mut taken: HashSet<i64> = HashSet::new();
    let ways = [SaidHow::Phrase, SaidHow::Piece, SaidHow::Capture];
    let several = if words.len() > 1 { ways.len() } else { 1 };
    for how in &ways[..several] {
        let (ids, whole) = match how {
            SaidHow::Phrase => captures(&conn, &phrase_of(asked.phrase()), late)?,
            SaidHow::Piece => captures(&conn, &words.join(" AND "), late)?,
            SaidHow::Capture => in_all(&conn, &words, late)?,
        };
        found.more |= !whole;
        let new: Vec<i64> = ids.into_iter().filter(|id| taken.insert(*id)).collect();
        let mut rows = of_captures(&conn, &new, within)?;
        rows.sort_unstable();
        rows.reverse();
        let room = most - found.hits.len();
        found.more |= rows.len() > room;
        let rows = rows.into_iter().take(room);
        found.hits.extend(rows.map(|(_, session_id)| SaidHit {
            how: *how,
            session_id,
        }));
        if found.hits.len() == most {
            found.more |= *how != ways[several - 1];
            break;
        }
        if late() {
            found.more = true;
            break;
        }
    }
    Ok(found)
}

/// The captures with a piece that matches, and whether that is all of them.
fn captures(
    conn: &Connection,
    question: &str,
    late: &dyn Fn() -> bool,
) -> Result<(HashSet<i64>, bool)> {
    let mut stmt = conn.prepare("SELECT rowid FROM words WHERE words MATCH ?1")?;
    let mut rows = stmt.query([question])?;
    let mut ids = HashSet::new();
    let mut read = 0u32;
    while let Some(row) = rows.next()? {
        ids.insert(row.get::<_, i64>(0)? >> PIECE_BITS);
        read += 1;
        if read.is_multiple_of(512) && late() {
            return Ok((ids, false));
        }
    }
    Ok((ids, true))
}

/// The captures that have each of `words` somewhere.
fn in_all(
    conn: &Connection,
    words: &[String],
    late: &dyn Fn() -> bool,
) -> Result<(HashSet<i64>, bool)> {
    let mut all: Option<HashSet<i64>> = None;
    for word in words {
        let (ids, whole) = captures(conn, word, late)?;
        // Half of a list would name captures that do not have the word.
        if !whole {
            return Ok((HashSet::new(), false));
        }
        let both = match all {
            Some(all) => all.intersection(&ids).copied().collect(),
            None => ids,
        };
        if both.is_empty() {
            return Ok((both, true));
        }
        all = Some(both);
    }
    Ok((all.unwrap_or_default(), true))
}

/// `(time of the file, session)` of those of `ids` that count.
fn of_captures(
    conn: &Connection,
    ids: &[i64],
    within: Option<&HashSet<String>>,
) -> Result<Vec<(i64, String)>> {
    let mut stmt =
        conn.prepare("SELECT artifact_id, modified_ns, session_id FROM capture WHERE id = ?1")?;
    let mut out = Vec::new();
    for id in ids {
        let row = stmt
            .query_row([id], |r| {
                Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?)))
            })
            .optional()?;
        if let Some((artifact_id, row)) = row {
            if within.is_none_or(|w| w.contains(&artifact_id)) {
                out.push(row);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find_words::fold;

    fn at(n: i64) -> Stamp {
        Stamp {
            size: n,
            modified_ns: n,
            changed_ns: n,
        }
    }

    fn put(index: &mut SaidIndex, name: &str, n: i64, pieces: &[&str]) {
        let pieces: Vec<String> = pieces.iter().map(|p| fold(p)).collect();
        index
            .put(&format!("a-{name}"), name, at(n), &pieces)
            .unwrap();
    }

    fn ask(path: &Path, text: &str) -> Vec<(SaidHow, String)> {
        let asked = Asked::new(text).unwrap();
        let found = find(path, &asked, None, 50, &|| false).unwrap();
        assert!(!found.more);
        let hits = found.hits.into_iter();
        hits.map(|h| (h.how, h.session_id)).collect()
    }

    fn names(path: &Path, text: &str) -> Vec<String> {
        ask(path, text).into_iter().map(|(_, name)| name).collect()
    }

    /// Whether the bytes of the index have `word`.
    fn holds(path: &Path, word: &str) -> bool {
        let all = files(path).into_iter();
        all.filter_map(|f| std::fs::read(f).ok())
            .any(|bytes| bytes.windows(word.len()).any(|w| w == word.as_bytes()))
    }

    #[test]
    fn the_phrase_comes_first_then_one_piece_then_the_whole_capture() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("said.db");
        let mut index = SaidIndex::open(&path).unwrap();
        put(&mut index, "apart", 9, &["a mirror", "two disks"]);
        put(
            &mut index,
            "piece",
            8,
            &["the disks of the mirror", "x", "x"],
        );
        put(&mut index, "phrase", 1, &["x", "due Mirror   disks, sì"]);
        put(&mut index, "newer", 2, &["mirror disks"]);
        put(&mut index, "half", 9, &["only a mirror"]);
        put(&mut index, "signs", 3, &["Perché l’acqua dell’Arno, così"]);
        let want = [
            (SaidHow::Phrase, "newer"),
            (SaidHow::Phrase, "phrase"),
            (SaidHow::Piece, "piece"),
            (SaidHow::Capture, "apart"),
        ];
        assert_eq!(
            ask(&path, "mirror disks"),
            want.map(|(how, name)| (how, name.to_string()))
        );
        // The last word can go on, a short one is a whole word.
        assert_eq!(names(&path, "mirror dis"), names(&path, "mirror disks"));
        assert!(names(&path, "mirror di").len() < 4);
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
            let asked = Asked::new(odd).unwrap();
            assert!(find(&path, &asked, None, 9, &|| false).is_ok(), "{odd}");
        }
    }

    #[test]
    fn only_what_counts_is_answered_and_what_is_left_out_is_said() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("said.db");
        let mut index = SaidIndex::open(&path).unwrap();
        for n in 1..=5 {
            put(&mut index, &format!("s{n}"), n, &["a needle"]);
        }
        let asked = Asked::new("needle").unwrap();
        let of = |f: SaidFound| {
            let hits: Vec<String> = f.hits.into_iter().map(|h| h.session_id).collect();
            (hits, f.more)
        };
        let within = HashSet::from(["a-s1".to_string(), "a-s3".to_string()]);
        let found = find(&path, &asked, Some(&within), 9, &|| false).unwrap();
        assert_eq!(of(found), (vec!["s3".into(), "s1".into()], false));
        let found = find(&path, &asked, None, 2, &|| false).unwrap();
        assert_eq!(of(found), (vec!["s5".into(), "s4".into()], true));
        assert!(find(&path, &asked, None, 9, &|| true).unwrap().more);
    }

    #[test]
    fn a_capture_that_goes_on_keeps_what_it_had() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("said.db");
        let mut index = SaidIndex::open(&path).unwrap();
        put(&mut index, "s", 1, &["one thing"]);
        put(&mut index, "s", 2, &["one thing", "another thing"]);
        assert!(!index.owes_cleaning().unwrap());
        assert_eq!(names(&path, "thing"), ["s"]);
        assert_eq!(names(&path, "another"), ["s"]);
        assert_eq!(index.stamps().unwrap()["a-s"], at(2));
        let pieces: i64 = index
            .conn
            .query_row("SELECT count(*) FROM piece", [], |r| r.get(0))
            .unwrap();
        assert_eq!(pieces, 2);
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
        assert!(holds(&path, "yyplantedyy") && holds(&path, "zzdeletedzz"));

        put(&mut index, "s", 2, &["the word is redacted now", "stays"]);
        index.remove("a-gone").unwrap();
        index.remove("a-never-there").unwrap();
        assert!(names(&path, "yyplantedyy").is_empty());
        assert!(names(&path, "zzdeletedzz").is_empty());
        assert!(index.owes_cleaning().unwrap());
        assert!(index.clean().unwrap());
        assert!(!index.owes_cleaning().unwrap());
        assert!(!holds(&path, "yyplanted") && !holds(&path, "zzdeleted"));
        assert_eq!(names(&path, "redacted"), ["s"]);
        assert_eq!(names(&path, "stays"), ["s"]);
        // Once more, now that there is one segment with nothing beside it.
        index.remove("a-s").unwrap();
        assert!(index.clean().unwrap());
        assert!(!holds(&path, "redacted"));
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
        let other = Connection::open(&path).unwrap();
        other.execute_batch("PRAGMA user_version = 99").unwrap();
        drop(other);
        assert!(SaidIndex::open(&path).unwrap().stamps().unwrap().is_empty());
        delete(&path).unwrap();
        std::fs::write(&path, b"this is no database, whatever its name says").unwrap();
        assert!(SaidIndex::open(&path).unwrap().stamps().unwrap().is_empty());
        delete(&path).unwrap();
        delete(&path).unwrap();
        assert!(!path.exists());
    }
}
