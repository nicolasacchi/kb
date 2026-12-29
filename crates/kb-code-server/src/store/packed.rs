//! What is extracted from a file version and only ever read for one version
//! at a time: where names occur in it, and how it is coloured.
//!
//! It is in a database of its own, `derived.db` beside `index.db`, with one
//! packed row per version. As a row per name, and as text, it was five sixths
//! of `index.db`: to count the usages of one file's symbols a cold disk took
//! minutes.
//!
//! All of it can be extracted again, so there is no migration and no backup:
//! a file of another [`FORMAT`], or one that is damaged, starts over empty,
//! and the walk at the start fills it. A row that is there says that the
//! version was extracted, also when nothing was found in it.
//!
//! What a SCIP index says cannot be extracted again, so it is not here. It
//! stays in the table `occurrences` of `index.db`, with the source `scip`, and
//! a read puts the two together.
//!
//! `index.db` also still has what earlier versions of the daemon extracted, in
//! `occurrences` with the source `ts` and in `highlights`. Nothing is added to
//! that and nothing cleans it up: it serves the version before this one after a
//! rollback, and it is read for what is not in `derived.db`: during the first
//! start, and for old versions of files, which no walk visits. `kb-code shrink`
//! ([`super::shrink`]) leaves out what no read asks for: a read here that looks
//! at more of it has to be in `Versions::fate` there.
use super::connections::Db;
use super::*;
use crate::highlight::{HighlightClass, Span};
use crate::lang::SaltFamily;
use crate::occurrences::{Occurrence, SOURCE_SCIP, SOURCE_TS};
use std::collections::{hash_map::Entry, HashSet};
use std::sync::Arc;

/// The name of the file, beside `index.db`.
pub(super) const FILE: &str = "derived.db";
/// Raise it when a packed row changes its shape.
const FORMAT: i64 = 1;
const LEVEL: i32 = 3;
/// The `user_version` of an `index.db` that a SCIP index was put into. It is
/// written with the rows: the row of `scip_runs` comes later or not at all.
const SCIP_INGESTED: i64 = 1;

pub(super) fn open(path: &Path) -> Result<Db> {
    let could_not = |source| StoreError::Derived {
        path: path.to_path_buf(),
        source,
    };
    let conn = match connect(path) {
        Err(e) if is_damage(&e) => {
            tracing::warn!(
                path = %path.display(), error = %e,
                "kb-code: this file is damaged; it starts over empty and is filled again"
            );
            remove(path)?;
            connect(path)
        }
        opened => opened,
    };
    Ok(Db::new(conn.map_err(could_not)?, path))
}

/// Not for a file that is locked, on a full disk or not ours to open.
fn is_damage(e: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
    matches!(e.sqlite_error_code(), Some(DatabaseCorrupt | NotADatabase))
}

fn remove(path: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm", ""] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                let file = file.display();
                let message = format!("could not remove the damaged {file}: {e}");
                return Err(std::io::Error::new(e.kind(), message).into());
            }
            _ => {}
        }
    }
    Ok(())
}

fn connect(path: &Path) -> rusqlite::Result<Connection> {
    let mut conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    let format: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if format != FORMAT {
        let tx = conn.transaction()?;
        tx.execute_batch(
            "DROP TABLE IF EXISTS occurrences;
             DROP TABLE IF EXISTS highlights;
             CREATE TABLE occurrences (
                 blob_hash TEXT NOT NULL,
                 salt      TEXT NOT NULL,
                 rows      INTEGER NOT NULL,
                 data      BLOB NOT NULL,
                 PRIMARY KEY (blob_hash, salt)
             );
             CREATE TABLE highlights (
                 blob_hash TEXT NOT NULL,
                 salt      TEXT NOT NULL,
                 rows      INTEGER NOT NULL,
                 data      BLOB NOT NULL,
                 PRIMARY KEY (blob_hash, salt)
             );",
        )?;
        tx.pragma_update(None, "user_version", FORMAT)?;
        tx.commit()?;
    }
    // Reads all keys, like the walk at the start does with those of the
    // highlights: damage there would stop the walk at every start.
    for table in PACKED_TABLES {
        let keys = format!("SELECT COUNT(*) FROM {table} WHERE salt > ''");
        conn.query_row(&keys, [], |_| Ok(()))?;
    }
    Ok(conn)
}

/// For each of [`PACKED_TABLES`] the versions it has, a blob with its salts.
pub(super) type Versions = HashMap<&'static str, HashMap<String, Vec<String>>>;

/// What is in the `derived.db` at `path`, for [`super::shrink`]. An error when
/// it is damaged or of another [`FORMAT`]: the daemon would start it over.
pub(super) fn versions(path: &Path) -> anyhow::Result<Versions> {
    let conn = Connection::open(path)?;
    let format: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    anyhow::ensure!(
        format == FORMAT,
        "{} is of another version of kb-code: start the daemon once, so that it fills it",
        path.display()
    );
    let found: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    anyhow::ensure!(found == "ok", "{} is damaged: {found}", path.display());
    let mut versions = Versions::new();
    for &table in PACKED_TABLES {
        let blobs = versions.entry(table).or_default();
        let mut stmt = conn.prepare(&format!("SELECT blob_hash, salt FROM {table}"))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            blobs.entry(row.get(0)?).or_default().push(row.get(1)?);
        }
    }
    Ok(versions)
}

/// Whether a SCIP index was ever put into this `index.db`. When not, no read
/// has to look for its rows.
pub(super) fn scip_ingested(index: &Connection) -> Result<bool> {
    let version: i64 = index.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    // An earlier version of the daemon left only the run.
    Ok(version == SCIP_INGESTED || index.prepare("SELECT 1 FROM scip_runs")?.exists([])?)
}

/// The occurrences of the version last asked for. A request asks for those of
/// one file many times, once per call site for example.
#[derive(Default)]
pub(super) struct Last {
    kept: Mutex<Option<Kept>>,
    writes: AtomicU64,
}

struct Kept {
    blob_hash: String,
    salt: String,
    rows: Arc<Vec<Occurrence>>,
}

impl Last {
    /// After every write: what was read before it is not kept.
    fn forget(&self) {
        self.writes.fetch_add(1, Ordering::Release);
        *self.kept.lock() = None;
    }
}

/// What goes into `data`: columns one after the other, each with its length
/// before it. Most numbers take one byte ([`put`]), and zstd takes out what
/// repeats.
#[derive(Default)]
struct Packer(Vec<u8>);

impl Packer {
    fn column(&mut self, mut bytes: Vec<u8>) {
        put(&mut self.0, bytes.len() as u64);
        self.0.append(&mut bytes);
    }

    fn numbers(&mut self, numbers: impl Iterator<Item = i64>) {
        let mut bytes = Vec::new();
        for number in numbers {
            // The sign goes into the lowest bit.
            put(&mut bytes, ((number << 1) ^ (number >> 63)) as u64);
        }
        self.column(bytes);
    }

    /// Numbers that mostly go up: how far each is from the one before.
    fn steps(&mut self, numbers: impl Iterator<Item = u32>) {
        let mut last = 0;
        self.numbers(numbers.map(|number| {
            let step = i64::from(number) - last;
            last = number.into();
            step
        }));
    }

