//! Writing a program that a test then runs. Shared by the lib's unit tests
//! and the integration tests.

use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// `std::fs::write` for a file that is executed afterwards.
///
/// Tests of one binary run as threads of one process. While `fs::write` holds
/// the file open, another test's `fork` copies that descriptor, and until the
/// forked child reaches its own `exec` the kernel refuses to run the file
/// (`ETXTBSY`, "Text file busy"). So a child process does the writing: this
/// process never has the file open, and there is nothing to copy.
pub fn write_script(path: impl AsRef<Path>, text: impl AsRef<[u8]>) -> io::Result<()> {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "cat > \"$1\"", "sh"])
        .arg(path.as_ref())
        .stdin(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    stdin.write_all(text.as_ref())?;
    drop(stdin);
    match child.wait()? {
        status if status.success() => Ok(()),
        status => Err(io::Error::other(format!("sh: {status}"))),
    }
}
