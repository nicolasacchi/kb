//! `kb-code shrink`: a small copy of `index.db`, without what earlier versions
//! of the daemon extracted and `derived.db` now has ([`super::packed`]).
//!
//! SQLite gives no space back to the disk by itself, and `VACUUM INTO` copies
//! every table. To leave rows out it would need them deleted first, in the
//! original or in a second full copy. So this does what `VACUUM` does, table
//! by table into a new file, and takes only a part of the two old tables. The
//! original is only read, except that its write-ahead log is put into it, as
//! at every normal end of the daemon.
//!
//! The daemon must be stopped. The original stays locked from the first step
//! to the last, so that nothing can be written that the copy would not have.
//! POSIX locks go away when the process closes ANY descriptor of the file:
//! nothing in here may open `index.db` a second time after [`lock`].
//!
//! # What stays
//!
//! Every other table, row by row. Of `occurrences` and `highlights` each row
//! that an answer can still come from ([`Versions::fate`]): what a SCIP index
//! says, and the versions `derived.db` does not have, for example of an old
//! patchset. The answers of the daemon are the same before and after.
use super::packed::{self, PACKED_TABLES};
use super::*;
use crate::lang::SaltFamily;
use anyhow::{bail, ensure, Context, Result};
use std::collections::HashSet;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// Put the copy in the place of the original.
    pub swap: bool,
    /// Leave out [`Fate::Cleaned`] too: old versions lose what they show.
    pub drop_cleaned: bool,
}

#[derive(Debug, serde::Serialize)]
pub struct Report {
    pub schema: &'static str,
    pub db: PathBuf,
    /// Of the original, with its write-ahead log.
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub old_tables: Vec<OldTable>,
    pub files_only_here: FilesOnlyHere,
    /// Rows of every table of the copy, all compared with the original.
    pub tables: Vec<TableRows>,
    pub steps: Vec<Step>,
    /// Where the copy is, when it is not swapped in.
    pub copy: Option<PathBuf>,
    /// Where the original is now, when it is.
    pub original: Option<PathBuf>,
}

/// Files in use that `derived.db` does not have. Their old rows stay.
#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct FilesOnlyHere {
    pub files: u64,
    /// The first [`FILES_NAMED`] of them, as `repo: path`.
    pub first: Vec<String>,
}

const FILES_NAMED: usize = 20;

#[derive(Debug, serde::Serialize)]
pub struct TableRows {
    pub name: String,
    pub rows: u64,
}

#[derive(Debug, serde::Serialize)]
pub struct Step {
    pub name: &'static str,
    pub ms: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct Tally {
    /// Pairs of a file version and a salt.
    pub versions: u64,
    pub rows: u64,
}

/// What was in one of the two old tables, see [`Fate`].
#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct OldTable {
    pub name: &'static str,
    /// Of a SCIP index. They stay.
    pub scip_rows: u64,
    pub in_derived_db: Tally,
    pub never_read: Tally,
    pub only_here: Tally,
    pub cleaned: Tally,
    pub cleaned_dropped: bool,
}

/// What becomes of the old rows of one version under one salt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// `derived.db` has them. Dropped.
    Packed,
    /// Under an old salt, which no read asks for. Dropped.
    Hidden,
    /// Nothing else has them, and the version is in use or was a short time
    /// ago. They stay.
    OnlyHere,
    /// Nothing else has them, and `derived_gc` found the version unused and
    /// deleted its other rows. They stay, or go with
    /// [`Options::drop_cleaned`].
    Cleaned,
}

/// `path` with `suffix` after its name.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// Where the finished copy is until it is swapped in.
fn copy_path(db: &Path) -> PathBuf {
    beside(db, ".compact")
}

/// Where the copy is while it is written and checked. A file with this name
/// is from a run that was interrupted.
fn work_path(db: &Path) -> PathBuf {
    beside(db, ".compact-unfinished")
}

