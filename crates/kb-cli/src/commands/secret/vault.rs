//! The one seam between `kb secret` and a password manager.
//!
//! Everything else here (the filter, `run`, `new`, `save`, `ls`, the exit
//! codes, the messages) speaks of a vault, an entry and a field, and does not
//! know which program is behind [`Vault`]. A provider is one file that
//! implements it, its table in `secret.toml` and the few lines of `config.rs`
//! that name it (docs/secrets.md, "Another password manager").
//!
//! # What 1Password's `op` would need (checked against its docs, not built)
//!
//! - `installed`: the program `op` on PATH.
//! - login: `op whoami` is an error without one, and so is every other call,
//!   which is then [`Fail::LoggedOut`]. A service account logs in with
//!   `OP_SERVICE_ACCOUNT_TOKEN` in the environment of each call: there is no
//!   session to renew. It must name the vault: `--vault V` every time.
//! - `entries`: `op item list --vault V --format json` (id, title).
//! - `fields`: `op item get ID --vault V --format json`, the labels of
//!   `fields[]` that have a value.
//! - `read`: the `value` of that field in the same JSON; one in a section is
//!   `Section.label`. Not `op read op://V/ID/FIELD`: a reference takes only
//!   some characters, so a name with an accent fails.
//! - `create`: `op item create --vault V -` with the JSON of an item on stdin
//!   (`op item template get Password` shows it), never `field=value` arguments.
//! - `replace`: `op item get` as above, the one value changed, and the JSON on
//!   the stdin of `op item edit ID --vault V`. It keeps the other fields.

use std::fmt;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The field of an entry when nothing else is said, and the one that is saved.
pub const MAIN_FIELD: &str = "password";

/// A value. It has no `Display`, and its `Debug` says nothing.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: String) -> Self {
        Self(value)
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret")
    }
}

/// An entry as it is listed. `id` is the provider's own and is never printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub id: String,
}

/// Why it stopped. Each one has its own exit code (docs/secrets.md).
#[derive(Debug, PartialEq, Eq)]
pub enum Fail {
    /// The configuration, or the program of the password manager, is not there
    /// or not right.
    Setup(String),
    /// No login, or it is over. Holds the sentence on what the person does.
    LoggedOut(String),
    /// A call took longer than the limit, or reached nobody.
    NoAnswer(String),
    /// No such entry or field, or more than one.
    NotFound(String),
    /// The entry is there, and `--replace` was not given.
    Exists(String),
    /// It stopped after something may have been saved: why it stopped, and the
    /// sentences on what is there now and what to do.
    Unsure(Box<Fail>, String),
    /// Anything else. Texts of the provider went through the filter.
    Other(String),
}

pub type Result<T> = std::result::Result<T, Fail>;

/// A password manager, seen from one vault. Every call may answer
/// [`Fail::LoggedOut`] or [`Fail::NoAnswer`]. No value may reach an argument
/// list, a file, or the text of a [`Fail`].
pub trait Vault: Sync {
    /// Whether the program is there. No network, no login.
    fn installed(&self) -> bool;
    /// The entries that are in use, not those in a bin.
    fn entries(&self) -> Result<Vec<Entry>>;
    /// The names of the fields that hold something.
    fn fields(&self, entry: &Entry) -> Result<Vec<String>>;
    /// The value of one field, to the byte. `None`: no such field.
    fn read(&self, entry: &Entry, field: &str) -> Result<Option<Secret>>;
    /// A new entry with the value in [`MAIN_FIELD`].
    fn create(&self, name: &str, value: &Secret) -> Result<()>;
    /// Another value in [`MAIN_FIELD`]. The old one is lost only once the new
    /// one is safe, and nothing else of the entry is lost at all. A failure
    /// means that the old one is there alone, unless it is [`Fail::Unsure`].
    fn replace(&self, entry: &Entry, value: &Secret) -> Result<()>;
}

/// What a call to the program of a provider gave.
pub struct Answer {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Run the program of a provider: `input` on its stdin, no terminal, and an end
/// after `limit` for it and everything it started.
pub fn call(mut command: Command, input: Option<&str>, limit: Duration) -> Result<Answer> {
    let program = command.get_program().to_string_lossy().into_owned();
    let deadline = Instant::now() + limit;
    let mut child = command
        .process_group(0)
        .stdin(match input {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Fail::Setup(format!("`{program}` cannot be started: {e}")))?;

    if let (Some(mut pipe), Some(input)) = (child.stdin.take(), input) {
        let input = input.to_owned();
        // A program that does not read to the end says why on its stderr.
        std::thread::spawn(move || pipe.write_all(input.as_bytes()));
    }
    let (tx, rx) = mpsc::channel();
    let out = child.stdout.take().expect("piped");
    let err = child.stderr.take().expect("piped");
    collect(out, true, tx.clone());
    collect(err, false, tx);

    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let ended = (0..2).all(|_| {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok((true, bytes)) => stdout = bytes,
            Ok((false, bytes)) => stderr = bytes,
            Err(_) => return false,
        }
        true
    });
    while ended && Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Ok(Answer {
                    status,
                    stdout,
                    stderr,
                })
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => return Err(Fail::Other(format!("`{program}`: {e}"))),
        }
    }
    // SAFETY: a plain kill(2) of the group made above; its leader is not reaped
    // yet, so the number is still its own.
    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    let _ = child.wait();
    let secs = limit.as_secs();
    Err(Fail::NoAnswer(format!(
        "nothing came within {secs} seconds"
    )))
}

fn collect(mut pipe: impl Read + Send + 'static, out: bool, to: mpsc::Sender<(bool, Vec<u8>)>) {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        let _ = to.send((out, bytes));
    });
}
