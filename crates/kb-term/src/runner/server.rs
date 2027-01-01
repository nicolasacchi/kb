//! `runner.sock`: newline-delimited JSON over a unix stream.
//!
//! Many requests per connection; the request line is capped at 128 KiB
//! (longer -> `bad-request`, connection closed). Responses answer in the
//! envelope `{v: 1, id, status: "ok"|"err", ...}`.
//!
//! The socket is bound under a 077 umask and `chmod 0600`. An existing
//! path that answers a probe connection means "another runner is
//! running"; a dead socket file is unlinked and re-bound. A connection
//! whose peer uid differs from the runner's uid is rejected.
//!
//! On SIGTERM/SIGINT kb-termd stops accepting, closes anchor masters,
//! removes `runner.sock` and leaves every holder alone.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

use serde_json::{json, Value};

use crate::runner::media;
use crate::runner::rpc;
use crate::runner::supervisor::Supervisor;
use crate::runner::upload;
use crate::runner::Runner;

/// The default umask for the runner socket (then `chmod 0600` as well).
const RUNNER_UMASK: u32 = 0o077;
/// 128 KiB request line cap. The worst legal escape is 2x: paste text
/// may not carry C0 controls other than tab and newline, nor DEL, so the
/// only bytes that grow when JSON-escaped are the quote and the
/// backslash (one byte to two). A 32 KiB paste of quotes is therefore
/// about 64 KiB plus the envelope, which the old 64 KiB cap refused.
const MAX_LINE: usize = 128 * 1024;

/// Bind `runner.sock`, replacing a stale socket file.
pub fn bind_runner_socket(path: &Path) -> std::io::Result<UnixListener> {
    if path.exists() {
        if probe_live(path) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AddrInUse,
                "another runner is running",
            ));
        }
        let _ = std::fs::remove_file(path);
    }
    bind_private(path, &umask_lock())
}

/// The umask belongs to the whole process: without the lock, two binds at
/// once can each restore the other's 077 and leave it in force for good.
fn umask_lock() -> std::sync::MutexGuard<'static, ()> {
    static UMASK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    UMASK.lock().unwrap_or_else(|e| e.into_inner())
}

fn bind_private(
    path: &Path,
    _held: &std::sync::MutexGuard<'_, ()>,
) -> std::io::Result<UnixListener> {
    let old_umask = unsafe { libc::umask(RUNNER_UMASK) };
    let result = UnixListener::bind(path);
    unsafe {
        libc::umask(old_umask);
    }
    let listener = result?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

fn probe_live(path: &Path) -> bool {
    // A live runner answers a connect; a dead socket file fails with
    // ECONNREFUSED. Any successful connect means "someone is listening".
    std::os::unix::net::UnixStream::connect(path).is_ok()
}

/// The peer-uid gate as a pure predicate: only a connection from the
/// runner's own uid runs; anything else (a different uid, or no
/// credential at all) is rejected.
fn peer_uid_allowed(peer: Option<u32>, server_uid: u32) -> bool {
    peer == Some(server_uid)
}

/// The peer uid of a connected stream (`SO_PEERCRED`).
fn peer_uid(stream: &UnixStream) -> Option<u32> {
    use std::os::unix::io::AsRawFd;
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut cred as *mut _ as *mut libc::c_void,
            &mut len,
        )
    };
    if rc == 0 {
        Some(cred.uid)
    } else {
        None
    }
}

/// Serve until a shutdown signal arrives. `shutdown` is signalled by the
/// caller (SIGTERM/SIGINT handling lives in the binary); the socket file
/// is removed and anchors closed before returning. Holders are untouched.
pub async fn serve<S: Supervisor + 'static>(
    runner: Arc<Runner<S>>,
    listener: UnixListener,
    sock_path: PathBuf,
    shutdown: broadcast::Receiver<()>,
) -> std::io::Result<()> {
    let mut shutdown = shutdown;
    let live = crate::runner::discovery::session_ids(&runner);
    runner.browsers.start(&live).await;
    let idle_close = tokio::spawn(close_idle_viewers_forever(Arc::downgrade(&runner)));
    let runs_kept = tokio::spawn(crate::runner::runs::keep_forever(Arc::downgrade(&runner)));
    loop {
        tokio::select! {
            _ = shutdown.recv() => {
                // Stop accepting, close anchor masters, remove the socket,
                // leave every holder alone.
                // The idle close must have ended before the viewers go, or it
                // could record the emptied set as the durable one.
                idle_close.abort();
                let _ = idle_close.await;
                runs_kept.abort();
                let _ = runs_kept.await;
                runner.browsers.close_all().await;
                runner.close_all_anchors().await;
                runner.close_viewers_for_all().await;
                if let Some(runs) = &runner.runs {
                    runs.host().close_all_anchors().await;
                    runs.host().close_viewers_for_all().await;
                }
                drop(listener);
                let _ = std::fs::remove_file(&sock_path);
                return Ok(());
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        if !peer_uid_allowed(peer_uid(&stream), runner.server_uid) {
                            // Wrong-uid connection: reject silently.
                            continue;
                        }
                        tokio::spawn(handle_connection(runner.clone(), stream));
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "accept failed");
                    }
                }
            }
        }
    }
}