fn remove_if_there(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| format!("could not remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

fn length(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.len())
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Write the small copy of `db`, compare it with the original and, if asked,
/// swap it in. `say` gets a line for each step.
///
/// The original is complete and in its place whenever this is interrupted: the
/// copy has a name of its own until a single rename.
pub fn run(db: &Path, options: Options, say: &mut dyn FnMut(&str)) -> Result<Report> {
    ensure!(db.is_file(), "no kb-code index at {}", db.display());
    // SQLite would make an empty one.
    let derived = db.with_file_name(packed::FILE);
    ensure!(
        derived.is_file(),
        "no {}: start the daemon once, so that it fills it",
        derived.display()
    );
    check_epoch(db)?;
    remove_if_there(&work_path(db))?;
    let done = locked_run(db, &derived, options, say);
    if done.is_err() {
        // The error says what went wrong; a file left here is overwritten.
        let _ = std::fs::remove_file(work_path(db));
    }
    done
}

/// This binary has to know every table and today's salts.
fn check_epoch(db: &Path) -> Result<()> {
    let conn = Connection::open(db)?;
    let volume = kb_core::sibling::volume_epoch(&conn)
        .with_context(|| format!("could not read {}", db.display()))?;
    ensure!(
        volume == Some(schema_epoch()),
        "{} is at schema epoch {} and this kb-code at {}: use the kb-code of the daemon that \
         ran last",
        db.display(),
        volume.map_or("none".to_string(), |epoch| epoch.to_string()),
        schema_epoch()
    );
    Ok(())
}

fn locked_run(
    db: &Path,
    derived: &Path,
    options: Options,
    say: &mut dyn FnMut(&str),
) -> Result<Report> {
    let mut steps = Vec::new();
    let mut since = Instant::now();
    let mut step = |name: &'static str, say: &mut dyn FnMut(&str)| {
        let ms = since.elapsed().as_millis() as u64;
        say(&format!("{name}: {:.1} s", ms as f64 / 1000.0));
        steps.push(Step { name, ms });
        since = Instant::now();
    };

    let work = work_path(db);
    let bytes_before = length(db) + length(&beside(db, "-wal"));
    let conn = lock(db, &work)?;
    // The copy of an earlier run is out of date.
    remove_if_there(&copy_path(db))?;
    crate::backup::ensure_free_space(db, &work)
        .context("not enough free space for the copy beside the original")?;
    step("lock the original", say);

    let packed = packed::versions(derived)?;
    let mut versions = Versions::read(&conn, packed)?;
    let files_only_here = versions.files_only_here(&conn)?;
    step("check derived.db", say);

    let kept = build(&conn, &mut versions, options)?;
    step("write the copy", say);

    let tables = verify(&conn, &work, &kept)?;
    std::fs::File::open(&work)?.sync_all()?;
    give_same_owner(db, &work)?;
    std::fs::rename(&work, copy_path(db))?;
    sync_directory(db)?;
    step("compare the copy", say);

    let mut report = Report {
        schema: "kbc-shrink/1",
        db: db.to_path_buf(),
        bytes_before,
        bytes_after: length(&copy_path(db)),
        old_tables: kept.into_iter().map(|kept| kept.table).collect(),
        files_only_here,
        tables,
        steps: Vec::new(),
        copy: Some(copy_path(db)),
        original: None,
    };
    if options.swap {
        report.original = Some(swap(db)?);
        report.copy = None;
        step("swap", say);
    }
    // Only now is the original free again.
    drop(conn);
    report.steps = steps;
    Ok(report)
}

/// A connection to a new database at `work`, with `db` as `old`, which nobody
/// else can open until the connection ends. An error when somebody has it open.
fn lock(db: &Path, work: &Path) -> Result<Connection> {
    let conn = Connection::open(work)?;
    conn.busy_timeout(Duration::from_secs(2))?;
    let path = db.to_str().context("the path of the index is not UTF-8")?;
    conn.execute("ATTACH ?1 AS old", [path])?;
    conn.execute_batch("PRAGMA old.locking_mode = EXCLUSIVE")?;
    // Puts the log into the file, which is then whole without it. That works
    // only for the last connection. The next start turns the log on again.
    let mode = conn.query_row("PRAGMA old.journal_mode = DELETE", [], |r| {
        r.get::<_, String>(0)
    });
    let locked = mode.and_then(|mode| {
        // The lock stays after the COMMIT.
        conn.execute_batch("BEGIN EXCLUSIVE; COMMIT")?;
        Ok(mode == "delete")
    });
    use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};
    match locked {
        Ok(true) => Ok(conn),
        Err(e) if !matches!(e.sqlite_error_code(), Some(DatabaseBusy | DatabaseLocked)) => {
            Err(e).with_context(|| format!("could not lock {}", db.display()))
        }
        _ => bail!(
            "{} is in use: stop the kb-code daemon first. Nothing was changed",
            db.display()
        ),
    }
}

/// What decides about the rows of the old tables.
struct Versions {
    packed: packed::Versions,
    /// The languages of the files that have a blob now.
    in_files: HashMap<String, Vec<String>>,
    /// Blobs with rows in another table of extracted data. Read from the copy,
    /// where these rows are close together.
    extracted: HashSet<String>,
}

