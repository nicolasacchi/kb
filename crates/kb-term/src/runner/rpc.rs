//! Runner RPC dispatch over the wire `Request`/`Response` types.
//!
//! Every entry validates the id ([`ids::valid_id`]) BEFORE it reaches a
//! path, socket name, unit name or argv; a bad id is `invalid-id` and an
//! unknown harness is `invalid-harness` (checked on the raw JSON so the
//! closed-set failure reports its own code instead of a parse error).
//!
//! Ops implemented in T8: list, launch, kill, resize, read, history, ping.
//! T9 adds: viewer_open, viewer_close, keys, paste, enter, take_size,
//! release_size, grid. Media (raw bytes after a `{"len":N}` header) is
//! answered by the connection handler in `server`, not by `dispatch`.
//!
//! A tmux client start costs hundreds of ms on a loaded host, so an op asks
//! about its own session only, and input through a viewer that is already
//! open asks nothing (`viewer_ready`).
//!
//! Success payloads for the T9 ops (viewer, paste, grid, empty) are
//! typed `Serialize` structs from [`crate::wire`] (`ViewerData`,
//! `PasteData`, `GridData`, `EmptyData`) so the wire map stays
//! generator-visible. Launch/kill/read/history keep their pre-existing
//! `json!` payloads (unchanged in this unit).

use serde_json::{json, Value};

use crate::runner::agents;
use crate::runner::changes;
use crate::runner::config::SupervisorKind;
use crate::runner::copies;
use crate::runner::diff;
use crate::runner::discovery;
use crate::runner::enter::QuietSource;
use crate::runner::exec;
use crate::runner::files;
use crate::runner::folder;
use crate::runner::from_repo;
use crate::runner::holders;
use crate::runner::ids::{valid_harness, valid_id};
use crate::runner::kill;
use crate::runner::launch;
use crate::runner::look;
use crate::runner::meta;
use crate::runner::outside;
use crate::runner::own_copy;
use crate::runner::recent;
use crate::runner::runs;
use crate::runner::search;
use crate::runner::supervisor::Supervisor;
use crate::runner::tail;
use crate::runner::term_sessions;
use crate::runner::upload;
use crate::runner::way;
use crate::runner::{Runner, RunnerError};
use crate::turns;
use crate::wire::{
    EmptyData, ExistsData, FileData, GridData, PasteData, Request, Response, UploadBeginData,
    ViewerData,
};

/// Parse an enveloped request line. The envelope is `{v, id, op, ...}`;
/// `v`/`id` are stripped before the wire `Request` (deny_unknown_fields)
/// is parsed. An unknown harness in a launch is `invalid-harness`.
pub fn parse_request(line: &[u8]) -> Result<Request, RunnerError> {
    let mut v: Value = serde_json::from_slice(line)
        .map_err(|e| RunnerError::BadRequest(format!("bad json: {e}")))?;
    let obj = v
        .as_object_mut()
        .ok_or_else(|| RunnerError::BadRequest("request must be an object".to_string()))?;
    if obj.get("op").and_then(Value::as_str) == Some("launch") {
        if let Some(h) = obj.get("harness").and_then(Value::as_str) {
            if !valid_harness(h) {
                return Err(RunnerError::InvalidHarness(h.to_string()));
            }
        }
    }
    obj.remove("v");
    // The envelope's request id is numeric (`{"v":1,"id":7,"op":...}`);
    // a STRING `id` is the op's own session id (kill, resize, stream, ...)
    // and must reach the wire `Request`. Stripping it unconditionally made
    // every id-carrying op fail with "missing field `id`" over the socket.
    if !obj.get("id").is_some_and(Value::is_string) {
        obj.remove("id");
    }
    // An error of serde quotes its input, and here that can be a password or
    // a command. Only
    // the name of an op nobody knows is told: kb-server reads "too old" in it.
    let hush = obj.get("op").and_then(Value::as_str).is_some_and(|op| {
        (op.starts_with("browser_") || op.starts_with("run_"))
            && crate::wire::RUNNER_OPS.contains(&op)
    });
    serde_json::from_value(v).map_err(|e| {
        RunnerError::BadRequest(if hush {
            "bad request: a field of it is missing, unknown or of another kind".to_string()
        } else {
            format!("bad request: {e}")
        })
    })
}

/// Run blocking file work off the async workers.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, RunnerError> + Send + 'static,
) -> Result<T, RunnerError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| RunnerError::Io("upload task failed".to_string()))?
}

/// Resolve the directory a `root` names for session `id`: the id grammar
/// and the session's presence are checked first, then `up` is the session's
/// upload dir and `cwd` the launch-recorded working directory (FXLS).
/// `browse:<n>` (BROWSEROOT) is the n-th entry of `browse_roots`, resolved
/// with `realpath` here (the one place a configured root meets the file
/// system); an index outside the list is `unknown-root`, a root that is
/// gone or not a directory is `not-found`.
pub(crate) async fn fs_root<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    root: &str,
    browse_roots: &[String],
) -> Result<(std::path::PathBuf, files::Root), RunnerError> {
    let which = files::Root::parse(root)?;
    upload::check_target(&runner.sessions_dir(), id)?;
    let dir = match which {
        files::Root::Up => upload::up_dir(&runner.sessions_dir(), id),
        files::Root::Cwd => discovery::launch_cwd(runner, id)
            .await
            .ok_or_else(|| RunnerError::NotFound("no working directory recorded".to_string()))?,
        files::Root::Browse(n) => {
            let entry = browse_roots
                .get(n)
                .ok_or_else(|| RunnerError::UnknownRoot("no such browse root".to_string()))?
                .clone();
            blocking(move || resolve_browse_root(&entry)).await?
        }
    };
    Ok((dir, which))
}

/// Re-validate (the list arrives over the socket) and `realpath` one
/// browse root: absolute, not `/`, no `.`/`..` segment, no NUL, and the
/// resolved path must be a directory and must not lie in a `.ssh` or `.git`
/// directory (`denied`). Blocking.
pub(crate) fn resolve_browse_root(entry: &str) -> Result<std::path::PathBuf, RunnerError> {
    let bad = entry.is_empty()
        || entry.contains('\0')
        || !entry.starts_with('/')
        || entry.split('/').any(|seg| seg == "." || seg == "..")
        || entry.split('/').all(str::is_empty);
    if bad {
        return Err(RunnerError::BadRequest(
            "a browse root must be a plain absolute path".to_string(),
        ));
    }
    let real = std::fs::canonicalize(entry)
        .map_err(|_| RunnerError::NotFound("the browse root is not available".to_string()))?;
    if real == std::path::Path::new("/") || !real.is_dir() {
        return Err(RunnerError::NotFound(
            "the browse root is not available".to_string(),
        ));
    }
    // A root whose own real path sits in a `.ssh` or `.git` directory would
    // make every file under it look ordinary to the root-relative deny list:
    // refuse it up front (typed, never silently dropped).
    if real
        .components()
        .any(|c| matches!(c, std::path::Component::Normal(n) if n == ".ssh" || n == ".git"))
    {
        return Err(RunnerError::Denied(
            "keys, .env files and git objects are never served".to_string(),
        ));
    }
    Ok(real)
}

/// Whether `viewer` of session `id` can take input right now, answered
/// without starting a process: the holder socket is there and the viewer's
/// hidden client is still attached. That client is a tmux client of this
/// very holder, so it ends when the holder does and its pump closes; a kill
/// also removes the socket. `false` means "ask the holder", not "dead".
/// Asking counts as input, so the idle close cannot take the client between
/// this answer and the bytes.
async fn viewer_ready<S: Supervisor>(runner: &Runner<S>, id: &str, viewer: &str) -> bool {
    runner.holder_socket(id).exists()
        && runner
            .viewer_pump_for_input(id, viewer)
            .await
            .is_some_and(|pump| !pump.is_closed())
}

/// The checks every input op (`keys`, `paste`, `enter`) makes before it
/// touches the pane, in reply order: the id grammar, the viewer grammar, a
/// live session, an open viewer. The holder is asked only when the viewer
/// is not ready.
async fn require_input_viewer<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    viewer: &str,
) -> Result<(), RunnerError> {
    if !valid_id(id) {
        return Err(RunnerError::InvalidId);
    }
    // A terminal being paused takes no more input (BPH-S1): a typed refusal
    // the browser answers by keeping the draft.
    runner.refuse_if_pausing(id)?;
    runner.keys_free(id).await?;
    runner.reap_anchor_closed_viewers(id).await;
    if !crate::viewer::valid_viewer(viewer) {
        return Err(RunnerError::BadViewer(format!("bad viewer id `{viewer}`")));
    }
    if viewer_ready(runner, id, viewer).await {
        return Ok(());
    }
    if !runner.session_live(id).await {
        return Err(RunnerError::NoSession(format!("no session {id}")));
    }
    if !runner.has_viewer(id, viewer).await {
        // The idle close gives a viewer's slot away. When others hold every
        // slot, say that: `no-viewer` reads as a terminal that is gone.
        if runner.viewers_full(id).await {
            return Err(RunnerError::TooManyViewers(format!(
                "session {id} already has {} viewers",
                runner.cfg.max_viewers_per_session
            )));
        }
        return Err(RunnerError::NoViewer(format!(
            "no viewer `{viewer}` for {id}"
        )));
    }
    Ok(())
}

/// Type `bytes` through a hidden client, once it has taken over its pty
/// (see [`crate::viewer::client_started`]).
async fn type_bytes(
    pump: &crate::responder::PumpHandle,
    bytes: Vec<u8>,
) -> Result<(), RunnerError> {
    crate::viewer::client_started(pump).await;
    pump.write(bytes).await
}

/// Record the `paste_only` flag of `id`. The durable option is written only
/// when the flag changes: each write is a tmux process, and most input
/// leaves the flag as it was.
async fn note_paste_only<S: Supervisor>(runner: &Runner<S>, id: &str, value: bool) {
    if runner.paste_only(id).await != value {
        runner.set_paste_only(id, value).await;
    }
}

/// What this runner can do on this host: without a pidfd there is no safe way to
/// end a program outside kb, and the runner does not offer it.
fn capabilities() -> Vec<&'static str> {
    let all = crate::wire::RUNNER_CAPABILITIES.iter().copied();
    all.filter(|name| *name != outside::CAPABILITY || outside::supported())
        .collect()
}