/// Close the hidden clients that nobody has typed through for a while, finish
/// the pauses whose stop gave no answer and close the browsers whose terminal
/// ended by itself, once per
/// [`IDLE_CHECK_EVERY`](crate::viewer::IDLE_CHECK_EVERY). Holds the runner only
/// during a pass, so a dropped runner ends the task.
async fn close_idle_viewers_forever<S: Supervisor + 'static>(runner: std::sync::Weak<Runner<S>>) {
    loop {
        tokio::time::sleep(crate::viewer::IDLE_CHECK_EVERY).await;
        let Some(runner) = runner.upgrade() else {
            return;
        };
        runner.close_idle_viewers().await;
        crate::runner::pause::finish_lost(&runner).await;
        crate::runner::browser::end_lost(&runner).await;
    }
}

async fn handle_connection<S: Supervisor + 'static>(runner: Arc<Runner<S>>, stream: UnixStream) {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    loop {
        let mut line = String::new();
        // Bounded read: an unterminated line can never buffer past
        // MAX_LINE + 1 bytes, so an oversized client is answered
        // `bad-request` instead of exhausting memory.
        let n = match (&mut reader)
            .take((MAX_LINE + 1) as u64)
            .read_line(&mut line)
            .await
        {
            Ok(n) => n,
            Err(_) => return,
        };
        if n == 0 {
            return; // EOF
        }
        if n > MAX_LINE {
            // Over-long request: bad-request and close the connection.
            // Even a newline-terminated line is rejected: the cap is a
            // byte count, not a terminator check, so a line of
            // MAX_LINE + 1 bytes (131073 with the `\n`) cannot fall through
            // to the parser.
            let err = crate::wire::Response::Err {
                code: "bad-request".to_string(),
                message: "request line exceeds 128 KiB".to_string(),
            };
            let _ = respond(&mut write_half, None, err).await;
            return;
        }
        let req_id = request_id(&line);
        // The `stream` op splices onto this connection: it is the LAST
        // request this connection ever answers. A successful open is
        // answered with the standard ok envelope, then the connection
        // becomes a tap relay (see `crate::runner::stream`). An open
        // failure is an ordinary error reply and the connection closes.
        if let Ok(crate::wire::Request::Stream {
            id,
            from,
            epoch,
            mseq,
            history,
            profile,
        }) = rpc::parse_request(line.as_bytes())
        {
            let join = Join {
                from,
                epoch,
                mseq,
                history,
                profile,
            };
            splice_stream(&runner, id, join, reader, write_half, req_id).await;
            return;
        }
        // The same splice for the terminal of a run, which another runner has.
        if let Ok(crate::wire::Request::RunStream {
            id,
            run,
            from,
            epoch,
            mseq,
            history,
            profile,
        }) = rpc::parse_request(line.as_bytes())
        {
            let runs = crate::runner::runs::of(&runner);
            match runs.and_then(|runs| runs.known(&id, &run).map(|()| runs)) {
                Ok(runs) => {
                    let join = Join {
                        from,
                        epoch,
                        mseq,
                        history,
                        profile,
                    };
                    splice_stream(runs.host(), run, join, reader, write_half, req_id).await;
                }
                Err(e) => {
                    let err = crate::wire::Response::Err {
                        code: e.code().to_string(),
                        message: e.message(),
                    };
                    let _ = respond(&mut write_half, req_id, err).await;
                }
            }
            return;
        }
        // `browser_view` is such a last request, too.
        if let Ok(crate::wire::Request::BrowserView { id, w, h }) =
            rpc::parse_request(line.as_bytes())
        {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let opened = async {
                if !crate::runner::browser::view::is_size(w, h) {
                    return Err(crate::runner::RunnerError::BadRequest(
                        "a view has 160 to 2560 pixels each way".to_string(),
                    ));
                }
                let term = rpc::browser_term(&runner, &id).await?;
                let view = term.view((w, h), tx).await;
                let view = view.map_err(crate::runner::RunnerError::Browser)?;
                Ok((term, view))
            };
            match opened.await {
                Ok((term, view)) => {
                    let ok = crate::wire::Response::Ok {
                        data: json!({ "view": view }),
                    };
                    if respond(&mut write_half, req_id, ok).await.is_err() {
                        term.view_left(&view);
                        return;
                    }
                    crate::runner::browser::view::splice(term, view, rx, reader, write_half).await;
                }
                Err(e) => {
                    let err = crate::wire::Response::Err {
                        code: e.code().to_string(),
                        message: e.message(),
                    };
                    let _ = respond(&mut write_half, req_id, err).await;
                }
            }
            return;
        }
        let resp = match rpc::parse_request(line.as_bytes()) {
            Ok(crate::wire::Request::Media { sha256 }) => {
                if respond_media(&mut write_half, req_id, &runner, sha256)
                    .await
                    .is_err()
                {
                    return;
                }
                continue;
            }
            Ok(crate::wire::Request::FsGet {
                id,
                root,
                path,
                offset,
                len,
                browse_roots,
            }) => {
                if respond_fs_get(
                    &mut write_half,
                    req_id,
                    &runner,
                    (id, root, path, browse_roots),
                    offset,
                    len,
                )
                .await
                .is_err()
                {
                    return;
                }
                continue;
            }
            Ok(crate::wire::Request::FsDoc { cwd, path }) => {
                if respond_fs_doc(&mut write_half, req_id, cwd, path)
                    .await
                    .is_err()
                {
                    return;
                }
                continue;
            }
            Ok(crate::wire::Request::Upload { id, mime, len }) => {
                // The body follows the request line on this connection. A
                // refusal before the body is read (or a short body) leaves
                // the stream out of step, so the connection ends there.
                if !respond_upload(&mut reader, &mut write_half, req_id, &runner, id, mime, len)
                    .await
                {
                    return;
                }
                continue;
            }
            Ok(crate::wire::Request::UploadAppend {
                id,
                upload,
                offset,
                len,
            }) => {
                // Same framing as `upload`: a refusal before the body is
                // read, or a short body, ends the connection.
                if !respond_upload_append(
                    &mut reader,
                    &mut write_half,
                    req_id,
                    &runner,
                    (id, upload),
                    offset,
                    len,
                )
                .await
                {
                    return;
                }
                continue;
            }
            // An `exec` command must not outlive the connection that asked
            // for it: when the peer hangs up first the dispatch future is
            // dropped, and its guard ends the command
            // (see `crate::runner::exec`). A `search` ends its captures the
            // same way, so the next one does not run beside it. An
            // `outside_end` whose asker is gone before the signal stops
            // nothing: nobody would go on with the session.
            Ok(
                req @ (crate::wire::Request::Exec { .. }
                | crate::wire::Request::Search { .. }
                | crate::wire::Request::OutsideEnd { .. }),
            ) => {
                tokio::select! {
                    resp = rpc::dispatch(&runner, &req) => resp,
                    () = peer_gone(&mut reader) => return,
                }
            }
            Ok(req) => rpc::dispatch(&runner, &req).await,
            Err(e) => crate::wire::Response::Err {
                code: e.code().to_string(),
                message: e.message(),
            },
        };
        if respond(&mut write_half, req_id, resp).await.is_err() {
            return;
        }
    }
}

