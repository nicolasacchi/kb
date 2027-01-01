//! Launch: create a session in the fixed start order.
//!
//! 1. generate the id + take the per-id lock
//! 2. start the holder; poll until the server answers
//! 3. create the session (the pane command is the gate: it waits on the
//!    `kbterm-go` channel so the harness emits no byte before the tap hears)
//! 4. `set-option -g` the `@kb_*` user options (never env/argv/secrets)
//! 5. spawn the anchor (first client: tmux answers pane OSC 10/11 from
//!    the first client's recorded colours, so the anchor attaches
//!    before the tap) and wait for its pid in `list-clients`
//! 6. start the tap and wait for a control-mode client
//! 7. `wait-for -S kbterm-go` releases the harness; read `pane_pid`
//!
//! After step 2, any failure runs a best-effort teardown and returns the
//! error: no stray processes, no leftover `s/<id>*` (a resume that failed
//! leaves what the ended terminal had: its records and, when it was paused,
//! its uploads).

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::profiles::{self, PlanRequest};
use crate::runner::anchor::Anchor;
use crate::runner::desktop;
use crate::runner::ids::{generate_id, valid_harness, valid_id};
use crate::runner::look::{FOLLOWS_OPTION, LOOK_OPTION};
use crate::runner::meta::as_argument;
use crate::runner::supervisor::Supervisor;
use crate::runner::tmux::Tmux;
use crate::runner::{Runner, RunnerConfig, RunnerError};
use crate::wire::{is_model_name, Harness, Look, Renderer, Request, MAX_RULES_BYTES};

/// The documented gate: `wait-for` holds the harness until the runner
/// sends `wait-for -S kbterm-go` after the tap and the anchor are in.
/// The ONLY shell string the runner ever builds. It runs under the
/// non-login `/bin/sh -c` (no `-l`): no user profile is sourced for a
/// pane. The unset prelude + prefix snippet prepended to this script
/// defend server-env inheritance (a tmux server inherits its first
/// client's env); they do not defend a login-profile threat the
/// launcher cannot have.
pub const GATE_SCRIPT: &str =
    "T=$1; S=$2; shift 2; \"$T\" -S \"$S\" wait-for kbterm-go; exec \"$@\"";

/// The default exit keys (the omp sequence; per-harness tables are T10).
pub const DEFAULT_EXIT_KEYS: [&str; 3] = ["C-c", "C-c", "C-d"];

/// Maximum `resume_sid` byte length (validation `bad-request` above this).
pub const MAX_RESUME_SID_LEN: usize = 256;

/// `text` as a tmux format that expands to exactly `text`. tmux expands the
/// start directory of a session as a format, and a format can do more than
/// name a variable; a directory name is data. `##` alone is not enough: tmux
/// leaves it doubled in front of a `[`.
fn literal_format(text: &str) -> String {
    text.replace('#', "#{l:##}")
}

/// Build the exact `new-session` argv for a launch. Pure (no IO) so the
/// gate shape is pinned by a unit test.
///
/// The `-e` entries come from the caller `env` map alone: `KB_TERM_ID`
/// is NOT hardcoded here because the plan env already carries it (one
/// source), so the argv never repeats it. The whole vector is ONE tmux
/// command, so no argument may end it (`meta::as_argument`).
#[allow(clippy::too_many_arguments)]
pub fn gate_argv(
    tmux_bin: &str,
    sock: &Path,
    _id: &str,
    cwd: &Path,
    cols: u16,
    rows: u16,
    env: &BTreeMap<String, String>,
    argv: &[String],
    script: &str,
) -> Vec<String> {
    let mut out = vec![
        "new-session".to_string(),
        "-d".to_string(),
        "-s".to_string(),
        "kb".to_string(),
        "-x".to_string(),
        cols.to_string(),
        "-y".to_string(),
        rows.to_string(),
        "-c".to_string(),
        literal_format(&cwd.to_string_lossy()),
    ];
    for (k, v) in env {
        out.push("-e".to_string());
        out.push(format!("{k}={v}"));
    }
    out.push("--".to_string());
    out.push("/bin/sh".to_string());
    out.push("-c".to_string());
    out.push(script.to_string());
    out.push("kbterm-gate".to_string());
    out.push(tmux_bin.to_string());
    out.push(sock.to_string_lossy().into_owned());
    out.extend(argv.iter().cloned());
    out.into_iter().map(as_argument).collect()
}
/// Build the pane wrapper script: server-env defence prelude + prefix
/// snippet + the gate. Pure (no IO) so the defence is pinned by a unit
/// test that does not need tmux; the production launch calls this exact
/// helper, so a test that fails without the defence proves the
/// production path emits it.
pub fn build_gate_script(unset_after_login: &[String]) -> Result<String, String> {
    let prelude = profiles::env::shell_unset_prelude(unset_after_login)?;
    Ok(format!(
        "{prelude}{} {GATE_SCRIPT}",
        profiles::env::shell_unset_prefixes_snippet()
    ))
}

/// A validated launch request (everything after the pre-tmux checks).
#[derive(Debug, Clone)]
pub struct ValidatedLaunch {
    /// Harness name (wire enum; for the `@kb_harness` option).
    pub harness: String,
    /// The caller's argv, if any: `None` from kb-server by design (the
    /// runner builds argv from the harness profile). Empty means "use
    /// the plan argv" — the plan governs unless verbatim mode is set.
    /// `Some` entries are validated (absolute `argv[0]`, harness-named,
    /// forbidden scan).
    pub argv: Vec<String>,
    /// Resume session id, if any.
    pub resume_sid: Option<String>,
    /// Source session id of a cross-harness handoff (validated plain
    /// token; `claude`/`omp` only; exclusive with `resume_sid`).
    pub handoff_from: Option<String>,
    /// The harness's renderer. `None` is classic; `Some(Fullscreen)` is for
    /// claude and omp, and for claude never with `handoff_from` (validated).
    /// `classic` is normalised to `None`, so a classic launch is
    /// indistinguishable from an old one.
    pub renderer: Option<Renderer>,
    /// The look the terminal starts with; `None` is the configured one, told
    /// to nobody.
    pub look: Option<Look>,
    /// Leave the program on its own theme.
    pub own_theme: bool,
    /// Working directory.
    pub cwd: std::path::PathBuf,
    /// Grid columns.
    pub cols: u16,
    /// Grid rows.
    pub rows: u16,
    /// Extra environment for the pane, merged on top of the profile
    /// env (see `merge_caller_env`).
    pub env: BTreeMap<String, String>,
    /// Exit keys used by the kill RPC. `None` means "no opinion": the
    /// harness profile's exit steps win. `Some` always wins, even when
    /// it equals the default the wire protocol folds `None` into.
    pub exit_keys: Option<Vec<String>>,
    /// The operator's standing rules for the session (validated: claude or
    /// omp, never blank).
    pub rules: Option<String>,
    /// The model a fresh session starts on (validated).
    pub model: Option<String>,
}

impl ValidatedLaunch {
    /// Whether the program is started on a theme that follows the look. A
    /// launch without a look is as it was before there was one.
    fn auto_theme(&self) -> bool {
        self.look.is_some() && !self.own_theme
    }

    /// A terminal that comes back under its id comes back as it was: a
    /// request without a look takes what the old launch record (`record`)
    /// says.
    fn keep_look(&mut self, record: Option<&[u8]>) {
        if self.look.is_some() {
            return;
        }
        let record = record
            .and_then(|b| serde_json::from_slice::<crate::runner::records::LaunchRecord>(b).ok());
        if let Some(record) = record {
            self.look = record.look.as_deref().and_then(Look::parse);
            self.own_theme = record.own_theme;
        }
    }
}

/// The outcome of a successful launch.
#[derive(Debug, Clone)]
pub struct LaunchOutcome {
    /// The session id.
    pub id: String,
    /// The harness pid (`#{pane_pid}`).
    pub pane_pid: u32,
    /// Grid columns.
    pub cols: u16,
    /// Grid rows.
    pub rows: u16,
}