impl Versions {
    fn read(conn: &Connection, packed: packed::Versions) -> Result<Self> {
        let mut in_files: HashMap<String, Vec<String>> = HashMap::new();
        let mut stmt = conn.prepare("SELECT DISTINCT blob_hash, lang FROM old.files")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            in_files.entry(row.get(0)?).or_default().push(row.get(1)?);
        }
        Ok(Self {
            packed,
            in_files,
            extracted: HashSet::new(),
        })
    }

    /// The highlights say what `derived.db` does not have: every extracted
    /// file has a row there, also when nothing is coloured. This is no reason
    /// to refuse. [`Self::fate`] keeps the old rows, and for a file that git
    /// does not track, or of a repo that is not loaded, waiting for the walk
    /// at the start would not help: it does not visit them.
    fn files_only_here(&self, conn: &Connection) -> Result<FilesOnlyHere> {
        let mut has_old = conn.prepare(
            "SELECT EXISTS (SELECT 1 FROM old.highlights WHERE blob_hash = ?1 AND salt = ?2)",
        )?;
        let mut files = conn.prepare(
            "SELECT r.name, f.path, f.blob_hash, f.lang
             FROM old.files f JOIN old.repos r ON r.id = f.repo_id
             ORDER BY f.repo_id, f.path",
        )?;
        let mut found = FilesOnlyHere::default();
        let mut rows = files.query([])?;
        while let Some(row) = rows.next()? {
            let (blob, lang): (String, String) = (row.get(2)?, row.get(3)?);
            let Some(lang) = crate::lang::for_id(&lang) else {
                continue;
            };
            let salt = lang.salt_for(SaltFamily::Highlight);
            if self.is_packed("highlights", &blob, |packed| packed == salt) {
                continue;
            }
            let is_here: bool = has_old.query_row([blob.as_str(), salt], |r| r.get(0))?;
            if !is_here {
                continue;
            }
            found.files += 1;
            if found.first.len() < FILES_NAMED {
                let (repo, path): (String, String) = (row.get(0)?, row.get(1)?);
                found.first.push(format!("{repo}: {path}"));
            }
        }
        Ok(found)
    }

    fn is_packed(&self, table: &str, blob: &str, salt: impl Fn(&str) -> bool) -> bool {
        let salts = self.packed.get(table).and_then(|blobs| blobs.get(blob));
        salts.is_some_and(|salts| salts.iter().any(|packed| salt(packed)))
    }

    /// Follows the reads of [`packed`]. One asks for a version under a salt of
    /// today, and looks into the old table when `derived.db` has nothing under
    /// it. [`Store::occurrences_by_names`] also takes any salt for the blob of
    /// a file, of the languages that are not packed.
    fn fate(&self, table: &str, blob: &str, salt: &str) -> Fate {
        if self.is_packed(table, blob, |packed| packed == salt) {
            return Fate::Packed;
        }
        let family = match table {
            "highlights" => SaltFamily::Highlight,
            _ => SaltFamily::Symbol,
        };
        let language = |salt: &str| salt.split('@').next().map(str::to_string);
        let of_a_file = self.in_files.contains_key(blob);
        let is_read = crate::lang::current_salts(family).contains(&salt)
            || (table == "occurrences"
                && of_a_file
                && !self.is_packed(table, blob, |packed| language(packed) == language(salt)));
        if !is_read {
            Fate::Hidden
        } else if of_a_file || self.extracted.contains(blob) {
            Fate::OnlyHere
        } else {
            Fate::Cleaned
        }
    }
}

/// An old table with the ranges of rowids that go into the copy.
struct Kept {
    table: OldTable,
    ranges: Vec<(i64, i64)>,
}

/// Fill the empty `main` from `old`, in the order of `VACUUM`: tables, rows,
/// indexes, and at the end what has no pages of its own.
fn build(conn: &Connection, versions: &mut Versions, options: Options) -> Result<Vec<Kept>> {
    let page_size: i64 = conn.query_row("PRAGMA old.page_size", [], |r| r.get(0))?;
    // No journal: when this is interrupted the file is thrown away.
    // `writable_schema` allows the names SQLite keeps to itself.
    conn.execute_batch(&format!(
        "PRAGMA foreign_keys = OFF;
         PRAGMA temp_store = FILE;
         PRAGMA main.page_size = {page_size};
         PRAGMA main.journal_mode = OFF;
         PRAGMA main.synchronous = OFF;
         PRAGMA main.cache_size = -262144;
         PRAGMA writable_schema = ON;
         BEGIN"
    ))?;
    let texts = |sql: &str| -> rusqlite::Result<Vec<String>> {
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect()
    };
    // SQLite makes `sqlite_sequence` with the first table that needs it.
    for sql in texts(
        "SELECT sql FROM old.sqlite_schema
         WHERE type = 'table' AND rootpage > 0 AND name != 'sqlite_sequence' ORDER BY rowid",
    )? {
        conn.execute_batch(&sql)?;
    }
    let tables = table_names(conn)?;
    let is_old = |table: &String| PACKED_TABLES.contains(&table.as_str());
    for table in tables.iter().filter(|t| !is_old(t) && *t != SEQUENCE) {
        copy_table(conn, table).with_context(|| format!("could not copy the table {table}"))?;
    }
    for table in sweep::index_tables() {
        let blobs = texts(&format!("SELECT DISTINCT blob_hash FROM main.{table}"))?;
        versions.extracted.extend(blobs);
    }
    let mut kept = Vec::new();
    for &table in PACKED_TABLES {
        let found = choose(conn, versions, table, options)?;
        let columns = columns(conn, table)?;
        let mut copy = conn.prepare(&format!(
            "INSERT INTO main.{table} (rowid, {columns})
             SELECT rowid, {columns} FROM old.{table} WHERE rowid BETWEEN ?1 AND ?2"
        ))?;
        for range in &found.ranges {
            copy.execute([range.0, range.1])?;
        }
        kept.push(found);
    }
    for sql in texts("SELECT sql FROM old.sqlite_schema WHERE type = 'index' AND sql IS NOT NULL")?
    {
        conn.execute_batch(&sql)?;
    }
    if tables.iter().any(|table| table == SEQUENCE) {
        // The inserts wrote it, with the numbers of the rows that are left.
        conn.execute_batch("DELETE FROM main.sqlite_sequence")?;
        copy_table(conn, SEQUENCE)?;
    }
    let user_version: i64 = conn.query_row(USER_VERSION_OF_OLD, [], |r| r.get(0))?;
    conn.execute_batch(&format!(
        "INSERT INTO main.sqlite_schema SELECT * FROM old.sqlite_schema
             WHERE type IN ('view', 'trigger') OR (type = 'table' AND rootpage = 0);
         PRAGMA main.user_version = {user_version};
         COMMIT"
    ))?;
    Ok(kept)
}