/// Where a viewer that joins a stream wants to go on.
struct Join {
    from: Option<u64>,
    epoch: Option<String>,
    mseq: Option<u64>,
    history: Option<u32>,
    profile: Option<crate::wire::Profile>,
}

/// Turn the connection into a relay to the tap of terminal `id`, to its end.
async fn splice_stream<S: Supervisor>(
    runner: &Runner<S>,
    id: String,
    join: Join,
    reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write_half: tokio::net::unix::OwnedWriteHalf,
    req_id: Option<Value>,
) {
    let Join {
        from,
        epoch,
        mseq,
        history,
        profile,
    } = join;
    if !crate::runner::ids::valid_id(&id) {
        let err = crate::wire::Response::Err {
            code: "invalid-id".to_string(),
            message: format!("invalid terminal id `{id}`"),
        };
        let _ = respond(&mut write_half, req_id, err).await;
        return;
    }
    // The client-side halves for the splice: the read half
    // comes from the line reader (any spliced frame starts
    // here), the write half is the one the RPC loop holds.
    let client_read = reader.into_inner();
    let history = history.filter(|_| !runner.tap_wants_no_history_field(&id));
    let profile = profile.unwrap_or(crate::wire::Profile::Desktop);
    let (tap, viewer, _slot) = match crate::runner::stream::connect_tap(
        runner,
        &id,
        from,
        epoch.as_deref(),
        mseq,
        history,
        profile,
    )
    .await
    {
        Ok(tap) => tap,
        Err(e) => {
            let err = crate::wire::Response::Err {
                code: e.code().to_string(),
                message: e.message(),
            };
            let _ = respond(&mut write_half, req_id, err).await;
            return;
        }
    };
    // The ok envelope goes out first so the client starts
    // decoding envelopes only after the handshake. It names the
    // viewer id this stream joined the tap under: the client
    // prefixes its C->S envelopes with the same id.
    let ok = crate::wire::Response::Ok {
        data: json!({ "viewer": viewer }),
    };
    if respond(&mut write_half, req_id, ok).await.is_err() {
        return;
    }
    let tap = if history.is_some() {
        let plain = crate::runner::stream::join_envelope(
            &viewer,
            from,
            epoch.as_deref(),
            mseq,
            None,
            profile,
        );
        let answered = match plain {
            Ok(plain) => crate::runner::stream::answered_tap(runner, &id, tap, &plain).await,
            Err(e) => Err(std::io::Error::other(e.to_string())),
        };
        match answered {
            Ok((tap, first)) => {
                if write_half.write_all(&first).await.is_err() {
                    return;
                }
                tap
            }
            Err(e) => {
                tracing::debug!(%id, %viewer, error = %e, "the tap is gone");
                return;
            }
        }
    } else {
        tap
    };
    let (tap_read, tap_write) = tap.into_split();
    let mut input = crate::runner::stream::HiddenInput::new(runner, &id, &viewer);
    let ended = crate::runner::stream::splice(
        tap_read,
        tap_write,
        client_read,
        write_half,
        &viewer,
        &mut input,
    )
    .await;
    // The viewer's hidden client (if the user typed) dies with
    // its stream, whichever side ended it.
    input.close().await;
    if let Err(e) = ended {
        tracing::debug!(%id, %viewer, error = %e, "stream splice ended with an error");
    }
}

