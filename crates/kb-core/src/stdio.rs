//! Terminal output for the `kb` and `kb-code` binaries: a reader that closes
//! the pipe early (`kb search x | head -1`) is a normal end.
//!
//! Rust ignores SIGPIPE, so a closed stdout is an `EPIPE` write error, and the
//! std `println!` turns that into a panic. The macros below shadow the std ones
//! crate-wide (`#[macro_use(print, println, eprint, eprintln)] extern crate
//! kb_core;`), so no call site changes and no verb can forget them.
//!
//! Only the OUTPUT is dropped. The verb runs on to its own end and exit code,
//! so a verb that prints and then writes state is never cut between the two.
//! SIGPIPE is left alone: the daemon and the verbs that feed a child process
//! still see `EPIPE` as an ordinary error on their sockets and child pipes.
//!
//! A verb that follows a stream has no end of its own; its `main` races it
//! against [`stdout_hangup`].

use std::fmt;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Set once a stdout write has failed with a closed pipe.
static STDOUT_CLOSED: AtomicBool = AtomicBool::new(false);

/// How often [`stdout_hangup`] looks at the pipe.
const HANGUP_POLL: Duration = Duration::from_millis(500);

/// A writer for which a closed pipe is a sink. Every other error is returned.
#[derive(Debug)]
pub struct Tolerant<W: Write> {
    inner: W,
    closed: Option<&'static AtomicBool>,
}

impl<W: Write> Tolerant<W> {
    fn settle<T>(&self, r: io::Result<T>, dropped: T) -> io::Result<T> {
        match r {
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {
                if let Some(flag) = self.closed {
                    flag.store(true, Ordering::Relaxed);
                }
                Ok(dropped)
            }
            r => r,
        }
    }
}

impl<W: Write> Write for Tolerant<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let r = self.inner.write(buf);
        self.settle(r, buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let r = self.inner.flush();
        self.settle(r, ())
    }
}

/// Locked stdout for verbs that write bytes themselves. Use it instead of
/// `std::io::stdout()` so the direct writers follow the same rule.
pub fn stdout() -> Tolerant<io::StdoutLock<'static>> {
    Tolerant {
        inner: io::stdout().lock(),
        closed: Some(&STDOUT_CLOSED),
    }
}

/// Write a whole body to stdout and flush it.
pub fn write_stdout(body: &[u8]) -> io::Result<()> {
    let mut out = stdout();
    out.write_all(body)?;
    out.flush()
}

#[doc(hidden)]
pub fn print_stdout(args: fmt::Arguments<'_>) {
    if let Err(e) = stdout().write_fmt(args) {
        panic!("failed printing to stdout: {e}");
    }
}

#[doc(hidden)]
pub fn print_stderr(args: fmt::Arguments<'_>) {
    let mut err = Tolerant {
        inner: io::stderr().lock(),
        closed: None,
    };
    if let Err(e) = err.write_fmt(args) {
        panic!("failed printing to stderr: {e}");
    }
}

/// `true` when stdout is a pipe or socket whose reader is gone: a write already
/// failed, or the next one would.
///
/// `POLLNVAL` is not a hang-up: some platforms answer it for a terminal, and
/// the Rust runtime reopens a stdout that was closed at start.
#[cfg(unix)]
pub fn stdout_closed() -> bool {
    if STDOUT_CLOSED.load(Ordering::Relaxed) {
        return true;
    }
    let mut fd = libc::pollfd {
        fd: libc::STDOUT_FILENO,
        events: 0,
        revents: 0,
    };
    // SAFETY: one stack `pollfd`, timeout 0, no retained pointer.
    let rc = unsafe { libc::poll(&mut fd, 1, 0) };
    rc > 0 && fd.revents & (libc::POLLHUP | libc::POLLERR) != 0
}

#[cfg(not(unix))]
pub fn stdout_closed() -> bool {
    STDOUT_CLOSED.load(Ordering::Relaxed)
}

/// Completes once stdout has no reader. Race a verb that follows a stream
/// against it, never a verb that writes state: the loser is cancelled. The
/// first look comes after one interval, so a verb that fails at once (a bad
/// flag, no daemon) still reports that.
pub async fn stdout_hangup() {
    loop {
        tokio::time::sleep(HANGUP_POLL).await;
        if stdout_closed() {
            return;
        }
    }
}

/// `std::print!`, except that a closed pipe drops the output.
#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => { $crate::stdio::print_stdout(::std::format_args!($($arg)*)) };
}

/// `std::println!`, except that a closed pipe drops the output.
#[macro_export]
macro_rules! println {
    () => { $crate::stdio::print_stdout(::std::format_args!("\n")) };
    ($($arg:tt)*) => {
        $crate::stdio::print_stdout(::std::format_args!("{}\n", ::std::format_args!($($arg)*)))
    };
}

/// `std::eprint!`, except that a closed pipe drops the output.
#[macro_export]
macro_rules! eprint {
    ($($arg:tt)*) => { $crate::stdio::print_stderr(::std::format_args!($($arg)*)) };
}

/// `std::eprintln!`, except that a closed pipe drops the output.
#[macro_export]
macro_rules! eprintln {
    () => { $crate::stdio::print_stderr(::std::format_args!("\n")) };
    ($($arg:tt)*) => {
        $crate::stdio::print_stderr(::std::format_args!("{}\n", ::std::format_args!($($arg)*)))
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fails(io::ErrorKind);

    impl Write for Fails {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(self.0.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(self.0.into())
        }
    }

    #[test]
    fn a_closed_pipe_is_a_sink_and_is_remembered() {
        static CLOSED: AtomicBool = AtomicBool::new(false);
        let mut w = Tolerant {
            inner: Fails(io::ErrorKind::BrokenPipe),
            closed: Some(&CLOSED),
        };
        w.write_all(b"dropped").unwrap();
        w.flush().unwrap();
        assert!(CLOSED.load(Ordering::Relaxed));
    }

    #[test]
    fn any_other_write_error_is_still_an_error() {
        static CLOSED: AtomicBool = AtomicBool::new(false);
        let mut w = Tolerant {
            inner: Fails(io::ErrorKind::StorageFull),
            closed: Some(&CLOSED),
        };
        assert_eq!(
            w.write_all(b"x").unwrap_err().kind(),
            io::ErrorKind::StorageFull
        );
        assert_eq!(w.flush().unwrap_err().kind(), io::ErrorKind::StorageFull);
        assert!(!CLOSED.load(Ordering::Relaxed));
    }
}