const SEQUENCE: &str = "sqlite_sequence";
const USER_VERSION_OF_OLD: &str = "PRAGMA old.user_version";

/// The tables that have rows of their own, also those behind a virtual table.
fn table_names(conn: &Connection) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT name FROM old.sqlite_schema WHERE type = 'table' AND rootpage > 0 ORDER BY name",
    )?;
    let names = stmt.query_map([], |r| r.get(0))?;
    Ok(names.collect::<rusqlite::Result<_>>()?)
}

/// The names of the columns, for an `INSERT` or a `SELECT`.
fn columns(conn: &Connection, table: &str) -> Result<String> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1, 'old')")?;
    let names = stmt.query_map([table], |r| r.get::<_, String>(0))?;
    let names: Vec<String> = names
        .map(|name| name.map(|name| quoted(&name)))
        .collect::<rusqlite::Result<_>>()?;
    Ok(names.join(", "))
}

/// All rows, each with its rowid: [`Store::latest_scip_run`] takes the last.
fn copy_table(conn: &Connection, table: &str) -> Result<()> {
    // `SELECT *` lets SQLite copy the pages in order, the index of the primary
    // key too, and keeps the rowids. Except in a table without a key and
    // without an index: there it numbers the rows again.
    let has_key: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1, 'main') WHERE pk > 0)
             OR EXISTS (SELECT 1 FROM pragma_index_list(?1, 'main'))",
        [table],
        |r| r.get(0),
    )?;
    let name = quoted(table);
    if has_key {
        conn.execute(
            &format!("INSERT INTO main.{name} SELECT * FROM old.{name}"),
            [],
        )?;
    } else {
        let columns = columns(conn, table)?;
        conn.execute(
            &format!(
                "INSERT INTO main.{name} (rowid, {columns})
                 SELECT rowid, {columns} FROM old.{name}"
            ),
            [],
        )?;
    }
    Ok(())
}

/// Read the keys of an old table once, in the order it is in on the disk (by
/// an index it would be all over it), and choose the rows that stay.
fn choose(
    conn: &Connection,
    versions: &Versions,
    table: &'static str,
    options: Options,
) -> Result<Kept> {
    let mut found = OldTable {
        name: table,
        cleaned_dropped: options.drop_cleaned,
        ..OldTable::default()
    };
    let mut ranges: Vec<(i64, i64)> = Vec::new();
    let mut after_kept = false;
    let of_scip = match table {
        "occurrences" => "source = 'scip'",
        _ => "0",
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT rowid, blob_hash, salt, {of_scip} FROM old.{table} NOT INDEXED"
    ))?;
    let mut rows = stmt.query([])?;
    let mut fates: HashMap<(String, String), Fate> = HashMap::new();
    // The rows of a version follow each other.
    let mut last: Option<(String, String, Fate)> = None;
    while let Some(row) = rows.next()? {
        let rowid: i64 = row.get(0)?;
        let keep = if row.get(3)? {
            found.scip_rows += 1;
            true
        } else {
            let (blob, salt) = (row.get_ref(1)?.as_str()?, row.get_ref(2)?.as_str()?);
            let (fate, is_new) = match &last {
                Some((b, s, fate)) if b == blob && s == salt => (*fate, false),
                _ => {
                    let key = (blob.to_string(), salt.to_string());
                    let known = fates.get(&key).copied();
                    let fate = known.unwrap_or_else(|| versions.fate(table, blob, salt));
                    last = Some((key.0.clone(), key.1.clone(), fate));
                    fates.insert(key, fate);
                    (fate, known.is_none())
                }
            };
            let tally = match fate {
                Fate::Packed => &mut found.in_derived_db,
                Fate::Hidden => &mut found.never_read,
                Fate::OnlyHere => &mut found.only_here,
                Fate::Cleaned => &mut found.cleaned,
            };
            tally.rows += 1;
            tally.versions += u64::from(is_new);
            match fate {
                Fate::Packed | Fate::Hidden => false,
                Fate::OnlyHere => true,
                Fate::Cleaned => !options.drop_cleaned,
            }
        };
        if keep && !after_kept {
            ranges.push((rowid, rowid));
        } else if let Some(range) = ranges.last_mut().filter(|_| keep) {
            range.1 = rowid;
        }
        after_kept = keep;
    }
    Ok(Kept {
        table: found,
        ranges,
    })
}