/// Resolves once the peer has closed its sending side (or the read fails).
/// Bytes of a further request arriving first leave it pending for good:
/// they stay buffered for the request loop, which reads them next.
async fn peer_gone(reader: &mut BufReader<tokio::net::unix::OwnedReadHalf>) {
    match reader.fill_buf().await {
        Ok(buf) if !buf.is_empty() => std::future::pending().await,
        _ => {}
    }
}

/// Answer an `upload` request (T18). Returns whether the connection may
/// carry another request: every refusal that leaves body bytes unread (or
/// a body cut short) returns `false`, and so does a failed write.
///
/// The order is the contract: the id grammar and the session's presence
/// are checked, and `len` against the cap, BEFORE a body byte is read, so
/// a refused request costs no memory; the body is then read in full under
/// [`upload::UPLOAD_BODY_TIMEOUT`] and only a complete body reaches the
/// disk, so a short body leaves nothing behind.
async fn respond_upload<S: Supervisor + 'static>(
    reader: &mut BufReader<tokio::net::unix::OwnedReadHalf>,
    w: &mut tokio::net::unix::OwnedWriteHalf,
    id: Option<Value>,
    runner: &Arc<Runner<S>>,
    session: String,
    mime: String,
    len: u64,
) -> bool {
    let refuse = |e: crate::runner::RunnerError| crate::wire::Response::Err {
        code: e.code().to_string(),
        message: e.message(),
    };
    let dir = runner.sessions_dir();
    if let Err(e) = upload::check_target(&dir, &session) {
        let _ = respond(w, id, refuse(e)).await;
        return false;
    }
    if len > upload::UPLOAD_MAX_BYTES {
        let e = crate::runner::RunnerError::TooLarge(format!(
            "upload exceeds {} MiB",
            upload::UPLOAD_MAX_BYTES / (1024 * 1024)
        ));
        let _ = respond(w, id, refuse(e)).await;
        return false;
    }
    // `len` is at most 8 MiB here, so the allocation is bounded.
    let mut body = vec![0u8; len as usize];
    let read =
        tokio::time::timeout(upload::UPLOAD_BODY_TIMEOUT, reader.read_exact(&mut body)).await;
    if !matches!(read, Ok(Ok(_))) {
        let e = crate::runner::RunnerError::Io("upload body was short or timed out".to_string());
        let _ = respond(w, id, refuse(e)).await;
        return false;
    }
    let busy = runner.busy_ids();
    let stored = tokio::task::spawn_blocking(move || {
        upload::sweep_orphans(&dir, |id| busy.contains(id));
        upload::store_upload(&dir, &session, &mime, &body)
    })
    .await;
    let resp = match stored {
        Ok(Ok(s)) => {
            let data = serde_json::to_value(crate::wire::UploadData {
                path: s.path.to_string_lossy().into_owned(),
                bytes: s.bytes,
                mime: s.mime.to_string(),
                sha256: s.sha256,
            })
            .unwrap_or(Value::Null);
            crate::wire::Response::Ok { data }
        }
        Ok(Err(e)) => refuse(e),
        Err(_) => refuse(crate::runner::RunnerError::Io(
            "upload task failed".to_string(),
        )),
    };
    respond(w, id, resp).await.is_ok()
}