    /// Words that repeat: each of them once, and for each row its place.
    fn words<'a>(&mut self, rows: impl Iterator<Item = &'a str>) {
        let mut bytes = Vec::new();
        let mut places: HashMap<&str, i64> = HashMap::new();
        let mut row_places = Vec::new();
        for word in rows {
            let next = places.len() as i64;
            row_places.push(*places.entry(word).or_insert_with(|| {
                put(&mut bytes, word.len() as u64);
                bytes.extend_from_slice(word.as_bytes());
                next
            }));
        }
        self.column(bytes);
        self.numbers(row_places.into_iter());
    }

    fn pack(self) -> Result<Vec<u8>> {
        Ok(zstd::bulk::compress(&self.0, LEVEL)?)
    }
}

/// `number` seven bits a byte, the lowest first; the high bit says that more
/// follow.
fn put(out: &mut Vec<u8>, mut number: u64) {
    while number >= 0x80 {
        out.push(number as u8 | 0x80);
        number >>= 7;
    }
    out.push(number as u8);
}

/// The number at the start of `bytes`, which then begins after it.
fn take(bytes: &mut &[u8]) -> Option<u64> {
    let mut number = 0;
    for shift in (0..u64::BITS).step_by(7) {
        let (byte, rest) = bytes.split_first()?;
        *bytes = rest;
        number |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(number);
        }
    }
    None
}

/// The columns of a [`Packer`], in the order they were put in. `None` when the
/// bytes are not what a `Packer` writes.
struct Columns<'a>(&'a [u8]);

impl<'a> Columns<'a> {
    fn column(&mut self) -> Option<&'a [u8]> {
        counted(&mut self.0)
    }

    fn numbers(&mut self) -> Option<Vec<i64>> {
        let mut column = self.column()?;
        let mut numbers = Vec::new();
        while !column.is_empty() {
            let number = take(&mut column)?;
            numbers.push((number >> 1) as i64 ^ -((number & 1) as i64));
        }
        Some(numbers)
    }

    fn steps(&mut self) -> Option<Vec<u32>> {
        let mut last = 0i64;
        let steps = self.numbers()?.into_iter();
        steps
            .map(|step| {
                last = last.checked_add(step)?;
                u32::try_from(last).ok()
            })
            .collect()
    }

    /// The words of [`Packer::words`]; [`Self::places`] comes next.
    fn words(&mut self) -> Option<Vec<&'a str>> {
        let mut column = self.column()?;
        let mut words = Vec::new();
        while !column.is_empty() {
            words.push(std::str::from_utf8(counted(&mut column)?).ok()?);
        }
        Some(words)
    }

    /// For each row the place of its word, one of `words`.
    fn places(&mut self, words: usize) -> Option<Vec<usize>> {
        let places = self.numbers()?.into_iter();
        places
            .map(|place| usize::try_from(place).ok().filter(|place| *place < words))
            .collect()
    }
}

/// The bytes at the start of `bytes` that have their length before them.
fn counted<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
    let length = usize::try_from(take(bytes)?).ok()?;
    let (counted, rest) = bytes.split_at_checked(length)?;
    *bytes = rest;
    Some(counted)
}

/// `read` of what is packed in `data`, a row of `table`.
fn unpack<T>(table: &str, data: &[u8], read: impl FnOnce(&[u8]) -> Option<T>) -> Result<T> {
    let data = zstd::stream::decode_all(data).ok();
    data.and_then(|data| read(&data))
        .ok_or_else(|| StoreError::DamagedRow(table.to_string()))
}

fn pack_occurrences(rows: &[Occurrence]) -> Result<Vec<u8>> {
    let mut packer = Packer::default();
    packer.words(rows.iter().map(|o| o.name.as_str()));
    packer.words(rows.iter().map(|o| o.role.as_str()));
    packer.steps(rows.iter().map(|o| o.ordinal));
    packer.steps(rows.iter().map(|o| o.line));
    packer.numbers(rows.iter().map(|o| o.col_start.into()));
    packer.numbers(
        rows.iter()
            .map(|o| i64::from(o.col_end) - i64::from(o.col_start)),
    );
    packer.numbers(rows.iter().map(|o| match o.local_def_ordinal {
        Some(ordinal) => i64::from(ordinal) + 1,
        None => 0,
    }));
    packer.pack()
}

/// The occurrences in `data` whose name is `wanted`, as they were packed.
fn unpack_occurrences(data: &[u8], wanted: impl Fn(&str) -> bool) -> Result<Vec<Occurrence>> {
    unpack("occurrences", data, |data| read_occurrences(data, wanted))
}

fn read_occurrences(data: &[u8], wanted: impl Fn(&str) -> bool) -> Option<Vec<Occurrence>> {
    let mut columns = Columns(data);
    let names = columns.words()?;
    let wanted: Vec<bool> = names.iter().map(|name| wanted(name)).collect();
    if !wanted.contains(&true) {
        return Some(Vec::new());
    }
    let name = columns.places(names.len())?;
    let roles = columns.words()?;
    let role = columns.places(roles.len())?;
    let ordinal = columns.steps()?;
    let line = columns.steps()?;
    let col_start = columns.numbers()?;
    let width = columns.numbers()?;
    let local_def = columns.numbers()?;
    let lengths = [
        role.len(),
        ordinal.len(),
        line.len(),
        col_start.len(),
        width.len(),
        local_def.len(),
    ];
    if lengths != [name.len(); 6] {
        return None;
    }
    let rows = (0..name.len()).filter(|&row| wanted[name[row]]);
    rows.map(|row| {
        let col_end = col_start[row].checked_add(width[row])?;
        Some(Occurrence {
            ordinal: ordinal[row],
            name: names[name[row]].to_string(),
            role: roles[role[row]].to_string(),
            line: line[row],
            col_start: u32::try_from(col_start[row]).ok()?,
            col_end: u32::try_from(col_end).ok()?,
            source: SOURCE_TS.to_string(),
            local_def_ordinal: match local_def[row] {
                0 => None,
                after => Some(u32::try_from(after.checked_sub(1)?).ok()?),
            },
        })
    })
    .collect()
}

fn pack_spans(spans: &[Span]) -> Result<Vec<u8>> {
    let mut classes: HashMap<HighlightClass, String> = HashMap::new();
    for span in spans {
        if let Entry::Vacant(free) = classes.entry(span.class) {
            free.insert(serde_json::to_string(&span.class)?);
        }
    }
    let mut packer = Packer::default();
    packer.words(spans.iter().map(|s| classes[&s.class].as_str()));
    packer.steps(spans.iter().map(|s| s.byte_start));
    packer.numbers(spans.iter().map(|s| s.byte_len.into()));
    packer.pack()
}

fn unpack_spans(data: &[u8]) -> Result<Vec<Span>> {
    unpack("highlights", data, read_spans)
}

fn read_spans(data: &[u8]) -> Option<Vec<Span>> {
    let mut columns = Columns(data);
    let classes = columns.words()?;
    let class = columns.places(classes.len())?;
    let classes: Vec<HighlightClass> = classes
        .iter()
        .map(|class| serde_json::from_str(class).ok())
        .collect::<Option<_>>()?;
    let byte_start = columns.steps()?;
    let byte_len = columns.numbers()?;
    if [byte_start.len(), byte_len.len()] != [class.len(); 2] {
        return None;
    }
    let rows = class.into_iter().zip(byte_start).zip(byte_len);
    rows.map(|((class, byte_start), byte_len)| {
        Some(Span {
            byte_start,
            byte_len: u32::try_from(byte_len).ok()?,
            class: classes[class],
        })
    })
    .collect()
}

