//! One REST input request at a time per terminal, in arrival order.
//!
//! The paste, enter and keys routes first open the relay's hidden client and
//! then send through it. Opening a closed one takes a moment, and a second
//! request that comes meanwhile finds it half open and could type first. So a
//! request takes a turn around those two steps, and tokio's mutex hands the
//! turns out in the order they were asked for.
//!
//! An Enter gives its turn back before it is sent: the runner holds it until
//! the screen is quiet, and a Ctrl-C must get past it. Keys that answer a
//! question keep theirs while the screen is read ([`super::ask`]).
//!
//! Dispatch takes no turn. Nothing orders its text against the operator's
//! keys, and a turn could not keep the two apart: it would end before the
//! Enter, and keys typed in a browser terminal never take one. It would only
//! make the operator's Ctrl-C wait for a paste. `[dispatch] draft_guard` is
//! what keeps dispatch away from a terminal the operator types in.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::sync::{Mutex as TurnLock, OwnedMutexGuard};

/// How long a request waits for the ones before it. Against a runner that
/// hangs, each of those takes its full deadline: a key that waited for many
/// of them must fail, not arrive a minute late.
const TURN_WAIT: Duration = Duration::from_secs(10);

/// The turns of all terminals. In memory only.
#[derive(Debug, Default)]
pub(crate) struct InputTurns {
    /// Weak, so that a lock lives only while a request holds it or waits for
    /// it. What is left of the others goes when the next lock is made.
    locks: Mutex<HashMap<String, Weak<TurnLock<()>>>>,
}

impl InputTurns {
    /// Wait for the turn on `term`, which lasts until the guard is dropped. A
    /// request that goes away gives up its turn or its place in the line.
    /// `None`: no turn came within [`TURN_WAIT`].
    pub(crate) async fn wait(&self, term: &str) -> Option<OwnedMutexGuard<()>> {
        tokio::time::timeout(TURN_WAIT, self.lock_of(term).lock_owned())
            .await
            .ok()
    }

