//! Terminal output for the kb-term binaries: a reader that closes the pipe
//! early (`kb-term ls | head -1`) is a normal end.
//!
//! The same rule as `kb_core::stdio`, kept as a small copy because this crate
//! has no `kb-core` edge. Rust ignores SIGPIPE, so a closed stdout is an
//! `EPIPE` write error, and the std `println!` turns that into a panic. The
//! macros below shadow the std ones in the whole crate (and in the binaries,
//! through `#[macro_use] extern crate`), so no verb can forget them.
//!
//! Only the output is dropped: the verb runs on to its own end and exit code.
//! SIGPIPE is left alone, so the runner and its child processes see no change.

use std::fmt::Arguments;
use std::io::{self, ErrorKind, Write};

fn emit(mut out: impl Write, name: &str, args: Arguments<'_>) {
    match out.write_fmt(args) {
        Err(e) if e.kind() != ErrorKind::BrokenPipe => panic!("failed printing to {name}: {e}"),
        _ => {}
    }
}

#[doc(hidden)]
pub fn print_stdout(args: Arguments<'_>) {
    emit(io::stdout().lock(), "stdout", args);
}

#[doc(hidden)]
pub fn print_stderr(args: Arguments<'_>) {
    emit(io::stderr().lock(), "stderr", args);
}

/// `true` when stdout is a pipe, socket or terminal whose other end is gone.
pub fn stdout_closed() -> bool {
    let mut fd = libc::pollfd {
        fd: libc::STDOUT_FILENO,
        events: 0,
        revents: 0,
    };
    // SAFETY: one stack `pollfd`, timeout 0, no retained pointer.
    let rc = unsafe { libc::poll(&mut fd, 1, 0) };
    rc > 0 && fd.revents & (libc::POLLHUP | libc::POLLERR) != 0
}

/// `std::print!`, except that a closed pipe drops the output.
#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => { $crate::stdio::print_stdout(::std::format_args!($($arg)*)) };
}

/// `std::println!`, except that a closed pipe drops the output.
#[macro_export]
macro_rules! println {
    ($($arg:tt)*) => {
        $crate::stdio::print_stdout(::std::format_args!("{}\n", ::std::format_args!($($arg)*)))
    };
}

/// `std::eprintln!`, except that a closed pipe drops the output.
#[macro_export]
macro_rules! eprintln {
    ($($arg:tt)*) => {
        $crate::stdio::print_stderr(::std::format_args!("{}\n", ::std::format_args!($($arg)*)))
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fails(ErrorKind);

    impl Write for Fails {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(self.0.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_closed_pipe_drops_the_output() {
        emit(Fails(ErrorKind::BrokenPipe), "stdout", format_args!("x"));
    }

    #[test]
    #[should_panic(expected = "failed printing to stdout")]
    fn any_other_write_error_is_still_reported() {
        emit(Fails(ErrorKind::StorageFull), "stdout", format_args!("x"));
    }
}
