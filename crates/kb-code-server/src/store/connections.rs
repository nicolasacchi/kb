//! Who has a connection to a database of the store, and for how long.
//!
//! One connection writes, behind a mutex. Every read has a read-only one to
//! itself, so a slow read holds up nobody: with the index on a disk and not
//! in the page cache, a single read can take minutes. The index is in WAL
//! mode: a read sees what was committed when it began, whatever is written
//! while it runs.
use super::*;
use parking_lot::{Condvar, MutexGuard};
use std::ops::{Deref, DerefMut};
use std::panic::Location;
use std::time::{Duration, Instant};

/// How many reads run at a time. One more waits until one of them ends.
const READERS: usize = 32;
/// Whoever has a connection for longer than this is named in the log.
const SLOW: Duration = Duration::from_secs(5);

/// The read-only connections. Each is opened when a read finds none free, and
/// stays open.
#[derive(Default)]
pub(super) struct Readers {
    pool: Mutex<Pool>,
    freed: Condvar,
}

#[derive(Default)]
struct Pool {
    idle: Vec<Connection>,
    open: usize,
}

impl Readers {
    fn take(&self, path: &Path) -> Result<Connection> {
        let mut pool = self.pool.lock();
        loop {
            if let Some(conn) = pool.idle.pop() {
                return Ok(conn);
            }
            if pool.open < READERS {
                break;
            }
            self.freed.wait(&mut pool);
        }
        pool.open += 1;
        drop(pool);
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let opened = Connection::open_with_flags(path, flags);
        if opened.is_err() {
            self.give_back(None);
        }
        Ok(opened?)
    }

    /// `None` when the connection is gone.
    fn give_back(&self, conn: Option<Connection>) {
        let mut pool = self.pool.lock();
        match conn {
            Some(conn) => pool.idle.push(conn),
            None => pool.open -= 1,
        }
        self.freed.notify_one();
    }
}

/// The connection of one read. All its statements see the same state.
pub(super) struct Reading<'a> {
    readers: &'a Readers,
    /// `None` only while it is dropped.
    conn: Option<Connection>,
    _watch: Watch,
}

impl Deref for Reading<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("a read has its connection")
    }
}

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        // One that cannot end its transaction would show the next read the
        // state of now.
        let ended = |conn: &Connection| conn.execute_batch("COMMIT").is_ok();
        self.readers.give_back(self.conn.take().filter(ended));
    }
}

/// The one connection that writes.
pub(super) struct Writing<'a> {
    conn: MutexGuard<'a, Connection>,
    _watch: Watch,
}

impl Deref for Writing<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.conn
    }
}

impl DerefMut for Writing<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }
}

/// Logs a call that has its connection for too long.
struct Watch {
    since: Instant,
    at: &'static Location<'static>,
    writes: bool,
}

impl Watch {
    fn new(at: &'static Location<'static>, writes: bool) -> Self {
        let since = Instant::now();
        Self { since, at, writes }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let held = self.since.elapsed();
        if held >= SLOW {
            tracing::warn!(
                at = %self.at,
                writes = self.writes,
                held_ms = held.as_millis() as u64,
                "kb-code store: a call had its connection for a long time"
            );
        }
    }
}

/// One database: the connection that writes it, and those that read it.
pub(super) struct Db {
    writer: Mutex<Connection>,
    path: PathBuf,
    readers: Readers,
}

impl Db {
    pub(super) fn new(writer: Connection, path: &Path) -> Self {
        Self {
            writer: Mutex::new(writer),
            path: path.to_path_buf(),
            readers: Readers::default(),
        }
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// The connection for what writes. A read on it waits for every write and
    /// makes the writes wait: use [`Self::read`].
    ///
    /// parking_lot, not std — eventual fairness is load-bearing here (see the
    /// Cargo.toml dep comment + the module doc's incident note): under a sink
    /// reconcile burst the writer re-locks in a tight per-file loop, and std's
    /// unfair handoff let who waited starve for the whole burst.
    #[track_caller]
    pub(super) fn lock(&self) -> Writing<'_> {
        let at = Location::caller();
        let conn = self.writer.lock();
        let _watch = Watch::new(at, true);
        Writing { conn, _watch }
    }

