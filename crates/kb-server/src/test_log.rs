//! Log capture for unit tests that share one process.

use tracing::subscriber::NoSubscriber;
use tracing::Dispatch;

/// Hold the result for as long as a test captures logs with a subscriber of its
/// own thread.
///
/// `tracing` decides once per log line whether anybody wants it, when the line
/// first runs. While only one subscriber exists it asks only the thread that
/// runs the line. If that is another test's thread, which has none, the line
/// stays off for the capturing test too. With a second subscriber it asks all.
#[must_use]
pub(crate) fn ask_every_subscriber() -> Dispatch {
    Dispatch::new(NoSubscriber::default())
}

#[test]
fn a_line_first_run_by_another_thread_is_captured() {
    fn line() {
        tracing::info!("the line");
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    let sub = tracing_subscriber::fmt()
        .with_writer(std::sync::Arc::new(file.reopen().unwrap()))
        .finish();
    let _all = ask_every_subscriber();
    tracing::subscriber::with_default(sub, || {
        std::thread::spawn(line).join().unwrap();
        line();
    });
    let log = std::fs::read_to_string(file.path()).unwrap();
    assert_eq!(log.matches("the line").count(), 1, "{log}");
}