    fn lock_of(&self, term: &str) -> Arc<TurnLock<()>> {
        let mut locks = self.locks.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(lock) = locks.get(term).and_then(Weak::upgrade) {
            return lock;
        }
        locks.retain(|_, lock| lock.strong_count() > 0);
        let lock = Arc::new(TurnLock::new(()));
        locks.insert(term.to_string(), Arc::downgrade(&lock));
        lock
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::middleware::{Identity, IdentitySource};
    use crate::routes::terms;
    use crate::state::KbHandles;
    use axum::body::Bytes;
    use axum::extract::{Path, State};
    use axum::http::{header, HeaderMap, StatusCode};
    use axum::Extension;
    use std::future::Future;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    use tokio::sync::{watch, Semaphore};

    /// The terminal whose hidden client is slow to open.
    const SLOW: &str = "abcd1234";
    const OTHER: &str = "feed5678";

    /// A fake runner. The first open on [`SLOW`] is answered only after
    /// `opened` has a permit. A later open finds the client there and is
    /// answered at once, as the real runner does. An Enter is answered only
    /// after `quiet` has a permit.
    struct Runner {
        state: Arc<KbHandles>,
        /// `(op, terminal, what was sent)` in the order the runner got them.
        got: watch::Receiver<Vec<(String, String, String)>>,
        opened: Arc<Semaphore>,
        quiet: Arc<Semaphore>,
        _tmp: tempfile::TempDir,
    }

    impl Runner {
        async fn start() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let paths = Arc::new(kb_core::paths::KbPaths::rooted_at(tmp.path(), "tturn"));
            let state = Arc::new(KbHandles::new("tturn".into(), paths, chrono::Utc::now()));
            let sock = tmp.path().join("r.sock");
            {
                let mut cfg = state.config.write().await;
                cfg.terminal.enabled = Some(true);
                cfg.terminal.runner_socket = Some(sock.clone());
                // Only the turns decide these tests, never a slow host.
                cfg.terminal.runner_timeout_secs = Some(60);
            }
            let listener = tokio::net::UnixListener::bind(&sock).unwrap();
            let (log, got) = watch::channel(Vec::new());
            let log = Arc::new(log);
            let opened = Arc::new(Semaphore::new(0));
            let quiet = Arc::new(Semaphore::new(0));
            let first_open = Arc::new(AtomicBool::new(true));
            let (may_open, may_enter) = (opened.clone(), quiet.clone());
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let log = log.clone();
                    let first_open = first_open.clone();
                    let (may_open, may_enter) = (may_open.clone(), may_enter.clone());
                    tokio::spawn(async move {
                        let mut reader = tokio::io::BufReader::new(stream);
                        let mut line = String::new();
                        let _ = reader.read_line(&mut line).await;
                        let req: serde_json::Value =
                            serde_json::from_str(line.trim()).unwrap_or_default();
                        let op = req["op"].as_str().unwrap_or_default().to_string();
                        let term = req["id"].as_str().unwrap_or_default().to_string();
                        let gate = match op.as_str() {
                            "viewer_open"
                                if term == SLOW && first_open.swap(false, Ordering::SeqCst) =>
                            {
                                Some(may_open)
                            }
                            "enter" => Some(may_enter),
                            _ => None,
                        };
                        let what = match op.as_str() {
                            "keys" => &req["input"]["named"][0],
                            _ => &req["text"],
                        };
                        let what = what.as_str().unwrap_or_default().to_string();
                        log.send_modify(|got| got.push((op, term, what)));
                        if let Some(gate) = gate {
                            let _ = gate.acquire().await;
                        }
                        let mut s = reader.into_inner();
                        let _ = s.write_all(b"{\"status\":\"ok\",\"data\":{}}\n").await;
                    });
                }
            });
            Self {
                state,
                got,
                opened,
                quiet,
                _tmp: tmp,
            }
        }

        /// The slow open has reached the runner.
        async fn opening(&mut self) {
            self.got
                .wait_for(|got| got.iter().any(|(op, ..)| op == "viewer_open"))
                .await
                .unwrap();
        }

        /// The input of `term`, in the order the runner got it.
        fn typed(&self, term: &str) -> Vec<String> {
            self.got
                .borrow()
                .iter()
                .filter(|(op, id, _)| id == term && op != "viewer_open")
                .map(|(op, _, what)| match op.as_str() {
                    "enter" => op.clone(),
                    _ => what.clone(),
                })
                .collect()
        }

        fn caller(&self) -> (Extension<Identity>, HeaderMap) {
            let mut headers = HeaderMap::new();
            headers.insert(
                header::ORIGIN,
                self.state.origin.parent_origin.parse().unwrap(),
            );
            headers.insert("x-kb-intent", "terminal".parse().unwrap());
            let identity = Identity {
                user: "u".to_string(),
                source: IdentitySource::Loopback,
            };
            (Extension(identity), headers)
        }

        fn key(&self, term: &str, key: &str) -> impl Future<Output = StatusCode> + Send + 'static {
            let state = State(self.state.clone());
            let (identity, headers) = self.caller();
            let term = Path(term.to_string());
            let body = Bytes::from(format!("{{\"keys\":[\"{key}\"]}}"));
            async move {
                terms::keys(state, identity, headers, term, body)
                    .await
                    .status()
            }
        }

        fn paste(
            &self,
            term: &str,
            text: &str,
        ) -> impl Future<Output = StatusCode> + Send + 'static {
            let state = State(self.state.clone());
            let (identity, headers) = self.caller();
            let term = Path(term.to_string());
            let body = Bytes::from(format!("{{\"text\":\"{text}\"}}"));
            async move {
                terms::paste(state, identity, headers, term, body)
                    .await
                    .status()
            }
        }

        fn enter(&self, term: &str) -> impl Future<Output = StatusCode> + Send + 'static {
            let state = State(self.state.clone());
            let (identity, headers) = self.caller();
            let term = Path(term.to_string());
            async move {
                terms::enter(state, identity, headers, term, Bytes::from_static(b"{}"))
                    .await
                    .status()
            }
        }

        /// Two keys on another terminal, start to end. That terminal waits
        /// for nobody, and a request that was started earlier on [`SLOW`]
        /// had the time to reach the runner, if nothing held it.
        async fn meanwhile(&self) {
            for key in ["1", "2"] {
                assert_eq!(self.key(OTHER, key).await, StatusCode::OK);
            }
        }
    }

    #[tokio::test]
    async fn input_waits_for_the_key_that_opens_the_client_and_other_terminals_do_not() {
        let mut runner = Runner::start().await;
        runner.quiet.add_permits(1);
        let up = tokio::spawn(runner.key(SLOW, "Up"));
        runner.opening().await;
        let paste = tokio::spawn(runner.paste(SLOW, "hi"));
        let enter = tokio::spawn(runner.enter(SLOW));
        runner.meanwhile().await;
        assert_eq!(runner.typed(OTHER), ["1", "2"]);
        assert!(runner.typed(SLOW).is_empty(), "{:?}", runner.typed(SLOW));

        runner.opened.add_permits(1);
        for request in [up, paste, enter] {
            assert_eq!(request.await.unwrap(), StatusCode::OK);
        }
        assert_eq!(runner.typed(SLOW), ["Up", "hi", "enter"]);
    }

    #[tokio::test]
    async fn a_ctrl_c_gets_past_an_enter_that_waits_for_a_quiet_screen() {
        let mut runner = Runner::start().await;
        let enter = tokio::spawn(runner.enter(SLOW));
        runner.opening().await;
        let ctrl_c = tokio::spawn(runner.key(SLOW, "C-c"));
        runner.opened.add_permits(1);
        assert_eq!(ctrl_c.await.unwrap(), StatusCode::OK);
        assert!(!enter.is_finished());

        runner.quiet.add_permits(1);
        assert_eq!(enter.await.unwrap(), StatusCode::OK);
    }

    #[tokio::test]
    async fn requests_that_go_away_do_not_hold_up_the_next() {
        let mut runner = Runner::start().await;
        let holds = tokio::spawn(runner.key(SLOW, "Up"));
        runner.opening().await;
        let waits = tokio::spawn(runner.key(SLOW, "Left"));
        let next = tokio::spawn(runner.key(SLOW, "Down"));
        runner.meanwhile().await;

        // The slow open never ends.
        waits.abort();
        holds.abort();
        assert_eq!(next.await.unwrap(), StatusCode::OK);
        assert_eq!(runner.typed(SLOW), ["Down"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_turn_that_does_not_come_is_given_up() {
        let turns = InputTurns::default();
        let stuck = turns.wait(SLOW).await;
        assert!(stuck.is_some());
        assert!(turns.wait(SLOW).await.is_none());
        drop(stuck);
        assert!(turns.wait(SLOW).await.is_some());
    }

    #[tokio::test]
    async fn ended_terminals_leave_no_locks_behind() {
        let turns = InputTurns::default();
        let held = turns.wait(SLOW).await;
        assert!(held.is_some());
        for n in 0..100 {
            assert!(turns.wait(&format!("t{n}")).await.is_some());
        }
        assert!(turns.locks.lock().unwrap().len() <= 2);
        // The one in use was not swept with them.
        let second = std::pin::pin!(turns.wait(SLOW));
        assert!(futures::poll!(second).is_pending());
    }
}