/// Validate a launch request. Every failure is `bad-request` and happens
/// before any tmux or process call (the unit test's fake proves it).
pub fn validate_launch(req: &Request, cfg: &RunnerConfig) -> Result<ValidatedLaunch, RunnerError> {
    let Request::Launch {
        harness,
        argv,
        resume_sid,
        handoff_from,
        renderer,
        id,
        cwd,
        cols,
        rows,
        env,
        exit_keys,
        rules,
        model,
        look,
        own_theme,
    } = req
    else {
        return Err(RunnerError::BadRequest("not a launch request".to_string()));
    };
    // kb-server sends `argv: None` by design (the runner builds argv
    // from the harness profile). `None` (and an empty `Some`) therefore
    // validates as "use the plan argv"; only a non-empty `Some` is
    // validated as verbatim caller argv. Production always uses the
    // plan argv, so a wire caller cannot run an alternate program.
    let argv: Vec<String> = argv.clone().unwrap_or_default();
    if !argv.is_empty() {
        if !argv[0].starts_with('/') {
            return Err(RunnerError::BadRequest(
                "argv[0] must be an absolute path".to_string(),
            ));
        }
        if let Some(bad) = argv
            .iter()
            .find(|a| profiles::table::FORBIDDEN_ARGV.contains(&a.as_str()))
        {
            return Err(RunnerError::BadRequest(format!(
                "argv element `{bad}` is forbidden"
            )));
        }
        let names_harness = std::path::Path::new(&argv[0])
            .file_name()
            .is_some_and(|f| f.to_str() == Some(harness.as_str()));
        if !names_harness && !cfg.allow_verbatim_probe {
            return Err(RunnerError::BadRequest(format!(
                "argv[0] must name the harness binary ({})",
                harness.as_str()
            )));
        }
        let total: usize = argv.iter().map(String::len).sum();
        if total > 32 * 1024 {
            return Err(RunnerError::BadRequest("argv exceeds 32 KiB".to_string()));
        }
        for arg in &argv {
            if arg.contains('\0') {
                return Err(RunnerError::BadRequest(
                    "argv contains a NUL byte".to_string(),
                ));
            }
        }
    }
    // `resume_sid` is written verbatim into `@kb_resume_sid` and echoed in
    // list; bound it (~256 B) so it can never grow past the line cap.
    if let Some(sid) = resume_sid {
        if sid.len() > MAX_RESUME_SID_LEN {
            return Err(RunnerError::BadRequest(format!(
                "resume_sid exceeds {MAX_RESUME_SID_LEN} bytes"
            )));
        }
        if sid.contains('\0') {
            return Err(RunnerError::BadRequest(
                "resume_sid contains a NUL byte".to_string(),
            ));
        }
    }
    // A caller-chosen id (BPH-S1) is for RESUMING a paused or ended terminal
    // under the id it had: it must be a valid id and rides only with a
    // resume sid. Whether it is free is decided under the per-id lock.
    if let Some(id) = id {
        if !valid_id(id) {
            return Err(RunnerError::InvalidId);
        }
        if resume_sid.is_none() {
            return Err(RunnerError::BadRequest(
                "a launch id is only accepted with a resume_sid".to_string(),
            ));
        }
    }
    // `handoff_from` becomes a fixed-position argv token of `kb sessions
    // handoff`: plain token only, handoff targets only, never combined
    // with a resume, and the runner always builds the argv itself.
    if let Some(sid) = handoff_from {
        if !profiles::is_plain_token(sid) {
            return Err(RunnerError::BadRequest(
                "handoff_from must be a plain token (at most 128 bytes)".to_string(),
            ));
        }
        if !matches!(harness, Harness::Claude | Harness::Omp) {
            return Err(RunnerError::BadRequest(
                "handoff_from requires harness claude or omp".to_string(),
            ));
        }
        if resume_sid.is_some() {
            return Err(RunnerError::BadRequest(
                "handoff_from and resume_sid are mutually exclusive".to_string(),
            ));
        }
        if !argv.is_empty() {
            return Err(RunnerError::BadRequest(
                "handoff_from does not take a caller argv".to_string(),
            ));
        }
    }
    // The renderer is a closed enum (the wire type refuses anything else at
    // parse time); `fullscreen` is for Claude and omp, and a handoff into
    // Claude stays classic.
    // `classic` normalises to `None` so `@kb_renderer` is never written for
    // it and the listing is identical to a launch from an older caller.
    let renderer = match renderer {
        None | Some(Renderer::Classic) => None,
        Some(Renderer::Fullscreen) => {
            if !Renderer::fullscreen_fits(*harness, false) {
                return Err(RunnerError::BadRequest(
                    "renderer fullscreen requires harness claude or omp".to_string(),
                ));
            }
            if !Renderer::fullscreen_fits(*harness, handoff_from.is_some()) {
                return Err(RunnerError::BadRequest(
                    "renderer fullscreen excludes a handoff into claude".to_string(),
                ));
            }
            Some(Renderer::Fullscreen)
        }
    };
    let rules = rules.clone().filter(|text| !text.trim().is_empty());
    if let Some(text) = &rules {
        if !profiles::takes_rules(harness.as_str()) || !argv.is_empty() {
            return Err(RunnerError::BadRequest(
                "rules require harness claude or omp and no caller argv".to_string(),
            ));
        }
        if text.len() > MAX_RULES_BYTES || text.contains('\0') {
            return Err(RunnerError::BadRequest(format!(
                "rules must be at most {MAX_RULES_BYTES} bytes without a NUL byte"
            )));
        }
    }
    if let Some(name) = model {
        if !is_model_name(name) || !profiles::takes_model(harness.as_str()) {
            return Err(RunnerError::BadRequest(
                "model must be a model's name, for claude, codex, grok or omp".to_string(),
            ));
        }
        if resume_sid.is_some() || handoff_from.is_some() || !argv.is_empty() {
            return Err(RunnerError::BadRequest(
                "a model is only accepted for a fresh session".to_string(),
            ));
        }
    }
    let cwd_path = std::path::Path::new(cwd);
    if !cwd_path.is_absolute() {
        return Err(RunnerError::BadRequest("cwd must be absolute".to_string()));
    }
    if !cwd_path.is_dir() {
        return Err(RunnerError::BadRequest(
            "cwd is not an existing directory".to_string(),
        ));
    }
    let cols = cols.unwrap_or(cfg.default_cols);
    let rows = rows.unwrap_or(cfg.default_rows);
    if !(20..=500).contains(&cols) {
        return Err(RunnerError::BadRequest("cols must be 20..=500".to_string()));
    }
    if !(5..=200).contains(&rows) {
        return Err(RunnerError::BadRequest("rows must be 5..=200".to_string()));
    }
    let env = env.clone().unwrap_or_default();
    if env.len() > 64 {
        return Err(RunnerError::BadRequest(
            "at most 64 env entries".to_string(),
        ));
    }
    for (k, v) in &env {
        if !valid_env_key(k) {
            return Err(RunnerError::BadRequest(format!("bad env key `{k}`")));
        }
        if v.contains('\0') {
            return Err(RunnerError::BadRequest(
                "env value contains a NUL byte".to_string(),
            ));
        }
        if v.len() > 8 * 1024 {
            return Err(RunnerError::BadRequest(
                "env value exceeds 8 KiB".to_string(),
            ));
        }
    }
    // `None` is kept as `None` (the profile exit steps win); only
    // caller-supplied keys are validated and stored, so explicit keys
    // that happen to equal the wire default still win downstream.
    let exit_keys = exit_keys.clone();
    if let Some(keys) = &exit_keys {
        if keys.len() > 8 {
            return Err(RunnerError::BadRequest("at most 8 exit keys".to_string()));
        }
        for key in keys {
            if !valid_exit_key(key) {
                return Err(RunnerError::BadRequest(format!("bad exit key `{key}`")));
            }
        }
    }
    Ok(ValidatedLaunch {
        harness: harness.as_str().to_string(),
        argv: argv.clone(),
        resume_sid: resume_sid.clone(),
        handoff_from: handoff_from.clone(),
        renderer,
        cwd: cwd_path.to_path_buf(),
        cols,
        rows,
        env,
        exit_keys,
        rules,
        model: model.clone(),
        look: *look,
        own_theme: *own_theme,
    })
}

fn valid_env_key(k: &str) -> bool {
    let mut chars = k.chars();
    match chars.next() {
        Some(c) if c.is_ascii_uppercase() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn valid_exit_key(k: &str) -> bool {
    (1..=16).contains(&k.len()) && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Launch one session (the full start order). Generic over the tmux driver
/// and the supervisor; the production [`Runner`] calls this with the real
/// driver, and the unit tests with the fakes.
pub async fn launch_session<S: Supervisor>(
    runner: &Runner<S>,
    spec: ValidatedLaunch,
) -> Result<LaunchOutcome, RunnerError> {
    launch_session_as(runner, spec, None).await
}

/// What a reused id's directory held before the launch, so a failed resume
/// can put the records back (the terminal stays an honest ended row).
struct PriorRecords {
    launch: Option<Vec<u8>>,
    exit: Option<Vec<u8>>,
}

impl PriorRecords {
    /// Whether the terminal was paused (and is again, once its records are
    /// back).
    fn was_paused(&self) -> bool {
        self.exit
            .as_deref()
            .and_then(crate::runner::records::parse_exit)
            .is_some_and(|rec| rec.info.reason.is_pause())
    }
}

/// [`launch_session`] with an optional caller-chosen id (BPH-S1). `Some(id)`
/// resumes a paused or ended terminal under the id it had. It is accepted
/// only when NO holder with that id answers: a live or silent holder is
/// refused (`busy`) without being touched, and a leftover socket of a dead
/// one is cleared. The old launch and exit records are removed (the terminal
/// is live again) and restored if the launch fails. `None` mints a fresh id.
pub async fn launch_session_as<S: Supervisor>(
    runner: &Runner<S>,
    mut spec: ValidatedLaunch,
    reuse: Option<String>,
) -> Result<LaunchOutcome, RunnerError> {
    let sessions_dir = runner.sessions_dir();
    let id = match &reuse {
        None => generate_id(&sessions_dir)?,
        Some(id) => {
            if !valid_id(id) {
                return Err(RunnerError::InvalidId);
            }
            if spec.resume_sid.is_none() {
                return Err(RunnerError::BadRequest(
                    "a launch id is only accepted with a resume_sid".to_string(),
                ));
            }
            id.clone()
        }
    };
    // The per-id lock: launch and kill of one id never interleave.
    let _lock = runner.id_lock(&id).await;
    let lock = _lock.lock().await;
    let prior = if reuse.is_some() {
        Some(claim_reused_id(runner, &id).await?)
    } else {
        None
    };
    if let Some(prior) = &prior {
        spec.keep_look(prior.launch.as_deref());
    }
    match launch_locked(runner, &id, &spec).await {
        Ok(outcome) => {
            drop(lock);
            Ok(outcome)
        }
        Err(e) => {
            drop(lock);
            // Best-effort teardown: read the pane/server pids BEFORE
            // stopping (the server must still answer), then stop the
            // units, drop the anchor, remove `s/<id>*`. An empty StopCtx
            // would leave a stubborn pane alive (its SIGTERMs would go
            // to nobody); the pids let direct mode SIGKILL it.
            runner.take_anchor(&id).await;
            let ctx = teardown_stop_ctx(runner, &id).await;
            let _ = runner.supervisor.stop(&id, ctx).await;
            runner.browsers.end(&id).await;
            if prior.as_ref().is_some_and(PriorRecords::was_paused) {
                remove_session_files_but_uploads(runner, &id).await;
            } else {
                remove_session_files(runner, &id).await;
            }
            if let Some(prior) = prior {
                restore_prior_records(runner, &id, prior);
            }
            Err(e)
        }
    }
}

/// Make a reused id free (the id lock is held): refuse when a holder answers
/// or may be alive, clear a dead holder's leftover socket and failed unit,
/// and take the old records out of the way, remembering them.
async fn claim_reused_id<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
) -> Result<PriorRecords, RunnerError> {
    let sock = runner.holder_socket(id);
    if std::fs::symlink_metadata(&sock).is_ok() {
        let probe = runner
            .tmux
            .run(
                &sock,
                &["list-sessions"],
                Some(crate::runner::kill::PROBE_TIMEOUT),
            )
            .await;
        match probe {
            Ok(o) if o.ok => {
                return Err(RunnerError::Busy(format!(
                    "a holder with id {id} is alive; nothing was changed"
                )));
            }
            Ok(o) if crate::runner::kill::is_no_server_answer(&o.stderr) => {
                // A dead holder's leftover inode: clear it.
                let _ = std::fs::remove_file(&sock);
            }
            // No answer in time or an unknown error: it may be alive.
            _ => {
                return Err(RunnerError::Busy(format!(
                    "the holder with id {id} does not answer; nothing was changed"
                )));
            }
        }
    }
    // A failed unit of the same name must not block the start.
    runner.supervisor.forget(id).await;
    let dir = runner.sessions_dir().join(id);
    let prior = PriorRecords {
        launch: std::fs::read(dir.join(crate::runner::records::LAUNCH_FILE)).ok(),
        exit: std::fs::read(dir.join(crate::runner::records::EXIT_FILE)).ok(),
    };
    let _ = std::fs::remove_file(dir.join(crate::runner::records::EXIT_FILE));
    Ok(prior)
}

/// Put a reused id's old records back after a failed launch.
fn restore_prior_records<S: Supervisor>(runner: &Runner<S>, id: &str, prior: PriorRecords) {
    use std::os::unix::fs::PermissionsExt;
    let dir = runner.sessions_dir().join(id);
    if prior.launch.is_none() && prior.exit.is_none() {
        return;
    }
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    for (name, bytes) in [
        (crate::runner::records::LAUNCH_FILE, prior.launch),
        (crate::runner::records::EXIT_FILE, prior.exit),
    ] {
        if let Some(bytes) = bytes {
            let _ = std::fs::write(dir.join(name), bytes);
        }
    }
}

/// The supervisor stop context for a teardown: the pane and server pids
/// read best-effort from the holder (each `None` when the server no
/// longer answers).
pub async fn teardown_stop_ctx<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
) -> crate::runner::supervisor::StopCtx {
    let (pane_pid, server_pid) = crate::runner::discovery::pane_and_server_pids(runner, id).await;
    crate::runner::supervisor::StopCtx {
        pane_pid,
        server_pid,
    }
}

async fn launch_locked<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    spec: &ValidatedLaunch,
) -> Result<LaunchOutcome, RunnerError> {
    let sock = runner.holder_socket(id);
    // Step 2: start the holder; poll until the server answers (5 s).
    start_holder_and_wait(runner, id).await?;
    // Step 3: build the launch plan (per-harness profiles) and create
    // the session (the pane command is the gate).
    // The desk is looked up anew each time: a terminal that comes back after a
    // new login gets the display of that one.
    let desk = desktop::for_launch(&runner.cfg).await;
    let door = runner.browsers.register(id, &spec.cwd).await;
    let plan = build_launch_plan(runner, id, spec, desk, door.as_deref())?;
    let plan_env: BTreeMap<String, String> = plan.env.iter().cloned().collect();
    let script = build_gate_script(&plan.unset_after_login)
        .map_err(|bad| RunnerError::Internal(format!("bad env name in unset prelude: {bad}")))?;
    // The plan argv governs the launch: `validate_launch` rejects any
    // caller argv[0] that does not name the harness binary unless
    // `allow_verbatim_probe` is set (test harness only), in which case
    // an integration fixture runs verbatim (still under the profile env
    // and exit keys). `spec.argv` empty (kb-server sends `argv: None`,
    // "use the plan") always yields the plan argv, even in verbatim
    // mode. Caller extras are otherwise discarded, so no wire-supplied
    // argv can smuggle `--kb-off` or a bare continue past the profile.
    let launch_argv = if spec.argv.is_empty()
        || is_profile_binary(&spec.argv, &plan.argv)
        || !runner.cfg.allow_verbatim_probe
    {
        plan.argv.clone()
    } else {
        spec.argv.clone()
    };
    let args = gate_argv(
        &runner.cfg.tmux_bin,
        &sock,
        id,
        &spec.cwd,
        spec.cols,
        spec.rows,
        &plan_env,
        &launch_argv,
        &script,
    );
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = runner.tmux.run(&sock, &arg_refs, None).await?;
    if !out.ok {
        return Err(RunnerError::TmuxFailed(format!(
            "new-session failed: {}",
            out.stderr.trim()
        )));
    }
    // Step 4: user options (never env, argv or secret-bearing text).
    let started = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let exit_keys = effective_exit_keys(spec, &plan);
    set_user_options(
        runner,
        &sock,
        id,
        spec,
        &exit_keys,
        recorded_exit_steps(spec, &plan),
        started,
    )
    .await?;
    // The launch record (BPH-S1): what this terminal was, kept on tmpfs so a
    // dead terminal can still say so. Best effort: a launch never fails on it.
    write_launch_record(runner, id, spec, started);
    // Steps 5 to 7: the anchor, the tap, then the harness goes.
    attach_and_release(runner, id, (spec.cols, spec.rows), spec.look).await?;
    // Step 8: pane_pid (stable since creation; read again as specified).
    let pane_pid = read_pane_pid(runner, &sock).await?;
    Ok(LaunchOutcome {
        id: id.to_string(),
        pane_pid,
        cols: spec.cols,
        rows: spec.rows,
    })
}