/// How many rows, and a hash over every value of them in order.
#[derive(Default)]
struct Digest {
    rows: u64,
    hash: blake3::Hasher,
}

impl Digest {
    fn add(&mut self, conn: &Connection, sql: &str, bind: &[i64]) -> Result<()> {
        let mut stmt = conn.prepare(sql)?;
        let columns = stmt.column_count();
        let mut rows = stmt.query(rusqlite::params_from_iter(bind))?;
        while let Some(row) = rows.next()? {
            self.rows += 1;
            for column in 0..columns {
                use rusqlite::types::ValueRef;
                match row.get_ref(column)? {
                    ValueRef::Null => self.value(0, &[]),
                    ValueRef::Integer(n) => self.value(1, &n.to_le_bytes()),
                    ValueRef::Real(n) => self.value(2, &n.to_bits().to_le_bytes()),
                    ValueRef::Text(text) => self.value(3, text),
                    ValueRef::Blob(bytes) => self.value(4, bytes),
                }
            }
        }
        Ok(())
    }

    fn value(&mut self, kind: u8, bytes: &[u8]) {
        self.hash.update(&[kind]);
        self.hash.update(&(bytes.len() as u64).to_le_bytes());
        self.hash.update(bytes);
    }

    fn end(&self) -> (u64, blake3::Hash) {
        (self.rows, self.hash.finalize())
    }
}

/// Read the copy at `work` with a connection of its own and compare it with
/// `old`: the schema, and in every table each row with its rowid and values.
fn verify(conn: &Connection, work: &Path, kept: &[Kept]) -> Result<Vec<TableRows>> {
    let copy = Connection::open_with_flags(
        work,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let found: String = copy.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
    ensure!(found == "ok", "the copy is damaged: {found}");

    let schema = |conn: &Connection, of: &str| -> Result<Vec<[Option<String>; 4]>> {
        let mut stmt = conn.prepare(&format!(
            "SELECT type, name, tbl_name, sql FROM {of}.sqlite_schema ORDER BY type, name"
        ))?;
        let rows = stmt.query_map([], |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?]))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    };
    ensure!(
        schema(&copy, "main")? == schema(conn, "old")?,
        "the copy has another schema"
    );
    let version = |conn: &Connection, sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0));
    ensure!(
        version(&copy, "PRAGMA main.user_version")? == version(conn, USER_VERSION_OF_OLD)?,
        "the copy has another user_version"
    );

    let mut tables = Vec::new();
    for table in table_names(conn)? {
        let without_rowid: bool = conn.query_row(
            "SELECT wr FROM pragma_table_list WHERE schema = 'old' AND name = ?1",
            [&table],
            |r| r.get(0),
        )?;
        let rowid = if without_rowid { "" } else { "rowid, " };
        let name = quoted(&table);
        let select = |of: &str| format!("SELECT {rowid}* FROM {of}.{name} NOT INDEXED");
        let (mut before, mut after) = (Digest::default(), Digest::default());
        after.add(&copy, &select("main"), &[])?;
        match kept.iter().find(|kept| kept.table.name == table) {
            Some(kept) => {
                let range = format!("{} WHERE rowid BETWEEN ?1 AND ?2", select("old"));
                for (first, last) in &kept.ranges {
                    before.add(conn, &range, &[*first, *last])?;
                }
            }
            None => before.add(conn, &select("old"), &[])?,
        }
        ensure!(
            before.end() == after.end(),
            "the table {table} is not the same in the copy: {} rows, {} expected",
            after.rows,
            before.rows
        );
        tables.push(TableRows {
            name: table,
            rows: after.rows,
        });
    }
    Ok(tables)
}

/// The operator can be another user than the daemon, which has to open the
/// copy.
fn give_same_owner(db: &Path, work: &Path) -> Result<()> {
    use std::os::unix::fs::{chown, MetadataExt};
    let (of, now) = (std::fs::metadata(db)?, std::fs::metadata(work)?);
    std::fs::set_permissions(work, of.permissions())?;
    if (of.uid(), of.gid()) != (now.uid(), now.gid()) {
        chown(work, Some(of.uid()), Some(of.gid()))
            .context("could not give the copy the owner of the original")?;
    }
    Ok(())
}