/// Where to look for the programs that hold a session.
async fn holders_host<S: Supervisor>(runner: &Runner<S>) -> holders::Host {
    // A systemd host tells by the unit a program runs in. Only a runner that
    // starts the holders itself has to ask them.
    let terminals = match runner.cfg.supervisor {
        SupervisorKind::Systemd => holders::Terminals::Units,
        SupervisorKind::Direct => holders::Terminals::of(&discovery::list_sessions(runner).await),
    };
    holders::Host {
        proc_root: runner.cfg.proc_root.clone(),
        uid: runner.server_uid,
        claude_sessions: term_sessions::sessions_dir(),
        omp_agent: crate::runner::tail::omp_agent_dir(),
        terminals,
    }
}

/// Close the runs of terminal `id` once it is gone, also when it was gone before
/// anybody asked: no page shows them any more, and they have no time limit. A
/// holder that is there, or may be, keeps its runs.
async fn close_runs_of<S: Supervisor, T>(
    runner: &Runner<S>,
    id: &str,
    ended: &Result<T, RunnerError>,
) {
    if let (Some(runs), Ok(_) | Err(RunnerError::NotFound(_))) = (&runner.runs, ended) {
        runs.close_all_of(id).await;
    }
}

/// Dispatch one parsed request against the runner.
pub async fn dispatch<S: Supervisor>(runner: &Runner<S>, req: &Request) -> Response {
    match dispatch_inner(runner, req).await {
        Ok(data) => Response::Ok { data },
        Err(e) => Response::Err {
            code: e.code().to_string(),
            message: e.message(),
        },
    }
}