/// Start the holder of `id`, make its folder and wait until its server answers.
pub(crate) async fn start_holder_and_wait<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
) -> Result<(), RunnerError> {
    let sock = runner.holder_socket(id);
    runner.supervisor.start_holder(id).await?;
    create_session_dir(runner, id).await?;
    let ready = poll_until(
        Duration::from_secs(5),
        Duration::from_millis(50),
        || async {
            let out = runner
                .tmux
                .run(&sock, &["show-options", "-gv", "@kb_conf_version"], None)
                .await;
            matches!(out, Ok(o) if o.ok)
        },
    )
    .await;
    if !ready {
        return Err(RunnerError::TmuxFailed(format!(
            "holder for {id} did not answer"
        )));
    }
    Ok(())
}

/// Attach the anchor and the tap to the pane of `id`, then open its gate.
pub(crate) async fn attach_and_release<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    size: (u16, u16),
    look: Option<Look>,
) -> Result<(), RunnerError> {
    let sock = runner.holder_socket(id);
    // The pane already exists (the gate holds the harness); name its pid
    // in the tap-timeout error so diagnostics can confirm the teardown.
    let pane_pid_early: u32 = read_pane_pid(runner, &sock).await.unwrap_or_default();
    // Step 5: anchor FIRST (it is the first client in tmux's list, and
    // tmux answers a pane's OSC 10/11 from the first attached client's
    // recorded colours — a later control-mode tap client carries a
    // zeroed bg that would otherwise shadow the anchor's responder
    // answers with black). The anchor must be visible (and have
    // answered tmux's startup queries) in list-clients before release.
    spawn_anchor_and_wait(runner, id, size.0, size.1, look).await?;
    // With a look the pane gets its own colour report as well, before the tap
    // attaches and before the program can ask.
    if let Some(look) = look {
        let colours = runner.cfg.responder_for(Some(look));
        crate::runner::look::report_colours(runner, id, &colours).await;
    }
    // Step 6: tap stage. The tap still attaches before the harness is
    // released (step 7), so it observes output from the first byte
    // exactly as before; only the client order changes.
    if runner.cfg.require_tap {
        runner.supervisor.start_tap(id).await?;
        let ready = wait_for_control_client(
            runner,
            &sock,
            Duration::from_secs(runner.cfg.tap_ready_secs),
        )
        .await;
        if !ready {
            return Err(RunnerError::TapTimeout(format!(
                "tap did not attach for {id} (pane_pid {pane_pid_early})"
            )));
        }
    }
    // Step 7: release the harness.
    let out = runner
        .tmux
        .run(&sock, &["wait-for", "-S", "kbterm-go"], None)
        .await?;
    if !out.ok {
        return Err(RunnerError::TmuxFailed(format!(
            "wait-for -S failed: {}",
            out.stderr.trim()
        )));
    }
    Ok(())
}

/// Write `s/<id>/launch.json` (`kb-term-launch/1`), best effort.
fn write_launch_record<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    spec: &ValidatedLaunch,
    started: u64,
) {
    let rec = crate::runner::records::LaunchRecord {
        schema: crate::runner::records::LAUNCH_SCHEMA.to_string(),
        harness: spec.harness.clone(),
        cwd: spec.cwd.to_string_lossy().into_owned(),
        started_unix: i64::try_from(started).unwrap_or(0),
        resume_sid: spec.resume_sid.clone(),
        renderer: spec.renderer.map(|r| r.as_str().to_string()),
        look: spec.look.map(|l| l.as_str().to_string()),
        own_theme: spec.own_theme,
    };
    if let Err(e) = crate::runner::records::write_launch(&runner.sessions_dir().join(id), &rec) {
        tracing::warn!(id, error = %e, "could not write the launch record");
    }
}

/// Read `#{pane_pid}` once.
pub(crate) async fn read_pane_pid<S: Supervisor>(
    runner: &Runner<S>,
    sock: &Path,
) -> Result<u32, RunnerError> {
    let out = runner
        .tmux
        .run(
            sock,
            &["display-message", "-p", "-t", "kb", "#{pane_pid}"],
            None,
        )
        .await?;
    if !out.ok {
        return Err(RunnerError::TmuxFailed(format!(
            "display-message pane_pid failed: {}",
            out.stderr.trim()
        )));
    }
    out.stdout
        .trim()
        .parse()
        .map_err(|_| RunnerError::TmuxFailed(format!("bad pane_pid `{}`", out.stdout.trim())))
}

async fn create_session_dir<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
) -> Result<(), RunnerError> {
    let dir = runner.sessions_dir().join(id);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| RunnerError::Internal(format!("create {}: {e}", dir.display())))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| RunnerError::Internal(format!("chmod {}: {e}", dir.display())))?;
    Ok(())
}

/// The `@kb_*` user options a launch records, in write order. Pure so the
/// optional ones (`@kb_resume_sid`, `@kb_handoff_from`, `@kb_renderer`) are
/// pinned without a tmux server.
fn user_option_pairs(
    spec: &ValidatedLaunch,
    exit_keys: &[String],
    exit_steps: Option<&'static [profiles::ExitStep]>,
    started: u64,
) -> Result<Vec<(&'static str, String)>, RunnerError> {
    let mut opts: Vec<(&'static str, String)> = vec![
        ("@kb_harness", spec.harness.clone()),
        ("@kb_cwd", spec.cwd.to_string_lossy().into_owned()),
        ("@kb_started", started.to_string()),
        (
            "@kb_exit_keys",
            serde_json::to_string(exit_keys).map_err(|e| RunnerError::Internal(e.to_string()))?,
        ),
    ];
    // Profile steps (with their waits) are recorded only when the caller
    // gave no exit keys; the kill path prefers `@kb_exit_steps`, so
    // recording them next to explicit keys would override the caller.
    if let Some(steps) = exit_steps {
        opts.push((
            "@kb_exit_steps",
            serde_json::to_string(&profiles::OwnedExitStep::from_slice(steps))
                .map_err(|e| RunnerError::Internal(e.to_string()))?,
        ));
    }
    if let Some(sid) = &spec.resume_sid {
        opts.push(("@kb_resume_sid", sid.clone()));
    }
    if let Some(sid) = &spec.handoff_from {
        opts.push(("@kb_handoff_from", sid.clone()));
    }
    // Written only for fullscreen (absent = classic), so a classic terminal
    // is byte-identical to one launched before the option existed. A reload,
    // another tab and the hub learn it from the listing.
    if let Some(renderer) = spec.renderer {
        opts.push(("@kb_renderer", renderer.as_str().to_string()));
    }
    // Absent for a launch without a look, for the same reason.
    if let Some(look) = spec.look {
        opts.push((LOOK_OPTION, look.as_str().to_string()));
        if spec.auto_theme() && profiles::follows_look(&spec.harness, spec.handoff_from.is_some()) {
            opts.push((FOLLOWS_OPTION, "1".to_string()));
        }
    }
    Ok(opts)
}

async fn set_user_options<S: Supervisor>(
    runner: &Runner<S>,
    sock: &Path,
    id: &str,
    spec: &ValidatedLaunch,
    exit_keys: &[String],
    exit_steps: Option<&'static [profiles::ExitStep]>,
    started: u64,
) -> Result<(), RunnerError> {
    let opts = user_option_pairs(spec, exit_keys, exit_steps, started)?;
    // (step 6 writes `@kb_anchor_pid`; until then it reads as absent and
    // adoption treats that as "recreate".)
    // tmux 3.7c's `set-option` has no `--` terminator: `key -- value`
    // is parsed as option=`key`, value=`--`, extra arg → "too many
    // arguments". Set the value directly after the option name.
    for (key, value) in opts {
        let value = as_argument(value);
        let out = runner
            .tmux
            .run(sock, &["set-option", "-g", key, &value], None)
            .await?;
        if !out.ok {
            return Err(RunnerError::TmuxFailed(format!(
                "set-option {key} failed: {}",
                out.stderr.trim()
            )));
        }
    }
    let _ = id;
    Ok(())
}
/// Build the launch profile for one launch from the runner's own env
/// (held implicitly: `profiles::plan` filters it through the allowlist),
/// add the variables of the desk, if there is one, and
/// then merge the validated caller env on top (`merge_caller_env`). The
/// plan env stays authoritative: the profile env and the kb-term
/// identity pair are never overridden by caller entries.
fn build_launch_plan<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    spec: &ValidatedLaunch,
    desk: Option<desktop::Desk>,
    door: Option<&str>,
) -> Result<profiles::LaunchPlan, RunnerError> {
    let base_env: Vec<(String, String)> = std::env::vars().collect();
    let run_dir = runner.sessions_dir().join(id);
    let cwd = spec.cwd.to_string_lossy().into_owned();
    let mut plan = profiles::plan(&PlanRequest {
        harness: &spec.harness,
        term_id: id,
        resume_sid: spec.resume_sid.as_deref(),
        handoff_from: spec.handoff_from.as_deref(),
        renderer: spec.renderer,
        auto_theme: spec.auto_theme(),
        cwd: &cwd,
        job_ulid: None,
        run_dir: &run_dir,
        base_env: &base_env,
        extra_passthrough: &[],
        rules: spec.rules.as_deref(),
        model: spec.model.as_deref(),
    })
    .map_err(|e| match e {
        profiles::PlanError::Io(msg) => RunnerError::Internal(format!("launch profile: {msg}")),
        other => RunnerError::BadRequest(format!("launch profile: {other}")),
    })?;
    desktop::add_to(&mut plan, desk);
    crate::runner::browser::add_to(&mut plan, door)
        .map_err(|e| RunnerError::Internal(format!("launch profile: {e}")))?;
    let mut plan = merge_caller_env(plan, &spec.env)?;
    desktop::drop_the_rest(&mut plan);
    Ok(plan)
}