fn sync_directory(db: &Path) -> Result<()> {
    let directory = db.parent().filter(|p| !p.as_os_str().is_empty());
    std::fs::File::open(directory.unwrap_or(Path::new(".")))?.sync_all()?;
    Ok(())
}

/// Give the original a second name with the date and put the copy in its
/// place. At no moment is there no `index.db`: the daemon would start with an
/// empty one.
fn swap(db: &Path) -> Result<PathBuf> {
    // [`lock`] removed it. With the copy it would be damage.
    let log = beside(db, "-wal");
    ensure!(!log.exists(), "{} is there again", log.display());
    let now = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let original = beside(db, &format!(".before-shrink-{now}"));
    std::fs::hard_link(db, &original).with_context(|| {
        format!(
            "could not give the original the name {}",
            original.display()
        )
    })?;
    std::fs::rename(copy_path(db), db)?;
    sync_directory(db)?;
    Ok(original)
}

#[cfg(test)]
mod shrink_tests {
    use super::*;
    use crate::highlight::{HighlightClass, Span};
    use crate::lang::RUST;
    use crate::occurrences::{Occurrence, SOURCE_TS};

    struct Volume {
        tmp: tempfile::TempDir,
        repo_id: i64,
    }

    /// Every answer the old tables have a part in, and the full-text search.
    type Answers = Vec<String>;

    impl Volume {
        /// As after the update to `derived.db`: `used` is in a file and packed,
        /// `patch` is an old version the cleanup keeps, `gone` one it has
        /// deleted the symbols of. All three have old rows.
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let store = Store::open(&tmp.path().join("index.db")).unwrap();
            let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
            store
                .upsert_file(repo_id, "a.rs", "used", "rust", 1)
                .unwrap();
            // The bytes of a Rust file that is no more, in one of no language.
            store
                .upsert_file(repo_id, "a.txt", "text", "unknown", 1)
                .unwrap();
            for blob in ["used", "patch"] {
                store
                    .mark_derived(blob, SaltFamily::Symbol, RUST.symbol_salt, 0)
                    .unwrap();
            }
            let found = [Occurrence {
                ordinal: 0,
                name: "widget".to_string(),
                role: "def".to_string(),
                line: 1,
                col_start: 3,
                col_end: 9,
                source: SOURCE_TS.to_string(),
                local_def_ordinal: None,
            }];
            let spans = [Span {
                byte_start: 0,
                byte_len: 2,
                class: HighlightClass::Keyword,
            }];
            store
                .replace_occurrences("used", RUST.symbol_salt, &found)
                .unwrap();
            store
                .put_highlights("used", RUST.highlight_salt, &spans)
                .unwrap();
            for blob in ["used", "patch", "gone"] {
                old_rows(&store, blob, RUST.symbol_salt, RUST.highlight_salt);
                old_rows(&store, blob, "rust@old", "rust@old+h");
            }
            old_rows(&store, "text", "rust@old", "rust@old+h");
            store
                .replace_scip_occurrences(
                    "used",
                    RUST.symbol_salt,
                    &[ScipOccurrenceIn {
                        name: "widget".to_string(),
                        role: "def".to_string(),
                        line: 1,
                        col_start: 3,
                        col_end: 9,
                    }],
                )
                .unwrap();
            // Tables with gaps in the rowids, with and without a key, and the
            // tables behind the full-text index.
            store.exec_sql_for_test(
                "INSERT INTO scip_runs (repo_id, head_sha, ingested_at, docs_accepted)
                     VALUES (1, 'first', 5, 1), (1, 'second', 5, 1), (1, 'third', 5, 1);
                 DELETE FROM scip_runs WHERE head_sha = 'first';
                 INSERT INTO file_opens (repo_id, path, opened_at)
                     VALUES (1, 'a.rs', 1), (1, 'a.rs', 2), (1, 'a.rs', 3);
                 DELETE FROM file_opens WHERE opened_at = 2;
                 INSERT INTO transcript_fts (rowid, text)
                     VALUES (3, 'one word'), (7, 'two words'), (9, 'a word');
                 DELETE FROM transcript_fts WHERE rowid = 3;",
            );
            Self { tmp, repo_id }
        }

        fn db(&self) -> PathBuf {
            self.tmp.path().join("index.db")
        }

        fn open(&self) -> Store {
            Store::open(&self.db()).unwrap()
        }