/// Answer an `upload_append` request (FXRUN). Same contract as
/// [`respond_upload`]: every check that needs no body (id, session, token,
/// chunk cap, offset, declared size) runs BEFORE a body byte is read, the
/// body is read in full under [`upload::UPLOAD_BODY_TIMEOUT`], and only a
/// complete chunk reaches the disk, so a short body leaves the partial at
/// its last good offset. Returns whether the connection may carry another
/// request.
async fn respond_upload_append<S: Supervisor + 'static>(
    reader: &mut BufReader<tokio::net::unix::OwnedReadHalf>,
    w: &mut tokio::net::unix::OwnedWriteHalf,
    id: Option<Value>,
    runner: &Arc<Runner<S>>,
    target: (String, String),
    offset: u64,
    len: u64,
) -> bool {
    let refuse = |e: crate::runner::RunnerError| crate::wire::Response::Err {
        code: e.code().to_string(),
        message: e.message(),
    };
    let (session, token) = target;
    let dir = runner.sessions_dir();
    let pre = {
        let (dir, session, token) = (dir.clone(), session.clone(), token.clone());
        tokio::task::spawn_blocking(move || {
            upload::check_append(&dir, &session, &token, offset, len)
        })
        .await
    };
    match pre {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => {
            let _ = respond(w, id, refuse(e)).await;
            return false;
        }
        Err(_) => {
            let e = crate::runner::RunnerError::Io("upload task failed".to_string());
            let _ = respond(w, id, refuse(e)).await;
            return false;
        }
    }
    // `len` is at most CHUNK_MAX_BYTES here, so the allocation is bounded.
    let mut body = vec![0u8; len as usize];
    let read =
        tokio::time::timeout(upload::UPLOAD_BODY_TIMEOUT, reader.read_exact(&mut body)).await;
    if !matches!(read, Ok(Ok(_))) {
        let e = crate::runner::RunnerError::Io("upload body was short or timed out".to_string());
        let _ = respond(w, id, refuse(e)).await;
        return false;
    }
    let appended = tokio::task::spawn_blocking(move || {
        upload::append_chunk(&dir, &session, &token, offset, &body)
    })
    .await;
    let resp = match appended {
        Ok(Ok(received)) => {
            let data = serde_json::to_value(crate::wire::UploadAppendData { received })
                .unwrap_or(Value::Null);
            crate::wire::Response::Ok { data }
        }
        Ok(Err(e)) => refuse(e),
        Err(_) => refuse(crate::runner::RunnerError::Io(
            "upload task failed".to_string(),
        )),
    };
    respond(w, id, resp).await.is_ok()
}

/// Answer a `media` request: the usual envelope header carrying
/// `{"len":N}`, then exactly N raw picture bytes. A failure is the
/// ordinary `err` envelope (`not-found`, `bad-request`, `too-large`)
/// with no bytes after it. The blocking file read runs off the async
/// workers.
async fn respond_media<S: Supervisor + 'static>(
    w: &mut tokio::net::unix::OwnedWriteHalf,
    id: Option<Value>,
    runner: &Arc<Runner<S>>,
    sha256: String,
) -> std::io::Result<()> {
    let dir = runner.sessions_dir();
    let read = tokio::task::spawn_blocking(move || media::read_media(&dir, &sha256)).await;
    match read {
        Ok(Ok(bytes)) => {
            let data = serde_json::to_value(crate::wire::MediaData {
                len: bytes.len() as u64,
            })
            .unwrap_or(Value::Null);
            respond(w, id, crate::wire::Response::Ok { data }).await?;
            w.write_all(&bytes).await
        }
        Ok(Err(e)) => {
            let err = crate::wire::Response::Err {
                code: e.code().to_string(),
                message: e.message(),
            };
            respond(w, id, err).await
        }
        Err(_) => {
            let err = crate::wire::Response::Err {
                code: "internal".to_string(),
                message: "media read failed".to_string(),
            };
            respond(w, id, err).await
        }
    }
}

/// Answer an `fs_get` request (FXLS): the usual envelope header carrying
/// the [`FsGetData`](crate::wire::FsGetData), then exactly `len` raw file
/// bytes (the `media` framing). A refusal is the ordinary `err` envelope
/// with no bytes after it. The session and root are resolved, and the file
/// opened and read, off the async workers.
async fn respond_fs_get<S: Supervisor + 'static>(
    w: &mut tokio::net::unix::OwnedWriteHalf,
    id: Option<Value>,
    runner: &Arc<Runner<S>>,
    target: (String, String, String, Vec<String>),
    offset: u64,
    len: u64,
) -> std::io::Result<()> {
    let (sid, root, path, browse_roots) = target;
    let resolved = rpc::fs_root(&**runner, &sid, &root, &browse_roots).await;
    let read = match resolved {
        Ok((dir, which)) => tokio::task::spawn_blocking(move || {
            crate::runner::files::fs_get_with(&dir, &path, offset, len, which.applies_denies())
        })
        .await
        .unwrap_or_else(|_| {
            Err(crate::runner::RunnerError::Io(
                "read task failed".to_string(),
            ))
        }),
        Err(e) => Err(e),
    };
    respond_read(w, id, read).await
}