/// Merge validated caller env (`Request::Launch.env`) into an
/// already-built plan. The plan env (allowlist + profile env + kb-term
/// identity) is authoritative for the pane: caller entries are added
/// (re-sorted) but never override the identity pair or a profile-owned
/// name (`PI_*`, `CLAUDE_*`), never name a tmux-owned or never-forward
/// name, and never reintroduce a forbidden outer-terminal name — those
/// are `bad-request`, not silently dropped.
fn merge_caller_env(
    mut plan: profiles::LaunchPlan,
    extra: &BTreeMap<String, String>,
) -> Result<profiles::LaunchPlan, RunnerError> {
    for (k, v) in extra {
        if !profiles::env::is_valid_env_identifier(k)
            || profiles::env::is_forbidden_name(k)
            || profiles::env::TMUX_OWNED.contains(&k.as_str())
            || profiles::env::NEVER_FORWARD.contains(&k.as_str())
            || profiles::env::is_profile_owned(k)
        {
            return Err(RunnerError::BadRequest(format!(
                "env key `{k}` may not be forwarded"
            )));
        }
        if let Some(pos) = plan.env.iter().position(|(n, _)| n == k) {
            plan.env[pos].1 = v.clone();
        } else {
            plan.env.push((k.clone(), v.clone()));
        }
    }
    plan.env.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(plan)
}

/// The effective exit keys for a launch: explicit caller keys always
/// win; only `None` (no caller opinion) falls back to the harness
/// profile's exit steps (flattened to the key strings the kill RPC
/// sends). Branching on `Option::is_some` — not on equality with the
/// wire default — means explicit keys that happen to equal the default
/// still win.
fn effective_exit_keys(spec: &ValidatedLaunch, plan: &profiles::LaunchPlan) -> Vec<String> {
    match &spec.exit_keys {
        None => flattened_exit_keys(plan.exit_steps),
        Some(keys) => keys.clone(),
    }
}

/// The structured exit steps to record in `@kb_exit_steps`: the profile
/// steps when the caller gave no exit keys, `None` (option left unset, so
/// the kill path sends the caller's keys) when it did.
fn recorded_exit_steps(
    spec: &ValidatedLaunch,
    plan: &profiles::LaunchPlan,
) -> Option<&'static [profiles::ExitStep]> {
    spec.exit_keys.is_none().then_some(plan.exit_steps)
}

/// Flatten exit steps to the key strings recorded for `@kb_exit_keys`
/// (waits live in `@kb_exit_steps`; the kill path honours them).
fn flattened_exit_keys(steps: &[profiles::ExitStep]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for step in steps {
        match step {
            profiles::ExitStep::Keys(keys) => out.extend(keys.iter().map(|k| k.to_string())),
            profiles::ExitStep::Text(text) => out.push(text.to_string()),
            profiles::ExitStep::WaitMs(_) => {}
        }
    }
    out
}
/// Whether the caller's `argv[0]` names the profile binary (its file
/// name equals the plan's bare binary, e.g. `/usr/bin/omp` -> `omp`).
fn is_profile_binary(caller_argv: &[String], plan_argv: &[String]) -> bool {
    let Some(first) = caller_argv.first() else {
        return false;
    };
    let Some(bin) = plan_argv.first() else {
        return false;
    };
    std::path::Path::new(first)
        .file_name()
        .is_some_and(|f| f.to_str() == Some(bin.as_str()))
}
#[cfg(test)]
mod profile_binary_tests {
    use super::*;

    #[test]
    fn profile_binary_matches_only_the_profile_name() {
        let plan_argv = vec!["omp".to_string()];
        assert!(is_profile_binary(&["/usr/bin/omp".to_string()], &plan_argv));
        assert!(is_profile_binary(
            &["/home/u/.local/bin/omp".to_string()],
            &plan_argv
        ));
        assert!(!is_profile_binary(
            &["/usr/bin/python3".to_string()],
            &plan_argv
        ));
        assert!(!is_profile_binary(
            &["/usr/bin/omp2".to_string()],
            &plan_argv
        ));
        assert!(!is_profile_binary(&[], &plan_argv));
    }
}

/// Poll `f` until it returns true or the deadline passes.
pub async fn poll_until<F, Fut>(deadline: Duration, interval: Duration, mut f: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let start = tokio::time::Instant::now();
    loop {
        if f().await {
            return true;
        }
        if start.elapsed() >= deadline {
            return false;
        }
        tokio::time::sleep(interval).await;
    }
}

/// Does a control-mode client show up in `list-clients`?
pub async fn control_client_present<S: Supervisor>(runner: &Runner<S>, sock: &Path) -> bool {
    // `# {client_control_mode}` is the believed-valid 3.7c format; when
    // tmux does not know a format it expands lines to empty, so fall back
    // to `#{client_flags}` containing `control-mode`.
    let out = runner
        .tmux
        .run(
            sock,
            &["list-clients", "-F", "#{client_control_mode}"],
            None,
        )
        .await;
    if let Ok(out) = out {
        if out.ok {
            let mut saw_empty = false;
            for line in out.stdout.lines() {
                let line = line.trim();
                if line == "1" {
                    return true;
                } else if line.is_empty() {
                    saw_empty = true;
                }
            }
            if !saw_empty {
                return false;
            }
        }
    }
    let out = runner
        .tmux
        .run(sock, &["list-clients", "-F", "#{client_flags}"], None)
        .await;
    matches!(out, Ok(o) if o.ok && o.stdout.lines().any(|l| l.contains("control-mode")))
}

async fn wait_for_control_client<S: Supervisor>(
    runner: &Runner<S>,
    sock: &Path,
    timeout: Duration,
) -> bool {
    poll_until(timeout, Duration::from_millis(50), || async {
        control_client_present(runner, sock).await
    })
    .await
}

/// Spawn the anchor, store it, write `@kb_anchor_pid`, and wait until its
/// pid shows up in `list-clients` (5 s). Shared with runner-start adopt. It
/// answers with the colours of `look`, or with the configured ones.
pub async fn spawn_anchor_and_wait<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    cols: u16,
    rows: u16,
    look: Option<Look>,
) -> Result<(), RunnerError> {
    let sock = runner.holder_socket(id);
    let (cell_w, cell_h) = runner.cfg.cell_px_dims();
    let anchor = Anchor::spawn(
        &runner.cfg.tmux_bin,
        &sock,
        cols,
        rows,
        cell_w,
        cell_h,
        &runner.cfg.responder_for(look),
    )?;
    let pid = anchor.pid();
    runner.store_anchor(id, anchor).await;
    let out = runner
        .tmux
        .run(
            &sock,
            &["set-option", "-g", "@kb_anchor_pid", &pid.to_string()],
            None,
        )
        .await?;
    if !out.ok {
        return Err(RunnerError::TmuxFailed(format!(
            "set-option @kb_anchor_pid failed: {}",
            out.stderr.trim()
        )));
    }
    let appeared = poll_until(
        Duration::from_secs(5),
        Duration::from_millis(50),
        || async {
            let out = runner
                .tmux
                .run(&sock, &["list-clients", "-F", "#{client_pid}"], None)
                .await;
            matches!(out, Ok(o) if o.ok && o.stdout.lines().any(|l| l.trim() == pid.to_string()))
        },
    )
    .await;
    if !appeared {
        return Err(RunnerError::TmuxFailed(format!(
            "anchor {pid} never appeared in list-clients for {id}"
        )));
    }
    // The anchor must have ANSWERED tmux's startup queries before the
    // harness is released (spec 4): wait until the client's termtype
    // is the kb profile (tmux sets it from the XTVERSION reply).
    let answered = poll_until(
        Duration::from_secs(5),
        Duration::from_millis(50),
        || async {
            let out = runner
                .tmux
                .run(
                    &sock,
                    &["list-clients", "-F", "#{client_pid} #{client_termtype}"],
                    None,
                )
                .await;
            matches!(out, Ok(o) if o.ok && o.stdout.lines().any(|l| {
                let mut p = l.split_whitespace();
                p.next() == Some(pid.to_string().as_str())
                    && p.next().unwrap_or("").starts_with("kb-term")
            }))
        },
    )
    .await;
    if !answered {
        return Err(RunnerError::TmuxFailed(format!(
            "anchor {pid} never answered tmux's startup queries for {id}"
        )));
    }
    Ok(())
}

/// Remove `<run-dir>/s/<id>.sock` and `<run-dir>/s/<id>/` (best effort).
pub async fn remove_session_files<S: Supervisor>(runner: &Runner<S>, id: &str) {
    if !valid_id(id) {
        return;
    }
    let _ = tokio::fs::remove_file(runner.holder_socket(id)).await;
    let _ = tokio::fs::remove_dir_all(runner.sessions_dir().join(id)).await;
}