        fn answers(&self) -> Answers {
            let store = self.open();
            let mut all = Vec::new();
            for blob in ["used", "patch", "gone", "text", "stray", "left"] {
                let rows = store.occurrences_for_blob(blob, RUST.symbol_salt).unwrap();
                all.push(format!("{blob} {rows:?}"));
                let spans = store.highlights_for_blob(blob, RUST.highlight_salt);
                all.push(format!("{blob} {:?}", spans.unwrap()));
            }
            let files = store.list_files(self.repo_id).unwrap();
            let named = store.occurrences_by_names(&files, &["widget".to_string()]);
            all.push(format!("{:?}", named.unwrap()));
            let run = store.latest_scip_run(self.repo_id).unwrap().unwrap();
            all.push(run.head_sha);
            let conn = store.read().unwrap();
            for sql in [
                "SELECT rowid FROM transcript_fts WHERE transcript_fts MATCH 'word'",
                "SELECT rowid FROM file_opens",
                "SELECT COUNT(*) FROM sqlite_schema WHERE type = 'trigger'",
            ] {
                let mut stmt = conn.prepare(sql).unwrap();
                let rows = stmt.query_map([], |r| r.get::<_, i64>(0)).unwrap();
                let rows: Vec<i64> = rows.map(|row| row.unwrap()).collect();
                all.push(format!("{rows:?}"));
            }
            all
        }

        fn shrink(&self, swap: bool, drop_cleaned: bool) -> Result<Report> {
            let options = Options { swap, drop_cleaned };
            run(&self.db(), options, &mut |_| {})
        }