/// Answer an `fs_doc` request (KEEPPLANS): the framing of [`respond_fs_get`]
/// without a session. The folder is checked and resolved as a browse root is,
/// here and not by whoever asks.
async fn respond_fs_doc(
    w: &mut tokio::net::unix::OwnedWriteHalf,
    id: Option<Value>,
    cwd: String,
    path: String,
) -> std::io::Result<()> {
    let read = tokio::task::spawn_blocking(move || {
        let root = rpc::resolve_browse_root(&cwd)?;
        crate::runner::files::fs_doc(&root, &path)
    })
    .await
    .unwrap_or_else(|_| {
        Err(crate::runner::RunnerError::Io(
            "read task failed".to_string(),
        ))
    });
    respond_read(w, id, read).await
}

/// The header line of a file read and its bytes, or the refusal.
async fn respond_read(
    w: &mut tokio::net::unix::OwnedWriteHalf,
    id: Option<Value>,
    read: Result<(crate::wire::FsGetData, Vec<u8>), crate::runner::RunnerError>,
) -> std::io::Result<()> {
    match read {
        Ok((head, bytes)) => {
            let data = serde_json::to_value(&head).unwrap_or(Value::Null);
            respond(w, id, crate::wire::Response::Ok { data }).await?;
            w.write_all(&bytes).await
        }
        Err(e) => {
            let err = crate::wire::Response::Err {
                code: e.code().to_string(),
                message: e.message(),
            };
            respond(w, id, err).await
        }
    }
}

fn request_id(line: &str) -> Option<Value> {
    serde_json::from_str::<Value>(line)
        .ok()
        .and_then(|v| v.get("id").cloned())
}

