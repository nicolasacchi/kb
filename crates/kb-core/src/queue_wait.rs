//! How long one caller's storage messages waited in the actor's queue.
//!
//! The histograms in [`crate::metrics`] say how long messages wait in general.
//! They cannot say it about one slow request, and they are off by default. Here
//! the caller opens a tally for its own work, and the storage actor adds the
//! wait of each message that work sent.

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

tokio::task_local! {
    static TALLY: Arc<QueueWait>;
}

#[derive(Debug, Default)]
pub struct QueueWait {
    total_us: AtomicU64,
    longest_us: AtomicU64,
}

impl QueueWait {
    /// Run `work` and add up the waits of the messages it sends. A task it
    /// spawns is not part of it.
    pub async fn track<F: Future>(self: Arc<Self>, work: F) -> F::Output {
        TALLY.scope(self, work).await
    }

    /// The tally of the work that runs right now, if somebody opened one.
    pub(crate) fn current() -> Option<Arc<Self>> {
        TALLY.try_with(Arc::clone).ok()
    }

    pub(crate) fn add(&self, waited: Duration) {
        let us = waited.as_micros() as u64;
        self.total_us.fetch_add(us, Ordering::Relaxed);
        self.longest_us.fetch_max(us, Ordering::Relaxed);
    }

    /// Over all messages. Messages sent side by side wait at the same time, so
    /// this can be more than the time that passed.
    pub fn total_ms(&self) -> u64 {
        self.total_us.load(Ordering::Relaxed) / 1_000
    }

    /// The longest wait of one message.
    pub fn longest_ms(&self) -> u64 {
        self.longest_us.load(Ordering::Relaxed) / 1_000
    }
}