        /// The files of the directory that belong to `index.db`.
        fn files(&self) -> Vec<String> {
            let entries = std::fs::read_dir(self.tmp.path()).unwrap();
            let names = entries.map(|e| e.unwrap().file_name().into_string().unwrap());
            let mut names: Vec<String> = names.filter(|n| n.starts_with("index.db")).collect();
            names.sort();
            names
        }
    }

    /// What an earlier version of the daemon extracted from `blob`: two names
    /// and a text for the colours that is larger than a page.
    fn old_rows(store: &Store, blob: &str, salt: &str, highlight_salt: &str) {
        store.exec_sql_for_test(&format!(
            "INSERT INTO occurrences
                 (blob_hash, salt, ordinal, name, role, line, col_start, col_end)
             VALUES ('{blob}', '{salt}', 0, 'widget', 'def', 1, 3, 9),
                    ('{blob}', '{salt}', 1, 'gadget', 'def', 2, 3, 9);
             INSERT INTO highlights (blob_hash, salt, spans)
             VALUES ('{blob}', '{highlight_salt}',
                 CAST('[{{\"byte_start\":1,\"byte_len\":2,\"class\":\"type\"}}]'
                      || printf('%50000s', '') AS BLOB));"
        ));
    }

    fn count(path: &Path, table: &str) -> i64 {
        let conn = Connection::open(path).unwrap();
        let sql = format!("SELECT COUNT(*) FROM {table}");
        conn.query_row(&sql, [], |r| r.get(0)).unwrap()
    }

    fn tally(versions: u64, rows: u64) -> Tally {
        Tally { versions, rows }
    }

    #[test]
    fn the_answers_are_the_same_after_the_swap() {
        let volume = Volume::new();
        let before = volume.answers();
        let report = volume.shrink(true, false).unwrap();
        assert!(report.bytes_after < report.bytes_before, "{report:?}");
        assert_eq!(volume.answers(), before);

        let of = |name: &str| report.old_tables.iter().find(|t| t.name == name).unwrap();
        let expected = OldTable {
            name: "occurrences",
            scip_rows: 1,
            in_derived_db: tally(1, 2),
            // Of `used`, `patch` and `gone`. The one of `text` is read: no
            // other row is there for that file.
            never_read: tally(3, 6),
            only_here: tally(2, 4),
            cleaned: tally(1, 2),
            cleaned_dropped: false,
        };
        assert_eq!(*of("occurrences"), expected);
        let highlights = of("highlights");
        assert_eq!(highlights.in_derived_db, tally(1, 1));
        assert_eq!(highlights.never_read, tally(4, 4));
        assert_eq!(highlights.only_here, tally(1, 1));
        assert_eq!(highlights.cleaned, tally(1, 1));

        // The original has all its rows, under its new name.
        let original = report.original.unwrap();
        assert!(report.copy.is_none());
        assert_eq!(report.files_only_here, FilesOnlyHere::default());
        assert_eq!(count(&original, "occurrences"), 15);
        assert_eq!(count(&volume.db(), "occurrences"), 7);
        assert_eq!(count(&volume.db(), "highlights"), 2);
        let name = original.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("index.db.before-shrink-"), "{name}");
        assert!(volume.files().iter().all(|f| !f.contains("compact")));
    }

    #[test]
    fn cleaned_versions_go_only_when_asked() {
        let volume = Volume::new();
        let before = volume.answers();
        let report = volume.shrink(true, true).unwrap();
        assert!(report.old_tables.iter().all(|t| t.cleaned_dropped));
        let after = volume.answers();
        let lost: Vec<&String> = before.iter().filter(|a| !after.contains(a)).collect();
        assert_eq!(lost.len(), 2, "{lost:?}");
        assert!(lost.iter().all(|answer| answer.starts_with("gone ")));
        assert!(after.contains(&"gone None".to_string()));
    }

    #[test]
    fn without_the_swap_the_original_stays_in_use() {
        let volume = Volume::new();
        let before = volume.answers();
        // What an interrupted run left is no database, and no obstacle.
        std::fs::write(work_path(&volume.db()), b"half").unwrap();
        for _ in 0..2 {
            let report = volume.shrink(false, false).unwrap();
            assert!(report.original.is_none());
            assert_eq!(report.copy, Some(copy_path(&volume.db())));
            assert_eq!(volume.files(), ["index.db", "index.db.compact"]);
            assert_eq!(count(&volume.db(), "occurrences"), 15);
        }
        assert_eq!(volume.answers(), before);
    }

    #[test]
    fn a_database_in_use_is_refused() {
        let volume = Volume::new();
        let store = volume.open();
        let error = volume.shrink(true, false).unwrap_err().to_string();
        assert!(error.contains("in use"), "{error}");
        // The daemon goes on.
        store.upsert_repo("other", "/tmp/other").unwrap();
        drop(store);
        assert!(volume.files().iter().all(|f| !f.contains("compact")));
        volume.shrink(true, false).unwrap();
    }

    #[test]
    fn nobody_can_open_the_original_meanwhile() {
        let volume = Volume::new();
        let conn = lock(&volume.db(), &work_path(&volume.db())).unwrap();
        let other = Connection::open(volume.db()).unwrap();
        other.busy_timeout(Duration::ZERO).unwrap();
        let read = other.query_row("SELECT COUNT(*) FROM repos", [], |r| r.get::<_, i64>(0));
        assert!(read.is_err());
        drop((conn, other));
        assert_eq!(count(&volume.db(), "repos"), 1);
    }

    /// No start puts these into `derived.db`: a file git does not track, and
    /// one of a repo that is not in the config any more.
    #[test]
    fn files_that_no_walk_visits_keep_their_old_rows() {
        let volume = Volume::new();
        let store = volume.open();
        let left = store.upsert_repo("left-repo", "/tmp/left").unwrap();
        for (repo_id, path, blob) in [
            (volume.repo_id, "notes.rs", "stray"),
            (left, "b.rs", "left"),
        ] {
            store.upsert_file(repo_id, path, blob, "rust", 1).unwrap();
            old_rows(&store, blob, RUST.symbol_salt, RUST.highlight_salt);
        }
        drop(store);
        let before = volume.answers();
        assert!(before.iter().any(|a| a.starts_with("stray Some")));
        assert!(before.iter().any(|a| a.starts_with("left Some")));

        // Also with the option that drops the most.
        let report = volume.shrink(true, true).unwrap();
        let expected = FilesOnlyHere {
            files: 2,
            first: vec!["r: notes.rs".to_string(), "left-repo: b.rs".to_string()],
        };
        assert_eq!(report.files_only_here, expected);
        let after = volume.answers();
        for (before, after) in before.iter().zip(&after) {
            assert!(before == after || before.starts_with("gone "), "{after}");
        }
    }

    /// Too early loses nothing, and a later run does the rest.
    #[test]
    fn a_file_the_walk_has_yet_to_visit_keeps_its_old_rows() {
        let volume = Volume::new();
        volume.open().delete_packed("used").unwrap();
        let before = volume.answers();
        let report = volume.shrink(true, false).unwrap();
        assert_eq!(report.files_only_here.first, ["r: a.rs"]);
        assert_eq!(volume.answers(), before);
    }

    #[test]
    fn without_a_derived_db_it_is_refused() {
        let volume = Volume::new();
        let files = volume.open().list_files(volume.repo_id).unwrap();
        std::fs::remove_file(volume.tmp.path().join(packed::FILE)).unwrap();
        let error = volume.shrink(true, false).unwrap_err().to_string();
        assert!(error.contains(packed::FILE), "{error}");
        assert!(volume.files().iter().all(|f| !f.contains("compact")));
        assert_eq!(volume.open().list_files(volume.repo_id).unwrap(), files);
    }

    #[test]
    fn a_copy_that_differs_is_found() {
        for change in [
            "UPDATE scip_runs SET head_sha = 'other' WHERE head_sha = 'third'",
            "UPDATE file_opens SET rowid = 2 WHERE rowid = 1",
            "DELETE FROM highlights",
            "DROP TRIGGER trg_scip_runs_ws",
            "PRAGMA user_version = 9",
        ] {
            let volume = Volume::new();
            let work = work_path(&volume.db());
            let conn = lock(&volume.db(), &work).unwrap();
            let packed = packed::versions(&volume.tmp.path().join(packed::FILE)).unwrap();
            let mut versions = Versions::read(&conn, packed).unwrap();
            let kept = build(&conn, &mut versions, Options::default()).unwrap();
            verify(&conn, &work, &kept).unwrap();
            Connection::open(&work)
                .unwrap()
                .execute_batch(change)
                .unwrap();
            assert!(verify(&conn, &work, &kept).is_err(), "{change}");
        }
    }
}
