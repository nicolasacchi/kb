//! A watcher that is dropped says at INFO that it stopped. ERROR is for one
//! that goes deaf while it is still in use.
//!
//! In a file of its own: the line comes from the drain thread, which only a
//! global subscriber sees, and a process has one of those.

use kb_core::events::EventBus;
use kb_core::indexer::IngestSink;
use kb_core::types::KbName;
use kb_core::watcher::{Watcher, WatcherConfig};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_dropped_watcher_stops_without_an_error() {
    let log = Captured::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .finish();
    tracing::subscriber::set_global_default(subscriber).unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let kb = KbName::new("smoke").unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    let watcher = Watcher::start(
        WatcherConfig::new(kb.clone(), vec![tmp.path().to_path_buf()])
            .with_debounce(Duration::from_millis(20)),
        IngestSink::new(tx, Arc::new(EventBus::default()), kb),
    )
    .unwrap();
    drop(watcher);

    let deadline = Instant::now() + Duration::from_secs(30);
    let line = loop {
        let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
        if let Some(line) = text.lines().find(|l| l.contains("watcher")) {
            break line.to_string();
        }
        assert!(Instant::now() < deadline, "the drain thread never ended");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(line.contains(" INFO "), "{line}");
    assert!(line.contains("watcher stopped"), "{line}");
}