async fn dispatch_inner<S: Supervisor>(
    runner: &Runner<S>,
    req: &Request,
) -> Result<Value, RunnerError> {
    match req {
        // `launch_renderers` and `fullscreen_harnesses` are capability
        // lists: kb-server relays them so the UI offers the full-screen
        // choice only for a harness this runner accepts it for. An older
        // runner answers without the second (Claude alone), an even older
        // one `{"pong":true}` alone.
        Request::Ping {} => {
            let mut said = json!({
            "pong": true,
            "launch_renderers": crate::wire::Renderer::ALL.map(crate::wire::Renderer::as_str),
            "fullscreen_harnesses":
                crate::wire::Renderer::FULLSCREEN_HARNESSES.map(crate::wire::Harness::as_str),
            // BPH-S1: what a newer runner adds (see `RUNNER_CAPABILITIES`).
            // An older runner has no such key.
            "capabilities": capabilities(),
            });
            // Only where the terminals are units of it. Absent, and in an older
            // runner always, a caller knows a restart by the boot id alone.
            if runner.cfg.supervisor == SupervisorKind::Systemd {
                if let Some(manager) = crate::runner::manager::current(&runner.cfg.proc_root) {
                    said["manager"] = json!(manager);
                }
            }
            Ok(said)
        }
        Request::List {} => {
            // The contract promises `SessionInfo`s (`Response::Ok` `data`
            // is an array of them); stale sockets are included with
            // null facts and `stale: true`.
            let entries = discovery::list_sessions(runner).await;
            let mut infos: Vec<crate::wire::SessionInfo> =
                entries.iter().map(discovery::session_entry_info).collect();
            let cwds = infos.iter().filter_map(|i| i.cwd.clone()).collect();
            runner.places.refresh(cwds).await;
            for info in &mut infos {
                let cwd = info.cwd.as_deref();
                info.place = cwd.and_then(|cwd| runner.places.get(cwd));
                info.browser = runner.browsers.state(&info.id);
            }
            Ok(serde_json::to_value(infos).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::Launch { .. } => {
            // Harness closed-set first (mirrors ids::HARNESSES; the wire
            // enum also rejects unknown names at parse time).
            if let Request::Launch { harness, .. } = req {
                if !valid_harness(harness.as_str()) {
                    return Err(RunnerError::InvalidHarness(harness.as_str().to_string()));
                }
            }
            let spec = launch::validate_launch(req, &runner.cfg)?;
            let reuse = match req {
                Request::Launch { id, .. } => id.clone(),
                _ => None,
            };
            let cwd = spec.cwd.to_string_lossy().into_owned();
            let out = launch::launch_session_as(runner, spec, reuse).await?;
            let places = std::sync::Arc::clone(&runner.places);
            tokio::spawn(async move { places.look(cwd).await });
            Ok(json!({
                "id": out.id,
                "pane_pid": out.pane_pid,
                "cols": out.cols,
                "rows": out.rows,
            }))
        }
        Request::Kill { id, grace_secs } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            let out = kill::kill_session(runner, id, *grace_secs).await;
            close_runs_of(runner, id, &out).await;
            let out = out?;
            let mut reply = json!({
                "exit_code": out.exit_code,
                "forced": out.forced,
            });
            // Only present when a stale entry was reaped, so the live
            // reply stays byte-identical.
            if out.stale_removed {
                reply["stale_removed"] = json!(true);
            }
            Ok(reply)
        }
        // BPH-A4: remove a stale entry's leftovers, never a live holder. A
        // holder that answers is `not-stale` (409 at the daemon).
        Request::Reap { id } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            let out = kill::reap_session(runner, id).await;
            close_runs_of(runner, id, &out).await;
            out?;
            Ok(json!({"stale_removed": true}))
        }
        // BPH-S1: host and per-terminal memory. Without `detail_ids` this
        // starts no process.
        Request::Memory { detail_ids } => {
            if let Some(ids) = detail_ids {
                if ids.len() > 64 || ids.iter().any(|i| !valid_id(i)) {
                    return Err(RunnerError::BadRequest(
                        "detail_ids must be at most 64 valid ids".to_string(),
                    ));
                }
            }
            let report = crate::runner::memory::report(runner, detail_ids.as_deref()).await;
            serde_json::to_value(report).map_err(|e| RunnerError::Internal(e.to_string()))
        }
        // BPH-S1: the terminals that ended, from their records alone.
        Request::Ended {} => {
            let rows = discovery::ended_rows(runner);
            serde_json::to_value(rows).map_err(|e| RunnerError::Internal(e.to_string()))
        }
        // BPH-S1: the guarded graceful pause (see `runner::pause`).
        Request::Pause {
            id,
            reason,
            by,
            grace_secs,
            guards,
            idle_secs,
            resume_sid,
        } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            let out = crate::runner::pause::pause_session(
                runner,
                id,
                crate::runner::pause::PauseArgs {
                    reason: *reason,
                    by: *by,
                    grace_secs: *grace_secs,
                    guards: guards.clone().unwrap_or_default(),
                    idle_secs: *idle_secs,
                    resume_sid: resume_sid.clone(),
                },
            )
            .await?;
            Ok(json!({
                "state": "done",
                "exit_status": out.exit_status,
                "forced": out.forced,
                "freed_bytes_est": out.freed_bytes_est,
                "dirty_cwd": out.dirty_cwd,
            }))
        }
        Request::Resize { id, cols, rows } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            resize(runner, id, *cols, *rows).await?;
            Ok(json!({}))
        }
        Request::History { id } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            read_cap(runner, id, true).await
        }
        Request::Read { id } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            read_cap(runner, id, false).await
        }
        Request::ViewerOpen { id, viewer } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            if !crate::viewer::valid_viewer(viewer) {
                return Err(RunnerError::BadViewer(format!("bad viewer id `{viewer}`")));
            }
            runner.reap_anchor_closed_viewers(id).await;
            // The web relay opens its viewer before every input call, so
            // the open viewer is the common case and costs no process.
            if !viewer_ready(runner, id, viewer).await {
                let Some((cols, rows)) = runner.current_grid(id).await else {
                    return Err(RunnerError::NoSession(format!("no session {id}")));
                };
                runner.viewer_open(id, viewer, cols, rows).await?;
                tracing::info!(id, viewer, "viewer opened");
            }
            Ok(serde_json::to_value(&ViewerData {
                viewer: viewer.clone(),
            })
            .map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::ViewerClose { id, viewer } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            if !crate::viewer::valid_viewer(viewer) {
                return Err(RunnerError::BadViewer(format!("bad viewer id `{viewer}`")));
            }
            if !runner.session_live(id).await {
                return Err(RunnerError::NoSession(format!("no session {id}")));
            }
            runner.viewer_close(id, viewer).await?;
            tracing::info!(id, viewer, "viewer closed");
            Ok(serde_json::to_value(&ViewerData {
                viewer: viewer.clone(),
            })
            .map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::Keys { id, viewer, input } => {
            require_input_viewer(runner, id, viewer).await?;
            // A local attach that no longer owns the grid never types.
            crate::runner::grid::check_input(runner, id, viewer).await?;
            let bytes = decode_keys_input(input)?;
            let pump = runner
                .viewer_pump(id, viewer)
                .await
                .ok_or_else(|| RunnerError::NoViewer(format!("no viewer `{viewer}` for {id}")))?;
            type_bytes(&pump, bytes).await?;
            note_paste_only(runner, id, false).await;
            Ok(serde_json::to_value(&EmptyData {})
                .map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::Paste { id, viewer, text } => {
            require_input_viewer(runner, id, viewer).await?;
            crate::runner::grid::check_input(runner, id, viewer).await?;
            let outcome = crate::runner::paste::paste_text(runner, &runner.tmux, id, text).await?;
            note_paste_only(runner, id, outcome.paste_only).await;
            Ok(serde_json::to_value(&PasteData {
                paste_only: outcome.paste_only,
                bracketed: outcome.bracketed,
            })
            .map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::Enter {
            id,
            viewer,
            blocked,
            from_composer,
        } => {
            require_input_viewer(runner, id, viewer).await?;
            crate::runner::grid::check_input(runner, id, viewer).await?;
            let last_paste_only = runner.paste_only(id).await;
            crate::runner::enter::enter_gate(*blocked, *from_composer, last_paste_only)?;
            let quiet = crate::runner::enter::AnchorQuiet { runner };
            let quiet_ms = runner.cfg.enter_quiet_ms;
            let max_wait_ms = runner.cfg.enter_max_wait_ms;
            crate::runner::enter::wait_quiet(|| quiet.quiet_for(id), quiet_ms, max_wait_ms).await?;
            let pump = runner
                .viewer_pump(id, viewer)
                .await
                .ok_or_else(|| RunnerError::NoViewer(format!("no viewer `{viewer}` for {id}")))?;
            type_bytes(&pump, vec![0x0d]).await?;
            note_paste_only(runner, id, false).await;
            Ok(serde_json::to_value(&EmptyData {})
                .map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::TakeSize {
            id,
            cols,
            rows,
            owner,
            force,
        } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            if !runner.session_live(id).await {
                return Err(RunnerError::NoSession(format!("no session {id}")));
            }
            let state = crate::runner::grid::take_size(
                runner,
                &runner.tmux,
                id,
                *cols,
                *rows,
                owner,
                *force,
            )
            .await?;
            Ok(serde_json::to_value(&GridData {
                cols: state.cols,
                rows: state.rows,
                owner: state.owner.clone(),
            })
            .map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::ReleaseSize { id, owner } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            if !runner.session_live(id).await {
                return Err(RunnerError::NoSession(format!("no session {id}")));
            }
            crate::runner::grid::release_size(runner, &runner.tmux, id, owner).await?;
            Ok(serde_json::to_value(&EmptyData {})
                .map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::Grid { id } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            if !runner.session_live(id).await {
                return Err(RunnerError::NoSession(format!("no session {id}")));
            }
            let state =
                crate::runner::grid::grid_state(&runner.tmux, &runner.holder_socket(id)).await?;
            Ok(serde_json::to_value(&GridData {
                cols: state.cols,
                rows: state.rows,
                owner: state.owner.clone(),
            })
            .map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // The daemon asks this before it mints a WebSocket ticket, on every
        // connect of every tab: a look at the holder socket, no process. A
        // stale socket exists, exactly as it is listed.
        Request::Exists { id } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            Ok(serde_json::to_value(&ExistsData {
                exists: runner.holder_socket(id).exists(),
            })
            .map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // The label and the pin go to the holder as they are asked for; the
        // label text is the operator's and is never logged.
        Request::SetMeta { id, label, pinned } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            let data = meta::set_meta(runner, id, label.as_deref(), *pinned).await?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::Copy {
            sid,
            to_sid,
            before,
        } => {
            let data = way::copy(sid, to_sid, before.as_deref()).await?;
            serde_json::to_value(data).map_err(|e| RunnerError::Internal(e.to_string()))
        }
        Request::Swap { id, to_sid } => {
            way::swap(runner, id, to_sid).await?;
            Ok(json!({}))
        }
        Request::Swapped { id, to_sid } => {
            way::swapped(runner, id, to_sid).await?;
            Ok(json!({}))
        }
        Request::SetLook { id, look: word } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            let data = look::set_look(runner, id, *word).await?;
            Ok(serde_json::to_value(data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // The names are the operator's and are never logged.
        Request::MakeFolder { parent, name, git } => {
            let (parent, name, git) = (parent.clone(), name.clone(), *git);
            let data = blocking(move || folder::make_folder(&parent, &name, git)).await?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // The folder is the operator's and is never logged.
        Request::Place { cwd } => {
            let data = runner.places.look(cwd.clone()).await;
            let data = data.ok_or_else(|| {
                RunnerError::NotFound("where the folder stands is not known".to_string())
            })?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::Changed { cwd } => {
            let cwd = std::path::PathBuf::from(cwd);
            let data = blocking(move || changes::changed_in(&cwd)).await?;
            Ok(serde_json::to_value(data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // Neither the folder nor the name is logged.
        Request::CopyPlan { cwd, name } => {
            let (cwd, name) = (cwd.clone(), name.clone());
            let data = blocking(move || own_copy::plan(&cwd, name.as_deref())).await?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::MakeCopy { cwd, name, key } => {
            let ask = own_copy::Ask {
                cwd: cwd.clone(),
                name: name.clone(),
            };
            let dir = runner.cfg.run_dir.join("own-copies");
            let data = runner.own_copies.answer(dir, key, ask).await?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // No address, no folder, no message and no name of a repository is logged.
        Request::CloneLook {
            address,
            parent,
            name,
        } => {
            let (address, parent, name) = (address.clone(), parent.clone(), name.clone());
            let data =
                blocking(move || from_repo::look(&address, &parent, name.as_deref())).await?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::MakeClone {
            key,
            address,
            parent,
            name,
            latest,
            modules,
            harness,
            launch,
            message,
        } => {
            let ask = from_repo::Ask {
                address: address.clone(),
                parent: parent.clone(),
                name: name.clone(),
                latest: *latest,
                modules: *modules,
            };
            let then = from_repo::Then {
                harness: harness.clone(),
                launch: launch.clone(),
                message: message.clone(),
            };
            let dir = runner.cfg.run_dir.join("clones");
            let data = runner.clones.make(dir, key, ask, then).await?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::Clones {} => {
            let data = runner.clones.list(&runner.cfg.run_dir.join("clones"));
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::CloneAct { key, act } => {
            let dir = runner.cfg.run_dir.join("clones");
            let data = runner.clones.act(dir, key, act.clone()).await?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::MyRepos {} => {
            let data = blocking(|| Ok(from_repo::my_repos())).await?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // SEARCH: one text in every terminal. Only its length and the counts
        // may reach a log line, never the text or a hit.
        Request::Search { text } => {
            let data = search::search(runner, text).await?;
            tracing::debug!(
                text_len = text.len(),
                searched = data.searched,
                skipped = data.skipped,
                "search finished"
            );
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::Typed { id, viewer } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            if !crate::viewer::valid_viewer(viewer) {
                return Err(RunnerError::BadViewer(format!("bad viewer id `{viewer}`")));
            }
            // Cheap presence check (no tmux probe): this runs after every
            // phone input call, and a missing holder socket is the same
            // `no-session` the other input ops answer.
            if !runner.holder_socket(id).exists() {
                return Err(RunnerError::NoSession(format!("no session {id}")));
            }
            crate::runner::stream::notify_typed(runner, id, viewer).await?;
            Ok(serde_json::to_value(&EmptyData {})
                .map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // `upload` carries raw bytes after its request line, which the
        // envelope-only dispatch cannot express: the connection handler
        // answers it (`server::respond_upload`) before dispatch.
        Request::Upload { .. } => Err(RunnerError::BadRequest(
            "upload is streamed by the connection handler".to_string(),
        )),
        // `upload_append` carries raw bytes after its request line; the
        // connection handler answers it (`server::respond_upload_append`).
        Request::UploadAppend { .. } => Err(RunnerError::BadRequest(
            "upload_append is streamed by the connection handler".to_string(),
        )),
        // The other chunked-upload ops are envelope-only. The blocking
        // file work runs off the async workers.
        Request::UploadBegin {
            id,
            name,
            mime,
            size,
        } => {
            let (dir, id, name, mime, size) = (
                runner.sessions_dir(),
                id.clone(),
                name.clone(),
                mime.clone(),
                *size,
            );
            let busy = runner.busy_ids();
            let token = blocking(move || {
                upload::sweep_orphans(&dir, |id| busy.contains(id));
                upload::begin_upload(&dir, &id, &name, &mime, size)
            })
            .await?;
            Ok(serde_json::to_value(&UploadBeginData {
                upload: token,
                chunk_max: upload::CHUNK_MAX_BYTES,
            })
            .map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::UploadCommit { id, upload: token } => {
            let (dir, id, token) = (runner.sessions_dir(), id.clone(), token.clone());
            let c = blocking(move || upload::commit_upload(&dir, &id, &token)).await?;
            Ok(serde_json::to_value(&FileData {
                path: c.path.to_string_lossy().into_owned(),
                bytes: c.bytes,
                mime: c.mime,
                kind: c.kind.to_string(),
                sha256: c.sha256,
                name: c.name,
            })
            .map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::UploadAbort { id, upload: token } => {
            let (dir, id, token) = (runner.sessions_dir(), id.clone(), token.clone());
            blocking(move || upload::abort_upload(&dir, &id, &token)).await?;
            Ok(serde_json::to_value(&EmptyData {})
                .map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        Request::UploadRemove { id, name } => {
            let (dir, id, name) = (runner.sessions_dir(), id.clone(), name.clone());
            let data = blocking(move || upload::remove_stored(&dir, &id, &name)).await?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // FXLS: a listing is an ordinary envelope reply. The blocking
        // directory walk runs off the async workers.
        Request::FsLs {
            id,
            root,
            path,
            browse_roots,
        } => {
            let (root_dir, which) = fs_root(runner, id, root, browse_roots).await?;
            let (root_name, path) = (which.wire_name(), path.clone());
            let denies = which.applies_denies();
            let data =
                blocking(move || files::fs_ls_with(&root_dir, &root_name, &path, denies)).await?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // CHGDIFF: a read-only per-file diff against HEAD. Expected states
        // (not a repo, untracked, binary, ...) are `ok` replies; only a
        // refusal (outside the cwd, not a regular file) is an error.
        Request::FsDiff {
            id,
            path,
            base,
            copy,
        } => {
            let (root_dir, _) = fs_root(runner, id, "cwd", &[]).await?;
            let (path, base, copy) = (path.clone(), *base, copy.clone());
            let read = move || diff::fs_diff_of(&root_dir, copy.as_deref(), &path, base);
            let data = blocking(read).await?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // The list those diffs belong to, under the same rules.
        Request::FsChanges { id, base, copy } => {
            let (root_dir, _) = fs_root(runner, id, "cwd", &[]).await?;
            let (base, copy) = (*base, copy.clone());
            let read = move || changes::fs_changes_of(&root_dir, copy.as_deref(), base);
            let data = blocking(read).await?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // The copies either of them can read instead. No folder is logged.
        Request::FsCopies { id } => {
            let (root_dir, _) = fs_root(runner, id, "cwd", &[]).await?;
            let data = blocking(move || copies::fs_copies(&root_dir)).await?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // FILERECENT: files written in the launch cwd since the session
        // started. The walk is blocking, so it runs off the async workers.
        Request::FsRecent { id } => {
            let (root_dir, _) = fs_root(runner, id, "cwd", &[]).await?;
            let since = discovery::launch_started(runner, id)
                .await
                .ok_or_else(|| RunnerError::NotFound("no start time recorded".to_string()))?;
            let data = blocking(move || recent::fs_recent(&root_dir, since)).await?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // DISPREBIND: which harness session each terminal hosts, attested by
        // the harness's own per-process record. Read-only; the file reads run
        // off the async workers.
        Request::TermSessions {} => {
            let entries = discovery::list_sessions(runner).await;
            let dir = term_sessions::sessions_dir();
            let omp = crate::runner::tail::omp_agent_dir();
            let out = blocking(move || {
                Ok(term_sessions::attest_all_with(
                    &entries,
                    dir.as_deref(),
                    omp.as_deref(),
                    std::path::Path::new("/proc"),
                ))
            })
            .await?;
            Ok(serde_json::to_value(&out).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // Who holds which session, from what the two harnesses leave on the
        // host. Read-only; the look over `/proc` runs off the async workers.
        Request::SessionHolders {} => {
            let host = holders_host(runner).await;
            let out = blocking(move || Ok(holders::session_holders(&host))).await?;
            Ok(serde_json::to_value(&out).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // Whether the program outside kb that holds a session could be ended,
        // and ending it. The proof and the one signal are the module's.
        Request::OutsideCheck {
            harness,
            session_id,
        } => {
            let host = holders_host(runner).await;
            let times = outside::Times::default();
            let out = outside::check(host, *harness, session_id, &times).await?;
            serde_json::to_value(&out).map_err(|e| RunnerError::Internal(e.to_string()))
        }
        Request::OutsideEnd {
            harness,
            session_id,
            seen,
        } => {
            let host = holders_host(runner).await;
            let times = outside::Times::default();
            let out = outside::end(host, *harness, session_id, seen, &times).await?;
            serde_json::to_value(&out).map_err(|e| RunnerError::Internal(e.to_string()))
        }
        // How much of each plan is used. Every outcome is an `ok` reply with
        // a state; the command, its limits and its reuse are the module's.
        Request::UsageLimits {} => {
            let data = runner.usage_limits.answer(&runner.cfg).await;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // The queue of heavy jobs: files that the jobs keep themselves.
        Request::Turns {} => {
            let queue = turn_queue(runner);
            let all = blocking(move || queue.look().map_err(turns_failed)).await?;
            let data = turns::data(&all);
            serde_json::to_value(data).map_err(|e| RunnerError::Internal(e.to_string()))
        }
        Request::TurnAct { id, act } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            let (queue, job, act) = (turn_queue(runner), id.clone(), *act);
            let all = blocking(move || queue.act(&job, act).map_err(turns_failed))
                .await?
                .ok_or_else(|| RunnerError::NotFound("this job is over".to_string()))?;
            tracing::info!(id, ?act, "heavy job changed");
            let data = turns::data(&all);
            serde_json::to_value(data).map_err(|e| RunnerError::Internal(e.to_string()))
        }
        // TAILCORE: the Conversation tail's host-side read. Claude and omp
        // (OMPTAIL); the path is derived from the session id and cwd and
        // opened beneath the harness's transcript folder, never taken from
        // the client. The read is blocking, so it runs off the async
        // workers.
        Request::FsTail {
            harness,
            session_id,
            cwd,
            from,
            inode,
            max_bytes,
            side,
        } => {
            tail::require_served(*harness)?;
            let omp = *harness == crate::wire::Harness::Omp;
            let root = if omp {
                tail::omp_sessions_root()
            } else {
                tail::projects_root()
            };
            let root = root.ok_or_else(|| {
                RunnerError::NotFound("no transcript folder on this host".to_string())
            })?;
            let args = tail::TailArgs {
                session_id: session_id.clone(),
                cwd: cwd.clone(),
                from: *from,
                inode: *inode,
                max_bytes: *max_bytes,
                side: side.clone(),
            };
            let data = blocking(move || {
                if omp {
                    tail::fs_tail_omp(&root, &args)
                } else {
                    tail::fs_tail(&root, &args)
                }
            })
            .await?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // AGENTS: the files a session's agents write beside its transcript,
        // found from that transcript and listed by fixed shapes only. The
        // walk is blocking, so it runs off the async workers.
        Request::FsAgents {
            harness,
            session_id,
            cwd,
        } => {
            tail::require_served(*harness)?;
            let omp = *harness == crate::wire::Harness::Omp;
            let root = if omp {
                tail::omp_sessions_root()
            } else {
                tail::projects_root()
            };
            let root = root.ok_or_else(|| {
                RunnerError::NotFound("no transcript folder on this host".to_string())
            })?;
            let (session_id, cwd) = (session_id.clone(), cwd.clone());
            let data = blocking(move || {
                if omp {
                    agents::fs_agents_omp(&root, &session_id, &cwd)
                } else {
                    agents::fs_agents(&root, &session_id, &cwd)
                }
            })
            .await?;
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // EXEC: one command line in the launch cwd, outside the harness.
        // The command is judged before the session is looked up (a lookup
        // runs tmux) and before anything is spawned. Every outcome of a run
        // is an `ok` reply; only an invalid command or an unknown session
        // is an error.
        Request::Exec {
            id,
            command,
            shell,
            timeout_secs,
        } => {
            exec::validate_command(command)?;
            let (cwd, _) = fs_root(runner, id, "cwd", &[]).await?;
            let spec = exec::ExecSpec::for_runner(cwd, command.clone(), *shell, *timeout_secs);
            let data = exec::exec(&runner.exec_slots, spec).await?;
            // Never the command text or its output: its length and the
            // outcome are all a log line may carry.
            tracing::debug!(
                id,
                command_len = command.len(),
                state = ?data.state,
                "exec finished"
            );
            Ok(serde_json::to_value(&data).map_err(|e| RunnerError::Internal(e.to_string()))?)
        }
        // `fs_get` carries raw bytes after its header line (the `media`
        // framing); the connection handler answers it
        // (`server::respond_fs_get`) before dispatch.
        Request::FsGet { .. } => Err(RunnerError::BadRequest(
            "fs_get is streamed by the connection handler".to_string(),
        )),
        // `fs_doc` too (`server::respond_fs_doc`).
        Request::FsDoc { .. } => Err(RunnerError::BadRequest(
            "fs_doc is streamed by the connection handler".to_string(),
        )),
        // `media` carries raw bytes after its header line, which the
        // envelope-only dispatch cannot express: the connection handler
        // answers it (`server::respond_media`) before dispatch. Reaching
        // this arm means a caller bypassed that path.
        Request::Media { .. } => Err(RunnerError::BadRequest(
            "media is streamed by the connection handler".to_string(),
        )),
        // The stream op never returns as an ordinary RPC: dispatch()
        // must not answer it (the server connection turns into a relay
        // — see server.rs). An ok-shape here would desync the splice,
        // so refuse loudly when reached through dispatch().
        Request::Stream { .. } => Err(RunnerError::BadRequest(
            "stream is a connection splice, not an RPC".to_string(),
        )),
        Request::BrowserStatus { id } => {
            browser_terminal(runner, id)?;
            browser_answer(Ok(runner.browsers.status(id).await))
        }
        Request::BrowserTake { id, view } => {
            if !(8..=16).contains(&view.len()) || !view.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(RunnerError::BadRequest("not the id of a view".to_string()));
            }
            let term = browser_term(runner, id).await?;
            browser_answer(term.take(view.clone()).await)
        }
        Request::BrowserGive { id, hold } => {
            let term = browser_term(runner, id).await?;
            browser_answer(term.give(hold.clone()).await)
        }
        Request::BrowserInput {
            id,
            hold,
            seq,
            page,
            events,
        } => {
            if !crate::runner::browser::is_input(*seq, events) {
                return Err(RunnerError::BadRequest(
                    "the input is empty or too much at once".to_string(),
                ));
            }
            let term = browser_term(runner, id).await?;
            browser_answer(term.input(hold.clone(), *seq, *page, events.clone()).await)
        }
        Request::BrowserKeep { id, keep } => {
            let term = browser_term(runner, id).await?;
            browser_answer(term.keep(*keep).await)
        }
        Request::BrowserForget { id } => {
            let term = browser_term(runner, id).await?;
            browser_answer(term.forget().await)
        }
        // Like `stream`: the connection becomes the view (`server.rs`).
        Request::BrowserView { .. } => Err(RunnerError::BadRequest(
            "browser_view is a connection splice, not an RPC".to_string(),
        )),
        Request::RunPrograms { names } => answer(runs::of(runner)?.programs(names).await),
        Request::RunStart {
            id,
            block,
            shell,
            script,
            steps,
            cols,
            rows,
            look,
        } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            let cwd = discovery::launch_cwd(runner, id)
                .await
                .ok_or_else(|| RunnerError::NoSession(format!("no terminal {id}")))?;
            let ask = runs::Ask {
                block,
                shell: *shell,
                script: *script,
                steps,
                cols: *cols,
                rows: *rows,
                look: *look,
            };
            answer(runs::of(runner)?.start(id, cwd, ask).await)
        }
        Request::RunList { id } => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            answer(Ok(runs::of(runner)?.list(id).await))
        }
        Request::RunGo {
            id,
            run,
            from,
            steps,
        } => answer(runs::of(runner)?.go(id, run, *from, steps).await),
        Request::RunStop { id, run } => answer(runs::of(runner)?.stop(id, run).await),
        Request::RunClose { id, run } => answer(runs::of(runner)?.close(id, run).await),
        Request::RunSize {
            id,
            run,
            cols,
            rows,
        } => {
            runs::of(runner)?.size(id, run, (*cols, *rows)).await?;
            Ok(json!({}))
        }
        Request::RunText { id, run } => answer(runs::of(runner)?.text(id, run).await),
        // Like `stream` (`server.rs`).
        Request::RunStream { .. } => Err(RunnerError::BadRequest(
            "run_stream is a connection splice, not an RPC".to_string(),
        )),
    }
}

/// Refuse an id that is none, and one of no terminal.
fn browser_terminal<S: Supervisor>(runner: &Runner<S>, id: &str) -> Result<(), RunnerError> {
    if !valid_id(id) {
        return Err(RunnerError::InvalidId);
    }
    if runner.browsers.knows(id) || runner.holder_socket(id).exists() {
        return Ok(());
    }
    Err(RunnerError::NoSession(format!("no terminal {id}")))
}

/// The browser of terminal `id`, or why it has none.
pub(crate) async fn browser_term<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
) -> Result<std::sync::Arc<crate::runner::browser::term::Term>, RunnerError> {
    browser_terminal(runner, id)?;
    runner.browsers.term(id).await.map_err(RunnerError::Browser)
}

fn browser_answer<T: serde::Serialize>(
    data: Result<T, crate::wire::BrowserRefusal>,
) -> Result<Value, RunnerError> {
    answer(data.map_err(RunnerError::Browser))
}

fn answer<T: serde::Serialize>(data: Result<T, RunnerError>) -> Result<Value, RunnerError> {
    serde_json::to_value(data?).map_err(|_| RunnerError::Internal("no answer".to_string()))
}

/// The queue `kb-term turn` uses on this host.
fn turn_queue<S: Supervisor>(runner: &Runner<S>) -> turns::Queue {
    turns::Queue::in_run_dir(&runner.cfg.run_dir, runner.cfg.proc_root.clone())
}

fn turns_failed(e: std::io::Error) -> RunnerError {
    RunnerError::Io(format!("the queue of heavy jobs: {e}"))
}

/// Decode a `keys` input payload to verbatim bytes (4 KiB decoded cap).
pub fn decode_keys_input(input: &crate::wire::KeyInput) -> Result<Vec<u8>, RunnerError> {
    use base64::Engine;
    match input {
        crate::wire::KeyInput::Bytes { bytes_b64 } => {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(bytes_b64)
                .map_err(|e| RunnerError::BadInput(format!("bad base64: {e}")))?;
            if bytes.len() > 4096 {
                return Err(RunnerError::TooLarge(
                    "keys input exceeds 4 KiB".to_string(),
                ));
            }
            Ok(bytes)
        }
        crate::wire::KeyInput::Named { named } => {
            let mut out = Vec::new();
            for name in named {
                let bytes = crate::runner::keys::named_key_bytes(name)
                    .ok_or_else(|| RunnerError::BadKey(format!("bad key `{name}`")))?;
                out.extend_from_slice(bytes);
            }
            if out.len() > 4096 {
                return Err(RunnerError::TooLarge(
                    "keys input exceeds 4 KiB".to_string(),
                ));
            }
            Ok(out)
        }
    }
}

/// Resize primitive — the legacy op obeys the grid-ownership policy:
/// bounds via `grid::valid_size` (`bad-size`), refuses any recorded
/// grid owner (`grid-owned`, no owner claim on the wire), and applies
/// through `grid::apply_size` (anchor + all viewers). See
/// `grid::resize_legacy`.
pub async fn resize<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    cols: u16,
    rows: u16,
) -> Result<(), RunnerError> {
    crate::runner::grid::resize_legacy(runner, &runner.tmux, id, cols, rows).await
}

/// read/history are interim and shape-stable: `capture-pane -p -J`
/// (history adds `-S -`), text capped at 16 MiB (truncated from the head,
/// `truncated: true`).
///
/// Interim backing, replaced by the headless twin when T5/T7 land; RPC
/// shape is frozen.
async fn read_cap<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    history: bool,
) -> Result<Value, RunnerError> {
    let text = discovery::capture_pane(runner, id, history).await?;
    const CAP: usize = 16 * 1024 * 1024;
    let (text, truncated) = if text.len() > CAP {
        let cut = text.len() - CAP;
        // Truncate on a char boundary so the output stays valid text.
        let cut = text.ceil_char_boundary(cut);
        (text[cut..].to_string(), true)
    } else {
        (text, false)
    };
    Ok(json!({"text": text, "truncated": truncated}))
}

#[cfg(test)]
mod parse_tests {
    use super::*;

    #[test]
    fn numeric_envelope_id_is_stripped() {
        let req = parse_request(br#"{"v":1,"id":7,"op":"ping"}"#).expect("ping");
        assert_eq!(req, Request::Ping {});
    }

    #[test]
    fn string_id_is_the_ops_own_session_id() {
        // Without the string-id carve-out these failed with
        // "missing field `id`": the envelope strip ate the session id.
        let stream = parse_request(br#"{"op":"stream","id":"abcd1234","from":null}"#)
            .expect("stream keeps its id");
        assert_eq!(
            stream,
            Request::Stream {
                id: "abcd1234".to_string(),
                from: None,
                epoch: None,
                mseq: None,
                history: None,
                profile: None,
            }
        );
        let kill = parse_request(br#"{"v":1,"op":"kill","id":"abcd1234","grace_secs":null}"#)
            .expect("kill keeps its id");
        assert_eq!(
            kill,
            Request::Kill {
                id: "abcd1234".to_string(),
                grace_secs: None
            }
        );
    }

    /// CHGDIFF version skew: a runner that predates an op answers it as a
    /// `bad-request` whose message starts `bad request: unknown variant
    /// `<op>``. kb-server's `GET /api/terms/{id}/diff` matches exactly that
    /// shape to say `runner-too-old`; this test pins the wording it relies on.
    #[test]
    fn an_unknown_op_answers_bad_request_naming_the_variant() {
        // A field of `stream` that the runner does not know is named too.
        // kb-server looks for that wording about `history` and `profile` in
        // the refusal of an older runner and then opens the stream without
        // the field.
        let err = parse_request(br#"{"op":"stream","id":"abcd1234","from":null,"zz_new":"a"}"#)
            .expect_err("unknown field");
        assert_eq!(err.code(), "bad-request");
        assert!(
            err.message().contains("unknown field `zz_new`"),
            "unexpected message: {}",
            err.message()
        );
        let err = parse_request(br#"{"v":1,"op":"zz_future_op","id":"abcd1234","path":"a"}"#)
            .expect_err("unknown op");
        assert_eq!(err.code(), "bad-request");
        assert!(
            err.message()
                .starts_with("bad request: unknown variant `zz_future_op`"),
            "unexpected message: {}",
            err.message()
        );
        // And this runner knows the op it ships.
        assert!(parse_request(br#"{"op":"fs_diff","id":"abcd1234","path":"a"}"#).is_ok());
        assert!(parse_request(br#"{"op":"fs_changes","id":"abcd1234","base":"head"}"#).is_ok());
        assert!(parse_request(br#"{"op":"fs_recent","id":"abcd1234"}"#).is_ok());
        assert!(parse_request(br#"{"op":"term_sessions"}"#).is_ok());
        assert!(parse_request(br#"{"op":"session_holders"}"#).is_ok());
        assert!(
            parse_request(br#"{"op":"outside_check","harness":"claude","session_id":"s1"}"#)
                .is_ok()
        );
        assert!(parse_request(
            br#"{"op":"outside_end","harness":"omp","session_id":"s1","seen":"m1"}"#
        )
        .is_ok());
        assert!(parse_request(br#"{"op":"set_meta","id":"abcd1234","pinned":true}"#).is_ok());
        assert!(parse_request(br#"{"op":"search","text":"needle"}"#).is_ok());
        assert!(parse_request(br#"{"op":"turns"}"#).is_ok());
        assert!(parse_request(br#"{"op":"turn_act","id":"abcd1234","act":"stop"}"#).is_ok());
        assert!(parse_request(
            br#"{"op":"fs_tail","harness":"claude","session_id":"s1","cwd":"/w"}"#
        )
        .is_ok());
        assert!(
            parse_request(br#"{"op":"exec","id":"abcd1234","command":"ls","shell":"sh"}"#).is_ok()
        );
    }

    /// EXEC: the envelope strip keeps the op's own string `id`, the optional
    /// `timeout_secs` defaults to `None`, and the shell set is closed.
    #[test]
    fn exec_parses_with_its_session_id_and_a_closed_shell_set() {
        let req = parse_request(
            br#"{"v":1,"op":"exec","id":"abcd1234","command":"make test","shell":"zsh"}"#,
        )
        .expect("exec");
        assert_eq!(
            req,
            Request::Exec {
                id: "abcd1234".to_string(),
                command: "make test".to_string(),
                shell: crate::wire::ExecShell::Zsh,
                timeout_secs: None,
            }
        );
        for bad in [
            &br#"{"op":"exec","id":"abcd1234","command":"ls","shell":"fish"}"#[..],
            br#"{"op":"exec","id":"abcd1234","command":"ls"}"#,
            br#"{"op":"exec","id":"abcd1234","shell":"sh"}"#,
            br#"{"op":"exec","id":"abcd1234","command":"ls","shell":"sh","cwd":"/"}"#,
            br#"{"op":"exec","id":"abcd1234","command":"ls","shell":"sh","timeout_secs":-1}"#,
        ] {
            let err = parse_request(bad).expect_err("must be refused");
            assert_eq!(err.code(), "bad-request");
        }
    }
}

/// FSR2: the `ping` reply carries the launch-renderer capability lists; BPH-S1
/// adds the `capabilities` list a caller reads before using a newer op.
#[cfg(test)]
mod ping_tests {
    use super::*;

    #[tokio::test]
    async fn ping_reports_pong_the_launch_renderers_and_the_capabilities() {
        let cfg = crate::runner::config::RunnerConfig::test_config(
            std::path::PathBuf::from("/tmp/kb-term-test"),
            "/pinned/tmux".to_string(),
            std::path::PathBuf::from("/dev/null"),
        );
        let runner = crate::runner::Runner::direct(cfg);
        match dispatch(&runner, &Request::Ping {}).await {
            Response::Ok { data } => assert_eq!(
                data,
                json!({
                    "pong": true,
                    "launch_renderers": ["classic", "fullscreen"],
                    "fullscreen_harnesses": ["claude", "omp"],
                    "capabilities": [
                        "launch_id",
                        "launch_look",
                        "memory",
                        "ended",
                        "pause",
                        "exit_records",
                        "launch_rules",
                        "agents",
                        "holders",
                        "ways",
                        "outside_end",
                        "browser",
                        "file_delete",
                        "runs",
                    ],
                })
            ),
            Response::Err { code, .. } => panic!("ping failed: {code}"),
        }
    }

    /// A runner whose terminals are units says whose; one that starts them itself
    /// (above) has none to name.
    #[tokio::test]
    async fn ping_names_the_user_manager_the_terminals_are_units_of() {
        let tmp = tempfile::tempdir().unwrap();
        for (dir, line) in [
            ("self", "800 (kb-termd) S 790"),
            ("790", "790 (systemd) S 1"),
        ] {
            std::fs::create_dir_all(tmp.path().join(dir)).unwrap();
            let rest = " 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 53100 0";
            std::fs::write(tmp.path().join(dir).join("stat"), format!("{line}{rest}")).unwrap();
        }
        let mut cfg = crate::runner::config::RunnerConfig::test_config(
            std::path::PathBuf::from("/tmp/kb-term-test"),
            "/pinned/tmux".to_string(),
            std::path::PathBuf::from("/dev/null"),
        );
        cfg.supervisor = SupervisorKind::Systemd;
        cfg.proc_root = tmp.path().to_path_buf();
        let runner = crate::runner::Runner::systemd(cfg);
        match dispatch(&runner, &Request::Ping {}).await {
            Response::Ok { data } => assert_eq!(data["manager"], json!({"id": "790:53100"})),
            Response::Err { code, .. } => panic!("ping failed: {code}"),
        }
    }
}

/// What a broken request of a run says: the commands of the person never.
#[cfg(test)]
mod runs_tests {
    use super::*;

    #[test]
    fn an_error_never_repeats_a_command() {
        for bad in [
            r#"{"op":"run_start","id":"abcd1234","steps":"canary"}"#,
            r#"{"op":"run_go","id":"abcd1234","run":"canary","from":"canary","steps":[]}"#,
            r#"{"op":"run_stop","id":"abcd1234","run":"r1","canary":1}"#,
        ] {
            let err = parse_request(bad.as_bytes()).expect_err("no request");
            assert_eq!(err.code(), "bad-request");
            assert!(!err.message().contains("canary"), "{}", err.message());
        }
    }
}

/// The shared browser on a runner that has it switched off, and what an error
/// says. The rest is `tests/runner_browser.rs`.
#[cfg(test)]
mod browser_tests {
    use super::*;

    #[tokio::test]
    async fn a_runner_with_the_browser_off_says_so_and_knows_its_terminals() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("s")).unwrap();
        std::fs::write(root.path().join("s/abcd1234.sock"), "").unwrap();
        let cfg = crate::runner::config::RunnerConfig::test_config(
            root.path().to_path_buf(),
            "/pinned/tmux".to_string(),
            std::path::PathBuf::from("/dev/null"),
        );
        let runner = crate::runner::Runner::direct(cfg);
        let ask =
            async |line: &str| dispatch(&runner, &parse_request(line.as_bytes()).unwrap()).await;
        match ask(r#"{"op":"browser_status","id":"abcd1234"}"#).await {
            Response::Ok { data } => {
                assert_eq!(data["setup"], "off");
                assert_eq!(data["state"], "none");
            }
            Response::Err { code, .. } => panic!("a status is never refused: {code}"),
        }
        for (line, want) in [
            (
                r#"{"op":"browser_take","id":"abcd1234","view":"view12345"}"#,
                "browser-off",
            ),
            (
                r#"{"op":"browser_take","id":"abcd1234","view":"../x"}"#,
                "bad-request",
            ),
            (r#"{"op":"browser_status","id":"zzzz1234"}"#, "no-session"),
            (r#"{"op":"browser_status","id":"../../x"}"#, "invalid-id"),
            (
                r#"{"op":"browser_input","id":"abcd1234","hold":"h","seq":1,"page":1,"events":[]}"#,
                "bad-request",
            ),
        ] {
            match ask(line).await {
                Response::Err { code, .. } => assert_eq!(code, want, "{line}"),
                Response::Ok { .. } => panic!("not refused: {line}"),
            }
        }
    }

    #[test]
    fn an_error_about_input_never_repeats_it_and_an_unknown_op_is_named() {
        for line in [
            r#"{"op":"browser_input","id":"a","hold":"h","seq":1,"page":1,"events":"typed-canary"}"#,
            r#"{"op":"browser_input","id":"a","hold":"h","seq":1,"page":1,"events":[{"kind":"typed-canary"}]}"#,
            r#"{"op":"browser_input","typed-canary":1}"#,
        ] {
            let said = parse_request(line.as_bytes()).unwrap_err().to_string();
            assert!(!said.contains("canary"), "{said}");
        }
        let said = parse_request(br#"{"op":"browser_later"}"#).unwrap_err();
        assert!(said.to_string().contains("unknown variant"), "{said}");
    }
}

/// `session_holders` and what builds on it through `dispatch`, over a `/proc`
/// made of files.
#[cfg(test)]
mod holders_tests {
    use super::*;

    #[tokio::test]
    async fn the_holders_are_read_from_the_configured_proc_and_no_proc_is_not_nobody() {
        let root = tempfile::tempdir().unwrap();
        let mut cfg = crate::runner::config::RunnerConfig::test_config(
            root.path().join("run"),
            "/pinned/tmux".to_string(),
            std::path::PathBuf::from("/dev/null"),
        );
        cfg.proc_root = root.path().join("proc");
        let runner = crate::runner::Runner::direct(cfg);
        let answer = dispatch(&runner, &Request::SessionHolders {}).await;
        assert_eq!(
            answer,
            Response::Ok {
                data: json!({"holders": [], "unclear": [], "unread": ["claude", "omp"]})
            }
        );
        let ask = |harness, sid: &str| {
            let session_id = sid.to_string();
            let check = Request::OutsideCheck {
                harness,
                session_id: session_id.clone(),
            };
            let end = Request::OutsideEnd {
                harness,
                session_id,
                seen: String::new(),
            };
            [check, end]
        };
        use crate::wire::Harness;
        for (harness, sid, want) in [
            (Harness::Claude, "s1", "outside:unclear"),
            (Harness::Omp, "s1", "outside:unclear"),
            (Harness::Codex, "s1", "bad-request"),
            (Harness::Claude, "../s1", "bad-request"),
        ] {
            for req in ask(harness, sid) {
                match dispatch(&runner, &req).await {
                    Response::Err { code, .. } => assert_eq!(code, want, "{req:?}"),
                    Response::Ok { data } => panic!("{req:?}: {data}"),
                }
            }
        }
    }
}

/// The queue of heavy jobs through `dispatch`: the same folder `kb-term turn`
/// uses, shown and changed.
#[cfg(test)]
mod turns_tests {
    use super::*;
    use crate::wire::{TurnAct, TurnState};

    #[tokio::test]
    async fn the_queue_is_shown_and_changed_by_job_id() {
        let root = tempfile::tempdir().unwrap();
        let cfg = crate::runner::config::RunnerConfig::test_config(
            root.path().to_path_buf(),
            "/pinned/tmux".to_string(),
            std::path::PathBuf::from("/dev/null"),
        );
        let runner = crate::runner::Runner::direct(cfg);
        let empty = dispatch(&runner, &Request::Turns {}).await;
        assert_eq!(
            empty,
            Response::Ok {
                data: json!({"turns": []})
            }
        );
        let owner = turns::Process::of(std::process::id()).unwrap();
        let join = |name: &str| {
            let new = turns::NewTicket {
                owner,
                name: name.to_string(),
                folder: "demo".to_string(),
                term_id: Some("abcd1234".to_string()),
            };
            turn_queue(&runner).join(new).unwrap()
        };
        let (first, second) = (join("cargo test"), join("npm ci"));
        let act = |id: &str, act: TurnAct| Request::TurnAct {
            id: id.to_string(),
            act,
        };
        let shown = |reply: Response| match reply {
            Response::Ok { data } => {
                serde_json::from_value::<crate::wire::TurnsData>(data)
                    .unwrap()
                    .turns
            }
            Response::Err { code, message } => panic!("{code}: {message}"),
        };
        let rows = shown(dispatch(&runner, &act(&second.id, TurnAct::First)).await);
        assert_eq!(rows[0].name, "npm ci");
        assert_eq!(rows[0].term_id.as_deref(), Some("abcd1234"));
        assert_eq!(rows[0].state, TurnState::Waiting);
        dispatch(&runner, &act(&first.id, TurnAct::Stop)).await;
        let rows = shown(dispatch(&runner, &Request::Turns {}).await);
        let stopping: Vec<_> = rows.iter().map(|r| (&*r.name, r.stopping)).collect();
        assert_eq!(stopping, [("npm ci", false), ("cargo test", true)]);
        for (id, want) in [("zzzz9999", "not-found"), ("../x", "invalid-id")] {
            match dispatch(&runner, &act(id, TurnAct::Stop)).await {
                Response::Err { code, .. } => assert_eq!(code, want),
                Response::Ok { data } => panic!("{id}: {data}"),
            }
        }
    }
}

/// FXMINTERM: the `kill` reply shape through `dispatch` (what the REST relay
/// forwards): `stale_removed` appears ONLY when a stale entry was reaped.
#[cfg(test)]
mod kill_reply_tests {
    use super::*;
    use crate::runner::supervisor::fake::FakeSupervisor;
    use crate::wire::Request;
    use std::os::unix::fs::PermissionsExt;

    fn runner_with_tmux(
        root: &std::path::Path,
        body: &str,
    ) -> Runner<crate::runner::supervisor::fake::FakeSupervisor> {
        let script = root.join("tmux.sh");
        crate::write_script::write_script(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cfg = crate::runner::config::RunnerConfig::test_config(
            root.join("run"),
            script.to_string_lossy().into_owned(),
            std::path::PathBuf::from("/dev/null"),
        );
        Runner::with_supervisor(cfg, FakeSupervisor::new())
    }

    fn kill_req() -> Request {
        Request::Kill {
            id: "abcd1234".to_string(),
            grace_secs: Some(2),
        }
    }

    #[tokio::test]
    async fn a_stale_kill_replies_ok_with_stale_removed_and_a_live_kill_does_not() {
        // Stale: the holder answers "no server running"; its leftovers go.
        let root = tempfile::tempdir().unwrap();
        let runner = runner_with_tmux(root.path(), "echo 'no server running' >&2; exit 1");
        let sdir = runner.sessions_dir();
        std::fs::create_dir_all(sdir.join("abcd1234")).unwrap();
        drop(std::os::unix::net::UnixListener::bind(sdir.join("abcd1234.sock")).unwrap());
        match dispatch(&runner, &kill_req()).await {
            Response::Ok { data } => assert_eq!(
                data,
                json!({"exit_code": null, "forced": false, "stale_removed": true}),
                "a reaped stale entry is a 200 carrying stale_removed"
            ),
            Response::Err { code, message } => panic!("stale kill failed ({code}): {message}"),
        }
        assert!(!sdir.join("abcd1234").exists() && !sdir.join("abcd1234.sock").exists());

        // Live: a holder that answers and whose pane is dead (exit 0): the
        // reply is byte-identical to before, with NO stale_removed key.
        let root = tempfile::tempdir().unwrap();
        let runner = runner_with_tmux(
            root.path(),
            "case \"$*\" in\n\
             *@kb_exit_steps*) echo '[]'; exit 0 ;;\n\
             *'#{pane_dead}'*) printf '1 0\\n'; exit 0 ;;\n\
             esac\n\
             exit 0",
        );
        std::fs::create_dir_all(runner.sessions_dir()).unwrap();
        match dispatch(&runner, &kill_req()).await {
            Response::Ok { data } => assert_eq!(
                data,
                json!({"exit_code": 0, "forced": false}),
                "the live reply carries no stale_removed"
            ),
            Response::Err { code, message } => panic!("live kill failed ({code}): {message}"),
        }
    }

    /// BPH-A4: the `reap` op parses, reaps a stale entry, and answers a
    /// holder that responds with the typed `not-stale` code, leaving the
    /// entry in place.
    #[tokio::test]
    async fn reap_replies_stale_removed_and_refuses_an_answering_holder_as_not_stale() {
        let reap = parse_request(br#"{"v":1,"op":"reap","id":"abcd1234"}"#).expect("reap parses");
        assert_eq!(
            reap,
            Request::Reap {
                id: "abcd1234".to_string()
            }
        );
        let root = tempfile::tempdir().unwrap();
        let runner = runner_with_tmux(root.path(), "echo 'no server running' >&2; exit 1");
        let sdir = runner.sessions_dir();
        std::fs::create_dir_all(sdir.join("abcd1234")).unwrap();
        drop(std::os::unix::net::UnixListener::bind(sdir.join("abcd1234.sock")).unwrap());
        match dispatch(&runner, &reap).await {
            Response::Ok { data } => assert_eq!(data, json!({"stale_removed": true})),
            Response::Err { code, message } => panic!("reap failed ({code}): {message}"),
        }
        assert!(!sdir.join("abcd1234").exists() && !sdir.join("abcd1234.sock").exists());

        let root = tempfile::tempdir().unwrap();
        let runner = runner_with_tmux(root.path(), "echo 'kb: 1 windows'; exit 0");
        let sdir = runner.sessions_dir();
        std::fs::create_dir_all(sdir.join("abcd1234")).unwrap();
        drop(std::os::unix::net::UnixListener::bind(sdir.join("abcd1234.sock")).unwrap());
        match dispatch(&runner, &reap).await {
            Response::Err { code, .. } => assert_eq!(code, "not-stale"),
            Response::Ok { data } => panic!("an answering holder was reaped: {data}"),
        }
        assert!(sdir.join("abcd1234").exists() && sdir.join("abcd1234.sock").exists());
    }
}

/// What each terminal action starts on a host with three terminals: one log
/// line per tmux process ([`discovery::fake_host`]).
#[cfg(test)]
mod process_count_tests {
    use super::*;
    use crate::runner::discovery::fake_host::{FakeHost, IDS};
    use crate::wire::KeyInput;

    fn open(id: &str) -> Request {
        Request::ViewerOpen {
            id: id.to_string(),
            viewer: "spa".to_string(),
        }
    }

    fn key(id: &str, name: &str) -> Request {
        Request::Keys {
            id: id.to_string(),
            viewer: "spa".to_string(),
            input: KeyInput::Named {
                named: vec![name.to_string()],
            },
        }
    }

    fn paste(id: &str, text: &str) -> Request {
        Request::Paste {
            id: id.to_string(),
            viewer: "spa".to_string(),
            text: text.to_string(),
        }
    }

    fn enter(id: &str) -> Request {
        Request::Enter {
            id: id.to_string(),
            viewer: "spa".to_string(),
            blocked: false,
            from_composer: true,
        }
    }

    async fn ok(host: &FakeHost, req: Request) -> Value {
        match dispatch(&host.runner, &req).await {
            Response::Ok { data } => data,
            Response::Err { code, message } => panic!("{req:?} failed ({code}): {message}"),
        }
    }

    async fn refused(host: &FakeHost, req: Request) -> String {
        match dispatch(&host.runner, &req).await {
            Response::Err { code, .. } => code,
            Response::Ok { data } => panic!("{req:?} must be refused, got {data}"),
        }
    }

    /// The processes `req` starts.
    async fn started_by(host: &FakeHost, req: Request) -> Vec<String> {
        let before = host.calls().len();
        ok(host, req).await;
        host.calls().split_off(before)
    }

    #[tokio::test]
    async fn a_first_viewer_open_touches_only_its_own_terminal() {
        let host = FakeHost::new(&[]);
        ok(&host, open(IDS[1])).await;
        host.client_attached().await;
        let calls = host.calls();
        // Describe, attach, record the viewer set.
        assert_eq!(calls.len(), 3, "{calls:?}");
        for call in &calls {
            assert!(call.contains(&format!("{}.sock", IDS[1])), "{calls:?}");
        }
        assert_eq!(
            host.runner
                .viewer_winsize(IDS[1], "spa")
                .await
                .map(Result::unwrap),
            Some((132, 37, 132 * 9, 37 * 18)),
            "the client starts at the pane's own grid"
        );
    }

    #[tokio::test]
    async fn keys_on_an_open_viewer_start_no_process() {
        let host = FakeHost::new(&[]);
        ok(&host, open(IDS[0])).await;
        host.client_attached().await;
        let opened = host.calls();
        // The web relay's sequence for each key: open, then type.
        for name in ["Up", "y"] {
            assert_eq!(ok(&host, open(IDS[0])).await, json!({"viewer": "spa"}));
            ok(&host, key(IDS[0], name)).await;
        }
        host.typed(b"\x1b[Ay").await;
        assert_eq!(host.calls(), opened, "an open viewer types for free");
    }

    /// The web relay's viewer closes after ten minutes without input, counted
    /// from the last key. That frees its slot and takes it out of the durable
    /// set; the next key opens it again and is delivered.
    #[tokio::test]
    async fn an_idle_web_viewer_is_closed_and_the_next_key_opens_it_again() {
        use crate::viewer::{pass_time, IDLE_CLOSE_AFTER};
        let host = FakeHost::new(&[]);
        let id = IDS[0];
        ok(&host, open(id)).await;
        ok(&host, key(id, "y")).await;
        host.typed(b"y").await;

        // Two waits that only together are long enough, with a key between.
        let part = IDLE_CLOSE_AFTER * 2 / 3;
        pass_time(part).await;
        ok(&host, key(id, "y")).await;
        host.typed(b"yy").await;
        pass_time(part).await;
        let before = host.calls();
        host.runner.close_idle_viewers().await;
        assert!(host.runner.has_viewer(id, "spa").await, "it typed since");
        assert_eq!(host.calls(), before, "looking starts nothing");

        pass_time(part).await;
        host.runner.close_idle_viewers().await;
        assert!(!host.runner.has_viewer(id, "spa").await);
        assert_eq!(host.runner.viewer_slots(id).await, 0, "the slot is free");
        let closed = host.calls().split_off(before.len());
        assert_eq!(closed.len(), 1, "{closed:?}");
        assert!(closed[0].ends_with("@kb_viewers "), "{closed:?}");

        // What the web relay sends for a key: open, then type.
        ok(&host, open(id)).await;
        ok(&host, key(id, "Enter")).await;
        host.typed(b"yy\r").await;
        let reopened = host.calls().split_off(before.len() + 1);
        assert_eq!(reopened.len(), 3, "describe, attach, record: {reopened:?}");
    }

    /// When other viewers took the slot an idle close freed, the next input
    /// names that reason, and works again once a slot is free.
    #[tokio::test]
    async fn input_after_an_idle_close_on_a_full_terminal_is_too_many_viewers() {
        let mut host = FakeHost::new(&[]);
        host.runner.cfg.max_viewers_per_session = 1;
        let id = IDS[0];
        ok(&host, open(id)).await;
        crate::viewer::pass_time(crate::viewer::IDLE_CLOSE_AFTER).await;
        host.runner.close_idle_viewers().await;
        let slot = host
            .runner
            .reserve_stream_slot(id, "ws-aaaa1111bb")
            .await
            .unwrap();
        for req in [open(id), key(id, "y"), paste(id, "x"), enter(id)] {
            assert_eq!(refused(&host, req).await, "too-many-viewers");
        }
        drop(slot);
        ok(&host, open(id)).await;
        ok(&host, key(id, "y")).await;
        host.typed(b"y").await;
    }

    /// A hidden client can end while its terminal lives on. The next open
    /// replaces it, so input is not refused for as long as someone types.
    #[tokio::test]
    async fn an_open_replaces_a_hidden_client_that_ended() {
        let host = FakeHost::new(&[]);
        let id = IDS[0];
        ok(&host, open(id)).await;
        host.client_attached().await;
        host.runner.viewer_pump(id, "spa").await.unwrap().close();
        assert_eq!(refused(&host, key(id, "y")).await, "busy-pty");
        ok(&host, open(id)).await;
        ok(&host, key(id, "y")).await;
        host.typed(b"y").await;
        assert_eq!(host.runner.viewer_slots(id).await, 1);
    }

    #[tokio::test]
    async fn a_paste_is_one_process_and_its_flag_is_written_only_on_a_change() {
        let mut host = FakeHost::new(&[]);
        host.runner.cfg.enter_max_wait_ms = 0;
        let id = IDS[0];
        ok(&host, open(id)).await;
        host.client_attached().await;
        assert_eq!(started_by(&host, paste(id, "hello")).await.len(), 1);
        // `/` latches the flag: one durable write, once.
        let latched = started_by(&host, paste(id, "/help")).await;
        assert_eq!(latched.len(), 2, "{latched:?}");
        assert!(latched[1].ends_with("@kb_paste_only 1"), "{latched:?}");
        assert_eq!(started_by(&host, paste(id, "/clear")).await.len(), 1);
        // The composer Enter stays refused, and the refusal starts nothing.
        let before = host.calls();
        assert_eq!(refused(&host, enter(id)).await, "paste-only");
        assert_eq!(host.calls(), before);
        // A key clears it: one durable write, once.
        let cleared = started_by(&host, key(id, "y")).await;
        assert_eq!(cleared.len(), 1, "{cleared:?}");
        assert!(cleared[0].ends_with("@kb_paste_only 0"), "{cleared:?}");
        assert!(started_by(&host, key(id, "y")).await.is_empty());
        // Enter now reaches its quiet wait (this host has no anchor, so the
        // output never counts as quiet) without a process of its own.
        let before = host.calls();
        assert_eq!(refused(&host, enter(id)).await, "busy");
        assert_eq!(host.calls(), before);
    }

    /// A resume takes the pause record away before the holder's socket is
    /// there. An upload to another terminal in that moment must not take the
    /// resuming one for a dead session: its id lock says it is not.
    #[tokio::test]
    async fn an_upload_leaves_the_files_of_a_terminal_that_is_being_resumed() {
        let host = FakeHost::new(&[]);
        let resuming = "dddd4444";
        let up = upload::up_dir(&host.runner.sessions_dir(), resuming);
        std::fs::create_dir_all(&up).unwrap();
        std::fs::write(up.join("a.txt"), b"synthetic").unwrap();
        let begin = || Request::UploadBegin {
            id: IDS[0].to_string(),
            name: "n.txt".to_string(),
            mime: "text/plain".to_string(),
            size: 1,
        };
        let held = host.runner.id_lock(resuming).await;
        ok(&host, begin()).await;
        assert!(up.join("a.txt").exists(), "an operation holds this id");
        drop(held);
        ok(&host, begin()).await;
        assert!(!up.exists(), "nobody does, and no record says paused");
    }

    #[tokio::test]
    async fn a_take_size_asks_only_its_own_terminal() {
        let host = FakeHost::new(&[]);
        let calls = started_by(
            &host,
            Request::TakeSize {
                id: IDS[2].to_string(),
                cols: 90,
                rows: 30,
                owner: "kb-term".to_string(),
                force: false,
            },
        )
        .await;
        // Liveness, grid, owner, resize, record the owner.
        assert_eq!(calls.len(), 5, "{calls:?}");
        for call in &calls {
            assert!(call.contains(&format!("{}.sock", IDS[2])), "{calls:?}");
        }
    }

    /// Skipping the question on an open viewer loses no refusal: an absent
    /// viewer, an absent terminal and one that ended under an open viewer
    /// each keep their answer.
    #[tokio::test]
    async fn input_keeps_its_no_session_and_no_viewer_answers() {
        let host = FakeHost::new(&[]);
        let [a, b, c] = IDS;
        for req in [key(a, "y"), paste(a, "x"), enter(a)] {
            let before = host.calls().len();
            assert_eq!(refused(&host, req).await, "no-viewer");
            assert_eq!(host.calls().len(), before + 1, "asks its own terminal");
        }
        let before = host.calls().len();
        for req in [
            open("dddd4444"),
            key("dddd4444", "y"),
            paste("dddd4444", "x"),
            enter("dddd4444"),
        ] {
            assert_eq!(refused(&host, req).await, "no-session");
        }
        assert_eq!(host.calls().len(), before, "no socket, no process");

        for id in [a, b, c] {
            ok(&host, open(id)).await;
        }
        // `a`: the socket is gone (a kill, or a holder that ended cleanly).
        std::fs::remove_file(host.runner.holder_socket(a)).unwrap();
        // `b` and `c`: the hidden client's pty closed.
        for id in [b, c] {
            host.runner.viewer_pump(id, "spa").await.unwrap().close();
        }
        // The holder still answers: the viewer is registered, its pty shut.
        assert_eq!(refused(&host, key(c, "y")).await, "busy-pty");
        host.stop_answering();
        for id in [a, b] {
            for req in [open(id), key(id, "y"), paste(id, "x"), enter(id)] {
                assert_eq!(refused(&host, req).await, "no-session");
            }
        }
    }

    #[tokio::test]
    async fn a_label_or_pin_write_is_one_process_on_its_own_terminal() {
        let host = FakeHost::new(&[("@kb_label", "release")]);
        let set = |id: &str| Request::SetMeta {
            id: id.to_string(),
            label: Some("release".to_string()),
            pinned: Some(false),
        };
        assert_eq!(
            ok(&host, set(IDS[2])).await,
            json!({"label": "release", "pinned": false})
        );
        let calls = host.calls();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert!(calls[0].contains(&format!("{}.sock", IDS[2])), "{calls:?}");
        assert_eq!(refused(&host, set("../aaaa1111")).await, "invalid-id");
        assert_eq!(refused(&host, set("dddd4444")).await, "not-found");
        assert_eq!(host.calls().len(), 1, "a refusal starts nothing");
    }

    /// `exists` answers as the listing would, from the socket alone: a
    /// holder that no longer answers is still listed, so it still exists.
    #[tokio::test]
    async fn exists_looks_at_the_socket_and_starts_nothing() {
        let host = FakeHost::new(&[]);
        let ask = |id: &str| Request::Exists { id: id.to_string() };
        assert_eq!(ok(&host, ask(IDS[0])).await, json!({"exists": true}));
        host.stop_answering();
        assert_eq!(ok(&host, ask(IDS[0])).await, json!({"exists": true}));
        std::fs::remove_file(host.runner.holder_socket(IDS[0])).unwrap();
        assert_eq!(ok(&host, ask(IDS[0])).await, json!({"exists": false}));
        assert_eq!(refused(&host, ask("abc")).await, "invalid-id");
        assert_eq!(refused(&host, ask("../aaaa1111")).await, "invalid-id");
        assert!(host.calls().is_empty());
    }
}

/// BPH-S1: the new ops through `dispatch`, and the typed `pausing` refusal.
#[cfg(test)]
mod bph_s1_tests {
    use super::*;
    use crate::wire::{KeyInput, Request};

    fn runner_in(
        dir: &std::path::Path,
    ) -> crate::runner::Runner<crate::runner::supervisor::fake::FakeSupervisor> {
        let run_dir = dir.join("run");
        std::fs::create_dir_all(run_dir.join("s")).unwrap();
        let mut cfg = crate::runner::config::RunnerConfig::test_config(
            run_dir,
            "/definitely/not/a/tmux".to_string(),
            std::path::PathBuf::from("/dev/null"),
        );
        // No real /proc or cgroup tree is read by these tests.
        cfg.proc_root = dir.join("proc");
        cfg.cgroup_root = dir.join("cg");
        cfg.block_root = dir.join("block");
        crate::runner::Runner::with_supervisor(
            cfg,
            crate::runner::supervisor::fake::FakeSupervisor::new(),
        )
    }

    fn code_of(resp: Response) -> String {
        match resp {
            Response::Err { code, .. } => code,
            Response::Ok { data } => panic!("expected an error, got {data}"),
        }
    }

    #[tokio::test]
    async fn memory_and_ended_answer_without_a_tmux_client() {
        let dir = tempfile::tempdir().unwrap();
        let runner = runner_in(dir.path());
        // The tmux binary does not exist: these ops must not need it.
        match dispatch(&runner, &Request::Memory { detail_ids: None }).await {
            Response::Ok { data } => {
                assert!(
                    data.get("host").is_some() && data.get("terms").is_some(),
                    "{data}"
                );
            }
            Response::Err { code, .. } => panic!("memory failed: {code}"),
        }
        match dispatch(&runner, &Request::Ended {}).await {
            Response::Ok { data } => assert_eq!(data, json!([])),
            Response::Err { code, .. } => panic!("ended failed: {code}"),
        }
    }

    #[tokio::test]
    async fn memory_rejects_a_bad_detail_id() {
        let dir = tempfile::tempdir().unwrap();
        let runner = runner_in(dir.path());
        let req = Request::Memory {
            detail_ids: Some(vec!["../x".to_string()]),
        };
        assert_eq!(code_of(dispatch(&runner, &req).await), "bad-request");
    }

    #[tokio::test]
    async fn pause_rejects_a_bad_request_before_any_process() {
        let dir = tempfile::tempdir().unwrap();
        let runner = runner_in(dir.path());
        for (id, reason) in [
            ("../x", crate::wire::EndReason::PausedMemory),
            ("abcd1234", crate::wire::EndReason::OomKill),
        ] {
            let req = Request::Pause {
                id: id.to_string(),
                reason,
                by: crate::wire::EndedBy::Policy,
                grace_secs: None,
                guards: None,
                idle_secs: None,
                resume_sid: None,
            };
            let code = code_of(dispatch(&runner, &req).await);
            assert!(
                matches!(code.as_str(), "invalid-id" | "bad-request"),
                "{code}"
            );
        }
    }

    #[tokio::test]
    async fn input_is_refused_as_pausing_while_a_pause_runs() {
        let dir = tempfile::tempdir().unwrap();
        let runner = runner_in(dir.path());
        let mark = runner.begin_pausing("abcd1234").expect("first mark");
        assert!(
            runner.begin_pausing("abcd1234").is_none(),
            "one pause per id"
        );
        let keys = Request::Keys {
            id: "abcd1234".to_string(),
            viewer: "spa".to_string(),
            input: KeyInput::Named {
                named: vec!["Enter".to_string()],
            },
        };
        assert_eq!(code_of(dispatch(&runner, &keys).await), "pausing");
        // Another terminal is unaffected.
        assert_ne!(
            code_of(
                dispatch(
                    &runner,
                    &Request::Keys {
                        id: "bbbb2222".to_string(),
                        viewer: "spa".to_string(),
                        input: KeyInput::Named {
                            named: vec!["Enter".to_string()]
                        },
                    },
                )
                .await
            ),
            "pausing"
        );
        drop(mark);
        assert!(!runner.is_pausing("abcd1234"), "the mark clears on drop");
    }
}