    /// A connection for what only reads.
    #[track_caller]
    pub(super) fn read(&self) -> Result<Reading<'_>> {
        let at = Location::caller();
        let reading = Reading {
            conn: Some(self.readers.take(&self.path)?),
            readers: &self.readers,
            _watch: Watch::new(at, false),
        };
        reading.execute_batch("BEGIN")?;
        Ok(reading)
    }

    fn hold_all(&self) -> (Vec<Result<Reading<'_>>>, Writing<'_>) {
        ((0..READERS).map(|_| self.read()).collect(), self.lock())
    }
}

impl Store {
    /// [`Db::lock`] of `index.db`.
    #[track_caller]
    pub(super) fn lock(&self) -> Writing<'_> {
        self.index.lock()
    }

    /// [`Db::read`] of `index.db`.
    #[track_caller]
    pub(super) fn read(&self) -> Result<Reading<'_>> {
        self.index.read()
    }

    /// TEST-ONLY (compiled unconditionally so INTEGRATION tests — a separate
    /// crate, where `#[cfg(test)]` items are invisible — can reach it): hold
    /// every connection of the store for `dur`, so that each call waits.
    /// Exists solely for the async-worker-starvation regression test (see the
    /// module doc's 2026-08-31 incident note).
    #[doc(hidden)]
    pub fn hold_lock_for_test(&self, dur: Duration) {
        let _held = (self.index.hold_all(), self.packed.hold_all());
        std::thread::sleep(dur);
    }
}

#[cfg(test)]
mod connections_tests {
    use super::*;
    use std::sync::{mpsc, Arc};

    fn open() -> (tempfile::TempDir, Arc<Store>) {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("index.db")).unwrap();
        (tmp, Arc::new(store))
    }

    /// What `call` gives, from a thread of its own; it must not take long.
    fn soon<T: Send + 'static>(call: impl FnOnce() -> T + Send + 'static) -> T {
        let (done, answer) = mpsc::channel();
        std::thread::spawn(move || done.send(call()));
        let answer = answer.recv_timeout(Duration::from_secs(30));
        answer.expect("the call waits for a connection")
    }

    #[test]
    fn a_read_waits_neither_for_a_write_nor_for_another_read() {
        let (_tmp, store) = open();
        let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
        store.upsert_file(repo_id, "a.rs", "h", "rust", 1).unwrap();
        let files = |store: &Arc<Store>| {
            let store = store.clone();
            soon(move || store.list_files(repo_id).unwrap().len())
        };

        let writing = store.lock();
        assert_eq!(files(&store), 1);
        drop(writing);

        let reading = store.read().unwrap();
        assert_eq!(files(&store), 1);
        let writer = store.clone();
        soon(move || writer.upsert_file(repo_id, "b.rs", "h", "rust", 1)).unwrap();
        assert_eq!(files(&store), 2);
        drop(reading);
    }

    #[test]
    fn a_read_sees_one_state_and_the_next_one_what_was_written() {
        let (_tmp, store) = open();
        let repos = |conn: &Connection| -> i64 {
            let count = "SELECT COUNT(*) FROM repos";
            conn.query_row(count, [], |r| r.get(0)).unwrap()
        };
        let reading = store.read().unwrap();
        assert_eq!(repos(&reading), 0);
        store.upsert_repo("r", "/tmp/r").unwrap();
        assert_eq!(repos(&reading), 0);
        drop(reading);
        // The same connection again: the read before has ended on it.
        assert_eq!(repos(&store.read().unwrap()), 1);
        assert_eq!(store.index.readers.pool.lock().open, 1);
    }

    #[test]
    fn a_read_cannot_write() {
        let (_tmp, store) = open();
        let conn = store.read().unwrap();
        assert!(conn.execute("DELETE FROM repos", []).is_err());
    }

    #[test]
    fn a_read_too_many_waits_for_one_to_end() {
        let (_tmp, store) = open();
        let mut all: Vec<_> = (0..READERS).map(|_| store.read().unwrap()).collect();
        let (done, answer) = mpsc::channel();
        let reader = store.clone();
        std::thread::spawn(move || done.send(reader.repo_id("r").unwrap()));
        let early = answer.recv_timeout(Duration::from_millis(200));
        assert_eq!(early, Err(mpsc::RecvTimeoutError::Timeout));
        all.pop();
        assert_eq!(answer.recv_timeout(Duration::from_secs(30)), Ok(None));
        assert_eq!(store.index.readers.pool.lock().open, READERS);
    }
}