async fn respond(
    w: &mut tokio::net::unix::OwnedWriteHalf,
    id: Option<Value>,
    resp: crate::wire::Response,
) -> std::io::Result<()> {
    let mut out = serde_json::to_value(&resp).unwrap_or_else(|_| json!({"status": "err"}));
    if let Some(obj) = out.as_object_mut() {
        obj.insert("v".to_string(), json!(1));
        obj.insert("id".to_string(), id.unwrap_or(Value::Null));
    }
    let mut line = serde_json::to_string(&out).unwrap_or_default();
    line.push('\n');
    w.write_all(line.as_bytes()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::config::RunnerConfig;
    use crate::runner::supervisor::DirectSupervisor;
    use crate::runner::Runner;
    use std::path::PathBuf;

    /// Spawn the serve loop with a stub handler path exercised through the
    /// real dispatch (ping needs no tmux) inside `dir`.
    async fn stub_runner(
        dir: &Path,
    ) -> (
        tokio::task::JoinHandle<()>,
        Arc<Runner<DirectSupervisor>>,
        broadcast::Sender<()>,
    ) {
        let cfg = RunnerConfig::test_config(
            dir.to_path_buf(),
            "/bin/true".to_string(),
            PathBuf::from("/dev/null"),
        );
        let runner = Arc::new(Runner::direct(cfg));
        let sock = runner.cfg.run_dir.join("runner").join("runner.sock");
        let _ = std::fs::create_dir_all(sock.parent().unwrap());
        let listener = bind_runner_socket(&sock).unwrap();
        let (tx, rx) = broadcast::channel::<()>(1);
        let server_runner = runner.clone();
        let handle = tokio::spawn(async move {
            let _ = serve(server_runner, listener, sock, rx).await;
        });
        (handle, runner, tx)
    }

    async fn rpc_roundtrip(sock: &Path, request: &str) -> String {
        let mut stream = UnixStream::connect(sock).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        stream.write_all(b"\n").await.unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            reader.read_line(&mut line),
        )
        .await
        .expect("rpc roundtrip must answer within 10 s")
        .unwrap();
        line
    }

    #[tokio::test]
    async fn runner_sock_is_0600_and_second_runner_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let (handle, runner, _tx) = stub_runner(&root).await;
        let sock = runner.cfg.run_dir.join("runner").join("runner.sock");
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "runner.sock must be 0600");
        let resp = rpc_roundtrip(&sock, r#"{"v":1,"id":7,"op":"ping"}"#).await;
        assert!(resp.contains(r#""v":1"#), "envelope version: {resp}");
        assert!(resp.contains(r#""id":7"#), "envelope id echoes: {resp}");
        assert!(resp.contains(r#""status":"ok""#), "ping ok: {resp}");
        // A second runner on the same socket must refuse.
        let second = bind_runner_socket(&sock);
        assert!(second.is_err(), "second runner must refuse to bind");
        assert_eq!(second.unwrap_err().to_string(), "another runner is running");
        handle.abort();
        let _ = std::fs::remove_file(&sock);
    }

    #[tokio::test]
    async fn stale_socket_file_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let sock = root.join("runner").join("runner.sock");
        let _ = std::fs::create_dir_all(sock.parent().unwrap());
        // Bind then drop WITHOUT unlinking: a dead socket file. Never put in
        // the listening state: a child another test forks at this moment holds
        // a copy of the descriptor, and a listening copy still accepts.
        let dead = tokio::net::UnixSocket::new_stream().unwrap();
        dead.bind(&sock).unwrap();
        drop(dead);
        assert!(sock.exists(), "dead socket file must exist");
        let listener = bind_runner_socket(&sock).expect("stale socket must be replaced");
        drop(listener);
        let _ = std::fs::remove_file(&sock);
    }

    async fn read_header(reader: &mut BufReader<UnixStream>) -> Value {
        let mut line = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            reader.read_line(&mut line),
        )
        .await
        .expect("media header must arrive within 10 s")
        .unwrap();
        serde_json::from_str(line.trim()).unwrap()
    }

    #[tokio::test]
    async fn media_answers_a_len_header_then_exactly_that_many_raw_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, runner, _tx) = stub_runner(dir.path()).await;
        let sock = runner.cfg.run_dir.join("runner").join("runner.sock");
        let sha = "ab".repeat(32);
        let payload: Vec<u8> = (0u8..=255).chain([10, 13, 0]).collect();
        let img = runner
            .sessions_dir()
            .join("abcd1234")
            .join("store")
            .join("img");
        std::fs::create_dir_all(&img).unwrap();
        std::fs::write(img.join(&sha), &payload).unwrap();

        let stream = UnixStream::connect(&sock).await.unwrap();
        let mut reader = BufReader::new(stream);
        let req = format!("{{\"v\":1,\"id\":3,\"op\":\"media\",\"sha256\":\"{sha}\"}}\n");
        reader.get_mut().write_all(req.as_bytes()).await.unwrap();
        let head = read_header(&mut reader).await;
        assert_eq!(head["status"], "ok");
        assert_eq!(head["id"], 3);
        assert_eq!(head["data"]["len"], payload.len());
        let mut body = vec![0u8; payload.len()];
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            reader.read_exact(&mut body),
        )
        .await
        .expect("media body must arrive within 10 s")
        .unwrap();
        assert_eq!(body, payload, "raw bytes survive newline and NUL bytes");

        // The connection stays usable: the next reply line is not
        // preceded by stray bytes.
        reader
            .get_mut()
            .write_all(b"{\"v\":1,\"id\":4,\"op\":\"ping\"}\n")
            .await
            .unwrap();
        let pong = read_header(&mut reader).await;
        assert_eq!(pong["id"], 4);
        assert_eq!(pong["status"], "ok");
        handle.abort();
        let _ = std::fs::remove_file(&sock);
    }

    #[tokio::test]
    async fn media_errors_carry_no_bytes_on_the_connection() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, runner, _tx) = stub_runner(dir.path()).await;
        let sock = runner.cfg.run_dir.join("runner").join("runner.sock");
        let stream = UnixStream::connect(&sock).await.unwrap();
        let mut reader = BufReader::new(stream);
        let cases = [
            ("cd".repeat(32), "not-found"),
            ("AB".repeat(32), "bad-request"),
            ("../../etc/passwd".to_string(), "bad-request"),
            ("ab".repeat(31), "bad-request"),
        ];
        for (n, (sha, code)) in cases.iter().enumerate() {
            let req = format!("{{\"v\":1,\"id\":{n},\"op\":\"media\",\"sha256\":\"{sha}\"}}\n");
            reader.get_mut().write_all(req.as_bytes()).await.unwrap();
            let head = read_header(&mut reader).await;
            assert_eq!(head["status"], "err", "{sha}");
            assert_eq!(head["code"], *code, "{sha}");
        }
        handle.abort();
        let _ = std::fs::remove_file(&sock);
    }

    #[tokio::test]
    async fn overlong_line_gets_bad_request() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let (handle, runner, _tx) = stub_runner(&root).await;
        let sock = runner.cfg.run_dir.join("runner").join("runner.sock");
        // 256 KiB without a newline: the server must answer bad-request
        // from a bounded read (never buffer the whole line).
        let mut stream = UnixStream::connect(&sock).await.unwrap();
        let big = vec![b'x'; 256 * 1024];
        let _ = stream.write_all(&big).await; // server closes early; EPIPE ok
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            reader.read_line(&mut line),
        )
        .await
        .expect("overlong line must be answered within 10 s")
        .unwrap();
        assert!(
            line.contains("bad-request"),
            "overlong line must be bad-request: {line}"
        );
        handle.abort();
        let _ = std::fs::remove_file(&sock);
    }

    /// `bind_private` forces 0600 even under a permissive caller
    /// umask AND restores the caller's umask afterwards (it temporarily
    /// sets 077 for the atomic-safe create, then puts the caller's back).
    #[tokio::test]
    async fn bind_restores_caller_umask_and_forces_0600() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("runner").join("runner.sock");
        std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
        // Other tests bind sockets in this process: hold them off.
        let held = umask_lock();
        let original = unsafe { libc::umask(0o027) };
        let listener = bind_private(&sock, &held).unwrap();
        drop(listener);
        let current = unsafe { libc::umask(0o027) };
        unsafe {
            libc::umask(original);
        }
        assert_eq!(current, 0o027, "bind must restore the caller's umask");
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "runner.sock must be 0600 even at umask 027");
        let _ = std::fs::remove_file(&sock);
    }

    /// The peer-uid gate as a pure predicate: same uid runs, a foreign uid
    /// is rejected, and a missing credential fails closed.
    #[test]
    fn peer_uid_gate_pins_same_foreign_and_missing() {
        assert!(peer_uid_allowed(Some(1000), 1000));
        assert!(!peer_uid_allowed(Some(1001), 1000));
        assert!(!peer_uid_allowed(Some(0), 1000));
        assert!(!peer_uid_allowed(None, 1000), "no credential fails closed");
    }

    /// Shutdown lifecycle: signalling the serve loop removes runner.sock
    /// and exits cleanly, leaving holders alone.
    #[tokio::test]
    async fn shutdown_removes_runner_sock_and_exits() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let (handle, runner, tx) = stub_runner(&root).await;
        let sock = runner.cfg.run_dir.join("runner").join("runner.sock");
        assert!(sock.exists(), "bound socket must exist");
        tx.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), handle)
            .await
            .expect("serve must exit after shutdown")
            .expect("serve must finish cleanly");
        assert!(
            !sock.exists(),
            "shutdown must remove runner.sock (holders untouched)"
        );
    }

    /// The request-line cap is a byte count, not a terminator check: a
    /// newline-terminated line of MAX_LINE+1 bytes (including the `\n`)
    /// is bad-request and closes the connection; it never reaches the
    /// request parser.
    #[tokio::test]
    async fn newline_terminated_overlong_line_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let (handle, runner, _tx) = stub_runner(&root).await;
        let sock = runner.cfg.run_dir.join("runner").join("runner.sock");
        let mut stream = UnixStream::connect(&sock).await.unwrap();
        let big = vec![b'x'; MAX_LINE];
        let _ = stream.write_all(&big).await;
        let _ = stream.write_all(b"\n").await;
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            reader.read_line(&mut line),
        )
        .await
        .expect("boundary line must be answered within 10 s")
        .unwrap();
        assert!(
            line.contains("bad-request") && line.contains("exceeds 128 KiB"),
            "terminated overlong line must be the explicit cap error: {line}"
        );
        let mut tail = String::new();
        let closed = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            reader.read_line(&mut tail),
        )
        .await
        .expect("closed connection must answer within 10 s")
        .unwrap();
        assert_eq!(closed, 0, "connection must be closed after the cap error");
        handle.abort();
        let _ = std::fs::remove_file(&sock);
    }

    #[tokio::test]
    async fn legal_paste_line_between_64_and_128_kib_passes_the_line_cap() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let (handle, runner, _tx) = stub_runner(&root).await;
        let sock = runner.cfg.run_dir.join("runner").join("runner.sock");
        // The worst legal 32 KiB paste: every byte is a quote, which JSON
        // escapes to two bytes.
        let req = serde_json::json!({
            "op": "paste", "id": "abcd1234", "viewer": "spa",
            "text": "\"".repeat(32 * 1024),
        });
        let mut line = serde_json::to_string(&req).unwrap();
        assert!(
            line.len() > 64 * 1024 && line.len() < MAX_LINE,
            "fixture must sit between the old and new cap: {}",
            line.len()
        );
        line.push('\n');
        let mut stream = UnixStream::connect(&sock).await.unwrap();
        stream.write_all(line.as_bytes()).await.unwrap();
        let mut reader = BufReader::new(stream);
        let mut reply = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            reader.read_line(&mut reply),
        )
        .await
        .expect("a legal line must be answered within 10 s")
        .unwrap();
        assert!(
            !reply.contains("request line exceeds"),
            "a legal 32 KiB paste must pass the line cap: {reply}"
        );
        // Inside the cap the reply echoes the request id; the over-cap path
        // answers `id: null`. Fails with MAX_LINE = 64 KiB.
        let parsed: serde_json::Value = serde_json::from_str(reply.trim()).unwrap();
        assert_eq!(parsed["id"], "abcd1234", "reply: {reply}");
        // The connection stays usable: a ping on the SAME stream answers ok.
        reader
            .get_mut()
            .write_all(b"{\"v\":1,\"id\":2,\"op\":\"ping\"}\n")
            .await
            .unwrap();
        let mut pong = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            reader.read_line(&mut pong),
        )
        .await
        .expect("ping on the same connection must answer within 10 s")
        .unwrap();
        assert!(
            pong.contains(r#""status":"ok""#),
            "ping after paste: {pong}"
        );
        handle.abort();
        let _ = std::fs::remove_file(&sock);
    }
}