/// [`remove_session_files`] without the uploads: a paused terminal whose
/// resume failed is still paused, and its conversation names those paths.
async fn remove_session_files_but_uploads<S: Supervisor>(runner: &Runner<S>, id: &str) {
    if !valid_id(id) {
        return;
    }
    let _ = tokio::fs::remove_file(runner.holder_socket(id)).await;
    let Ok(entries) = std::fs::read_dir(runner.sessions_dir().join(id)) else {
        return;
    };
    for entry in entries.flatten() {
        // The type of the entry itself: a symlink is unlinked, not followed.
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if !is_dir {
            let _ = std::fs::remove_file(entry.path());
        } else if entry.file_name() != crate::runner::upload::UP_DIR {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// The harness by its wire spelling (for `@kb_harness`).
pub fn harness_name(h: Harness) -> &'static str {
    h.as_str()
}

/// Whether `harness` (string) is in the closed set.
pub fn harness_known(harness: &str) -> bool {
    valid_harness(harness)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::PathBuf;

    #[test]
    fn gate_argv_is_exactly_the_documented_shape() {
        // `KB_TERM_ID` rides in the env map (the plan env); gate_argv
        // never hardcodes it, so the vector carries it exactly once.
        let env: BTreeMap<String, String> = HashMap::from([
            ("FOO".to_string(), "bar".to_string()),
            ("A_B".to_string(), "x y".to_string()),
            ("KB_TERM_ID".to_string(), "abc12345".to_string()),
        ])
        .into_iter()
        .collect();
        let argv = vec![
            "/usr/bin/omp".to_string(),
            "--flag with space".to_string(),
            "semi;colon".to_string(),
            "quo\"te".to_string(),
        ];
        let script =
            "unset FOO; T=$1; S=$2; shift 2; \"$T\" -S \"$S\" wait-for kbterm-go; exec \"$@\"";
        let got = gate_argv(
            "/pinned/tmux",
            Path::new("/run/s/abc12345.sock"),
            "abc12345",
            Path::new("/work/proj"),
            120,
            40,
            &env,
            &argv,
            script,
        );
        assert_eq!(
            got,
            vec![
                "new-session",
                "-d",
                "-s",
                "kb",
                "-x",
                "120",
                "-y",
                "40",
                "-c",
                "/work/proj",
                "-e",
                "A_B=x y",
                "-e",
                "FOO=bar",
                "-e",
                "KB_TERM_ID=abc12345",
                "--",
                "/bin/sh",
                "-c",
                "unset FOO; T=$1; S=$2; shift 2; \"$T\" -S \"$S\" wait-for kbterm-go; exec \"$@\"",
                "kbterm-gate",
                "/pinned/tmux",
                "/run/s/abc12345.sock",
                "/usr/bin/omp",
                "--flag with space",
                "semi;colon",
                "quo\"te",
            ]
        );
    }

    /// The start directory is the one argument tmux expands: every `#` in it
    /// is written as text, and nothing else in the vector is changed.
    #[test]
    fn the_start_directory_reaches_tmux_as_text() {
        let argv = |cwd: &str| {
            gate_argv(
                "/pinned/tmux",
                Path::new("/run/s/abc12345.sock"),
                "abc12345",
                Path::new(cwd),
                120,
                40,
                &BTreeMap::from([("FOO".to_string(), "#{x}".to_string())]),
                &["/usr/bin/omp".to_string(), "a#b".to_string()],
                "exec \"$@\"",
            )
        };
        for (cwd, want) in [
            ("/work/proj", "/work/proj"),
            ("/work/c#", "/work/c#{l:##}"),
            ("/work/#{pane_pid}", "/work/#{l:##}{pane_pid}"),
            ("/work/#(id)", "/work/#{l:##}(id)"),
            ("/work/##[x]", "/work/#{l:##}#{l:##}[x]"),
        ] {
            let got = argv(cwd);
            let at = got.iter().position(|a| a == "-c").unwrap() + 1;
            assert_eq!(got[at], want);
            let mut rest = got;
            rest.remove(at);
            let mut plain = argv("/work/proj");
            plain.remove(at);
            assert_eq!(rest, plain, "{cwd}");
        }
    }

    /// A `;` at the end of an argument would end the tmux command there: a
    /// directory, an environment value and a program argument may all end in
    /// one, and none of them may cut the launch short.
    #[test]
    fn no_launch_argument_ends_the_tmux_command() {
        let env = BTreeMap::from([("FOO".to_string(), "bar;".to_string())]);
        let got = gate_argv(
            "/pinned/tmux",
            Path::new("/run/s/abc12345.sock"),
            "abc12345",
            Path::new("/work/odd;"),
            120,
            40,
            &env,
            &["/usr/bin/omp".to_string(), "last;".to_string()],
            "exec \"$@\"",
        );
        for want in ["/work/odd\\;", "FOO=bar\\;", "last\\;"] {
            assert!(got.iter().any(|a| a == want), "{want}: {got:?}");
        }
    }

    /// The recorded launch directory keeps a `;` at its end.
    #[tokio::test]
    async fn a_directory_that_ends_in_a_semicolon_is_recorded_whole() {
        use crate::runner::discovery::fake_host::{FakeHost, IDS};
        let host = FakeHost::new(&[]);
        let mut spec = validate_launch(&claude_launch(None, None), &cfg()).unwrap();
        spec.cwd = PathBuf::from("/work/odd;");
        let sock = host.runner.holder_socket(IDS[0]);
        set_user_options(&host.runner, &sock, IDS[0], &spec, &[], None, 7)
            .await
            .unwrap();
        let calls = host.calls();
        assert!(
            calls
                .iter()
                .any(|c| c.ends_with("set-option -g @kb_cwd /work/odd\\;")),
            "{calls:?}"
        );
    }

    #[test]
    fn launch_rejects_bad_requests() {
        let cfg = RunnerConfig::test_config(
            PathBuf::from("/tmp/kb-term-test"),
            "/pinned/tmux".to_string(),
            PathBuf::from("/dev/null"),
        );
        let base = || Request::Launch {
            harness: Harness::Omp,
            argv: Some(vec!["/usr/bin/omp".to_string()]),
            resume_sid: None,
            handoff_from: None,
            renderer: None,
            id: None,
            cwd: "/tmp".to_string(),
            cols: Some(120),
            rows: Some(40),
            env: None,
            exit_keys: None,
            rules: None,
            model: None,
            look: None,
            own_theme: false,
        };
        let mut bad = vec![];
        let mut r = base();
        if let Request::Launch { cwd, .. } = &mut r {
            *cwd = "relative".to_string();
        }
        bad.push(r);
        let mut r = base();
        if let Request::Launch { cwd, .. } = &mut r {
            *cwd = "/definitely/not/a/dir/kb-term".to_string();
        }
        bad.push(r);
        let mut r = base();
        if let Request::Launch { argv, .. } = &mut r {
            *argv = Some(vec!["cat".to_string()]);
        }
        bad.push(r);
        let mut r = base();
        if let Request::Launch { cols, .. } = &mut r {
            *cols = Some(3);
        }
        bad.push(r);
        let mut r = base();
        if let Request::Launch { env, .. } = &mut r {
            *env = Some(
                [("lower".to_string(), "x".to_string())]
                    .into_iter()
                    .collect(),
            );
        }
        bad.push(r);
        let mut r = base();
        if let Request::Launch { exit_keys, .. } = &mut r {
            *exit_keys = Some(vec!["C-c;rm".to_string()]);
        }
        bad.push(r);
        let mut r = base();
        if let Request::Launch { argv, .. } = &mut r {
            *argv = Some(vec!["/bin/cat\0x".to_string()]);
        }
        bad.push(r);
        // `validate_launch` is pure (takes neither Tmux nor Supervisor),
        // so it cannot spawn anything by construction; the ordering
        // "validation before any tmux/process call" is pinned at the RPC
        // boundary by `bad_launch_precedes_any_tmux_call` below.
        for req in bad {
            let err = validate_launch(&req, &cfg).unwrap_err();
            assert_eq!(err.code(), "bad-request", "request {req:?}");
        }
    }

    /// `resume_sid` is bounded at 256 B: a 257-B sid is `bad-request`
    /// (not silently truncated and not written to `@kb_resume_sid`),
    /// while exactly 256 B validates.
    #[test]
    fn validate_rejects_overlong_resume_sid() {
        let cfg = cfg();
        let mut req = launch_with(&["/usr/bin/omp"]);
        if let Request::Launch { resume_sid, .. } = &mut req {
            *resume_sid = Some("s".repeat(257));
        }
        let err = validate_launch(&req, &cfg).unwrap_err();
        assert_eq!(err.code(), "bad-request");
        let mut req = launch_with(&["/usr/bin/omp"]);
        if let Request::Launch { resume_sid, .. } = &mut req {
            *resume_sid = Some("s".repeat(256));
        }
        assert!(
            validate_launch(&req, &cfg).is_ok(),
            "exactly 256 B must validate"
        );
    }

    #[test]
    fn rules_are_for_claude_and_omp_and_bounded() {
        let cfg = cfg();
        let with = |to: Harness, text: String| {
            let mut req = launch_with(&[]);
            if let Request::Launch { harness, rules, .. } = &mut req {
                *harness = to;
                *rules = Some(text);
            }
            validate_launch(&req, &cfg)
        };
        let kept = with(Harness::Claude, "Answer in Italian".to_string()).unwrap();
        assert_eq!(kept.rules.as_deref(), Some("Answer in Italian"));
        assert_eq!(
            with(Harness::Omp, " \n ".to_string()).unwrap().rules,
            None,
            "blank rules are no rules"
        );
        for (to, text) in [
            (Harness::Codex, "x".to_string()),
            (Harness::Omp, "x\0y".to_string()),
            (Harness::Omp, "x".repeat(MAX_RULES_BYTES + 1)),
        ] {
            assert_eq!(with(to, text).unwrap_err().code(), "bad-request");
        }
    }

    #[test]
    fn a_model_is_for_a_fresh_session_of_a_harness_that_takes_one() {
        let cfg = cfg();
        let with = |to: Harness, name: &str, sid: Option<&str>| {
            let mut req = launch_with(&[]);
            if let Request::Launch {
                harness,
                model,
                resume_sid,
                ..
            } = &mut req
            {
                *harness = to;
                *model = Some(name.to_string());
                *resume_sid = sid.map(str::to_string);
            }
            validate_launch(&req, &cfg)
        };
        for to in [Harness::Claude, Harness::Codex, Harness::Grok, Harness::Omp] {
            let kept = with(to, "opus", None).unwrap();
            assert_eq!(kept.model.as_deref(), Some("opus"));
        }
        for (to, name, sid) in [
            (Harness::Opencode, "opus", None),
            (Harness::Omp, "--kb-off", None),
            (Harness::Omp, "opus", Some("s-1")),
        ] {
            assert_eq!(with(to, name, sid).unwrap_err().code(), "bad-request");
        }
    }

    fn handoff_req(harness: Harness, sid: &str) -> Request {
        Request::Launch {
            harness,
            argv: None,
            resume_sid: None,
            handoff_from: Some(sid.to_string()),
            renderer: None,
            id: None,
            cwd: "/tmp".to_string(),
            cols: Some(120),
            rows: Some(40),
            env: None,
            exit_keys: None,
            rules: None,
            model: None,
            look: None,
            own_theme: false,
        }
    }

    /// `handoff_from` validates for claude/omp with a plain token and is
    /// carried into the validated spec; every unsafe shape is `bad-request`.
    #[test]
    fn validate_handoff_from_accepts_plain_token_and_rejects_the_rest() {
        let cfg = cfg();
        for harness in [Harness::Claude, Harness::Omp] {
            let spec = validate_launch(&handoff_req(harness, "a1b2.c_d:e-f"), &cfg).unwrap();
            assert_eq!(spec.handoff_from.as_deref(), Some("a1b2.c_d:e-f"));
            assert_eq!(spec.resume_sid, None);
        }
        validate_launch(&handoff_req(Harness::Claude, &"s".repeat(128)), &cfg).unwrap();
        let too_long = "s".repeat(129);
        for bad in ["", "a;b", "-x", "a b", "a/b", "a\0b", too_long.as_str()] {
            let err = validate_launch(&handoff_req(Harness::Claude, bad), &cfg).unwrap_err();
            assert_eq!(err.code(), "bad-request", "sid {bad:?}");
        }
        for harness in [Harness::Codex, Harness::Opencode, Harness::Grok] {
            let err = validate_launch(&handoff_req(harness, "sid-1"), &cfg).unwrap_err();
            assert_eq!(err.code(), "bad-request", "harness {harness:?}");
        }
    }

    /// `handoff_from` is exclusive with `resume_sid`, requires an absolute
    /// cwd, and takes no caller argv.
    #[test]
    fn validate_handoff_from_rejects_resume_relative_cwd_and_argv() {
        let cfg = cfg();
        let mut req = handoff_req(Harness::Omp, "sid-1");
        if let Request::Launch { resume_sid, .. } = &mut req {
            *resume_sid = Some("other".to_string());
        }
        assert_eq!(
            validate_launch(&req, &cfg).unwrap_err().code(),
            "bad-request"
        );
        let mut req = handoff_req(Harness::Omp, "sid-1");
        if let Request::Launch { cwd, .. } = &mut req {
            *cwd = "relative".to_string();
        }
        assert_eq!(
            validate_launch(&req, &cfg).unwrap_err().code(),
            "bad-request"
        );
        let mut req = handoff_req(Harness::Omp, "sid-1");
        if let Request::Launch { argv, .. } = &mut req {
            *argv = Some(vec!["/usr/bin/omp".to_string()]);
        }
        assert_eq!(
            validate_launch(&req, &cfg).unwrap_err().code(),
            "bad-request"
        );
    }

    /// The launch teardown context carries the pane and server pids read
    /// best-effort (a stubborn pane is then SIGKILLable); an empty
    /// StopCtx would send SIGTERMs to nobody and leak it.
    #[tokio::test]
    async fn teardown_stop_ctx_reads_pane_and_server_pids() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake_tmux.sh");
        crate::write_script::write_script(
            &script,
            "#!/bin/sh\n\
             case \"$*\" in\n\
             *'#{pane_pid}'*) printf '4242\\n' ;;\n\
             *'#{pid}'*) printf '5151\\n' ;;\n\
             esac\n\
             exit 0\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let run_dir = dir.path().join("run");
        let cfg = RunnerConfig::test_config(
            run_dir,
            script.to_string_lossy().into_owned(),
            PathBuf::from("/dev/null"),
        );
        let runner = crate::runner::Runner::direct(cfg);
        let ctx = teardown_stop_ctx(&runner, "abcd1234").await;
        assert_eq!(
            ctx.pane_pid,
            Some(4242),
            "teardown ctx must carry the pane pid"
        );
        assert_eq!(
            ctx.server_pid,
            Some(5151),
            "teardown ctx must carry the server pid"
        );
    }

    /// The launch-failure arm hands the supervisor a REAL stop context
    /// (pane + server pids read before the stop). Reverting the call site
    /// to `StopCtx::default()` leaves a stubborn pane unsignalled and
    /// fails this: the recording fake supervisor must see both pids.
    #[tokio::test]
    async fn failed_launch_teardown_passes_pane_and_server_pids_to_stop() {
        use crate::runner::supervisor::fake::FakeSupervisor;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake_tmux.sh");
        crate::write_script::write_script(
            &script,
            "#!/bin/sh\n\
             case \"$*\" in\n\
             *new-session*) echo boom >&2; exit 1 ;;\n\
             *'#{pane_pid}'*) printf '4242\\n' ;;\n\
             *'#{pid}'*) printf '5151\\n' ;;\n\
             esac\n\
             exit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let run_dir = dir.path().join("run");
        std::fs::create_dir_all(run_dir.join("s")).unwrap();
        let cfg = RunnerConfig::test_config(
            run_dir,
            script.to_string_lossy().into_owned(),
            PathBuf::from("/dev/null"),
        );
        let runner = crate::runner::Runner::with_supervisor(cfg, FakeSupervisor::new());
        let req = Request::Launch {
            harness: Harness::Omp,
            argv: None,
            resume_sid: None,
            handoff_from: None,
            renderer: None,
            id: None,
            cwd: dir.path().to_string_lossy().into_owned(),
            cols: None,
            rows: None,
            env: None,
            exit_keys: None,
            rules: None,
            model: None,
            look: None,
            own_theme: false,
        };
        let spec = validate_launch(&req, &runner.cfg).expect("valid launch");
        let err = launch_session(&runner, spec).await;
        assert!(err.is_err(), "new-session fails, so the launch fails");
        let ctxs = runner.supervisor.stop_ctxs.lock().unwrap().clone();
        assert_eq!(ctxs.len(), 1, "teardown stops the holder once: {ctxs:?}");
        assert!(valid_id(&ctxs[0].0), "stop names the session id");
        assert_eq!(
            (ctxs[0].1, ctxs[0].2),
            (Some(4242), Some(5151)),
            "teardown must pass the pane and server pids"
        );
    }

    /// Validation precedes ANY tmux/process interaction: with a tmux
    /// binary that does not exist, a bad launch must still answer
    /// `bad-request` (not `tmux-failed`) and create no holder. If
    /// validation ever ran after the holder spawn, spawning the bogus
    /// binary would fail first and the code would differ.
    #[tokio::test]
    async fn bad_launch_precedes_any_tmux_call() {
        let dir = tempfile::tempdir().unwrap();
        let run_dir = dir.path().join("run");
        std::fs::create_dir_all(run_dir.join("s")).unwrap();
        std::fs::create_dir_all(run_dir.join("runner")).unwrap();
        let cfg = RunnerConfig::test_config(
            run_dir.clone(),
            "/definitely/not/a/tmux/kb-term".to_string(),
            std::path::PathBuf::from("/dev/null"),
        );
        let runner = crate::runner::Runner::direct(cfg);
        let req = Request::Launch {
            harness: Harness::Omp,
            argv: Some(vec!["relative-argv".to_string()]),
            resume_sid: None,
            handoff_from: None,
            renderer: None,
            id: None,
            cwd: "/tmp".to_string(),
            cols: Some(120),
            rows: Some(40),
            env: None,
            exit_keys: None,
            rules: None,
            model: None,
            look: None,
            own_theme: false,
        };
        match crate::runner::rpc::dispatch(&runner, &req).await {
            crate::wire::Response::Err { code, .. } => assert_eq!(code, "bad-request"),
            crate::wire::Response::Ok { .. } => panic!("bad launch must be bad-request"),
        }
        let entries: Vec<_> = std::fs::read_dir(run_dir.join("s"))
            .unwrap()
            .flatten()
            .collect();
        assert!(entries.is_empty(), "no holder may be spawned");
    }

    fn claude_launch(renderer: Option<Renderer>, handoff: Option<&str>) -> Request {
        Request::Launch {
            harness: Harness::Claude,
            argv: None,
            resume_sid: None,
            handoff_from: handoff.map(str::to_string),
            renderer,
            id: None,
            cwd: "/tmp".to_string(),
            cols: None,
            rows: None,
            env: None,
            exit_keys: None,
            rules: None,
            model: None,
            look: None,
            own_theme: false,
        }
    }

    /// FSR2: `@kb_renderer` is written for fullscreen only. A classic or
    /// absent renderer writes no option, so the listing of a classic
    /// terminal is unchanged.
    #[test]
    fn renderer_option_is_recorded_only_for_fullscreen() {
        let cfg = cfg();
        let keys = vec!["C-c".to_string()];
        for renderer in [None, Some(Renderer::Classic)] {
            let spec = validate_launch(&claude_launch(renderer, None), &cfg).unwrap();
            assert_eq!(spec.renderer, None, "classic normalises to None");
            let opts = user_option_pairs(&spec, &keys, None, 7).unwrap();
            assert!(opts.iter().all(|(k, _)| *k != "@kb_renderer"), "{opts:?}");
        }
        let spec = validate_launch(&claude_launch(Some(Renderer::Fullscreen), None), &cfg).unwrap();
        assert_eq!(spec.renderer, Some(Renderer::Fullscreen));
        let opts = user_option_pairs(&spec, &keys, None, 7).unwrap();
        assert!(
            opts.contains(&("@kb_renderer", "fullscreen".to_string())),
            "{opts:?}"
        );
    }

    fn with_look(to: Harness, word: Option<Look>, own: bool, handoff: bool) -> ValidatedLaunch {
        let mut req = claude_launch(None, handoff.then_some("sid-1"));
        if let Request::Launch {
            harness,
            look,
            own_theme,
            ..
        } = &mut req
        {
            (*harness, *look, *own_theme) = (to, word, own);
        }
        validate_launch(&req, &cfg()).unwrap()
    }

    /// The word is recorded only when there is one, and `follows` only for a
    /// program that surely does and was not left on its own theme.
    #[test]
    fn the_look_is_recorded_and_whether_the_program_follows_it() {
        let recorded = |spec: &ValidatedLaunch| -> Vec<(&'static str, String)> {
            let mut opts = user_option_pairs(spec, &[], None, 7).unwrap();
            opts.retain(|(k, _)| k.starts_with("@kb_look"));
            opts
        };
        for (harness, look, own, handoff, follows) in [
            (Harness::Claude, Look::Light, false, false, true),
            (Harness::Claude, Look::Dark, false, false, true),
            (Harness::Claude, Look::Light, true, false, false),
            (Harness::Claude, Look::Light, false, true, false),
            (Harness::Omp, Look::Light, false, true, true),
            (Harness::Codex, Look::Light, false, false, false),
        ] {
            let mut want = vec![(LOOK_OPTION, look.as_str().to_string())];
            if follows {
                want.push((FOLLOWS_OPTION, "1".to_string()));
            }
            let spec = with_look(harness, Some(look), own, handoff);
            assert_eq!(recorded(&spec), want, "{harness:?} {own} {handoff}");
        }
        for own in [false, true] {
            let spec = with_look(Harness::Claude, None, own, false);
            assert!(recorded(&spec).is_empty());
            assert!(!spec.auto_theme());
        }
    }

    /// A terminal that comes back under its id keeps its look and its choice
    /// about the theme, unless the request says a look itself.
    #[test]
    fn a_reused_id_keeps_the_look_of_its_record() {
        let record = |look: &str| {
            format!(
                r#"{{"schema":"kb-term-launch/1","harness":"claude","cwd":"/w","started_unix":1{look}}}"#
            )
        };
        let light = record(r#","look":"light","own_theme":true"#);
        let mut spec = with_look(Harness::Claude, None, false, false);
        spec.keep_look(Some(light.as_bytes()));
        assert_eq!((spec.look, spec.own_theme), (Some(Look::Light), true));

        let mut spec = with_look(Harness::Claude, Some(Look::Dark), false, false);
        spec.keep_look(Some(light.as_bytes()));
        assert_eq!((spec.look, spec.own_theme), (Some(Look::Dark), false));

        for old in [None, Some(record("")), Some("broken".to_string())] {
            let mut spec = with_look(Harness::Claude, None, false, false);
            spec.keep_look(old.as_ref().map(String::as_bytes));
            assert_eq!((spec.look, spec.own_theme), (None, false), "{old:?}");
        }
    }

    /// FSR2: the runner re-validates the renderer: fullscreen is for claude
    /// and omp, and never with a handoff into claude (bad-request, before
    /// any tmux call).
    #[test]
    fn validate_takes_fullscreen_for_claude_and_omp_only() {
        let cfg = cfg();
        let with = |to: Harness, handoff: Option<&str>| {
            let mut req = claude_launch(Some(Renderer::Fullscreen), handoff);
            if let Request::Launch { harness, .. } = &mut req {
                *harness = to;
            }
            validate_launch(&req, &cfg)
        };
        for other in [Harness::Codex, Harness::Opencode, Harness::Grok] {
            assert!(
                matches!(with(other, None), Err(RunnerError::BadRequest(_))),
                "{other:?}"
            );
        }
        // omp keeps the choice, started by itself or by a handoff, and it is
        // recorded for the listing.
        for handoff in [None, Some("sid-1")] {
            let spec = with(Harness::Omp, handoff).unwrap();
            assert_eq!(spec.renderer, Some(Renderer::Fullscreen));
            let opts = user_option_pairs(&spec, &[], None, 7).unwrap();
            assert!(
                opts.contains(&("@kb_renderer", "fullscreen".to_string())),
                "{opts:?}"
            );
        }
        assert!(matches!(
            validate_launch(
                &claude_launch(Some(Renderer::Fullscreen), Some("sid-1")),
                &cfg
            ),
            Err(RunnerError::BadRequest(_))
        ));
        // Classic with a handoff stays valid (it is the absent value).
        assert!(
            validate_launch(&claude_launch(Some(Renderer::Classic), Some("sid-1")), &cfg).is_ok()
        );
    }

    fn cfg() -> RunnerConfig {
        RunnerConfig::test_config(
            PathBuf::from("/tmp/kb-term-test"),
            "/pinned/tmux".to_string(),
            PathBuf::from("/dev/null"),
        )
    }

    fn cfg_probe() -> RunnerConfig {
        let mut c = cfg();
        c.allow_verbatim_probe = true;
        c
    }

    fn launch_with(argv: &[&str]) -> Request {
        Request::Launch {
            harness: Harness::Omp,
            argv: Some(argv.iter().map(ToString::to_string).collect()),
            resume_sid: None,
            handoff_from: None,
            renderer: None,
            id: None,
            cwd: "/tmp".to_string(),
            cols: Some(120),
            rows: Some(40),
            env: None,
            exit_keys: None,
            rules: None,
            model: None,
            look: None,
            own_theme: false,
        }
    }

    /// The profile governs the launch: a caller argv that does not
    /// name the harness binary is `bad-request`, and forbidden argv
    /// elements never pass — even under verbatim mode, so a verbatim
    /// argv cannot smuggle `--kb-off` or `-c` through validation.
    #[test]
    fn validate_rejects_argv_not_naming_the_harness() {
        let err = validate_launch(&launch_with(&["/tmp/copy-of-omp"]), &cfg()).unwrap_err();
        assert_eq!(err.code(), "bad-request");
        let err = validate_launch(&launch_with(&["/usr/bin/omp", "--kb-off"]), &cfg()).unwrap_err();
        assert_eq!(err.code(), "bad-request");
        assert!(
            validate_launch(&launch_with(&["/usr/bin/omp"]), &cfg()).is_ok(),
            "an argv[0] naming the harness binary validates"
        );
    }
    /// kb-server sends `argv: None` by design (the runner builds argv
    /// from the harness profile). `validate_launch` must accept it
    /// (empty ValidatedLaunch argv → plan argv in `launch_locked`), and
    /// the committed `req_launch.json` golden bytes must validate too.
    #[test]
    fn validate_accepts_missing_argv_from_kb_server() {
        let req = Request::Launch {
            harness: Harness::Omp,
            argv: None,
            resume_sid: None,
            handoff_from: None,
            renderer: None,
            id: None,
            cwd: "/tmp".to_string(),
            cols: Some(120),
            rows: Some(40),
            env: None,
            exit_keys: None,
            rules: None,
            model: None,
            look: None,
            own_theme: false,
        };
        let v = validate_launch(&req, &cfg()).unwrap();
        assert!(v.argv.is_empty(), "None argv means use the plan");
        let golden = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/req_launch.json");
        let bytes = std::fs::read(golden).unwrap();
        let mut req: Request = serde_json::from_slice(&bytes).unwrap();
        // The golden's cwd is a synthetic path that does not exist on the
        // test host; point it at a real dir so only the shape is judged.
        if let Request::Launch { cwd, .. } = &mut req {
            *cwd = "/tmp".to_string();
        }
        assert!(
            validate_launch(&req, &cfg()).is_ok(),
            "golden bytes validate"
        );
        // An empty `Some` behaves like `None`.
        let req = Request::Launch {
            harness: Harness::Omp,
            argv: Some(vec![]),
            resume_sid: None,
            handoff_from: None,
            renderer: None,
            id: None,
            cwd: "/tmp".to_string(),
            cols: Some(120),
            rows: Some(40),
            env: None,
            exit_keys: None,
            rules: None,
            model: None,
            look: None,
            own_theme: false,
        };
        let v = validate_launch(&req, &cfg()).unwrap();
        assert!(v.argv.is_empty());
    }

    /// Only `allow_verbatim_probe` (test harness only) lets a fixture
    /// program run verbatim, and the forbidden scan applies there too.
    /// The ambient env never gates it: with the flag off the same
    /// argv is `bad-request` even when the legacy env var is set.
    #[test]
    fn validate_probe_flag_allows_fixtures_but_not_forbidden_argv() {
        std::env::set_var("KB_TERM_TEST_PROBE", "1");
        let err = validate_launch(
            &launch_with(&["/usr/bin/python3", "-I", "/fixtures/probe.py"]),
            &cfg(),
        )
        .unwrap_err();
        assert_eq!(
            err.code(),
            "bad-request",
            "ambient env must not honour verbatim argv"
        );
        std::env::remove_var("KB_TERM_TEST_PROBE");
        let ok = validate_launch(
            &launch_with(&["/usr/bin/python3", "-I", "/fixtures/probe.py"]),
            &cfg_probe(),
        );
        assert!(
            ok.is_ok(),
            "verbatim argv validates under the explicit flag"
        );
        let err = validate_launch(
            &launch_with(&["/usr/bin/python3", "--kb-off"]),
            &cfg_probe(),
        )
        .unwrap_err();
        assert_eq!(err.code(), "bad-request");
        let err = validate_launch(&launch_with(&["/usr/bin/python3", "-c", "x"]), &cfg_probe())
            .unwrap_err();
        assert_eq!(err.code(), "bad-request");
    }

    /// The pane wrapper script emitted by the production helper carries
    /// the server-env defence: `unset` prelude + prefix snippet + gate.
    /// Without the defence the forbidden names would survive server-env
    /// inheritance; with it they are unset before exec.
    #[test]
    fn gate_script_contains_unset_defence() {
        let names = vec![
            "KITTY_WINDOW_ID".to_string(),
            "TERM_PROGRAM".to_string(),
            "GHOSTTY_FOO".to_string(),
        ];
        let script = build_gate_script(&names).unwrap();
        assert!(
            script.contains("unset KITTY_WINDOW_ID"),
            "prelude: {script}"
        );
        assert!(script.contains("GHOSTTY_"), "snippet: {script}");
        assert!(script.contains(GATE_SCRIPT), "gate: {script}");
        assert!(
            !script.contains("-l"),
            "non-login wrapper must not invoke a login shell: {script}"
        );
        // The gate argv itself is the non-login shell, never `-l`.
        let env: BTreeMap<String, String> = BTreeMap::new();
        let got = gate_argv(
            "/pinned/tmux",
            Path::new("/run/s/abc12345.sock"),
            "abc12345",
            Path::new("/tmp"),
            120,
            40,
            &env,
            &["/usr/bin/omp".to_string()],
            &script,
        );
        let sh_pos = got.iter().position(|a| a == "/bin/sh").unwrap();
        assert_eq!(&got[sh_pos + 1], "-c", "gate uses /bin/sh -c");
        assert!(!got.iter().any(|a| a == "-l"), "gate never uses -l");
    }

    /// Run a gate script (with `/bin/true` standing in for tmux so
    /// `wait-for` returns at once) under a dirty, cleared environment and
    /// return what `env` printed.
    fn run_gate_env(script: &str) -> String {
        let out = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(script)
            .arg("kbterm-gate")
            .arg("/bin/true")
            .arg("/nonexistent.sock")
            .arg("/usr/bin/env")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("KITTY_WINDOW_ID", "1")
            .env("TERM_PROGRAM", "x")
            .env("GHOSTTY_FOO", "1")
            .env("KB_TERM_ID", "abcd1234")
            .output()
            .expect("run gate script");
        assert!(out.status.success(), "gate script failed: {out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// EXECUTES the production wrapper: the unset prelude + prefix
    /// snippet strip outer-terminal identity inherited from the server
    /// env and keep everything else, while the bare gate (control arm)
    /// lets all of it through, proving the defence is what removes it.
    #[test]
    fn executed_gate_script_strips_inherited_terminal_identity() {
        let names = ["KITTY_WINDOW_ID=", "TERM_PROGRAM=", "GHOSTTY_FOO="];
        let control = run_gate_env(GATE_SCRIPT);
        for name in names {
            assert!(
                control.contains(name),
                "control run must show {name}: {control}"
            );
        }
        let script = build_gate_script(&profiles::env::unset_after_login(&[])).unwrap();
        let guarded = run_gate_env(&script);
        for name in names {
            assert!(!guarded.contains(name), "defence leaked {name}: {guarded}");
        }
        assert!(
            guarded.contains("KB_TERM_ID=abcd1234"),
            "unrelated env must survive: {guarded}"
        );
    }

    /// Explicit caller exit keys always win — even when they equal the
    /// wire default the protocol folds `None` into. Only `None` falls
    /// back to the harness profile's exit steps.
    #[test]
    fn effective_exit_keys_explicit_default_still_wins() {
        let plan = profiles::plan(&PlanRequest {
            harness: "claude",
            term_id: "abc123",
            resume_sid: None,
            handoff_from: None,
            renderer: None,
            cwd: "/tmp",
            job_ulid: None,
            run_dir: std::path::Path::new("/tmp/kb-term-test"),
            base_env: &[],
            extra_passthrough: &[],
            rules: None,
            model: None,
            auto_theme: false,
        })
        .unwrap();
        let spec = ValidatedLaunch {
            harness: "claude".to_string(),
            argv: vec!["claude".to_string()],
            resume_sid: None,
            handoff_from: None,
            renderer: None,
            cwd: PathBuf::from("/tmp"),
            cols: 120,
            rows: 40,
            env: BTreeMap::new(),
            exit_keys: None,
            rules: None,
            model: None,
            look: None,
            own_theme: false,
        };
        assert_eq!(
            effective_exit_keys(&spec, &plan),
            vec!["/exit".to_string(), "Enter".to_string()],
            "None falls back to the claude profile steps"
        );
        let explicit = ValidatedLaunch {
            exit_keys: Some(DEFAULT_EXIT_KEYS.iter().map(ToString::to_string).collect()),
            ..spec
        };
        assert_eq!(
            effective_exit_keys(&explicit, &plan),
            vec!["C-c".to_string(), "C-c".to_string(), "C-d".to_string()],
            "explicit default-equal keys still win over the profile"
        );
        // The kill path prefers `@kb_exit_steps`, so explicit keys must
        // leave it unrecorded or the profile steps would override them.
        assert!(
            recorded_exit_steps(&explicit, &plan).is_none(),
            "explicit keys: no profile steps recorded"
        );
        assert!(
            recorded_exit_steps(
                &ValidatedLaunch {
                    exit_keys: None,
                    ..explicit
                },
                &plan
            )
            .is_some(),
            "no caller keys: the profile steps are recorded"
        );
    }

    /// The plan env is authoritative: caller env merges on top but can
    /// never override the identity pair, a profile-owned name, or
    /// forward a forbidden, tmux-owned, or identity name.
    #[test]
    fn merge_caller_env_keeps_plan_authoritative() {
        let plan = || {
            profiles::plan(&PlanRequest {
                harness: "claude",
                term_id: "abc123",
                resume_sid: None,
                handoff_from: None,
                renderer: None,
                cwd: "/tmp",
                job_ulid: None,
                run_dir: std::path::Path::new("/tmp/kb-term-test"),
                base_env: &[],
                extra_passthrough: &[],
                rules: None,
                model: None,
                auto_theme: false,
            })
            .unwrap()
        };
        let mut extra = BTreeMap::new();
        extra.insert("FOO".to_string(), "bar".to_string());
        let merged = merge_caller_env(plan(), &extra).unwrap();
        assert!(merged.env.contains(&("FOO".to_string(), "bar".to_string())));
        assert!(merged
            .env
            .contains(&("KB_TERM_ID".to_string(), "abc123".to_string())));
        let mut sorted = merged.env.clone();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(merged.env, sorted, "merged env stays sorted by name");
        for bad_key in [
            "KB_TERM_ID",
            "KITTY_WINDOW_ID",
            "TERM",
            "KB_SESSION_ID",
            "PI_FORCE_IMAGE_PROTOCOL",
            "PI_CONFIG_FILES",
            "PI_IMAGE_PROTOCOL",
            "CLAUDE_CODE_DISABLE_ALTERNATE_SCREEN",
            "CLAUDE_CODE_TMUX_TRUECOLOR",
            "KB_TERM_AUTO_THEME",
        ] {
            let mut extra = BTreeMap::new();
            extra.insert(bad_key.to_string(), "x".to_string());
            assert_eq!(
                merge_caller_env(plan(), &extra).unwrap_err().code(),
                "bad-request",
                "key {bad_key}"
            );
        }
    }

    fn resume_launch(id: Option<&str>, cwd: &str, sid: Option<&str>) -> Request {
        Request::Launch {
            harness: Harness::Claude,
            argv: None,
            resume_sid: sid.map(str::to_string),
            handoff_from: None,
            renderer: None,
            id: id.map(str::to_string),
            cwd: cwd.to_string(),
            cols: None,
            rows: None,
            env: None,
            exit_keys: None,
            rules: None,
            model: None,
            look: None,
            own_theme: false,
        }
    }

    /// Write a fake tmux that answers `list-sessions` with `list_script` and
    /// fails `new-session`.
    fn id_reuse_runner(
        dir: &Path,
        list_script: &str,
    ) -> crate::runner::Runner<crate::runner::supervisor::fake::FakeSupervisor> {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("fake_tmux.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n\
                 case \"$*\" in\n\
                 *list-sessions*) {list_script} ;;\n\
                 *new-session*) echo boom >&2; exit 1 ;;\n\
                 esac\n\
                 exit 0\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let run_dir = dir.join("run");
        std::fs::create_dir_all(run_dir.join("s")).unwrap();
        let cfg = RunnerConfig::test_config(
            run_dir,
            script.to_string_lossy().into_owned(),
            PathBuf::from("/dev/null"),
        );
        crate::runner::Runner::with_supervisor(
            cfg,
            crate::runner::supervisor::fake::FakeSupervisor::new(),
        )
    }

    #[test]
    fn a_launch_id_needs_a_resume_sid_and_a_valid_id() {
        let cfg = cfg();
        for (id, sid) in [
            (Some("abcd1234"), None),
            (Some("../etc"), Some("sid-1")),
            (Some("ABCD1234"), Some("sid-1")),
        ] {
            let err = validate_launch(&resume_launch(id, "/tmp", sid), &cfg).unwrap_err();
            assert!(
                matches!(err.code(), "bad-request" | "invalid-id"),
                "{id:?}/{sid:?}: {}",
                err.code()
            );
        }
        assert!(validate_launch(
            &resume_launch(Some("abcd1234"), "/tmp", Some("sid-1")),
            &cfg
        )
        .is_ok());
        assert!(validate_launch(&resume_launch(None, "/tmp", None), &cfg).is_ok());
    }

    /// A holder that answers is never touched, and the old records stay.
    #[tokio::test]
    async fn a_reused_id_with_a_live_holder_is_busy_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let runner = id_reuse_runner(dir.path(), "exit 0");
        let sdir = runner.sessions_dir();
        std::fs::write(sdir.join("abcd1234.sock"), b"").unwrap();
        std::fs::create_dir_all(sdir.join("abcd1234")).unwrap();
        std::fs::write(sdir.join("abcd1234").join("exit.json"), b"{}").unwrap();
        let req = resume_launch(
            Some("abcd1234"),
            dir.path().to_str().unwrap(),
            Some("sid-1"),
        );
        let spec = validate_launch(&req, &runner.cfg).unwrap();
        let err = launch_session_as(&runner, spec, Some("abcd1234".to_string()))
            .await
            .unwrap_err();
        assert_eq!(err.code(), "busy");
        assert!(sdir.join("abcd1234.sock").exists());
        assert!(sdir.join("abcd1234").join("exit.json").exists());
        assert!(
            runner.supervisor.calls.lock().unwrap().is_empty(),
            "nothing was forgotten or stopped"
        );
    }

    /// A holder that does not answer in time may be alive: refused as busy.
    #[tokio::test]
    async fn a_reused_id_with_an_unknown_answer_is_busy() {
        let dir = tempfile::tempdir().unwrap();
        let runner = id_reuse_runner(dir.path(), "echo 'something odd' >&2; exit 1");
        let sdir = runner.sessions_dir();
        std::fs::write(sdir.join("abcd1234.sock"), b"").unwrap();
        let req = resume_launch(
            Some("abcd1234"),
            dir.path().to_str().unwrap(),
            Some("sid-1"),
        );
        let spec = validate_launch(&req, &runner.cfg).unwrap();
        let err = launch_session_as(&runner, spec, Some("abcd1234".to_string()))
            .await
            .unwrap_err();
        assert_eq!(err.code(), "busy");
        assert!(sdir.join("abcd1234.sock").exists());
    }

    /// A resume that fails leaves a paused terminal paused, with the files
    /// its conversation names; the rest of the failed launch goes. A terminal
    /// that ended by itself keeps no uploads.
    #[tokio::test]
    async fn a_failed_resume_keeps_the_uploads_of_a_paused_terminal_only() {
        use crate::runner::records::{create_exit_exclusive, read_exit, ExitRecord};
        use crate::wire::{EndReason, EndedBy, EndedInfo, ExitState};
        for (reason, kept) in [
            (EndReason::PausedManual, true),
            (EndReason::PausedMemory, true),
            (EndReason::Exited, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let runner = id_reuse_runner(dir.path(), "exit 0");
            let term = runner.sessions_dir().join("abcd1234");
            std::fs::create_dir_all(term.join("up")).unwrap();
            std::fs::write(term.join("up").join("a.txt"), b"synthetic").unwrap();
            std::fs::create_dir_all(term.join("left")).unwrap();
            std::fs::write(term.join("left.txt"), b"synthetic").unwrap();
            let rec = ExitRecord::new(EndedInfo::new(ExitState::Done, reason, EndedBy::Operator));
            assert!(create_exit_exclusive(&term, &rec).unwrap());
            let req = resume_launch(
                Some("abcd1234"),
                dir.path().to_str().unwrap(),
                Some("sid-1"),
            );
            let spec = validate_launch(&req, &runner.cfg).unwrap();
            let res = launch_session_as(&runner, spec, Some("abcd1234".to_string())).await;
            assert!(res.is_err(), "new-session fails");
            assert_eq!(term.join("up").join("a.txt").exists(), kept, "{reason:?}");
            assert!(!term.join("left").exists() && !term.join("left.txt").exists());
            assert_eq!(read_exit(&term), Some(rec), "the record is back");
        }
    }

    /// A dead holder's leftover socket is cleared, the failed unit forgotten;
    /// when the launch itself then fails the old records come back, so the
    /// terminal stays an honest ended row.
    #[tokio::test]
    async fn a_failed_reuse_restores_the_prior_records() {
        let dir = tempfile::tempdir().unwrap();
        let runner = id_reuse_runner(dir.path(), "echo 'no server running on /x' >&2; exit 1");
        let sdir = runner.sessions_dir();
        std::fs::write(sdir.join("abcd1234.sock"), b"").unwrap();
        std::fs::create_dir_all(sdir.join("abcd1234")).unwrap();
        std::fs::write(sdir.join("abcd1234").join("exit.json"), b"EXIT").unwrap();
        std::fs::write(sdir.join("abcd1234").join("launch.json"), b"LAUNCH").unwrap();
        let req = resume_launch(
            Some("abcd1234"),
            dir.path().to_str().unwrap(),
            Some("sid-1"),
        );
        let spec = validate_launch(&req, &runner.cfg).unwrap();
        let err = launch_session_as(&runner, spec, Some("abcd1234".to_string())).await;
        assert!(err.is_err(), "new-session fails");
        assert!(!sdir.join("abcd1234.sock").exists(), "leftover cleared");
        assert!(runner
            .supervisor
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|(m, id)| *m == "forget" && id == "abcd1234"));
        assert_eq!(
            std::fs::read(sdir.join("abcd1234").join("exit.json")).unwrap(),
            b"EXIT"
        );
        assert_eq!(
            std::fs::read(sdir.join("abcd1234").join("launch.json")).unwrap(),
            b"LAUNCH"
        );
    }

    /// What the launch hands to tmux: a terminal that comes back takes the
    /// display of today, not the one it had, and with the switch off none.
    #[tokio::test]
    async fn a_resume_takes_the_desk_of_now_and_the_switch_keeps_it_out() {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
        for (name, body) in [
            (
                "tmux",
                format!(
                    "case \"$*\" in *new-session*) printf '%s\\n' \"$@\" > '{}'; exit 1 ;; esac",
                    at("log")
                ),
            ),
            ("systemctl", format!("cat '{}'", at("block"))),
        ] {
            crate::write_script::write_script(at(name), format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(at(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let run_dir = dir.path().join("run");
        std::fs::create_dir_all(run_dir.join("s")).unwrap();
        let mut cfg = RunnerConfig::test_config(run_dir, at("tmux"), PathBuf::from("/dev/null"));
        cfg.desktop_windows = true;
        cfg.systemctl_bin = PathBuf::from(at("systemctl"));
        let mut runner = crate::runner::Runner::with_supervisor(
            cfg,
            crate::runner::supervisor::fake::FakeSupervisor::new(),
        );
        let req = resume_launch(
            Some("abcd1234"),
            dir.path().to_str().unwrap(),
            Some("sid-1"),
        );
        let mut open = Vec::new();
        for login in ["first", "second"] {
            // Full paths: the test needs no XDG_RUNTIME_DIR.
            let socket = at(login);
            open.push(UnixListener::bind(&socket).unwrap());
            std::fs::write(
                at("block"),
                format!("SECRET=synthetic-secret\nWAYLAND_DISPLAY={socket}\n"),
            )
            .unwrap();
            let spec = validate_launch(&req, &runner.cfg).unwrap();
            let end = launch_session_as(&runner, spec, Some("abcd1234".to_string())).await;
            assert!(end.is_err(), "new-session fails");
            let args = std::fs::read_to_string(at("log")).unwrap();
            let given: Vec<&str> = args
                .lines()
                .filter(|l| l.starts_with("WAYLAND_DISPLAY=") || l.starts_with("XDG_SESSION_TYPE="))
                .collect();
            let want = format!("WAYLAND_DISPLAY={socket}");
            assert_eq!(given, [want.as_str(), "XDG_SESSION_TYPE=wayland"]);
            assert!(!args.contains("synthetic-secret"));
        }
        runner.cfg.desktop_windows = false;
        let spec = validate_launch(&req, &runner.cfg).unwrap();
        let end = launch_session_as(&runner, spec, Some("abcd1234".to_string())).await;
        assert!(end.is_err(), "new-session fails");
        let args = std::fs::read_to_string(at("log")).unwrap();
        assert!(!args.contains("WAYLAND_DISPLAY="), "{args}");
        let dropped = args.lines().any(|l| {
            l.strip_prefix("unset ")
                .and_then(|l| l.split(';').next())
                .is_some_and(|l| l.split(' ').any(|n| n == "WAYLAND_DISPLAY"))
        });
        assert!(dropped, "the wrapper drops it: {args}");
    }
}