/// Whether the table `occurrences` of `index.db` has rows of `source` for
/// `(blob_hash, salt)`. Those of a SCIP index are numbered after all others,
/// so it is enough to look at the first or the last.
fn in_index(conn: &Connection, source: &str, blob_hash: &str, salt: &str) -> Result<bool> {
    let end = if source == SOURCE_SCIP { "DESC" } else { "ASC" };
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT source FROM occurrences WHERE blob_hash = ?1 AND salt = ?2
         ORDER BY ordinal {end} LIMIT 1"
    ))?;
    let found: Option<String> = stmt.query_row([blob_hash, salt], |r| r.get(0)).optional()?;
    Ok(found.as_deref() == Some(source))
}

/// Those rows with their salts, in no order: under `salt`, or under any, and
/// of `names`, or of all.
fn from_index(
    conn: &Connection,
    source: &str,
    blob_hash: &str,
    salt: Option<&str>,
    names: Option<&[String]>,
) -> Result<Vec<(String, Occurrence)>> {
    let mut sql = "SELECT salt, ordinal, name, role, line, col_start, col_end, source,
                          local_def_ordinal
                   FROM occurrences WHERE blob_hash = ? AND source = ?"
        .to_string();
    let mut bind = vec![blob_hash, source];
    if let Some(salt) = salt {
        sql.push_str(" AND salt = ?");
        bind.push(salt);
    }
    if let Some(names) = names {
        let slots = vec!["?"; names.len()].join(",");
        sql.push_str(&format!(" AND name IN ({slots})"));
        bind.extend(names.iter().map(String::as_str));
    }
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(bind), |r| {
        let occurrence = Occurrence {
            ordinal: r.get(1)?,
            name: r.get(2)?,
            role: r.get(3)?,
            line: r.get(4)?,
            col_start: r.get(5)?,
            col_end: r.get(6)?,
            source: r.get(7)?,
            local_def_ordinal: r.get(8)?,
        };
        Ok((r.get(0)?, occurrence))
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

/// What a write replaces: the rows of `blob_hash` under any salt of the
/// language of `salt`. A new salt leaves none of the old one behind.
fn delete_language(
    tx: &Transaction<'_>,
    table: &str,
    blob_hash: &str,
    salt: &str,
    also: &str,
) -> Result<()> {
    let sql = format!("DELETE FROM {table} WHERE blob_hash = ?1 AND salt LIKE ?2 {also}");
    tx.execute(&sql, params![blob_hash, lang_prefix_pattern(salt)])?;
    Ok(())
}

impl Store {
    /// `call` with `derived.db`, whose name its errors get.
    pub(super) fn in_derived<'a, T>(&'a self, call: impl FnOnce(&'a Db) -> Result<T>) -> Result<T> {
        call(&self.packed).map_err(|e| match e {
            StoreError::Sqlite(source) => StoreError::Derived {
                path: self.packed.path().to_path_buf(),
                source,
            },
            other => other,
        })
    }

    // --- what was extracted (V72-H2b) --------------------------------------
    //
    // A gate asks whether a version WAS extracted, never how many rows that
    // gave: a comment-only file has no symbols, and it would be parsed again
    // on every visit. For the symbols a row of `derived_status` says so, for
    // the highlights the packed row itself.

    /// `true` if `(blob_hash, family, salt)` has been derived — the gate
    /// `ingest::index_file` uses.
    pub fn is_derived(&self, blob_hash: &str, family: SaltFamily, salt: &str) -> Result<bool> {
        Ok(self.derived_rows(blob_hash, family, salt)?.is_some())
    }

    /// `true` iff both the symbols and the highlights of `blob_hash` are
    /// derived, each under its salt.
    pub fn is_derived_pair(
        &self,
        blob_hash: &str,
        symbol_salt: &str,
        highlight_salt: &str,
    ) -> Result<bool> {
        Ok(self.is_derived(blob_hash, SaltFamily::Symbol, symbol_salt)?
            && self.is_derived(blob_hash, SaltFamily::Highlight, highlight_salt)?)
    }

    /// The recorded row count for a derivation, or `None` when there was
    /// none. `Some(0)` and `None` are DIFFERENT answers.
    pub fn derived_rows(
        &self,
        blob_hash: &str,
        family: SaltFamily,
        salt: &str,
    ) -> Result<Option<i64>> {
        let read = |db: &Db, sql: &str| -> Result<Option<i64>> {
            let conn = db.read()?;
            let mut stmt = conn.prepare_cached(sql)?;
            Ok(stmt.query_row([blob_hash, salt], |r| r.get(0)).optional()?)
        };
        match family {
            SaltFamily::Symbol => read(
                &self.index,
                "SELECT rows FROM derived_status
                 WHERE blob_hash = ?1 AND salt = ?2 AND family = 'symbols'",
            ),
            SaltFamily::Highlight => {
                let sql = "SELECT rows FROM highlights WHERE blob_hash = ?1 AND salt = ?2";
                self.in_derived(|db| read(db, sql))
            }
        }
    }

    /// Every derivation under one of TODAY's salts, as
    /// `(blob_hash, family, salt)`: what the boot walk knows before it starts
    /// (`ingest::DerivedPreload`), instead of asking for each unchanged file.
    /// Of all repos, since what is derived belongs to none (ADR-2).
    pub fn derived_status_for_current_salts(&self) -> Result<Vec<(String, String, String)>> {
        let mut all = Vec::new();
        let mut add = |family: SaltFamily, db: &Db, from: &str| -> Result<()> {
            let salts = crate::lang::current_salts(family);
            let slots = vec!["?"; salts.len()].join(",");
            let conn = db.read()?;
            let mut stmt = conn.prepare(&format!(
                "SELECT blob_hash, salt FROM {from} salt IN ({slots})"
            ))?;
            let rows = stmt.query_map(rusqlite::params_from_iter(salts), |r| {
                Ok((r.get(0)?, family.as_str().to_string(), r.get(1)?))
            })?;
            for row in rows {
                all.push(row?);
            }
            Ok(())
        };
        let symbols = "derived_status WHERE family = 'symbols' AND";
        add(SaltFamily::Symbol, &self.index, symbols)?;
        self.in_derived(|db| add(SaltFamily::Highlight, db, "highlights WHERE"))?;
        Ok(all)
    }

    /// Record a derivation without its rows — the direct door for tests and
    /// for a future pass that derives nothing at all.
    pub fn mark_derived(
        &self,
        blob_hash: &str,
        family: SaltFamily,
        salt: &str,
        rows: usize,
    ) -> Result<()> {
        match family {
            SaltFamily::Symbol => {
                let mut conn = self.lock();
                let tx = conn.transaction()?;
                mark_derived_in(&tx, blob_hash, family, salt, rows)?;
                tx.commit()?;
                Ok(())
            }
            SaltFamily::Highlight => self.write_highlights(blob_hash, salt, rows, &[]),
        }
    }

    // --- highlights --------------------------------------------------------

    pub fn has_highlights(&self, blob_hash: &str, salt: &str) -> Result<bool> {
        self.is_derived(blob_hash, SaltFamily::Highlight, salt)
    }

    /// Replace the highlight spans of `(blob_hash, salt)`.
    pub fn put_highlights(&self, blob_hash: &str, salt: &str, spans: &[Span]) -> Result<()> {
        self.write_highlights(blob_hash, salt, spans.len(), spans)
    }

    fn write_highlights(
        &self,
        blob_hash: &str,
        salt: &str,
        rows: usize,
        spans: &[Span],
    ) -> Result<()> {
        self.write_packed("highlights", blob_hash, salt, rows, pack_spans(spans)?)
    }

    fn write_packed(
        &self,
        table: &str,
        blob_hash: &str,
        salt: &str,
        rows: usize,
        data: Vec<u8>,
    ) -> Result<()> {
        self.in_derived(|db| {
            let mut conn = db.lock();
            let tx = conn.transaction()?;
            delete_language(&tx, table, blob_hash, salt, "")?;
            tx.execute(
                &format!(
                    "INSERT INTO {table} (blob_hash, salt, rows, data) VALUES (?1, ?2, ?3, ?4)"
                ),
                params![blob_hash, salt, rows as i64, data],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn highlights_for_blob(&self, blob_hash: &str, salt: &str) -> Result<Option<Vec<Span>>> {
        let read = |db: &Db, sql: &str| -> Result<Option<Vec<u8>>> {
            let conn = db.read()?;
            let mut stmt = conn.prepare_cached(sql)?;
            Ok(stmt.query_row([blob_hash, salt], |r| r.get(0)).optional()?)
        };
        let packed = "SELECT data FROM highlights WHERE blob_hash = ?1 AND salt = ?2";
        if let Some(data) = self.in_derived(|db| read(db, packed))? {
            return unpack_spans(&data).map(Some);
        }
        // Not in `derived.db` yet: from the table it had in `index.db`.
        let before = "SELECT spans FROM highlights WHERE blob_hash = ?1 AND salt = ?2";
        let json = read(&self.index, before)?;
        Ok(json.map(|json| serde_json::from_slice(&json)).transpose()?)
    }

    // --- occurrences -------------------------------------------------------
    //
    // What tree-sitter found is packed, what a SCIP index says is in `index.db`
    // (see the module doc). `local_def_ordinal` is about the ordinals of the
    // first; a read numbers those of the second after them.

    /// `true` if the occurrences of `(blob_hash, salt)` were extracted — the
    /// gate of that pass in `ingest::index_file`, independent of the symbols
    /// and of what a SCIP index says.
    pub fn has_occurrences(&self, blob_hash: &str, salt: &str) -> Result<bool> {
        self.in_derived(|db| {
            let conn = db.read()?;
            let sql = "SELECT 1 FROM occurrences WHERE blob_hash = ?1 AND salt = ?2";
            let mut stmt = conn.prepare_cached(sql)?;
            Ok(stmt.exists([blob_hash, salt])?)
        })
    }

    /// Replace what tree-sitter found in `(blob_hash, salt)`. What a SCIP
    /// index said about it stays.
    pub fn replace_occurrences(
        &self,
        blob_hash: &str,
        salt: &str,
        occurrences: &[Occurrence],
    ) -> Result<()> {
        let data = pack_occurrences(occurrences)?;
        self.write_packed("occurrences", blob_hash, salt, occurrences.len(), data)?;
        self.last_occurrences.forget();
        Ok(())
    }

    /// Replace what a SCIP index says about `(blob_hash, salt)` —
    /// `crate::scip`'s ingest route, once per accepted document.
    ///
    /// The ordinals go on after the rows an earlier version of the daemon left
    /// there: it has both sources under one primary key.
    pub fn replace_scip_occurrences(
        &self,
        blob_hash: &str,
        salt: &str,
        occurrences: &[ScipOccurrenceIn],
    ) -> Result<()> {
        {
            let mut conn = self.lock();
            let tx = conn.transaction()?;
            let of_scip = "AND source = 'scip'";
            delete_language(&tx, "occurrences", blob_hash, salt, of_scip)?;
            let first: i64 = tx.query_row(
                "SELECT COALESCE(MAX(ordinal), -1) + 1 FROM occurrences
                 WHERE blob_hash = ?1 AND salt = ?2",
                [blob_hash, salt],
                |r| r.get(0),
            )?;
            {
                let mut stmt = tx.prepare_cached(
                    "INSERT INTO occurrences
                         (blob_hash, salt, ordinal, name, role, line, col_start, col_end, source)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'scip')",
                )?;
                for (ordinal, o) in (first..).zip(occurrences) {
                    stmt.execute(params![
                        blob_hash,
                        salt,
                        ordinal,
                        o.name,
                        o.role,
                        o.line,
                        o.col_start,
                        o.col_end,
                    ])?;
                }
            }
            // [`Store::unused_blobs_page`] finds the version by this when it
            // has nothing else: it can change before it is extracted.
            tx.execute(
                "INSERT OR REPLACE INTO derived_status (blob_hash, family, salt, rows)
                 VALUES (?1, 'scip', ?2, ?3)",
                params![blob_hash, salt, occurrences.len() as i64],
            )?;
            tx.pragma_update(None, "user_version", SCIP_INGESTED)?;
            tx.commit()?;
        }
        // Before `forget`, so that no read keeps an answer without these.
        self.has_scip.store(true, Ordering::Release);
        self.last_occurrences.forget();
        Ok(())
    }

    /// The occurrences of one version by ordinal, of both sources.
    pub fn occurrences_for_blob(
        &self,
        blob_hash: &str,
        salt: &str,
    ) -> Result<Arc<Vec<Occurrence>>> {
        let last = &self.last_occurrences;
        if let Some(kept) = &*last.kept.lock() {
            if kept.blob_hash == blob_hash && kept.salt == salt {
                return Ok(kept.rows.clone());
            }
        }
        let writes = last.writes.load(Ordering::Acquire);
        let rows = Arc::new(self.both_sources(blob_hash, salt)?);
        let mut kept = last.kept.lock();
        if last.writes.load(Ordering::Acquire) == writes {
            *kept = Some(Kept {
                blob_hash: blob_hash.to_string(),
                salt: salt.to_string(),
                rows: rows.clone(),
            });
        }
        Ok(rows)
    }

    fn both_sources(&self, blob_hash: &str, salt: &str) -> Result<Vec<Occurrence>> {
        let of_index = |source: &str| -> Result<Vec<Occurrence>> {
            let conn = self.read()?;
            if !in_index(&conn, source, blob_hash, salt)? {
                return Ok(Vec::new());
            }
            let rows = from_index(&conn, source, blob_hash, Some(salt), None)?;
            let mut rows: Vec<Occurrence> = rows.into_iter().map(|(_, o)| o).collect();
            rows.sort_by_key(|o| o.ordinal);
            Ok(rows)
        };
        let packed = self.packed_occurrences(blob_hash)?;
        let mut rows = match packed.iter().find(|(of, _)| of == salt) {
            Some((_, data)) => unpack_occurrences(data, |_| true)?,
            None => of_index(SOURCE_TS)?,
        };
        rows.sort_by_key(|o| o.ordinal);
        if self.has_scip.load(Ordering::Acquire) {
            let after = rows.last().map_or(0, |o| o.ordinal.saturating_add(1));
            let scip = of_index(SOURCE_SCIP)?.into_iter().zip(0u32..);
            rows.extend(scip.map(|(o, n)| Occurrence {
                ordinal: after.saturating_add(n),
                ..o
            }));
        }
        Ok(rows)
    }

    /// The packed occurrences of `blob_hash`, with the salt of each row.
    fn packed_occurrences(&self, blob_hash: &str) -> Result<Vec<(String, Vec<u8>)>> {
        self.in_derived(|db| {
            let conn = db.read()?;
            let sql = "SELECT salt, data FROM occurrences WHERE blob_hash = ?1";
            let mut stmt = conn.prepare_cached(sql)?;
            let rows = stmt.query_map([blob_hash], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<std::result::Result<_, _>>()?)
        })
    }

    /// One occurrence by its ordinal within `(blob_hash, salt)` — V3.G1 locals
    /// arm: a reference's `local_def_ordinal` points here.
    pub fn occurrence_by_ordinal(
        &self,
        blob_hash: &str,
        salt: &str,
        ordinal: u32,
    ) -> Result<Option<Occurrence>> {
        let rows = self.occurrences_for_blob(blob_hash, salt)?;
        Ok(rows.iter().find(|o| o.ordinal == ordinal).cloned())
    }

    /// The occurrence covering 1-based `line` / 0-based `col` (i.e.
    /// `col_start <= col < col_end`), if any — `resolve.rs`'s position lookup.
    /// `None` when the position is on no identifier or the version was not
    /// extracted, and then the caller takes the word at the position.
    ///
    /// S1: when a SCIP index knows the same span, its row wins. This is the
    /// whole of "scip rows also make the position lookup itself exact"
    /// (`resolve.rs`'s module doc).
    pub fn occurrence_at(
        &self,
        blob_hash: &str,
        salt: &str,
        line: u32,
        col: u32,
    ) -> Result<Option<Occurrence>> {
        let rows = self.occurrences_for_blob(blob_hash, salt)?;
        let covers = |o: &&Occurrence| o.line == line && o.col_start <= col && col < o.col_end;
        Ok(rows
            .iter()
            .filter(covers)
            .min_by_key(|o| (o.source != SOURCE_SCIP, o.ordinal))
            .cloned())
    }

    /// Every definition named `name` that tree-sitter found in one version —
    /// the "file-local" tier of `resolve.rs`. Those of a SCIP index have a
    /// tier of their own, [`Store::scip_def_occurrences_by_name`].
    pub fn def_occurrences_by_name(
        &self,
        blob_hash: &str,
        salt: &str,
        name: &str,
    ) -> Result<Vec<Occurrence>> {
        self.defs_from(SOURCE_TS, blob_hash, salt, name)
    }

    /// Every definition named `name` a SCIP index has in one version —
    /// `resolve.rs`'s `"scip-exact"` tier, ranked ABOVE file-local.
    pub fn scip_def_occurrences_by_name(
        &self,
        blob_hash: &str,
        salt: &str,
        name: &str,
    ) -> Result<Vec<Occurrence>> {
        self.defs_from(SOURCE_SCIP, blob_hash, salt, name)
    }

    fn defs_from(
        &self,
        source: &str,
        blob_hash: &str,
        salt: &str,
        name: &str,
    ) -> Result<Vec<Occurrence>> {
        let rows = self.occurrences_for_blob(blob_hash, salt)?;
        let is_def = |o: &&Occurrence| o.name == name && o.role == "def" && o.source == source;
        Ok(rows.iter().filter(is_def).cloned().collect())
    }

    /// The occurrences in `files` whose name is one of `names`, whatever
    /// their role, ordered by name, path and position. At one position what
    /// tree-sitter found comes first: who counts a position once takes that.
    pub fn occurrences_by_names(
        &self,
        files: &[FileRow],
        names: &[String],
    ) -> Result<Vec<(String, Occurrence)>> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let one_of: HashSet<&str> = names.iter().map(String::as_str).collect();
        let found = crate::fanout::map_in_parallel(files, |file| {
            self.named_in(file, names, |name| one_of.contains(name))
        });
        let mut out = Vec::new();
        for (file, found) in files.iter().zip(found) {
            out.extend(found?.into_iter().map(|o| (file.path.clone(), o)));
        }
        out.sort_by(|(pa, a), (pb, b)| {
            let of_scip = |o: &Occurrence| o.source == SOURCE_SCIP;
            (&a.name, pa, a.line, a.col_start, of_scip(a), a.ordinal).cmp(&(
                &b.name,
                pb,
                b.line,
                b.col_start,
                of_scip(b),
                b.ordinal,
            ))
        });
        Ok(out)
    }

    /// Those in one file. It shows the rows of its language's current salt,
    /// and all it has when it has none under that one: the rule of
    /// [`current_salt_cte`]. The ordinals of a SCIP index are those of the
    /// table, not those of [`Self::occurrences_for_blob`].
    fn named_in(
        &self,
        file: &FileRow,
        names: &[String],
        wanted: impl Fn(&str) -> bool,
    ) -> Result<Vec<Occurrence>> {
        let salt = crate::lang::for_id(&file.lang).map_or("", |l| l.symbol_salt);
        let blob = file.blob_hash.as_str();
        let of_index =
            |conn: &Connection, source, salt| from_index(conn, source, blob, salt, Some(names));

        let packed = self.packed_occurrences(blob)?;
        let mut is_current = true;
        let mut rows = Vec::new();
        if let Some((_, data)) = packed.iter().find(|(of, _)| of == salt) {
            rows = unpack_occurrences(data, &wanted)?;
        } else {
            let conn = self.read()?;
            is_current = in_index(&conn, SOURCE_TS, blob, salt)?;
            if is_current {
                let found = of_index(&conn, SOURCE_TS, Some(salt))?;
                rows.extend(found.into_iter().map(|(_, o)| o));
            } else {
                // Two languages can have files with the same bytes, and only
                // one of them may be packed yet.
                let language = |salt: &str| salt.split('@').next().map(str::to_string);
                let is_packed = |salt: &str| {
                    let mut packed = packed.iter();
                    packed.any(|(of, _)| language(of) == language(salt))
                };
                for (_, data) in &packed {
                    rows.extend(unpack_occurrences(data, &wanted)?);
                }
                let found = of_index(&conn, SOURCE_TS, None)?.into_iter();
                rows.extend(found.filter(|(of, _)| !is_packed(of)).map(|(_, o)| o));
            }
        }
        if self.has_scip.load(Ordering::Acquire) {
            let conn = self.read()?;
            let is_current = is_current || in_index(&conn, SOURCE_SCIP, blob, salt)?;
            let found = of_index(&conn, SOURCE_SCIP, is_current.then_some(salt))?;
            rows.extend(found.into_iter().map(|(_, o)| o));
        }
        Ok(rows)
    }

    /// How many of `repo_id`'s files have at least one occurrence from a SCIP
    /// index that a read shows, so under the current salt of their language —
    /// `ScipStatus::docs_covered`. A blob shared by two paths counts once per
    /// path, like in `count_files_by_langs`.
    pub fn count_scip_covered_files(&self, repo_id: i64) -> Result<u64> {
        if !self.has_scip.load(Ordering::Acquire) {
            return Ok(0);
        }
        let files = self.list_files(repo_id)?;
        let conn = self.read()?;
        let mut covered = 0;
        for file in &files {
            let Some(lang) = crate::lang::for_id(&file.lang) else {
                continue;
            };
            if in_index(&conn, SOURCE_SCIP, &file.blob_hash, lang.symbol_salt)? {
                covered += 1;
            }
        }
        Ok(covered)
    }

    // --- counting and cleaning up (`sweep`) ---------------------------------

    /// Rows of `table`, one of [`PACKED_TABLES`], for `blobs`: occurrences one
    /// by one, highlights per version, as when each of these was a row. This is
    /// what a new salt extracts again, so not what a SCIP index says.
    pub(super) fn packed_census(&self, table: &str, blobs: &[String]) -> Result<u64> {
        let slots = vec!["?"; blobs.len()].join(",");
        let count = match table {
            "occurrences" => "COALESCE(SUM(rows), 0)",
            _ => "COUNT(*)",
        };
        let sql = format!("SELECT {count} FROM {table} WHERE blob_hash IN ({slots})");
        self.in_derived(|db| {
            let blobs = rusqlite::params_from_iter(blobs);
            let rows: i64 = db.read()?.query_row(&sql, blobs, |r| r.get(0))?;
            Ok(rows as u64)
        })
    }

    /// Delete the packed rows of `blob` and return how many there were.
    pub(super) fn delete_packed(&self, blob: &str) -> Result<usize> {
        let deleted = self.in_derived(|db| {
            let mut deleted = 0;
            let mut conn = db.lock();
            let tx = conn.transaction()?;
            for table in PACKED_TABLES {
                let sql = format!("DELETE FROM {table} WHERE blob_hash = ?1");
                deleted += tx.prepare_cached(&sql)?.execute([blob])?;
            }
            tx.commit()?;
            Ok(deleted)
        })?;
        self.last_occurrences.forget();
        Ok(deleted)
    }
}

/// Delete what a SCIP index says about `blob` from `index.db`. What earlier
/// versions of the daemon extracted stays there.
pub(super) fn delete_scip(tx: &Transaction<'_>, blob: &str) -> Result<usize> {
    let sql = "DELETE FROM occurrences WHERE blob_hash = ?1 AND source = 'scip'";
    Ok(tx.prepare_cached(sql)?.execute([blob])?)
}

/// Delete the rows of a SCIP index for `blobs` that are under an old salt,
/// where the version was extracted under the current one of the language. The
/// other rows of the version are not in this table, so `derived_status` says
/// that.
pub(super) fn sweep_stale_scip(tx: &Transaction<'_>, blobs: &[String]) -> Result<u64> {
    let (cte, salts) = current_salt_cte(SaltFamily::Symbol);
    let slots = vec!["?"; blobs.len()].join(",");
    let sql = format!(
        "{cte}
         DELETE FROM occurrences
         WHERE blob_hash IN ({slots})
           AND source = 'scip'
           AND salt NOT IN (SELECT salt FROM cur)
           AND EXISTS (
                 SELECT 1 FROM derived_status d
                 WHERE d.blob_hash = occurrences.blob_hash
                   AND d.family = 'symbols'
                   AND d.salt IN (SELECT salt FROM cur)
                   AND d.salt LIKE
                       substr(occurrences.salt, 1, instr(occurrences.salt, '@')) || '%'
               )"
    );
    let bind = salts.into_iter().chain(blobs.iter().map(String::as_str));
    let deleted = tx.execute(&sql, rusqlite::params_from_iter(bind))?;
    Ok(deleted as u64)
}

/// The tables of `derived.db`.
pub(super) const PACKED_TABLES: &[&str] = &["highlights", "occurrences"];

#[cfg(test)]
mod packed_tests {
    use super::*;

    fn open_temp() -> (tempfile::TempDir, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("index.db")).unwrap();
        (tmp, store)
    }

    fn occurrence(ordinal: u32, name: &str, role: &str, line: u32, col: (u32, u32)) -> Occurrence {
        Occurrence {
            ordinal,
            name: name.to_string(),
            role: role.to_string(),
            line,
            col_start: col.0,
            col_end: col.1,
            source: SOURCE_TS.to_string(),
            local_def_ordinal: (role == "ref").then_some(ordinal / 2),
        }
    }

    /// Rows come back as they went in, whatever their order, and also those
    /// whose width is not that of the name (a SCIP range can be wider).
    #[test]
    fn what_is_packed_comes_back_the_same() {
        let (_tmp, store) = open_temp();
        let rows = vec![
            occurrence(0, "größe", "def", 7, (4, 11)),
            occurrence(1, "größe", "ref", 7, (20, 27)),
            occurrence(2, "x", "import", 3, (0, 40)),
            occurrence(9, "größe", "ref", 900, (0, 0)),
        ];
        store.replace_occurrences("b", "rust@1", &rows).unwrap();
        assert_eq!(*store.occurrences_for_blob("b", "rust@1").unwrap(), rows);

        let span = |byte_start, byte_len, class| Span {
            byte_start,
            byte_len,
            class,
        };
        let spans = vec![
            span(0, 2, HighlightClass::Keyword),
            span(3, 0, HighlightClass::StringSpecial),
            span(3, 70_000, HighlightClass::Keyword),
        ];
        store.put_highlights("b", "rust@1+h", &spans).unwrap();
        let read = |blob: &str| store.highlights_for_blob(blob, "rust@1+h").unwrap();
        assert_eq!(read("b"), Some(spans));
        assert_eq!(read("other"), None);
    }

    /// Nothing found is an answer too: the version is not extracted again.
    #[test]
    fn a_version_without_occurrences_counts_as_extracted() {
        let (_tmp, store) = open_temp();
        assert!(!store.has_occurrences("b", "rust@1").unwrap());
        store.replace_occurrences("b", "rust@1", &[]).unwrap();
        assert!(store.has_occurrences("b", "rust@1").unwrap());
        assert!(store
            .occurrences_for_blob("b", "rust@1")
            .unwrap()
            .is_empty());
    }

    /// The occurrences of the last version stay in memory; a write shows.
    #[test]
    fn a_new_extraction_replaces_the_one_in_memory() {
        let (_tmp, store) = open_temp();
        let names = |blob: &str| -> Vec<String> {
            let rows = store.occurrences_for_blob(blob, "rust@1").unwrap();
            rows.iter().map(|o| o.name.clone()).collect()
        };
        let put = |blob: &str, name: &str| {
            let row = occurrence(0, name, "def", 1, (0, 1));
            store.replace_occurrences(blob, "rust@1", &[row]).unwrap();
        };
        put("b", "old");
        assert_eq!(names("b"), ["old"]);
        put("b", "new");
        assert_eq!(names("b"), ["new"]);
        put("c", "other");
        assert_eq!(
            (names("c"), names("b")),
            (vec!["other".into()], vec!["new".into()])
        );
    }

    fn said(name: &str) -> ScipOccurrenceIn {
        ScipOccurrenceIn {
            name: name.to_string(),
            role: "def".to_string(),
            line: 1,
            col_start: 3,
            col_end: 9,
        }
    }

    /// How many rows with `name` the files of `repo_id` with this path have.
    fn named(store: &Store, repo_id: i64, path: &str, name: &str) -> usize {
        let mut files = store.list_files(repo_id).unwrap();
        files.retain(|f| f.path == path);
        let found = store.occurrences_by_names(&files, &[name.to_string()]);
        found.unwrap().len()
    }

    /// A row as an earlier version of the daemon wrote it.
    fn insert_before(store: &Store, salt: &str, ordinal: u32, name: &str, source: &str) {
        store.exec_sql_for_test(&format!(
            "INSERT INTO occurrences
                 (blob_hash, salt, ordinal, name, role, line, col_start, col_end, source)
             VALUES ('b', '{salt}', {ordinal}, '{name}', 'def', 1, 3, 9, '{source}')"
        ));
    }

    /// During the first start with `derived.db`, and for a version no walk
    /// visits, the answer comes from the tables in `index.db`.
    #[test]
    fn a_version_not_extracted_again_yet_is_read_from_index_db() {
        let (_tmp, store) = open_temp();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let salt = crate::lang::RUST.symbol_salt;
        store.upsert_file(repo_id, "a.rs", "b", "rust", 1).unwrap();
        insert_before(&store, salt, 0, "widget", SOURCE_TS);
        insert_before(&store, "rust@stale", 0, "gone", SOURCE_TS);
        store.exec_sql_for_test(
            "INSERT INTO highlights (blob_hash, salt, spans)
             VALUES ('b', 'rust@h', CAST('[{\"byte_start\":1,\"byte_len\":2,\"class\":\"type\"}]' AS BLOB))",
        );
        let named = |name: &str| named(&store, repo_id, "a.rs", name);
        assert_eq!((named("widget"), named("gone")), (1, 0));
        let spans = store.highlights_for_blob("b", "rust@h").unwrap();
        assert_eq!(spans.unwrap().len(), 1);
        // For the walk it is not extracted: it goes into `derived.db`.
        assert!(!store.has_occurrences("b", salt).unwrap());
        assert!(!store.has_highlights("b", "rust@h").unwrap());

        // What a SCIP index says does not hide what is there.
        store
            .replace_scip_occurrences("b", salt, &[said("widget")])
            .unwrap();
        assert_eq!(named("widget"), 2);
        let at = store.occurrence_at("b", salt, 1, 5).unwrap().unwrap();
        assert_eq!((at.source.as_str(), at.ordinal), (SOURCE_SCIP, 1));

        // Then what tree-sitter finds is new, and the rest stays.
        let row = occurrence(0, "gadget", "def", 1, (3, 9));
        store.replace_occurrences("b", salt, &[row]).unwrap();
        assert_eq!((named("widget"), named("gadget")), (1, 1));
        assert_eq!(store.count_scip_covered_files(repo_id).unwrap(), 1);
    }

    /// The bytes of two files can be the same in two languages. One of them is
    /// packed first, and the other one still has its old rows until then.
    #[test]
    fn a_packed_row_hides_only_the_old_rows_of_its_language() {
        let (_tmp, store) = open_temp();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let ruby = crate::lang::for_id("ruby").unwrap().symbol_salt;
        store.upsert_file(repo_id, "a.rs", "b", "rust", 1).unwrap();
        store.upsert_file(repo_id, "a.rb", "b", "ruby", 1).unwrap();
        let row = occurrence(0, "in_ruby", "def", 1, (0, 1));
        store.replace_occurrences("b", ruby, &[row]).unwrap();
        let named = |path: &str, name: &str| named(&store, repo_id, path, name);

        insert_before(&store, "rust@old", 0, "in_rust", SOURCE_TS);
        insert_before(&store, "ruby@old", 0, "gone", SOURCE_TS);
        assert_eq!(named("a.rs", "in_rust"), 1);
        assert_eq!((named("a.rs", "gone"), named("a.rb", "gone")), (0, 0));

        let rust = crate::lang::RUST.symbol_salt;
        insert_before(&store, rust, 0, "in_rust", SOURCE_TS);
        assert_eq!(named("a.rs", "in_rust"), 1);
        assert_eq!((named("a.rs", "in_ruby"), named("a.rb", "in_ruby")), (0, 1));
        let rows = store.occurrences_for_blob("b", rust).unwrap();
        assert_eq!(rows[0].name, "in_rust");
    }

    /// Without a row in `scip_runs`, which an ingest does not always leave, and
    /// without `derived.db`, which is in no backup.
    #[test]
    fn what_a_scip_index_says_outlives_derived_db() {
        let (tmp, store) = open_temp();
        store
            .replace_occurrences("b", "rust@1", &[occurrence(0, "x", "def", 1, (0, 1))])
            .unwrap();
        store
            .replace_scip_occurrences("b", "rust@1", &[said("x")])
            .unwrap();
        drop(store);
        remove(&tmp.path().join(FILE)).unwrap();
        let store = Store::open(&tmp.path().join("index.db")).unwrap();
        assert!(!store.has_occurrences("b", "rust@1").unwrap());
        let rows = store.occurrences_for_blob("b", "rust@1").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].source, SOURCE_SCIP);
    }

    #[test]
    fn scip_rows_under_an_old_salt_are_swept_once_the_version_is_extracted() {
        let (_tmp, store) = open_temp();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let salt = crate::lang::RUST.symbol_salt;
        store.upsert_file(repo_id, "a.rs", "b", "rust", 1).unwrap();
        store
            .replace_scip_occurrences("b", "rust@old", &[said("x")])
            .unwrap();
        insert_before(&store, "rust@old", 1, "kept", SOURCE_TS);
        let left = || -> Vec<String> {
            let conn = store.read().unwrap();
            let mut stmt = conn.prepare("SELECT name FROM occurrences").unwrap();
            let rows = stmt.query_map([], |r| r.get(0)).unwrap();
            rows.collect::<std::result::Result<_, _>>().unwrap()
        };
        assert_eq!(store.count_scip_covered_files(repo_id).unwrap(), 0);
        let ruby = crate::lang::for_id("ruby").unwrap().symbol_salt;
        store
            .mark_derived("b", SaltFamily::Symbol, ruby, 0)
            .unwrap();
        assert_eq!(store.sweep_stale_salt_derived().unwrap().total(), 0);
        store
            .mark_derived("b", SaltFamily::Symbol, salt, 0)
            .unwrap();
        assert_eq!(store.sweep_stale_salt_derived().unwrap().occurrences, 1);
        assert_eq!(left(), ["kept"]);

        // Those under the current salt stay until the version is unused.
        store
            .replace_scip_occurrences("b", salt, &[said("x")])
            .unwrap();
        assert_eq!(store.sweep_stale_salt_derived().unwrap().total(), 0);
        assert_eq!(store.count_scip_covered_files(repo_id).unwrap(), 1);
        store.upsert_file(repo_id, "a.rs", "c", "rust", 1).unwrap();
        store.delete_unused_blobs(&["b".to_string()], 9).unwrap();
        assert_eq!(left(), ["kept"]);
    }

    #[test]
    fn a_damaged_file_starts_over_empty() {
        let (tmp, store) = open_temp();
        store.replace_occurrences("b", "rust@1", &[]).unwrap();
        drop(store);
        let path = tmp.path().join(FILE);
        for suffix in ["", "-wal"] {
            let mut file = path.clone().into_os_string();
            file.push(suffix);
            std::fs::write(file, [b'x'; 8192]).unwrap();
        }
        let store = Store::open(&tmp.path().join("index.db")).unwrap();
        assert!(!store.has_occurrences("b", "rust@1").unwrap());
        store.replace_occurrences("b", "rust@1", &[]).unwrap();
        drop(store);
        let store = Store::open(&tmp.path().join("index.db")).unwrap();
        assert!(store.has_occurrences("b", "rust@1").unwrap());
    }

    /// The first pages are good, and one with keys of the highlights is not.
    #[test]
    fn a_damaged_page_of_keys_starts_over_empty() {
        let (tmp, store) = open_temp();
        for n in 0..500 {
            let blob = format!("{n:064}");
            store.put_highlights(&blob, "rust@1+h", &[]).unwrap();
        }
        let page_size: i64 = {
            let conn = store.packed.lock();
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
                .unwrap();
            conn.query_row("PRAGMA page_size", [], |r| r.get(0))
                .unwrap()
        };
        drop(store);
        let path = tmp.path().join(FILE);
        let mut bytes = std::fs::read(&path).unwrap();
        // The first byte of a leaf page of an index is 10.
        let mut pages = bytes.chunks_mut(page_size as usize);
        pages.rfind(|page| page[0] == 10).unwrap().fill(b'x');
        std::fs::write(&path, bytes).unwrap();

        let store = Store::open(&tmp.path().join("index.db")).unwrap();
        assert!(store.derived_status_for_current_salts().unwrap().is_empty());
        let blob = format!("{:064}", 0);
        assert!(!store.has_highlights(&blob, "rust@1+h").unwrap());
        store.put_highlights(&blob, "rust@1+h", &[]).unwrap();
        assert!(store.has_highlights(&blob, "rust@1+h").unwrap());
    }

    #[test]
    fn an_error_of_derived_db_has_its_name() {
        let (_tmp, store) = open_temp();
        let conn = store.packed.lock();
        conn.execute_batch("DROP TABLE highlights; DROP TABLE occurrences")
            .unwrap();
        drop(conn);
        let blobs = ["b".to_string()];
        for result in [
            store.derived_status_for_current_salts().map(drop),
            store.has_highlights("b", "rust@1").map(drop),
            store.highlights_for_blob("b", "rust@1").map(drop),
            store.put_highlights("b", "rust@1", &[]),
            store.has_occurrences("b", "rust@1").map(drop),
            store.occurrences_for_blob("b", "rust@1").map(drop),
            store.replace_occurrences("b", "rust@1", &[]),
            store.packed_census("highlights", &blobs).map(drop),
            store.unused_blobs_page("", 1).map(drop),
            store.delete_unused_blobs(&blobs, 1).map(drop),
        ] {
            let error = result.unwrap_err().to_string();
            assert!(error.contains(FILE), "{error}");
        }
    }

    /// A file can change after its SCIP index came and before the walk
    /// extracted it: then nothing else is there for the version.
    #[test]
    fn a_version_with_only_scip_rows_is_found_when_it_is_unused() {
        let (_tmp, store) = open_temp();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        let salt = crate::lang::RUST.symbol_salt;
        store.upsert_file(repo_id, "a.rs", "b", "rust", 1).unwrap();
        store
            .replace_scip_occurrences("b", salt, &[said("x")])
            .unwrap();
        // It does not count as extracted, nor as something to extract again.
        assert!(!store.is_derived("b", SaltFamily::Symbol, salt).unwrap());
        assert!(store.derived_status_for_current_salts().unwrap().is_empty());
        let census = store.derived_row_census_page(None, 9).unwrap();
        assert!(census.counts.iter().all(|(_, rows)| *rows == 0));
        assert!(store.unused_blobs_page("", 9).unwrap().0.is_empty());

        store.upsert_file(repo_id, "a.rs", "c", "rust", 1).unwrap();
        let (unused, _) = store.unused_blobs_page("", 9).unwrap();
        assert_eq!(unused, ["b"]);
        store.delete_unused_blobs(&unused, 9).unwrap();
        assert!(store.occurrences_for_blob("b", salt).unwrap().is_empty());
        assert!(store.unused_blobs_page("", 9).unwrap().0.is_empty());
    }

    /// Only damage makes it start over.
    #[test]
    fn a_file_that_cannot_be_opened_is_an_error_with_its_name() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(FILE);
        std::fs::create_dir(&path).unwrap();
        let opened = Store::open(&tmp.path().join("index.db"));
        let error = opened.err().expect("a directory is no database");
        assert!(matches!(error, StoreError::Derived { .. }), "{error:?}");
        assert!(error.to_string().contains(FILE), "{error}");
        assert!(path.is_dir());
    }

    #[test]
    fn a_damaged_row_is_an_error() {
        let (_tmp, store) = open_temp();
        store.replace_occurrences("b", "rust@1", &[]).unwrap();
        store.put_highlights("b", "rust@1", &[]).unwrap();
        let no_columns = zstd::bulk::compress(&[], LEVEL).unwrap();
        for damaged in [b"not zstd".to_vec(), no_columns] {
            for table in PACKED_TABLES {
                let sql = format!("UPDATE {table} SET data = ?1");
                store.packed.lock().execute(&sql, [&damaged]).unwrap();
            }
            store.last_occurrences.forget();
            let read = store.occurrences_for_blob("b", "rust@1").map(drop);
            let spans = store.highlights_for_blob("b", "rust@1").map(drop);
            for read in [read, spans] {
                assert!(matches!(read, Err(StoreError::DamagedRow(_))), "{read:?}");
            }
        }
    }

    /// Whatever the bytes are, reading them ends, and a part is not taken for
    /// the whole.
    #[test]
    fn no_damage_makes_the_reader_panic() {
        let rows = [
            occurrence(0, "one", "def", 7, (4, 7)),
            occurrence(1, "two", "ref", 9, (2, 5)),
        ];
        let span = |byte_start, class| Span {
            byte_start,
            byte_len: 3,
            class,
        };
        let spans = [
            span(0, HighlightClass::Keyword),
            span(9, HighlightClass::StringSpecial),
        ];
        let plain = |packed: Vec<u8>| zstd::stream::decode_all(&packed[..]).unwrap();
        let occurrences = |data: &[u8]| read_occurrences(data, |_| true).is_some();
        let highlights = |data: &[u8]| read_spans(data).is_some();
        let check = |data: Vec<u8>, read: &dyn Fn(&[u8]) -> bool| {
            assert!(read(&data));
            for at in 0..data.len() {
                assert!(!read(&data[..at]), "cut at {at}");
                for byte in 0..=u8::MAX {
                    let mut damaged = data.clone();
                    damaged[at] = byte;
                    read(&damaged);
                }
            }
        };
        check(plain(pack_occurrences(&rows).unwrap()), &occurrences);
        check(plain(pack_spans(&spans).unwrap()), &highlights);
        // The place of a word that is not there.
        let mut packer = Packer::default();
        packer.words(["def"].into_iter());
        let mut columns = Columns(&packer.0);
        assert_eq!(columns.words(), Some(vec!["def"]));
        assert_eq!(columns.places(0), None);
        // Longer than a number can be.
        assert_eq!(take(&mut &[0xff; 11][..]), None);
    }

    /// A row packed in another way cannot be read, so the file starts over.
    #[test]
    fn a_file_of_another_format_starts_over_empty() {
        let (tmp, store) = open_temp();
        store.replace_occurrences("b", "rust@1", &[]).unwrap();
        let path = tmp.path().join("index.db");
        drop(store);
        let store = Store::open(&path).unwrap();
        assert!(store.has_occurrences("b", "rust@1").unwrap());
        let conn = store.packed.lock();
        conn.pragma_update(None, "user_version", FORMAT + 1)
            .unwrap();
        drop(conn);
        drop(store);
        let store = Store::open(&path).unwrap();
        assert!(!store.has_occurrences("b", "rust@1").unwrap());
    }
}
