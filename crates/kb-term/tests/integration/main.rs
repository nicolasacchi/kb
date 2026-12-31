//! kb-term integration tests: the runner against the pinned tmux 3.7c.
//!
//! ONE binary (`cargo test -p kb-term --test integration`, the term-int
//! lane's selector); the test fns are `term_int_*`. Run only where
//! `KB_TMUX_BIN` is set; `workspace-test` skips via [`common::require_tmux`].

mod common;
#[path = "../common/write_script.rs"]
mod write_script;

use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use common::{fixture, pid_gone, poll_until, require_tmux, TestRunner};
use kb_term::runner::discovery;
use kb_term::runner::rpc;
use kb_term::runner::{adopt_anchors, check_tmux_version, ensure_layout};
use kb_term::wire::{Request, Response, SearchData};
use write_script::write_script;

/// Boot a runner the way kb-termd does: layout + version + adopt.
async fn boot_runner(tr: &TestRunner) {
    ensure_layout(&tr.runner.cfg).await.unwrap();
    check_tmux_version(&tr.runner.tmux, &tr.runner.cfg.expected_tmux)
        .await
        .unwrap();
    adopt_anchors(&tr.runner).await.unwrap();
}

// 1. The shipped conf loads clean and carries every documented option.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_conf_loads_clean() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    // Load the conf into a throwaway holder (the production `-D -f` form)
    // and read the options back from the live `kb` session.
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("t.sock");
    let conf = common::conf_path();
    run_tmux_file_probe(&tmux_bin, &sock, &conf);
}

// Every assert below fails with the conf absent (window-size reads the
// default `latest`, @kb_conf_version reads empty) or with a conf line
// edited out: window-size manual is proven behaviorally by
// term_int_grid_is_fixed_until_resized, so a query that cannot see it
// (the round-5 `-g -w`, which read back `latest`) is the wrong query,
// not a broken conf.
fn run_tmux_file_probe(tmux_bin: &str, sock: &std::path::Path, conf: &std::path::Path) {
    use std::process::Command;
    // Start the holder (tmux -D) with the shipped conf.
    let mut child = Command::new(tmux_bin)
        .arg("-D")
        .arg("-S")
        .arg(sock)
        .arg("-f")
        .arg(conf)
        .spawn()
        .unwrap();
    // The -D server must answer before source-file/show-options can run.
    let mut up = false;
    for _ in 0..100 {
        let mut cmd = Command::new(tmux_bin);
        cmd.arg("-S").arg(sock).arg("list-sessions");
        match common::run_bounded(&mut cmd, Duration::from_secs(2)) {
            Some(o) if o.status.success() => {
                up = true;
                break;
            }
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    assert!(up, "the -D holder with the shipped conf must answer");
    // `source-file -n` (no-exec) must exit 0 on the shipped conf.
    let mut cmd = Command::new(tmux_bin);
    cmd.arg("-S")
        .arg(sock)
        .arg("source-file")
        .arg("-n")
        .arg(conf);
    let out = common::run_bounded(&mut cmd, Duration::from_secs(10)).unwrap();
    assert!(out.status.success(), "source-file -n must exit 0");
    // Create the session the window/pane queries resolve to.
    let out = Command::new(tmux_bin)
        .arg("-S")
        .arg(sock)
        .arg("new-session")
        .arg("-d")
        .arg("-s")
        .arg("kb")
        .arg("--")
        .arg("/bin/sh")
        .arg("-c")
        .arg("sleep 30")
        .output()
        .unwrap();
    assert!(out.status.success(), "new-session must succeed");
    // Window/pane queries also use `-g`: show-options has no `-t` in
    // 3.7's argument spec, and a bare `-w`/`-p` has no current session
    // to resolve against (commands via `-S` carry no client context),
    // so it errors and prints nothing. `-g` reads the global option —
    // exactly what the conf's `set -g` lines write. Round 5's
    // `-g -w` answered `latest` only because its throwaway server was
    // started with `new-session -f conf` instead of the `-D -f` form,
    // so the conf never loaded; with the `-D -f` holder the same query
    // answers `manual`.
    // Query scopes per the tmux manual:
    // - session options (mouse, history-limit) and the user option
    //   @kb_conf_version via -g (the global session values the conf
    //   sets with set -g).
    // - window-size via -g -w: the global window option, which is what
    //   `set -g window-size manual` writes. Round 5's same query
    //   answered `latest` only because its throwaway server was
    //   started with `new-session -f conf` instead of the `-D -f`
    //   form, so the conf never loaded; this run proves @kb_conf_version
    //   reads back 2, i.e. the conf now loads.
    // - exit-empty / extended-keys are SERVER options (set -s in the
    //   conf); the manual says they are displayed with -s, not -g.
    // - allow-passthrough / remain-on-exit are PANE options; they are
    //   read from the live pane kb:0.0 (the only pane), whose value
    //   inherits the set -g globals. A bare -w/-p has no target to
    //   resolve (commands via -S carry no client context) and prints
    //   nothing, so explicit targets are required.
    let checks: [(&str, &str, &[&str]); 8] = [
        ("@kb_conf_version", "2", &["-g"]),
        ("window-size", "manual", &["-g", "-w"]),
        ("exit-empty", "off", &["-s"]),
        ("mouse", "off", &["-g"]),
        ("allow-passthrough", "off", &["-A", "-p", "-t", "kb:0.0"]),
        ("history-limit", "50000", &["-g"]),
        ("remain-on-exit", "on", &["-A", "-p", "-t", "kb:0.0"]),
        ("extended-keys", "always", &["-s"]),
    ];
    for (opt, want, flags) in checks {
        let mut cmd = Command::new(tmux_bin);
        cmd.arg("-S").arg(sock).arg("show-options");
        for f in flags {
            cmd.arg(*f);
        }
        cmd.arg("-v").arg(opt);
        let out = common::run_bounded(&mut cmd, Duration::from_secs(10)).unwrap();
        let got = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        assert_eq!(got, want, "show-options {opt} (stderr: {err})");
    }
    // No keys bound in root or prefix.
    for table in ["root", "prefix"] {
        let mut cmd = Command::new(tmux_bin);
        cmd.arg("-S")
            .arg(sock)
            .arg("list-keys")
            .arg("-T")
            .arg(table);
        let out = common::run_bounded(&mut cmd, Duration::from_secs(10)).unwrap();
        let got = String::from_utf8_lossy(&out.stdout).trim().to_string();
        assert!(
            got.is_empty(),
            "list-keys -T {table} must be empty, got: {got}"
        );
    }
    let _ = Command::new(tmux_bin)
        .arg("-S")
        .arg(sock)
        .arg("kill-server")
        .output();
    let _ = child.kill();
    let _ = child.wait();
}

// 2. exit-empty off keeps the -D server alive with no sessions.
// (Name mandated by the brief's `term_int_*` examples; the `D` is not
// snake_case, so the lint is allowed rather than renaming the pinned test.)
#[allow(non_snake_case)]
#[tokio::test(flavor = "multi_thread")]
async fn term_int_exit_empty_off_keeps_the_D_server_alive() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("d.sock");
    let conf = common::conf_path();
    // Start the holder (tmux -D) with no session at all.
    let mut child = std::process::Command::new(&tmux_bin)
        .arg("-D")
        .arg("-S")
        .arg(&sock)
        .arg("-f")
        .arg(&conf)
        .spawn()
        .unwrap();
    let sock = sock.clone();
    let tmux = tmux_bin.clone();
    let alive = poll_until(Duration::from_secs(5), || {
        let sock = sock.clone();
        let tmux = tmux.clone();
        async move {
            let out = std::process::Command::new(&tmux)
                .arg("-S")
                .arg(&sock)
                .arg("list-sessions")
                .output();
            matches!(out, Ok(o) if o.status.success())
        }
    })
    .await;
    assert!(alive, "the -D server must answer with no session");
    // `tmux -D` is the foreground server: the spawned child IS the server
    // and has not exited (the systemd unit execs it on that premise).
    assert!(
        child.try_wait().unwrap().is_none(),
        "tmux -D must keep running in the foreground"
    );
    // Create then kill the only session; still answers.
    for args in [
        vec![
            "new-session",
            "-d",
            "-s",
            "kb",
            "--",
            "/bin/sh",
            "-c",
            "sleep 30",
        ],
        vec!["kill-session", "-t", "kb"],
    ] {
        let out = std::process::Command::new(&tmux_bin)
            .arg("-S")
            .arg(&sock)
            .args(&args)
            .output()
            .unwrap();
        assert!(out.status.success(), "tmux {:?}", args);
    }
    let still = poll_until(Duration::from_secs(3), || {
        let sock = sock.clone();
        let tmux = tmux.clone();
        async move {
            let out = std::process::Command::new(&tmux)
                .arg("-S")
                .arg(&sock)
                .arg("display-message")
                .arg("-p")
                .arg("alive")
                .output();
            matches!(out, Ok(o) if o.status.success())
        }
    })
    .await;
    assert!(still, "the -D server must outlive zero sessions");
    assert!(
        child.try_wait().unwrap().is_none(),
        "the -D server process must outlive zero sessions"
    );
    // kill-server ends the foreground server, and so its process.
    let _ = std::process::Command::new(&tmux_bin)
        .arg("-S")
        .arg(&sock)
        .arg("kill-server")
        .output();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut exited = false;
    while std::time::Instant::now() < deadline {
        if child.try_wait().unwrap().is_some() {
            exited = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if !exited {
        let _ = child.kill();
        let _ = child.wait();
    }
    assert!(
        exited,
        "kill-server must end the foreground -D server process"
    );
}

// 3. wait-for -S before wait-for returns immediately.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_wait_for_signal_before_wait_returns() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("w.sock");
    let conf = common::conf_path();
    let mut child = std::process::Command::new(&tmux_bin)
        .arg("-D")
        .arg("-S")
        .arg(&sock)
        .arg("-f")
        .arg(&conf)
        .spawn()
        .unwrap();
    let sock_owned = sock.clone();
    let tmux_owned = tmux_bin.clone();
    poll_until(Duration::from_secs(5), move || {
        let sock = sock_owned.clone();
        let tmux = tmux_owned.clone();
        async move {
            let out = std::process::Command::new(&tmux)
                .arg("-S")
                .arg(&sock)
                .arg("list-sessions")
                .output();
            matches!(out, Ok(o) if o.status.success())
        }
    })
    .await;
    // Signal BEFORE starting the waiter.
    let out = std::process::Command::new(&tmux_bin)
        .arg("-S")
        .arg(&sock)
        .arg("wait-for")
        .arg("-S")
        .arg("kbterm-go")
        .output()
        .unwrap();
    assert!(out.status.success(), "wait-for -S must succeed");
    // The next wait-for must return within 1 s.
    let start = std::time::Instant::now();
    let out = std::process::Command::new(&tmux_bin)
        .arg("-S")
        .arg(&sock)
        .arg("wait-for")
        .arg("kbterm-go")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "wait-for after -S must return immediately, took {:?}",
        start.elapsed()
    );
    let _ = child.kill();
    let _ = child.wait();
}

// 4. Start order: anchor first (it is the colour source for the pane),
//    then the tap, then release. The harness observes exactly one
//    control-mode (tap) and one non-control (anchor) client, its first
//    instruction runs after the tap attach, and the anchor precedes the
//    tap in list-clients order.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_start_order_anchor_then_tap_then_release() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin.clone());
    boot_runner(&tr).await;
    let probe_out = tr.dir.path().join("probe.out");
    let run_dir = tr.runner.cfg.run_dir.to_string_lossy().into_owned();
    let (id, _pane_pid) = tr
        .launch(vec![
            fixture("probe.sh").to_string_lossy().into_owned(),
            probe_out.to_string_lossy().into_owned(),
            tmux_bin.clone(),
            run_dir,
        ])
        .await;
    // probe.sh records ts, $$, then one control-mode flag per client.
    // The file is created by `>` before content lands, so poll for a
    // complete record (ts + $$ + the tap and anchor flag lines), not
    // mere existence.
    let probe = poll_until(Duration::from_secs(10), || {
        let probe_out = probe_out.clone();
        async move {
            std::fs::read_to_string(&probe_out)
                .map(|s| s.lines().count() >= 4)
                .unwrap_or(false)
        }
    })
    .await;
    assert!(probe, "probe.sh must have run and written its file");
    let text = std::fs::read_to_string(&probe_out).unwrap();
    let mut lines = text.lines();
    let harness_ts: u64 = lines.next().unwrap().trim().parse().unwrap();
    let _harness_pid = lines.next().unwrap();
    let flags: Vec<&str> = lines.map(str::trim).collect();
    assert_eq!(
        flags.iter().filter(|f| **f == "1").count(),
        1,
        "exactly one control-mode client (the tap): {text}"
    );
    assert_eq!(
        flags.iter().filter(|f| **f == "0").count(),
        1,
        "exactly one non-control client (the anchor): {text}"
    );
    // The anchor must precede the tap in list-clients order: tmux
    // answers a pane's OSC 10/11 from the first attached client's
    // recorded colours, and the control-mode tap carries a zeroed bg.
    assert_eq!(
        flags.first(),
        Some(&"0"),
        "anchor (non-control) must be the first client: {text}"
    );
    // The tap's attach timestamp (fake_tap.sh) precedes the harness.
    let tap_ts = std::fs::read_to_string(
        tr.dir
            .path()
            .join("run")
            .join("s")
            .join(format!("{id}.tap_ts")),
    )
    .unwrap()
    .trim()
    .parse::<u64>()
    .unwrap();
    assert!(
        harness_ts > tap_ts,
        "the harness must run after the tap attach ({harness_ts} > {tap_ts})"
    );
}

// 5. A missing tap times out and cleans up completely.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_tap_timeout_cleans_up() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let mut tr = TestRunner::with_tap(tmux_bin, true, false);
    boot_runner(&tr).await;
    tr.runner.cfg.tap_ready_secs = 1;
    let req = common::launch_req(
        vec!["/bin/cat".to_string()],
        tr.dir.path().to_string_lossy().into_owned(),
    );
    let resp = tr.launch_raw(&req).await;
    match resp {
        Response::Err { code, message } => {
            assert_eq!(
                code, "tap-timeout",
                "missing tap must be tap-timeout: {message}"
            );
            // The error names the session and the pane pid it held:
            // "tap did not attach for <id> (pane_pid <pid>)". A random id may itself end in "for".
            let id = message
                .split("attach for ")
                .nth(1)
                .and_then(|s| s.split_whitespace().next())
                .unwrap_or("")
                .to_string();
            assert!(
                kb_term::runner::ids::valid_id(&id),
                "message must name the id: {message}"
            );
            let pane: u32 = message
                .split("(pane_pid ")
                .nth(1)
                .and_then(|s| s.trim_end_matches(')').parse().ok())
                .unwrap_or(0);
            // No leftover s/<id>* (socket or dir), no probe of any kind.
            let leftovers: Vec<_> = std::fs::read_dir(tr.runner.sessions_dir())
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with(&id))
                .collect();
            assert!(leftovers.is_empty(), "no s/{id}* may remain: {leftovers:?}");
            // The gate pane is gone and the runner reaped its children.
            if pane != 0 {
                assert!(pid_gone(pane), "gate pane {pane} must be gone");
            }
        }
        Response::Ok { data } => panic!("tap-timeout expected, got ok {data}"),
    }
}

// 6. pane_pid == the harness pid (the exec chain).
#[tokio::test(flavor = "multi_thread")]
async fn term_int_pane_pid_is_the_harness_pid() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin.clone());
    boot_runner(&tr).await;
    let out = tr.dir.path().join("pid.out");
    let run_dir = tr.runner.cfg.run_dir.to_string_lossy().into_owned();
    let (id, pane_pid) = tr
        .launch(vec![
            fixture("probe.sh").to_string_lossy().into_owned(),
            out.to_string_lossy().into_owned(),
            tmux_bin,
            run_dir,
        ])
        .await;
    // probe.sh writes ts, $$, then the control-mode flags. The file is
    // created by `>` before content lands, so poll for a complete
    // record (>= 3 lines means the $$ line is fully in), not existence.
    let present = poll_until(Duration::from_secs(10), || {
        let out = out.clone();
        async move {
            std::fs::read_to_string(&out)
                .map(|s| s.lines().count() >= 3)
                .unwrap_or(false)
        }
    })
    .await;
    assert!(present, "probe.sh must have written $$");
    let text = std::fs::read_to_string(&out).unwrap();
    let harness_pid: u32 = text.lines().nth(1).unwrap().trim().parse().unwrap();
    assert_eq!(harness_pid, pane_pid, "pane_pid must be the harness pid");
    let _ = id;
}

// 7. List is state-free.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_list_is_state_free() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let dir = tempfile::TempDir::new_in("/tmp").unwrap();
    let run_dir = dir.path().join("run");
    std::fs::create_dir_all(run_dir.join("s")).unwrap();
    std::fs::create_dir_all(run_dir.join("runner")).unwrap();
    let cwd = dir.path().to_string_lossy().into_owned();
    // The tap config must be set on the config BEFORE Runner::direct:
    // direct() clones tap_bin into the supervisor at construction, so a
    // later seed.cfg.tap_bin assignment is invisible to start_tap (a
    // no-op) and launch dies tap-timeout. This was the round-5
    // term_int_list_is_state_free failure.
    let mut seed_cfg = kb_term::runner::RunnerConfig::test_config(
        run_dir.clone(),
        tmux_bin.clone(),
        common::conf_path(),
    );
    seed_cfg.tap_bin = Some(fixture("fake_tap.sh"));
    seed_cfg.require_tap = true;
    seed_cfg.allow_verbatim_probe = true;
    let seed = kb_term::runner::Runner::direct(seed_cfg);
    ensure_layout(&seed.cfg).await.unwrap();
    check_tmux_version(&seed.tmux, "3.7c").await.unwrap();
    adopt_anchors(&seed).await.unwrap();
    let req = common::launch_req(vec!["/bin/cat".to_string()], cwd.clone());
    let (id, _pane) = match rpc::dispatch(&seed, &req).await {
        Response::Ok { data } => (
            data["id"].as_str().unwrap().to_string(),
            data["pane_pid"].as_u64().unwrap(),
        ),
        Response::Err { code, message } => panic!("launch failed ({code}): {message}"),
    };
    // Seed state.
    let before = discovery::list_sessions(&seed)
        .await
        .into_iter()
        .find(|e| e.id == id)
        .unwrap();
    // Drop A; runner B lists the same sessions (from disk + tmux only).
    drop(seed);
    let fresh = kb_term::runner::Runner::direct(kb_term::runner::RunnerConfig::test_config(
        run_dir.clone(),
        tmux_bin,
        common::conf_path(),
    ));
    ensure_layout(&fresh.cfg).await.unwrap();
    check_tmux_version(&fresh.tmux, "3.7c").await.unwrap();
    adopt_anchors(&fresh).await.unwrap();
    let after = discovery::list_sessions(&fresh)
        .await
        .into_iter()
        .find(|e| e.id == id)
        .expect("runner B must list the session runner A launched");
    assert_eq!(after.harness, before.harness);
    assert_eq!(after.cwd, before.cwd);
    assert_eq!(after.started_unix, before.started_unix);
    assert_eq!(after.cols, before.cols);
    assert_eq!(after.rows, before.rows);
    assert_eq!(after.conf_version, 2, "the holder loaded conf v2");
    // Cleanup guard: kill the holder.
    let sock = run_dir.join("s").join(format!("{id}.sock"));
    let _ = std::process::Command::new(&fresh.cfg.tmux_bin)
        .arg("-S")
        .arg(&sock)
        .arg("kill-server")
        .output();
}

// The list RPC reply `data` is an array of `SessionInfo`s that
// round-trips through the wire type (live entries carry their facts).
#[tokio::test(flavor = "multi_thread")]
async fn term_int_list_data_parses_as_session_infos() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    let cwd = tr.dir.path().to_string_lossy().into_owned();
    let req = common::launch_req(vec!["/bin/cat".to_string()], cwd);
    let id = match rpc::dispatch(&tr.runner, &req).await {
        Response::Ok { data } => data["id"].as_str().unwrap().to_string(),
        Response::Err { code, message } => panic!("launch failed ({code}): {message}"),
    };
    match rpc::dispatch(&tr.runner, &Request::List {}).await {
        Response::Ok { data } => {
            let infos: Vec<kb_term::wire::SessionInfo> =
                serde_json::from_value(data).expect("list data must parse as SessionInfo array");
            let info = infos
                .iter()
                .find(|s| s.id == id)
                .expect("launched session must appear in list");
            assert_eq!(info.harness, Some(kb_term::wire::Harness::Omp));
            assert!(info.pane_pid.is_some() && info.cols.is_some() && info.rows.is_some());
            assert!(!info.stale, "a live session must not read stale");
            // Every option is read in one chained tmux call. The unset ones
            // in the middle of it print nothing and must not move the others.
            assert_eq!(
                info.cwd.as_deref(),
                Some(&*tr.dir.path().to_string_lossy()),
                "the launch directory is read back"
            );
            assert!(info.started_unix.is_some() && info.anchor_pid.is_some());
            assert_eq!(info.conf_version, 2);
            assert_eq!((&info.resume_sid, &info.grid_owner), (&None, &None));
            assert_eq!(info.renderer, None);
        }
        Response::Err { code, message } => panic!("list failed ({code}): {message}"),
    }
}

/// The listed row of `id`, as `runner` answers it.
async fn listed_meta(
    runner: &kb_term::runner::Runner<kb_term::runner::supervisor::DirectSupervisor>,
    id: &str,
) -> kb_term::wire::TermMeta {
    match rpc::dispatch(runner, &Request::List {}).await {
        Response::Ok { data } => {
            let infos: Vec<kb_term::wire::SessionInfo> =
                serde_json::from_value(data).expect("list data must parse");
            let info = infos.into_iter().find(|s| s.id == id).expect("listed");
            assert_eq!((info.cols, info.rows), (Some(120), Some(40)));
            info.meta.expect("a live terminal knows its label and pin")
        }
        Response::Err { code, message } => panic!("list failed ({code}): {message}"),
    }
}

// A label and a pin, against the real pinned tmux: whatever the label
// spells comes back as it was written (tmux formats, shell text, the `;`
// that ends a tmux command, the runner's own field separator), in the reply
// and in the listing, and a second runner on the same holders reads the
// same: that is what a restarted runner and every other device see.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_label_and_pin_round_trip_as_text_and_outlive_the_runner() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    let (id, _pid) = tr.launch(vec!["/bin/cat".to_string()]).await;
    assert_eq!(
        listed_meta(&tr.runner, &id).await,
        kb_term::wire::TermMeta::default(),
        "nothing is set, and the machine's name is no title"
    );
    let set = |label: Option<&str>, pinned: Option<bool>| Request::SetMeta {
        id: id.clone(),
        label: label.map(str::to_string),
        pinned,
    };
    let data = dispatch_ok(&tr, set(None, Some(true))).await;
    assert_eq!(data, serde_json::json!({"label": null, "pinned": true}));
    for label in [
        "release 日本 🎉",
        "#{pane_pid} #(id) #[fg=red] ## %H",
        "$HOME `id` \"q\" 'p' | & > x",
        "a;",
        "a\\;",
        ";",
        "\\",
        "-gu",
        "kb-term:end-of-field",
    ] {
        let data = dispatch_ok(&tr, set(Some(label), None)).await;
        assert_eq!(data, serde_json::json!({"label": label, "pinned": true}));
        let meta = listed_meta(&tr.runner, &id).await;
        assert_eq!(meta.label.as_deref(), Some(label));
        assert!(meta.pinned, "the pin is left as it was");
    }
    let fresh = kb_term::runner::Runner::direct(tr.runner.cfg.clone());
    let meta = listed_meta(&fresh, &id).await;
    assert_eq!(meta.label.as_deref(), Some("kb-term:end-of-field"));
    assert!(meta.pinned);

    let data = dispatch_ok(&tr, set(Some(" \n"), Some(false))).await;
    assert_eq!(data, serde_json::json!({"label": null, "pinned": false}));
    assert_eq!(
        listed_meta(&tr.runner, &id).await,
        kb_term::wire::TermMeta::default()
    );
}

// A directory name is text to tmux, whatever it spells: the program starts IN
// the directory, the listing names it, and a command written in the name does
// not run. (The start directory is the sure sign of an expansion: tmux may
// end a command it started before that command has done anything.)
#[tokio::test(flavor = "multi_thread")]
async fn term_int_a_directory_name_that_spells_a_tmux_format_is_text() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    let ran = tr.dir.path().join("ran");
    for name in [
        format!("a#(: >{})", ran.display()),
        "b#{pane_pid}".to_string(),
        "c#S ##[red] #".to_string(),
    ] {
        let dir = tr.dir.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let cwd = dir.to_string_lossy().into_owned();
        let req = common::launch_req(vec!["/bin/cat".to_string()], cwd.clone());
        let data = dispatch_ok(&tr, req).await;
        let entry = discovery::list_sessions(&tr.runner)
            .await
            .into_iter()
            .find(|e| data["id"] == e.id.as_str())
            .expect("listed");
        assert_eq!(entry.cwd.as_deref(), Some(cwd.as_str()));
        let pane = std::fs::read_link(format!("/proc/{}/cwd", entry.pane_pid.unwrap())).unwrap();
        assert_eq!(pane, dir.canonicalize().unwrap());
    }
    assert!(!ran.exists(), "the command in a directory name ran");
}

// A directory whose name ends in `;`, which tmux reads as the end of a
// command: the program starts in it and the listing names it whole.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_a_directory_that_ends_in_a_semicolon_launches_and_is_listed_whole() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    let dir = tr.dir.path().join("odd;");
    std::fs::create_dir(&dir).unwrap();
    let cwd = dir.to_string_lossy().into_owned();
    let req = common::launch_req(vec!["/bin/cat".to_string()], cwd.clone());
    let id = dispatch_ok(&tr, req).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let entry = discovery::list_sessions(&tr.runner)
        .await
        .into_iter()
        .find(|e| e.id == id)
        .expect("listed");
    assert_eq!(entry.cwd.as_deref(), Some(cwd.as_str()));
    let pane = std::fs::read_link(format!("/proc/{}/cwd", entry.pane_pid.unwrap())).unwrap();
    assert_eq!(pane, dir.canonicalize().unwrap());
}

// The title a program sets with OSC 2 reaches the listing as text, without
// its text-direction character and without a format being expanded.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_list_carries_the_title_the_program_set() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    // A file, not `sh -c`: the runner refuses `-c` in a launch.
    let program = tr.dir.path().join("titled.sh");
    std::fs::write(
        &program,
        "printf '\\033]2;fix #{pane_pid} \\342\\200\\256now\\007'\nexec /bin/cat\n",
    )
    .unwrap();
    let (id, _pid) = tr
        .launch(vec![
            "/bin/sh".to_string(),
            program.to_string_lossy().into_owned(),
        ])
        .await;
    let (tr, id) = (&tr, &id);
    let seen = poll_until(Duration::from_secs(10), || async move {
        listed_meta(&tr.runner, id).await.title.as_deref() == Some("fix #{pane_pid} now")
    })
    .await;
    assert!(seen, "title: {:?}", listed_meta(&tr.runner, id).await.title);
}

/// Start a shell script (`body`) in a terminal of its own; its id.
async fn launch_script(tr: &TestRunner, name: &str, body: &str) -> String {
    let program = tr.dir.path().join(name);
    std::fs::write(&program, format!("{body}\nexec /bin/cat\n")).unwrap();
    let program = program.to_string_lossy().into_owned();
    tr.launch(vec!["/bin/sh".to_string(), program]).await.0
}

/// The hits of terminal `id` for `text`, once a search reached every terminal
/// and found `text` as often as `count` says (output arrives when it does,
/// and a loaded machine can need more than one search).
async fn hits_of(tr: &TestRunner, id: &str, text: &str, count: usize) -> Vec<(String, u32)> {
    let start = std::time::Instant::now();
    loop {
        let req = Request::Search {
            text: text.to_string(),
        };
        let data: SearchData =
            serde_json::from_value(dispatch_ok(tr, req).await).expect("search data");
        let hits: Vec<(String, u32)> = data
            .terms
            .iter()
            .filter(|t| t.id == id)
            .flat_map(|t| &t.hits)
            .map(|h| (h.text.clone(), h.from_end))
            .collect();
        if data.skipped == 0 && hits.len() == count {
            return hits;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "{text:?}: {data:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

// A search reads the scroll-back as well as the screen. Colours, wide
// characters and the end of a row do not split a match, the text is no
// pattern, and the pane is left as it was.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_search_finds_a_line_in_the_scroll_back_whole() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    // 120 columns: "wrapped text" stands across the end of the row.
    let body = format!(
        "echo 'First Needle'\nseq 1 300\n\
         printf '\\033[31mcol\\033[32moured\\033[0m\\n'\n\
         echo '{}wrapped text'\necho '端末エラー発生'\necho settled",
        "x".repeat(115)
    );
    let id = launch_script(&tr, "back.sh", &body).await;
    let other = launch_script(&tr, "other.sh", "echo 'nothing of it'").await;
    assert_eq!(
        hits_of(&tr, &id, "settled", 1).await,
        [("settled".to_string(), 0)]
    );
    let state = || {
        let format = "#{pane_in_mode} #{history_size} #{cursor_x} #{cursor_y}";
        tr.tmux(
            &tr.sock(&id),
            &["display-message", "-p", "-t", "kb", format],
        )
    };
    let before = state();
    assert!(before.0 && before.1.starts_with("0 "), "{before:?}");
    for (text, line, from_end) in [
        ("エラー", "端末エラー発生".to_string(), 1),
        (
            "wrapped text",
            format!("{}wrapped text", "x".repeat(115)),
            2,
        ),
        ("coloured", "coloured".to_string(), 3),
        ("first needle", "First Needle".to_string(), 304),
    ] {
        assert_eq!(hits_of(&tr, &id, text, 1).await, [(line, from_end)]);
    }
    assert!(hits_of(&tr, &id, "f.rst", 0).await.is_empty());
    assert!(hits_of(&tr, &other, "needle", 0).await.is_empty());
    assert_eq!(state(), before, "a search changes nothing in the pane");
}

// The limits: the newest five of more hits, and only the last 5000 lines.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_search_keeps_five_hits_of_the_last_lines() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    let body = "echo 'too old mark'\nseq 1 5000\nfor i in 1 2 3 4 5 6; do echo \"mark $i\"; done";
    let id = launch_script(&tr, "limits.sh", body).await;
    assert_eq!(hits_of(&tr, &id, "mark 6", 1).await.len(), 1);
    let want: Vec<(String, u32)> = (0..5).map(|n| (format!("mark {}", 6 - n), n)).collect();
    assert_eq!(hits_of(&tr, &id, "mark", 5).await, want);
    let req = Request::Search {
        text: "MARK".to_string(),
    };
    let data: SearchData = serde_json::from_value(dispatch_ok(&tr, req).await).unwrap();
    assert!(data.terms.iter().all(|t| t.more), "{data:?}");
    assert!(hits_of(&tr, &id, "too old", 0).await.is_empty());
}

// A full-screen program hides the normal screen. What it shows are the newest
// lines, the hidden screen and its scroll-back come right before them, and
// every line is there once: also when nothing has scrolled off yet.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_search_reads_a_full_screen_program_and_the_screen_behind_it() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    let full_screen = "printf '\\033[?1049h\\033[Hfront of house'";
    let long = format!("echo 'behind the scenes'\nseq 1 100\necho 'still behind'\n{full_screen}");
    let long = launch_script(&tr, "long.sh", &long).await;
    let short = format!("echo 'short page'\n{full_screen}");
    let short = launch_script(&tr, "short.sh", &short).await;
    for id in [&long, &short] {
        let (tr, sock) = (&tr, tr.sock(id));
        let sock = &sock;
        let covered = poll_until(Duration::from_secs(10), || async move {
            let format = "#{alternate_on}";
            tr.tmux(sock, &["display-message", "-p", "-t", "kb", format])
                .1
                == "1"
        })
        .await;
        assert!(covered, "the full-screen program is up");
    }
    assert_eq!(
        hits_of(&tr, &long, "behind", 2).await,
        [
            ("still behind".to_string(), 1),
            ("behind the scenes".to_string(), 102)
        ]
    );
    assert_eq!(
        hits_of(&tr, &short, "short page", 1).await,
        [("short page".to_string(), 1)]
    );
    for id in [&long, &short] {
        assert_eq!(
            hits_of(&tr, id, "front of house", 1).await,
            [("front of house".to_string(), 0)]
        );
    }
}

// The grid fix end to end, against the real pinned tmux: a live pane's
// `#{pane_dead_status}` is EMPTY, and the list RPC must still report the
// launch size (a whitespace split once collapsed the empty field and read
// a 120x40 pane as 40x1).
#[tokio::test(flavor = "multi_thread")]
async fn term_int_list_reports_the_launch_grid_for_a_live_pane() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    let cwd = tr.dir.path().to_string_lossy().into_owned();
    let mut req = common::launch_req(vec!["/bin/cat".to_string()], cwd);
    if let Request::Launch { cols, rows, .. } = &mut req {
        *cols = Some(132);
        *rows = Some(37);
    }
    let id = match rpc::dispatch(&tr.runner, &req).await {
        Response::Ok { data } => data["id"].as_str().unwrap().to_string(),
        Response::Err { code, message } => panic!("launch failed ({code}): {message}"),
    };
    // Premise: the live pane really has an empty dead status.
    let (ok, status) = tr.tmux(
        &tr.sock(&id),
        &["display-message", "-p", "-t", "kb", "#{pane_dead_status}"],
    );
    assert!(ok, "display-message must succeed on a live pane");
    assert_eq!(status, "", "a live pane's pane_dead_status is empty");
    match rpc::dispatch(&tr.runner, &Request::List {}).await {
        Response::Ok { data } => {
            let infos: Vec<kb_term::wire::SessionInfo> =
                serde_json::from_value(data).expect("list data must parse");
            let info = infos.iter().find(|s| s.id == id).expect("listed");
            assert_eq!(
                (info.cols, info.rows),
                (Some(132), Some(37)),
                "list must report the launch grid, not shifted columns"
            );
            assert!(!info.pane_dead && info.exit_code.is_none());
            assert!(info.pane_pid.is_some() && !info.stale);
        }
        Response::Err { code, message } => panic!("list failed ({code}): {message}"),
    }
}

// 8. Runner restart keeps the session and re-anchors it.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_runner_restart_keeps_the_session_and_recreates_the_anchor() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let dir = tempfile::TempDir::new_in("/tmp").unwrap();
    let run_dir = dir.path().join("run");
    std::fs::create_dir_all(run_dir.join("s")).unwrap();
    std::fs::create_dir_all(run_dir.join("runner")).unwrap();
    let cwd = dir.path().to_string_lossy().into_owned();
    let mut cfg = kb_term::runner::RunnerConfig::test_config(
        run_dir.clone(),
        tmux_bin.clone(),
        common::conf_path(),
    );
    cfg.tap_bin = Some(fixture("fake_tap.sh"));
    cfg.require_tap = true;
    cfg.allow_verbatim_probe = true;
    let a = kb_term::runner::Runner::direct(cfg);
    ensure_layout(&a.cfg).await.unwrap();
    check_tmux_version(&a.tmux, "3.7c").await.unwrap();
    adopt_anchors(&a).await.unwrap();
    let req = common::launch_req(vec!["/bin/cat".to_string()], cwd);
    let (id, pane_pid) = match rpc::dispatch(&a, &req).await {
        Response::Ok { data } => (
            data["id"].as_str().unwrap().to_string(),
            data["pane_pid"].as_u64().unwrap() as u32,
        ),
        Response::Err { code, message } => panic!("launch failed ({code}): {message}"),
    };
    let old_anchor = discovery::anchor_pid(&a, &id)
        .await
        .expect("anchor pid set at launch");
    // Drop the runner (closes anchor masters; the session survives).
    drop(a);
    // The dropped runner must not leave a zombie anchor process behind.
    let reaped = poll_until(
        Duration::from_secs(10),
        || async move { pid_gone(old_anchor) },
    )
    .await;
    assert!(reaped, "the old anchor process must be reaped after drop");
    // The old anchor client must disappear from list-clients.
    let tmux = tmux_bin.clone();
    let sock = run_dir.join("s").join(format!("{id}.sock"));
    let gone = poll_until(Duration::from_secs(10), || {
        let tmux = tmux.clone();
        let sock = sock.clone();
        async move {
            let out = std::process::Command::new(&tmux)
                .arg("-S")
                .arg(&sock)
                .arg("list-clients")
                .arg("-F")
                .arg("#{client_pid}")
                .output();
            match out {
                Ok(o) if o.status.success() => !String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l.trim() == old_anchor.to_string()),
                _ => false,
            }
        }
    })
    .await;
    assert!(gone, "the old anchor must be gone after the runner died");
    assert!(
        !pid_gone(pane_pid),
        "the harness must survive the runner restart"
    );
    // A new runner adopts and re-anchors.
    let b = kb_term::runner::Runner::direct(kb_term::runner::RunnerConfig::test_config(
        run_dir.clone(),
        tmux_bin.clone(),
        common::conf_path(),
    ));
    ensure_layout(&b.cfg).await.unwrap();
    check_tmux_version(&b.tmux, "3.7c").await.unwrap();
    adopt_anchors(&b).await.unwrap();
    let new_anchor = discovery::anchor_pid(&b, &id)
        .await
        .expect("new anchor pid");
    assert_ne!(new_anchor, old_anchor, "a fresh anchor must be spawned");
    let listed = poll_until(Duration::from_secs(5), || {
        let tmux = tmux.clone();
        let sock = sock.clone();
        async move {
            let out = std::process::Command::new(&tmux)
                .arg("-S")
                .arg(&sock)
                .arg("list-clients")
                .arg("-F")
                .arg("#{client_pid}")
                .output();
            match out {
                Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l.trim() == new_anchor.to_string()),
                _ => false,
            }
        }
    })
    .await;
    assert!(listed, "the new anchor must be in list-clients");
    let _ = std::process::Command::new(&tmux_bin)
        .arg("-S")
        .arg(&sock)
        .arg("kill-server")
        .output();
}

// 9. Graceful kill via exit keys.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_graceful_kill_via_exit_keys() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    let cwd = tr.dir.path().to_string_lossy().into_owned();
    let req = Request::Launch {
        harness: kb_term::wire::Harness::Omp,
        argv: Some(vec!["/bin/cat".to_string()]),
        resume_sid: None,
        handoff_from: None,
        renderer: None,
        id: None,
        cwd,
        cols: Some(120),
        rows: Some(40),
        env: None,
        exit_keys: Some(vec!["C-d".to_string()]),
        rules: None,
        model: None,
        look: None,
        own_theme: false,
    };
    let (id, _) = match tr.launch_raw(&req).await {
        Response::Ok { data } => (
            data["id"].as_str().unwrap().to_string(),
            data["pane_pid"].as_u64().unwrap(),
        ),
        Response::Err { code, message } => panic!("launch failed ({code}): {message}"),
    };
    let resp = rpc::dispatch(
        &tr.runner,
        &Request::Kill {
            id: id.clone(),
            grace_secs: Some(5),
        },
    )
    .await;
    match resp {
        Response::Ok { data } => {
            assert_eq!(data["exit_code"], 0, "cat must exit 0 on C-d");
            assert_eq!(data["forced"], false, "graceful kill must not force");
        }
        Response::Err { code, message } => panic!("kill failed ({code}): {message}"),
    }
    assert!(!tr.sock(&id).exists(), "the holder socket must be gone");
    assert!(
        !tr.runner.sessions_dir().join(&id).exists(),
        "the session dir must be gone"
    );
}

// 10. A stray ignoring HUP is reaped (SIGKILL path).
#[tokio::test(flavor = "multi_thread")]
async fn term_int_kill_reaps_a_stray_that_ignores_hup() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin.clone());
    boot_runner(&tr).await;
    let (id, pane_pid) = tr
        .launch(vec![fixture("stubborn.sh").to_string_lossy().into_owned()])
        .await;
    assert!(!pid_gone(pane_pid), "the stubborn harness must be alive");
    let resp = rpc::dispatch(
        &tr.runner,
        &Request::Kill {
            id: id.clone(),
            grace_secs: Some(1),
        },
    )
    .await;
    match resp {
        Response::Ok { data } => {
            assert_eq!(data["forced"], true, "the SIGKILL path must have run");
        }
        Response::Err { code, message } => panic!("kill failed ({code}): {message}"),
    }
    let gone = poll_until(Duration::from_secs(5), || async move { pid_gone(pane_pid) }).await;
    assert!(gone, "the stubborn harness pid must be gone");
    // The holder must be gone too (no socket, no server answering).
    assert!(!tr.sock(&id).exists(), "the holder socket must be gone");
}

// 10b. A group member that ignores HUP/TERM and outlives its LEADER is
// still SIGKILLed: the stop path probes process GROUPS, not leader pids.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_kill_sigkills_a_group_member_that_outlives_its_leader() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    let pid_file = tr.dir.path().join("stray.pid");
    let script = tr.dir.path().join("stray-holder.sh");
    std::fs::write(
        &script,
        format!(
            "sh -c 'trap \"\" HUP INT TERM; echo $$ > {}; exec sleep 300' &\nexec /bin/cat\n",
            pid_file.display()
        ),
    )
    .unwrap();
    let req = Request::Launch {
        harness: kb_term::wire::Harness::Omp,
        argv: Some(vec![
            "/bin/sh".to_string(),
            script.to_string_lossy().into_owned(),
        ]),
        resume_sid: None,
        handoff_from: None,
        renderer: None,
        id: None,
        cwd: tr.dir.path().to_string_lossy().into_owned(),
        cols: Some(120),
        rows: Some(40),
        env: None,
        exit_keys: Some(vec!["C-d".to_string()]),
        rules: None,
        model: None,
        look: None,
        own_theme: false,
    };
    let id = match tr.launch_raw(&req).await {
        Response::Ok { data } => data["id"].as_str().unwrap().to_string(),
        Response::Err { code, message } => panic!("launch failed ({code}): {message}"),
    };
    let have_pid = poll_until(Duration::from_secs(5), || {
        let f = pid_file.clone();
        async move {
            std::fs::read_to_string(f)
                .map(|s| s.trim().parse::<u32>().is_ok())
                .unwrap_or(false)
        }
    })
    .await;
    assert!(have_pid, "the stray must publish its pid");
    let stray: u32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(!pid_gone(stray), "the stray must be alive before the kill");
    let resp = rpc::dispatch(
        &tr.runner,
        &Request::Kill {
            id,
            grace_secs: Some(5),
        },
    )
    .await;
    match resp {
        Response::Ok { data } => {
            assert_eq!(data["exit_code"], 0, "the leader (cat) exits 0 on C-d");
            assert_eq!(
                data["forced"], true,
                "a surviving group member must force the SIGKILL verdict"
            );
        }
        Response::Err { code, message } => panic!("kill failed ({code}): {message}"),
    }
    let gone = poll_until(Duration::from_secs(5), || async move { pid_gone(stray) }).await;
    assert!(gone, "the TERM-ignoring group member must be SIGKILLed");
}

// 11. The grid is fixed until resized; the anchor pty tracks resizes.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_grid_is_fixed_until_resized() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin.clone());
    boot_runner(&tr).await;
    let (id, _) = tr.launch(vec!["/bin/cat".to_string()]).await;
    // Attach a second raw client at 50x20 and type; the window stays 120x40.
    let sock = tr.sock(&id);
    let (cols, rows) = window_size(&tr, &sock);
    assert_eq!((cols, rows), (120, 40), "initial grid");
    let (mut master, _slave) = pty_pair(50, 20);
    let mut child = std::process::Command::new(&tmux_bin)
        .arg("-S")
        .arg(&sock)
        .arg("attach-session")
        .arg("-t")
        .arg("kb")
        .env("TERM", "xterm-256color")
        .env("HOME", std::env::var("HOME").unwrap_or_default())
        .stdin(master.try_clone().unwrap())
        .stdout(master.try_clone().unwrap())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn raw client");
    use std::io::Write;
    let _ = master.write_all(b"x");
    let _ = std::process::Command::new(&tmux_bin)
        .arg("-S")
        .arg(&sock)
        .arg("send-keys")
        .arg("-t")
        .arg("kb")
        .arg("x")
        .output();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (cols, rows) = window_size(&tr, &sock);
    assert_eq!((cols, rows), (120, 40), "typing must never move the window");
    let _ = child.kill();
    let _ = child.wait();
    // Resize to 100x30; the anchor pty pixel fields must be 900x540.
    let resp = rpc::dispatch(
        &tr.runner,
        &Request::Resize {
            id: id.clone(),
            cols: 100,
            rows: 30,
        },
    )
    .await;
    match resp {
        Response::Ok { .. } => {}
        Response::Err { code, message } => panic!("resize failed ({code}): {message}"),
    }
    let (cols, rows) = window_size(&tr, &sock);
    assert_eq!((cols, rows), (100, 30), "resize must move the window");
    let winsize = tr
        .runner
        .anchor_winsize(&id)
        .await
        .expect("anchor present")
        .expect("winsize_of must succeed");
    assert_eq!(winsize, (100, 30, 900, 540), "anchor pty pixel fields");
}

fn window_size(tr: &TestRunner, sock: &std::path::Path) -> (u16, u16) {
    let (ok, out) = tr.tmux(
        sock,
        &[
            "display-message",
            "-p",
            "-t",
            "kb",
            "#{window_width} #{window_height}",
        ],
    );
    assert!(ok, "display-message window size");
    let mut it = out.split_whitespace();
    (
        it.next().unwrap().parse().unwrap(),
        it.next().unwrap().parse().unwrap(),
    )
}

/// A pty pair (master file, slave path-less fd pair) sized cols x rows.
fn pty_pair(cols: u16, rows: u16) -> (std::fs::File, std::fs::File) {
    let ws = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: cols * 9,
        ws_ypixel: rows * 18,
    };
    let mut master: libc::c_int = -1;
    let mut slave: libc::c_int = -1;
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            &ws,
        )
    };
    assert_eq!(rc, 0, "openpty");
    use std::os::unix::io::FromRawFd;
    let master = unsafe { std::fs::File::from_raw_fd(master) };
    let slave = unsafe { std::fs::File::from_raw_fd(slave) };
    (master, slave)
}

// 12. history and read return screen text.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_history_and_read_return_screen_text() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin.clone());
    boot_runner(&tr).await;
    // cat echoes its input; type three known lines into the pane.
    let (id, _) = tr.launch(vec!["/bin/cat".to_string()]).await;
    let sock = tr.sock(&id);
    for line in ["alpha-line-one", "beta-line-two", "gamma-line-three"] {
        let out = std::process::Command::new(&tmux_bin)
            .arg("-S")
            .arg(&sock)
            .arg("send-keys")
            .arg("-t")
            .arg("kb")
            .arg("-l")
            .arg(line)
            .output()
            .unwrap();
        assert!(out.status.success());
        let out = std::process::Command::new(&tmux_bin)
            .arg("-S")
            .arg(&sock)
            .arg("send-keys")
            .arg("-t")
            .arg("kb")
            .arg("Enter")
            .output()
            .unwrap();
        assert!(out.status.success());
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    for req in [
        Request::Read { id: id.clone() },
        Request::History { id: id.clone() },
    ] {
        match rpc::dispatch(&tr.runner, &req).await {
            Response::Ok { data } => {
                assert_eq!(data["truncated"], false, "{req:?} truncated");
                let text = data["text"].as_str().unwrap();
                for line in ["alpha-line-one", "beta-line-two", "gamma-line-three"] {
                    assert!(
                        text.contains(line),
                        "{req:?} must contain {line}, got: {text}"
                    );
                }
            }
            Response::Err { code, message } => panic!("{req:?} failed ({code}): {message}"),
        }
    }
}

// 13. Invalid ids never reach tmux.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_invalid_ids_never_reach_tmux() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    for req in [
        Request::Kill {
            id: "../x".to_string(),
            grace_secs: None,
        },
        Request::Read {
            id: "../x".to_string(),
        },
        Request::Resize {
            id: "../x".to_string(),
            cols: 100,
            rows: 30,
        },
    ] {
        match rpc::dispatch(&tr.runner, &req).await {
            Response::Err { code, .. } => assert_eq!(code, "invalid-id", "{req:?}"),
            Response::Ok { data } => panic!("{req:?} must be invalid-id, got ok {data}"),
        }
    }
    // No session was created (no holder for any id).
    let entries: Vec<_> = std::fs::read_dir(tr.runner.sessions_dir())
        .unwrap()
        .flatten()
        .collect();
    assert!(entries.is_empty(), "no holder may be created for bad ids");
}

// 14. The runner refuses a wrong pinned-tmux version.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_runner_rejects_wrong_tmux_version() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let dir = tempfile::TempDir::new_in("/tmp").unwrap();
    let run_dir = dir.path().join("run");
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_kb-termd"));
    cmd.arg("--run-dir")
        .arg(&run_dir)
        .arg("--tmux-bin")
        .arg(&tmux_bin)
        .arg("--conf")
        .arg(common::conf_path())
        .arg("--supervisor")
        .arg("direct")
        .arg("--require-tap")
        .arg("--expected-tmux")
        .arg("9.9");
    let out = common::run_bounded(&mut cmd, Duration::from_secs(15)).unwrap();
    assert!(!out.status.success(), "a wrong version must exit non-zero");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("tmux-version"),
        "the failure must carry the tmux-version code: {stderr}"
    );
}

// 14b. A runner that is told to stop does not wait for a separate copy that is being
//      made: that may take ten minutes, and no terminal is answered meanwhile.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_a_stop_does_not_wait_for_a_slow_copy() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let dir = tempfile::TempDir::new_in("/tmp").unwrap();
    let run_dir = dir.path().join("run");
    let main = dir.path().join("garden");
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&main).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let real = std::env::split_paths(&path)
        .map(|d| d.join("git"))
        .find(|g| g.is_file())
        .unwrap();
    let who = ["-c", "user.name=T", "-c", "user.email=t@example.invalid"];
    let commit = ["commit", "-q", "--allow-empty", "-m", "init"];
    for args in [&["init", "-q", "-b", "main"][..], &commit[..]] {
        let mut git = std::process::Command::new(&real);
        git.arg("-C").arg(&main).args(who).args(args);
        git.env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        assert!(git.status().unwrap().success(), "{args:?}");
    }
    let slow = format!(
        "#!/bin/sh\ncase \"$*\" in *read-tree*) sleep 60;; esac\nexec {} \"$@\"\n",
        real.display()
    );
    let fake = bin.join("git");
    write_script(&fake, slow).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

    let dirs = std::iter::once(bin).chain(std::env::split_paths(&path));
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_kb-termd"))
        .arg("--run-dir")
        .arg(&run_dir)
        .arg("--tmux-bin")
        .arg(&tmux_bin)
        .arg("--conf")
        .arg(common::conf_path())
        .arg("--supervisor")
        .arg("direct")
        .env("PATH", std::env::join_paths(dirs).unwrap())
        .env("HOME", dir.path())
        .spawn()
        .unwrap();
    let sock = run_dir.join("runner").join("runner.sock");
    let up = poll_until(Duration::from_secs(15), || {
        std::future::ready(sock.exists())
    })
    .await;
    assert!(up, "the runner is up");
    let mut client = kb_term::runner_client::RunnerClient::connect(&sock)
        .await
        .unwrap();
    let ask = Request::MakeCopy {
        cwd: main.to_string_lossy().into_owned(),
        name: Some("one".to_string()),
        key: "0f2ced58-12fa".to_string(),
    };
    let said = client.call(&ask).await.unwrap();
    assert_eq!(said["state"], "making");

    // SAFETY: a plain signal to the child this test started.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    let mut end = None;
    let ended = std::time::Instant::now() + Duration::from_secs(30);
    while end.is_none() && std::time::Instant::now() < ended {
        end = child.try_wait().unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if end.is_none() {
        let _ = child.kill();
    }
    let _ = child.wait();
    assert!(end.is_some_and(|s| s.success()), "it stopped by itself");
}

// 15. Kill after a runner restart still reaps the pane and the server
//     (the second runner's holders map is empty; stop() must signal from
//     StopCtx without a held Child).
#[tokio::test(flavor = "multi_thread")]
async fn term_int_kill_after_restart_reaps_holder() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let dir = tempfile::TempDir::new_in("/tmp").unwrap();
    let run_dir = dir.path().join("run");
    std::fs::create_dir_all(run_dir.join("s")).unwrap();
    std::fs::create_dir_all(run_dir.join("runner")).unwrap();
    let cwd = dir.path().to_string_lossy().into_owned();
    let mut cfg = kb_term::runner::RunnerConfig::test_config(
        run_dir.clone(),
        tmux_bin.clone(),
        common::conf_path(),
    );
    cfg.tap_bin = Some(fixture("fake_tap.sh"));
    cfg.require_tap = true;
    cfg.allow_verbatim_probe = true;
    let a = kb_term::runner::Runner::direct(cfg);
    ensure_layout(&a.cfg).await.unwrap();
    check_tmux_version(&a.tmux, "3.7c").await.unwrap();
    adopt_anchors(&a).await.unwrap();
    let req = common::launch_req(vec!["/bin/cat".to_string()], cwd);
    let (id, pane_pid) = match rpc::dispatch(&a, &req).await {
        Response::Ok { data } => (
            data["id"].as_str().unwrap().to_string(),
            data["pane_pid"].as_u64().unwrap() as u32,
        ),
        Response::Err { code, message } => panic!("launch failed ({code}): {message}"),
    };
    let (_, server_pid) = discovery::pane_and_server_pids(&a, &id).await;
    let server_pid = server_pid.expect("server pid readable before restart");
    assert!(!pid_gone(pane_pid), "the harness must be alive");
    // Drop runner A; the holder survives as a setsid process nobody owns.
    drop(a);
    // Fresh runner B: its holders map is empty.
    let b = kb_term::runner::Runner::direct(kb_term::runner::RunnerConfig::test_config(
        run_dir.clone(),
        tmux_bin,
        common::conf_path(),
    ));
    ensure_layout(&b.cfg).await.unwrap();
    check_tmux_version(&b.tmux, "3.7c").await.unwrap();
    adopt_anchors(&b).await.unwrap();
    let resp = rpc::dispatch(
        &b,
        &Request::Kill {
            id: id.clone(),
            grace_secs: Some(2),
        },
    )
    .await;
    match resp {
        Response::Ok { .. } => {}
        Response::Err { code, message } => panic!("kill-after-restart failed ({code}): {message}"),
    }
    let gone = poll_until(Duration::from_secs(10), || async move {
        pid_gone(pane_pid) && pid_gone(server_pid)
    })
    .await;
    assert!(
        gone,
        "pane {pane_pid} and server {server_pid} must be reaped"
    );
    assert!(
        !run_dir.join("s").join(format!("{id}.sock")).exists(),
        "the holder socket must be removed"
    );
}

// 10c. FXMINTERM: a session whose tmux server died out from under it (so
// its socket inode and session dir are left behind) is a STALE entry:
// `kill` reaps exactly those leftovers (reply `stale_removed`), and the
// entry is gone from `ls`. Against the real pinned tmux: the server is
// SIGKILLed, so the socket is left as a dead inode and tmux itself answers
// the "no server" shape the reap keys on.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_kill_reaps_a_stale_entry_whose_tmux_server_died() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::with_tap(tmux_bin, false, false);
    boot_runner(&tr).await;
    let (id, pane_pid) = tr.launch(vec!["/bin/cat".to_string()]).await;
    let (_, server_pid) = discovery::pane_and_server_pids(&tr.runner, &id).await;
    let server_pid = server_pid.expect("the server pid is readable while it lives");
    let sock = tr.sock(&id);
    assert!(sock.exists(), "a live holder has its socket");
    // Kill the tmux server out from under the session.
    // SAFETY: plain kill(2) on a pid this test just read from tmux itself.
    let rc = unsafe { libc::kill(server_pid as i32, libc::SIGKILL) };
    assert_eq!(rc, 0, "SIGKILL the tmux server");
    let dead = poll_until(
        Duration::from_secs(10),
        || async move { pid_gone(server_pid) },
    )
    .await;
    assert!(dead, "the tmux server must be gone");
    // The pane's process dies with its pty (best effort; not asserted).
    let _ = poll_until(Duration::from_secs(5), || async move { pid_gone(pane_pid) }).await;
    // The leftovers are still there: a dead socket inode and the session dir.
    assert!(sock.exists(), "SIGKILL leaves the socket inode behind");
    assert!(tr.runner.sessions_dir().join(&id).exists());
    assert!(
        !tr.tmux(&sock, &["list-sessions"]).0,
        "no tmux answers on the leftover socket"
    );
    assert!(
        discovery::list_sessions(&tr.runner)
            .await
            .iter()
            .any(|e| e.id == id),
        "precondition: the stale entry is listed"
    );
    // The operator's `kb-term kill <id>` is exactly this runner op.
    match rpc::dispatch(
        &tr.runner,
        &Request::Kill {
            id: id.clone(),
            grace_secs: Some(2),
        },
    )
    .await
    {
        Response::Ok { data } => {
            assert_eq!(data["stale_removed"], true, "{data}");
            assert_eq!(data["forced"], false, "{data}");
            assert!(data["exit_code"].is_null(), "{data}");
        }
        Response::Err { code, message } => panic!("stale kill failed ({code}): {message}"),
    }
    assert!(!sock.exists(), "the stale socket is removed");
    assert!(
        !tr.runner.sessions_dir().join(&id).exists(),
        "the stale session dir is removed"
    );
    assert!(
        !discovery::list_sessions(&tr.runner)
            .await
            .iter()
            .any(|e| e.id == id),
        "the entry is gone from ls"
    );
}

// 10d. FUTERM: the same stale entry reaped through the operator's CLI path.
// `kb-term kill <id>` (`attach::run_kill`) dials a real runner.sock; its
// reply must carry `stale_removed` (exit 0, the "removed stale session"
// line), the leftovers must be gone, and a second kill is the honest
// not-found (exit 4).
#[tokio::test(flavor = "multi_thread")]
async fn term_int_kb_term_kill_reaps_a_stale_entry_through_the_cli_path() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::with_tap(tmux_bin, false, false);
    boot_runner(&tr).await;
    let (id, _pane_pid) = tr.launch(vec!["/bin/cat".to_string()]).await;
    let (_, server_pid) = discovery::pane_and_server_pids(&tr.runner, &id).await;
    let server_pid = server_pid.expect("the server pid is readable while it lives");
    let sock = tr.sock(&id);
    // SAFETY: plain kill(2) on a pid this test just read from tmux itself.
    let rc = unsafe { libc::kill(server_pid as i32, libc::SIGKILL) };
    assert_eq!(rc, 0, "SIGKILL the tmux server");
    assert!(
        poll_until(
            Duration::from_secs(10),
            || async move { pid_gone(server_pid) }
        )
        .await,
        "the tmux server must be gone"
    );
    assert!(sock.exists(), "SIGKILL leaves the socket inode behind");
    // A second runner over the same run dir answers the CLI on runner.sock.
    let served = std::sync::Arc::new(kb_term::runner::Runner::direct(tr.runner.cfg.clone()));
    let runner_sock = served.cfg.run_dir.join("runner").join("runner.sock");
    let listener = kb_term::runner::server::bind_runner_socket(&runner_sock).unwrap();
    let (stop, rx) = tokio::sync::broadcast::channel::<()>(1);
    let task = tokio::spawn({
        let runner_sock = runner_sock.clone();
        async move {
            let _ = kb_term::runner::server::serve(served, listener, runner_sock, rx).await;
        }
    });
    let args = || kb_term::attach::KillArgs {
        id: id.clone(),
        grace_secs: Some(2),
        runner_sock: Some(runner_sock.display().to_string()),
    };
    let code = tokio::time::timeout(Duration::from_secs(60), kb_term::attach::run_kill(args()))
        .await
        .expect("the CLI kill must not hang");
    assert_eq!(code, 0, "a stale kill through the CLI succeeds");
    assert!(!sock.exists(), "the stale socket is removed");
    assert!(
        !tr.runner.sessions_dir().join(&id).exists(),
        "the stale session dir is removed"
    );
    let code = tokio::time::timeout(Duration::from_secs(60), kb_term::attach::run_kill(args()))
        .await
        .expect("the second CLI kill must not hang");
    assert_eq!(code, 4, "nothing left: an honest not-found");
    let _ = stop.send(());
    let _ = tokio::time::timeout(Duration::from_secs(10), task).await;
}

// ---- T9: responder identity, viewer bridge, paste/enter/keys, grid ----

use base64::Engine;

/// Locate `python3` (the pane fixture interpreter) on PATH.
fn python3_bin() -> String {
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            let cand = dir.join("python3");
            if cand.exists() {
                return cand.to_string_lossy().into_owned();
            }
        }
    }
    "/usr/bin/python3".to_string()
}

/// The `pane_probe.py` log for (mode, path).
fn probe_log(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    dir.join(format!("{name}.log"))
}

/// Launch a probe pane and return (id, log path).
async fn launch_probe(tr: &TestRunner, mode: &str) -> (String, std::path::PathBuf) {
    let log = probe_log(tr.dir.path(), mode);
    let argv = vec![
        python3_bin(),
        "-I".to_string(),
        fixture("pane_probe.py").to_string_lossy().into_owned(),
        mode.to_string(),
        log.to_string_lossy().into_owned(),
    ];
    let (id, _pid) = tr.launch(argv).await;
    // Give the fixture a moment to open the log and send its first bytes.
    tokio::time::sleep(Duration::from_millis(300)).await;
    (id, log)
}

/// Read a probe log file (empty if missing).
fn read_log(path: &std::path::Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// Poll until the log satisfies `f` or the deadline passes.
async fn poll_log<F>(path: &std::path::Path, deadline: Duration, mut f: F) -> bool
where
    F: FnMut(&str) -> bool,
{
    let start = std::time::Instant::now();
    loop {
        if f(&read_log(path)) {
            return true;
        }
        if start.elapsed() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Dispatch expecting Ok (panics with the error otherwise).
async fn dispatch_ok(tr: &TestRunner, req: Request) -> serde_json::Value {
    match rpc::dispatch(&tr.runner, &req).await {
        Response::Ok { data } => data,
        Response::Err { code, message } => panic!("{req:?} failed ({code}): {message}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn term_int_identity_is_the_kb_profile() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin.clone());
    boot_runner(&tr).await;
    let (id, log) = launch_probe(&tr, "query").await;
    // The anchor answers tmux's startup queries; one viewer joins beside it.
    dispatch_ok(
        &tr,
        Request::ViewerOpen {
            id: id.clone(),
            viewer: "web".to_string(),
        },
    )
    .await;
    // The brief's identity setup: anchor + viewer at grid 100x30,
    // cell 9x18. Launch boots at 120x40, so take the grid before the
    // identity assertions run.
    let grid_data = dispatch_ok(
        &tr,
        Request::TakeSize {
            id: id.clone(),
            cols: 100,
            rows: 30,
            owner: "a".to_string(),
            force: false,
        },
    )
    .await;
    assert_eq!(grid_data["cols"].as_u64().unwrap(), 100);
    assert_eq!(grid_data["rows"].as_u64().unwrap(), 30);
    assert_eq!(grid_data["owner"], "a");
    // Every non-control client is the kb profile: TERM xterm-256color,
    // termtype kb-term, no sixel. (The fake tap is a control client.)
    let sock = tr.sock(&id);
    // The viewer client takes a moment to attach; also wait until tmux
    // has processed both hidden clients' startup answers (their
    // termtype is the kb profile only after tmux consumed the
    // XTVERSION/OSC replies), so the pane-log assertions below run
    // against the responder's confirmed state, not a raced one.
    let tmux_bin2 = tmux_bin.clone();
    let appeared = poll_until(Duration::from_secs(10), || {
        let tmux_bin2 = tmux_bin2.clone();
        let sock = sock.clone();
        async move {
            let out = std::process::Command::new(&tmux_bin2)
                .arg("-S")
                .arg(&sock)
                .arg("list-clients")
                .arg("-F")
                .arg("#{client_control_mode} #{client_termtype}")
                .output();
            match out {
                Ok(o) if o.status.success() => {
                    let text = String::from_utf8_lossy(&o.stdout);
                    let answered = text.lines().filter(|l| {
                        let mut p = l.split_whitespace();
                        p.next() == Some("0") && p.next().unwrap_or("").starts_with("kb-term")
                    });
                    answered.count() >= 2
                }
                _ => false,
            }
        }
    })
    .await;
    assert!(
        appeared,
        "two non-control clients must answer with the kb profile"
    );
    let (_, out) = tr.tmux(
        &sock,
        &[
            "list-clients",
            "-F",
            "#{client_control_mode} #{client_termname} #{client_termtype} #{client_termfeatures}",
        ],
    );
    let mut noncontrol = 0;
    for line in out.lines() {
        let mut parts = line.split_whitespace();
        let control = parts.next().unwrap_or("");
        if control == "1" {
            continue;
        }
        noncontrol += 1;
        let termname = parts.next().unwrap_or("");
        let termtype = parts.next().unwrap_or("");
        let features = parts.next().unwrap_or("");
        assert_eq!(termname, "xterm-256color", "line {line}");
        assert!(
            termtype.starts_with("kb-term"),
            "termtype must start with kb-term: {line}"
        );
        assert!(
            !features.contains("sixel"),
            "no sixel feature may be advertised: {line}"
        );
    }
    assert!(noncontrol >= 2, "anchor + viewer expected: {out}");
    // The pane got an OSC 11 reply equal to the cfg colour: the bytes
    // `rgb:1e1e/1e1e/1e1e` (the bg #1e1e1e) appear in the log as hex.
    // Under the binding grid policy (`window-size manual` + explicit
    // `resize-window`) tmux 3.7c never reads client pixel winsizes: the
    // manual branch of clients_calculate_size ignores client pixels and
    // recalculate passes 0, so the pane is answered with tmux's default
    // 16x32 cell forever, not the profile cell 9x18. Hence CSI 16t
    // answers `6;32;16t` (hex `363b33323b313674`) and CSI 14t carries
    // the pane pixel size rows*32 x cols*16 for the session grid
    // (30x100 -> 960 x 1600 below), never cols*9 x rows*18.
    let osc11 = "7267623a316531652f316531652f31653165";
    let t16 = "363b33323b313674";
    let t14_w = "31363030";
    let t14_h = "393630";
    let ok = poll_log(&log, Duration::from_secs(10), |text| {
        text.contains(osc11) && text.contains(t16) && text.contains(t14_w) && text.contains(t14_h)
    })
    .await;
    assert!(
        ok,
        "pane log must carry the OSC 11 bg reply, the 16t answer 6;32;16t and the 14t pixel size 960x1600: {}",
        read_log(&log)
    );
    // Winsize pin (behavioral): the take above moved the session to the
    // brief's 100x30 grid; the identity proof above is the OSC reply.
    // (The pane tile is checked below in the take_size test: tmux
    // derives the pane winsize from this window, one pane per window.)
    let (ok, size) = tr.tmux(
        &sock,
        &[
            "display-message",
            "-p",
            "-t",
            "kb",
            "#{window_width}x#{window_height}",
        ],
    );
    assert!(ok && size == "100x30", "window 100x30: {size}");
}

#[tokio::test(flavor = "multi_thread")]
async fn term_int_keys_reach_the_pane_unsplit() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    let (id, log) = launch_probe(&tr, "raw").await;
    dispatch_ok(
        &tr,
        Request::ViewerOpen {
            id: id.clone(),
            viewer: "web".to_string(),
        },
    )
    .await;
    let b64 = base64::engine::general_purpose::STANDARD
        .encode([0x02u8, b'%', 0x1b, b'[', b'1', b'3', b';', b'2', b'u']);
    dispatch_ok(
        &tr,
        Request::Keys {
            id: id.clone(),
            viewer: "web".to_string(),
            input: kb_term::wire::KeyInput::Bytes { bytes_b64: b64 },
        },
    )
    .await;
    // Read-boundary-invariant check: the probe logs one hex line per read,
    // and tmux may split or coalesce key writes across reads, so assert on
    // the concatenation of all lines instead of per-line membership
    // (substring matches would also fire inside longer hex, e.g. "02" in
    // "025" — the exact suffix pins order and contiguity).
    // Ctrl-B arrives as `CSI 98;5u` (kitty re-encoding: the probe asked
    // for kitty keyboard with `CSI > 4;2 m`, and the holder uses
    // `extended-keys always` + `extended-keys-format csi-u`, so tmux
    // re-encodes per the pane's requested mode per the brief's spec 8).
    // `%` stays raw. The kitty `CSI 13;2u` key passes through verbatim.
    let want = "1b5b39383b3575251b5b31333b3275";
    let ok = poll_log(&log, Duration::from_secs(10), |text| {
        let joined: String = text.lines().collect();
        joined.ends_with(want)
    })
    .await;
    assert!(ok, "keys must reach the pane verbatim: {}", read_log(&log));
    let (_, panes) = tr.tmux(
        &tr.sock(&id),
        &["list-panes", "-t", "kb", "-F", "#{pane_id}"],
    );
    assert_eq!(panes.lines().count(), 1, "still exactly one pane");
}

#[tokio::test(flavor = "multi_thread")]
async fn term_int_sgr_mouse_is_byte_identical_on_an_alt_screen_pane() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    let (id, log) = launch_probe(&tr, "altmouse").await;
    dispatch_ok(
        &tr,
        Request::ViewerOpen {
            id: id.clone(),
            viewer: "web".to_string(),
        },
    )
    .await;
    // CSI < 0;10;5 M / CSI < 0;10;5 m / CSI < 64;10;5 M in one keys call.
    let payload: Vec<u8> = [
        b"\x1b[<0;10;5M".as_slice(),
        b"\x1b[<0;10;5m".as_slice(),
        b"\x1b[<64;10;5M".as_slice(),
    ]
    .concat();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&payload);
    dispatch_ok(
        &tr,
        Request::Keys {
            id: id.clone(),
            viewer: "web".to_string(),
            input: kb_term::wire::KeyInput::Bytes { bytes_b64: b64 },
        },
    )
    .await;
    let want: String = payload.iter().map(|b| format!("{b:02x}")).collect();
    let ok = poll_log(&log, Duration::from_secs(10), |text| text.contains(&want)).await;
    assert!(
        ok,
        "SGR mouse must be byte-identical: want {want}, got {}",
        read_log(&log)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn term_int_paste_is_bracketed_only_when_the_pane_asked_and_multiline_is_refused_otherwise() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    // Pane A: bracketed on.
    let (id_a, log_a) = launch_probe(&tr, "paste-on").await;
    dispatch_ok(
        &tr,
        Request::ViewerOpen {
            id: id_a.clone(),
            viewer: "web".to_string(),
        },
    )
    .await;
    let data = dispatch_ok(
        &tr,
        Request::Paste {
            id: id_a.clone(),
            viewer: "web".to_string(),
            text: "a\nb".to_string(),
        },
    )
    .await;
    assert_eq!(data["bracketed"], true);
    assert_eq!(data["paste_only"], false);
    let ok = poll_log(&log_a, Duration::from_secs(10), |text| {
        text.contains("1b5b3230307e610a621b5b3230317e")
    })
    .await;
    assert!(ok, "bracketed paste A: {}", read_log(&log_a));
    // /x is paste_only.
    let data = dispatch_ok(
        &tr,
        Request::Paste {
            id: id_a.clone(),
            viewer: "web".to_string(),
            text: "/x".to_string(),
        },
    )
    .await;
    assert_eq!(data["paste_only"], true);
    // Pane B: bracketed off.
    let (id_b, log_b) = launch_probe(&tr, "paste-off").await;
    dispatch_ok(
        &tr,
        Request::ViewerOpen {
            id: id_b.clone(),
            viewer: "web".to_string(),
        },
    )
    .await;
    let resp = rpc::dispatch(
        &tr.runner,
        &Request::Paste {
            id: id_b.clone(),
            viewer: "web".to_string(),
            text: "a\nb".to_string(),
        },
    )
    .await;
    match resp {
        Response::Err { code, .. } => assert_eq!(code, "multi-line-refused"),
        Response::Ok { .. } => panic!("multi-line unbracketed paste must be refused"),
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        read_log(&log_b).is_empty(),
        "refused paste reaches nothing: {}",
        read_log(&log_b)
    );
    // Single-line pastes raw, no CR appended.
    dispatch_ok(
        &tr,
        Request::Paste {
            id: id_b.clone(),
            viewer: "web".to_string(),
            text: "ab".to_string(),
        },
    )
    .await;
    let ok = poll_log(&log_b, Duration::from_secs(10), |text| {
        // "ab" = 6162; a CR (0d) would make 610d62 or similar failures.
        text.contains("6162")
    })
    .await;
    assert!(ok, "raw single-line paste: {}", read_log(&log_b));
    assert!(
        !read_log(&log_b).contains("0d"),
        "no CR may be appended: {}",
        read_log(&log_b)
    );
}

/// FUPHONESEND: the runner-side paste is ONE tmux client process, so it
/// costs milliseconds, not the 0.7-1.3 s four spawns cost on a loaded host.
/// The p50 bound is the brief's 150 ms; CI is far faster than that, so the
/// bound guards against a regression to per-step spawns only loosely, and the
/// spawn count itself is pinned in `paste.rs` over the fake.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_paste_latency_p50_is_within_150ms() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    let (id, log) = launch_probe(&tr, "paste-on").await;
    dispatch_ok(
        &tr,
        Request::ViewerOpen {
            id: id.clone(),
            viewer: "web".to_string(),
        },
    )
    .await;
    let mut ms = Vec::new();
    for i in 0..15 {
        let t0 = std::time::Instant::now();
        dispatch_ok(
            &tr,
            Request::Paste {
                id: id.clone(),
                viewer: "web".to_string(),
                text: format!("line {i}\nsecond"),
            },
        )
        .await;
        ms.push(t0.elapsed().as_millis());
    }
    ms.sort_unstable();
    let p50 = ms[ms.len() / 2];
    eprintln!("FUPHONESEND runner paste ms: {ms:?} p50={p50}");
    assert!(p50 <= 150, "paste p50 {p50} ms over {ms:?}");
    // And every paste really arrived, bracketed, text intact.
    let ok = poll_log(&log, Duration::from_secs(10), |t| {
        t.contains("1b5b3230307e6c696e652031340a7365636f6e641b5b3230317e")
    })
    .await;
    assert!(ok, "last paste arrived: {}", read_log(&log));
}

#[tokio::test(flavor = "multi_thread")]
async fn term_int_enter_waits_for_quiet_and_honours_blocked() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    let (id, log) = launch_probe(&tr, "tick").await;
    dispatch_ok(
        &tr,
        Request::ViewerOpen {
            id: id.clone(),
            viewer: "web".to_string(),
        },
    )
    .await;
    // Blocked: code blocked, pane receives nothing.
    let resp = rpc::dispatch(
        &tr.runner,
        &Request::Enter {
            id: id.clone(),
            viewer: "web".to_string(),
            blocked: true,
            from_composer: false,
        },
    )
    .await;
    match resp {
        Response::Err { code, .. } => assert_eq!(code, "blocked"),
        Response::Ok { .. } => panic!("blocked enter must fail"),
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !read_log(&log).contains("0d"),
        "blocked enter writes nothing: {}",
        read_log(&log)
    );
    // Real enter: waits for quiet (last print + window). The window is
    // pinned against the probe's `stop <epoch>` (wall clock, same source
    // as here): a broken/shrunken `enter_quiet_ms` returns too early and
    // fails the lower bound. The return time stands in for the `0d`
    // write (the RPC writes it just before returning), so it must land
    // in [stop + window - 100ms, stop + window + 1500ms].
    let quiet_ms = tr.runner.cfg.enter_quiet_ms;
    assert_eq!(quiet_ms, 400, "the pinned window under test");
    dispatch_ok(
        &tr,
        Request::Enter {
            id: id.clone(),
            viewer: "web".to_string(),
            blocked: false,
            from_composer: false,
        },
    )
    .await;
    let enter_wall = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    // Wait for the probe's stop line and pin its epoch.
    let ok = poll_log(&log, Duration::from_secs(10), |text| {
        text.lines().any(|l| l.starts_with("stop "))
    })
    .await;
    assert!(ok, "probe must log its stop epoch: {}", read_log(&log));
    let stop: f64 = read_log(&log)
        .lines()
        .filter_map(|l| l.strip_prefix("stop "))
        .filter_map(|s| s.trim().parse().ok())
        .next()
        .expect("stop <epoch> line must parse");
    let delta_ms = ((enter_wall - stop) * 1000.0) as i64;
    assert!(
        delta_ms >= quiet_ms as i64 - 100 && delta_ms < quiet_ms as i64 + 1500,
        "enter must land at stop + {quiet_ms}ms +- tol (got stop+{delta_ms}ms)"
    );
    let ok = poll_log(&log, Duration::from_secs(10), |text| text.contains("0d")).await;
    assert!(ok, "0d reaches the pane: {}", read_log(&log));
}

#[tokio::test(flavor = "multi_thread")]
async fn term_int_take_size_moves_the_window_and_a_foreign_owner_is_refused() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin.clone());
    boot_runner(&tr).await;
    let (id, _log) = launch_probe(&tr, "raw").await;
    let sock = tr.sock(&id);
    // take 100x30 as `a`.
    let data = dispatch_ok(
        &tr,
        Request::TakeSize {
            id: id.clone(),
            cols: 100,
            rows: 30,
            owner: "a".to_string(),
            force: false,
        },
    )
    .await;
    assert_eq!(data["cols"].as_u64().unwrap(), 100);
    assert_eq!(data["rows"].as_u64().unwrap(), 30);
    assert_eq!(data["owner"], "a");
    let (_, size) = tr.tmux(
        &sock,
        &[
            "display-message",
            "-p",
            "-t",
            "kb",
            "#{window_width}x#{window_height}",
        ],
    );
    assert_eq!(size, "100x30", "window after take");
    // The pane tile agrees with the window (what an in-pane
    // `stty size` would print: tmux sizes the pane tty from the
    // window, one pane per window).
    let (_, pane) = tr.tmux(
        &sock,
        &[
            "display-message",
            "-p",
            "-t",
            "kb",
            "#{pane_width}x#{pane_height}",
        ],
    );
    assert_eq!(pane, "100x30", "pane tile after take");
    // Typing through an extra hidden client never moves the grid.
    dispatch_ok(
        &tr,
        Request::ViewerOpen {
            id: id.clone(),
            viewer: "extra".to_string(),
        },
    )
    .await;
    let b64 = base64::engine::general_purpose::STANDARD.encode([b'x']);
    dispatch_ok(
        &tr,
        Request::Keys {
            id: id.clone(),
            viewer: "extra".to_string(),
            input: kb_term::wire::KeyInput::Bytes { bytes_b64: b64 },
        },
    )
    .await;
    let (_, size2) = tr.tmux(
        &sock,
        &[
            "display-message",
            "-p",
            "-t",
            "kb",
            "#{window_width}x#{window_height}",
        ],
    );
    assert_eq!(size2, "100x30", "typing must not move the grid");
    // Foreign take without force: refused, size unchanged.
    let resp = rpc::dispatch(
        &tr.runner,
        &Request::TakeSize {
            id: id.clone(),
            cols: 80,
            rows: 24,
            owner: "b".to_string(),
            force: false,
        },
    )
    .await;
    match resp {
        Response::Err { code, .. } => assert_eq!(code, "grid-owned"),
        Response::Ok { .. } => panic!("foreign take must be grid-owned"),
    }
    let (_, size3) = tr.tmux(
        &sock,
        &[
            "display-message",
            "-p",
            "-t",
            "kb",
            "#{window_width}x#{window_height}",
        ],
    );
    assert_eq!(size3, "100x30", "refused take changes nothing");
    // With force: 80x24, owner b, list shows b.
    let data = dispatch_ok(
        &tr,
        Request::TakeSize {
            id: id.clone(),
            cols: 80,
            rows: 24,
            owner: "b".to_string(),
            force: true,
        },
    )
    .await;
    assert_eq!(data["owner"], "b");
    let (_, size4) = tr.tmux(
        &sock,
        &[
            "display-message",
            "-p",
            "-t",
            "kb",
            "#{window_width}x#{window_height}",
        ],
    );
    assert_eq!(size4, "80x24");
    // The grid RPC + list agree on the owner.
    let grid = dispatch_ok(&tr, Request::Grid { id: id.clone() }).await;
    assert_eq!(grid["owner"], "b");
    assert_eq!(grid["cols"].as_u64().unwrap(), 80);
    // release_size: non-owner is refused, owner clears (size unchanged).
    let resp = rpc::dispatch(
        &tr.runner,
        &Request::ReleaseSize {
            id: id.clone(),
            owner: "a".to_string(),
        },
    )
    .await;
    match resp {
        Response::Err { code, .. } => assert_eq!(code, "grid-owned"),
        Response::Ok { .. } => panic!("non-owner release must be grid-owned"),
    }
    dispatch_ok(
        &tr,
        Request::ReleaseSize {
            id: id.clone(),
            owner: "b".to_string(),
        },
    )
    .await;
    let grid = dispatch_ok(&tr, Request::Grid { id: id.clone() }).await;
    assert_eq!(grid["owner"], serde_json::Value::Null);
    assert_eq!(
        grid["cols"].as_u64().unwrap(),
        80,
        "release must not resize"
    );
    // Re-take so the restart check below still finds an owner.
    dispatch_ok(
        &tr,
        Request::TakeSize {
            id: id.clone(),
            cols: 80,
            rows: 24,
            owner: "b".to_string(),
            force: false,
        },
    )
    .await;
    // The owner survives a runner restart (read from `@kb_owner_grid`):
    // a fresh in-process runner with no memory of this session reads the
    // same owner back out of the holder. Checked BEFORE dropping `tr`,
    // because the TestRunner drop guard kills the holder server (which
    // would erase the very state under test).
    let run_dir = tr.runner.cfg.run_dir.clone();
    let runner2 = kb_term::runner::Runner::direct(kb_term::runner::RunnerConfig::test_config(
        run_dir.clone(),
        tmux_bin.clone(),
        common::conf_path(),
    ));
    let owned = runner2.session_live(&id).await;
    assert!(owned);
    let state = kb_term::runner::grid::grid_state(&runner2.tmux, &runner2.holder_socket(&id))
        .await
        .unwrap();
    assert_eq!(state.owner, Some("b".to_string()));
    let _ = std::process::Command::new(&tmux_bin)
        .arg("-S")
        .arg(run_dir.join("s").join(format!("{id}.sock")))
        .arg("kill-server")
        .output();
}

#[tokio::test(flavor = "multi_thread")]
async fn term_int_legacy_resize_obeys_ownership_and_updates_viewers() {
    // The legacy `resize{id,cols,rows}` RPC carries no owner claim: it
    // must refuse while an owner is recorded (`grid-owned`, window and
    // viewer ptys untouched), and after a release it must move the
    // window AND the anchor + viewer pty winsizes (cells + pixels).
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    let (id, _log) = launch_probe(&tr, "raw").await;
    let sock = tr.sock(&id);
    dispatch_ok(
        &tr,
        Request::ViewerOpen {
            id: id.clone(),
            viewer: "web".to_string(),
        },
    )
    .await;
    // Take 100x30 as `a` (anchor + viewer at 900x540).
    dispatch_ok(
        &tr,
        Request::TakeSize {
            id: id.clone(),
            cols: 100,
            rows: 30,
            owner: "a".to_string(),
            force: false,
        },
    )
    .await;
    // Legacy resize while owned: refused, nothing moves.
    let resp = rpc::dispatch(
        &tr.runner,
        &Request::Resize {
            id: id.clone(),
            cols: 80,
            rows: 24,
        },
    )
    .await;
    match resp {
        Response::Err { code, .. } => assert_eq!(code, "grid-owned"),
        Response::Ok { .. } => panic!("legacy resize under an owner must be grid-owned"),
    }
    assert_eq!(
        window_size(&tr, &sock),
        (100, 30),
        "refused resize moves nothing"
    );
    assert_eq!(
        tr.runner
            .viewer_winsize(&id, "web")
            .await
            .expect("viewer present")
            .expect("viewer winsize_of must succeed"),
        (100, 30, 900, 540),
        "refused resize leaves the viewer pty at 100x30"
    );
    // Release by the owner, then legacy resize applies everywhere.
    dispatch_ok(
        &tr,
        Request::ReleaseSize {
            id: id.clone(),
            owner: "a".to_string(),
        },
    )
    .await;
    dispatch_ok(
        &tr,
        Request::Resize {
            id: id.clone(),
            cols: 80,
            rows: 24,
        },
    )
    .await;
    assert_eq!(
        window_size(&tr, &sock),
        (80, 24),
        "legacy resize moves the window"
    );
    assert_eq!(
        tr.runner
            .anchor_winsize(&id)
            .await
            .expect("anchor present")
            .expect("anchor winsize_of must succeed"),
        (80, 24, 720, 432),
        "legacy resize updates the anchor pty"
    );
    assert_eq!(
        tr.runner
            .viewer_winsize(&id, "web")
            .await
            .expect("viewer present")
            .expect("viewer winsize_of must succeed"),
        (80, 24, 720, 432),
        "legacy resize updates the viewer pty (cells + pixel fields)"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn term_int_runner_restart_readopts_a_responder_anchor() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let dir = tempfile::TempDir::new_in("/tmp").unwrap();
    let run_dir = dir.path().join("run");
    std::fs::create_dir_all(run_dir.join("s")).unwrap();
    std::fs::create_dir_all(run_dir.join("runner")).unwrap();
    let cfg1 = {
        let mut cfg = kb_term::runner::RunnerConfig::test_config(
            run_dir.clone(),
            tmux_bin.clone(),
            common::conf_path(),
        );
        cfg.tap_bin = Some(fixture("fake_tap.sh"));
        cfg.require_tap = true;
        cfg.allow_verbatim_probe = true;
        cfg
    };
    let a = kb_term::runner::Runner::direct(cfg1);
    ensure_layout(&a.cfg).await.unwrap();
    check_tmux_version(&a.tmux, "3.7c").await.unwrap();
    adopt_anchors(&a).await.unwrap();
    let cwd = dir.path().to_string_lossy().into_owned();
    let req = common::launch_req(vec!["/bin/cat".to_string()], cwd);
    let (id, _pane) = match rpc::dispatch(&a, &req).await {
        Response::Ok { data } => (
            data["id"].as_str().unwrap().to_string(),
            data["pane_pid"].as_u64().unwrap() as u32,
        ),
        Response::Err { code, message } => panic!("launch failed ({code}): {message}"),
    };
    // Stop the runner (drop everything it owns, closing the masters).
    drop(a);
    tokio::time::sleep(Duration::from_millis(500)).await;
    // Start the runner again; the session and harness pane survive.
    let cfg2 = {
        let mut cfg = kb_term::runner::RunnerConfig::test_config(
            run_dir.clone(),
            tmux_bin.clone(),
            common::conf_path(),
        );
        cfg.tap_bin = Some(fixture("fake_tap.sh"));
        cfg.require_tap = true;
        cfg.allow_verbatim_probe = true;
        cfg
    };
    let b = kb_term::runner::Runner::direct(cfg2);
    ensure_layout(&b.cfg).await.unwrap();
    check_tmux_version(&b.tmux, "3.7c").await.unwrap();
    adopt_anchors(&b).await.unwrap();
    // Within a bounded wait a non-control client with termtype kb-term
    // exists again; the identity assertions from the first test hold.
    let sock = b.holder_socket(&id);
    let tmux = tmux_bin.clone();
    let ok = poll_until(Duration::from_secs(10), || {
        let tmux = tmux.clone();
        let sock = sock.clone();
        async move {
            let out = std::process::Command::new(&tmux)
                .arg("-S")
                .arg(&sock)
                .arg("list-clients")
                .arg("-F")
                .arg("#{client_control_mode} #{client_termtype}")
                .output();
            match out {
                Ok(o) if o.status.success() => {
                    String::from_utf8_lossy(&o.stdout).lines().any(|l| {
                        let mut p = l.split_whitespace();
                        p.next() == Some("0") && p.next().unwrap_or("").starts_with("kb-term")
                    })
                }
                _ => false,
            }
        }
    })
    .await;
    assert!(ok, "a kb-term responder anchor must reappear");
    let _ = std::process::Command::new(&tmux_bin)
        .arg("-S")
        .arg(&sock)
        .arg("kill-server")
        .output();
}
#[tokio::test(flavor = "multi_thread")]
async fn term_int_restart_restores_viewers_and_paste_only() {
    // The viewer set and paste_only flag are durable (holder options),
    // so a runner restart re-opens the recorded viewers and forgets no
    // guard. Proves: after a restart with NO ViewerOpen RPC, the
    // viewer exists and keys work; paste_only still gates composer
    // Enter. Without persistence this fails (no-viewer / paste-only
    // forgotten).
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let dir = tempfile::TempDir::new_in("/tmp").unwrap();
    let run_dir = dir.path().join("run");
    std::fs::create_dir_all(run_dir.join("s")).unwrap();
    std::fs::create_dir_all(run_dir.join("runner")).unwrap();
    let mk_cfg = || {
        let mut cfg = kb_term::runner::RunnerConfig::test_config(
            run_dir.clone(),
            tmux_bin.clone(),
            common::conf_path(),
        );
        cfg.tap_bin = Some(fixture("fake_tap.sh"));
        cfg.require_tap = true;
        cfg.allow_verbatim_probe = true;
        cfg
    };
    let a = kb_term::runner::Runner::direct(mk_cfg());
    ensure_layout(&a.cfg).await.unwrap();
    check_tmux_version(&a.tmux, "3.7c").await.unwrap();
    adopt_anchors(&a).await.unwrap();
    let log = dir.path().join("paste.log");
    let argv = vec![
        python3_bin(),
        "-I".to_string(),
        fixture("pane_probe.py").to_string_lossy().into_owned(),
        "paste-on".to_string(),
        log.to_string_lossy().into_owned(),
    ];
    let cwd = dir.path().to_string_lossy().into_owned();
    let req = common::launch_req(argv, cwd);
    let id = match rpc::dispatch(&a, &req).await {
        Response::Ok { data } => data["id"].as_str().unwrap().to_string(),
        Response::Err { code, message } => panic!("launch failed ({code}): {message}"),
    };
    match rpc::dispatch(
        &a,
        &Request::ViewerOpen {
            id: id.clone(),
            viewer: "web".to_string(),
        },
    )
    .await
    {
        Response::Ok { .. } => {}
        Response::Err { code, message } => panic!("viewer_open failed ({code}): {message}"),
    }
    match rpc::dispatch(
        &a,
        &Request::Paste {
            id: id.clone(),
            viewer: "web".to_string(),
            text: "/help".to_string(),
        },
    )
    .await
    {
        Response::Ok { data } => assert_eq!(data["paste_only"], true),
        Response::Err { code, message } => panic!("paste failed ({code}): {message}"),
    }
    assert!(a.has_viewer(&id, "web").await);
    assert!(a.paste_only(&id).await);
    // Stop the runner (drop everything it owns, closing the masters).
    drop(a);
    tokio::time::sleep(Duration::from_millis(500)).await;
    // Start the runner again: adoption re-opens the recorded viewers
    // and the paste_only guard is still there — no ViewerOpen RPC.
    let b = kb_term::runner::Runner::direct(mk_cfg());
    ensure_layout(&b.cfg).await.unwrap();
    check_tmux_version(&b.tmux, "3.7c").await.unwrap();
    adopt_anchors(&b).await.unwrap();
    assert!(
        b.has_viewer(&id, "web").await,
        "the recorded viewer must be re-opened by adoption"
    );
    assert!(
        b.paste_only(&id).await,
        "paste_only must survive the restart"
    );
    // Composer Enter is still paste-gated.
    match rpc::dispatch(
        &b,
        &Request::Enter {
            id: id.clone(),
            viewer: "web".to_string(),
            blocked: false,
            from_composer: true,
        },
    )
    .await
    {
        Response::Err { code, .. } => assert_eq!(code, "paste-only"),
        Response::Ok { .. } => panic!("composer enter must stay paste-only after restart"),
    }
    // The re-opened viewer types (bounded; the probe logs raw input).
    let b64 = base64::engine::general_purpose::STANDARD.encode([b'x']);
    match rpc::dispatch(
        &b,
        &Request::Keys {
            id: id.clone(),
            viewer: "web".to_string(),
            input: kb_term::wire::KeyInput::Bytes { bytes_b64: b64 },
        },
    )
    .await
    {
        Response::Ok { .. } => {}
        Response::Err { code, message } => {
            panic!("keys through the re-opened viewer must work ({code}): {message}")
        }
    }
    let _ = std::process::Command::new(&tmux_bin)
        .arg("-S")
        .arg(b.holder_socket(&id))
        .arg("kill-server")
        .output();
}

#[tokio::test(flavor = "multi_thread")]
async fn term_int_viewers_are_drained_and_never_slow_the_pane() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin.clone());
    boot_runner(&tr).await;
    let (id, _log) = launch_probe(&tr, "flood").await;
    for v in ["v1", "v2", "v3"] {
        dispatch_ok(
            &tr,
            Request::ViewerOpen {
                id: id.clone(),
                viewer: v.to_string(),
            },
        )
        .await;
    }
    // The flood must still reach pane death (viewers never block the pane).
    let sock = tr.sock(&id);
    let tmux = tmux_bin.clone();
    let dead = poll_until(Duration::from_secs(20), || {
        let tmux = tmux.clone();
        let sock = sock.clone();
        async move {
            let out = std::process::Command::new(&tmux)
                .arg("-S")
                .arg(&sock)
                .arg("display-message")
                .arg("-p")
                .arg("-t")
                .arg("kb")
                .arg("#{pane_dead}")
                .output();
            matches!(out, Ok(o) if o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "1")
        }
    })
    .await;
    assert!(dead, "flood pane must die (remain-on-exit)");
    for v in ["v1", "v2", "v3"] {
        let stats = tr.runner.viewer_stats(&id, v).await;
        assert!(stats.is_some(), "viewer {v} must exist");
        let (drained, answered) = stats.unwrap();
        assert!(drained > 0, "viewer {v} must have drained output");
        assert!(
            answered > 0,
            "viewer {v} pump must have answered tmux queries: {answered}"
        );
    }
    let anchor = tr.runner.anchor_stats(&id).await;
    assert!(anchor.is_some() && anchor.unwrap().0 > 0);
    assert!(
        anchor.unwrap().1 > 0,
        "anchor pump must have answered tmux queries"
    );
    // Closing a viewer removes it from list-clients. The drop path
    // SIGTERMs (does not SIGHUP/close the master synchronously and does
    // not reap inline), so poll until the pid leaves before asserting.
    use std::collections::HashSet;
    let (_, before) = tr.tmux(&sock, &["list-clients", "-F", "#{client_pid}"]);
    let before: HashSet<&str> = before.lines().collect();
    dispatch_ok(
        &tr,
        Request::ViewerClose {
            id: id.clone(),
            viewer: "v1".to_string(),
        },
    )
    .await;
    let sock2 = sock.clone();
    let tmux_bin2 = tmux_bin.clone();
    let n_before = before.len();
    let gone = poll_until(Duration::from_secs(10), || {
        let sock = sock2.clone();
        let tmux = tmux_bin2.clone();
        async move {
            let out = std::process::Command::new(&tmux)
                .arg("-S")
                .arg(&sock)
                .arg("list-clients")
                .arg("-F")
                .arg("#{client_pid}")
                .output();
            match out {
                Ok(o) if o.status.success() => {
                    String::from_utf8_lossy(&o.stdout).lines().count() < n_before
                }
                _ => false,
            }
        }
    })
    .await;
    assert!(gone, "closed viewer must leave list-clients within 10s");
    assert!(!tr.runner.has_viewer(&id, "v1").await);
    assert!(tr.runner.has_viewer(&id, "v2").await);
}

#[tokio::test(flavor = "multi_thread")]
async fn term_int_anchor_death_closes_viewers_promptly_without_an_rpc() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin.clone());
    boot_runner(&tr).await;
    let (id, _log) = launch_probe(&tr, "raw").await;
    dispatch_ok(
        &tr,
        Request::ViewerOpen {
            id: id.clone(),
            viewer: "web".to_string(),
        },
    )
    .await;
    assert!(tr.runner.has_viewer(&id, "web").await);
    // Kill the anchor client (its pid is the @kb_anchor_pid option).
    let anchor_pid = discovery::anchor_pid(&tr.runner, &id)
        .await
        .expect("anchor pid must be recorded");
    let _ = std::process::Command::new("kill")
        .arg("-9")
        .arg(anchor_pid.to_string())
        .status();
    // The anchor pump reports closed within a bounded wait.
    let sock = tr.sock(&id);
    let tmux = tmux_bin.clone();
    let sock2 = sock.clone();
    let closed = poll_until(Duration::from_secs(10), || {
        let tmux = tmux.clone();
        let sock = sock2.clone();
        async move {
            let out = std::process::Command::new(&tmux)
                .arg("-S")
                .arg(&sock)
                .arg("list-clients")
                .arg("-F")
                .arg("#{client_pid}")
                .output();
            match out {
                Ok(o) if o.status.success() => !String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l.trim() == anchor_pid.to_string()),
                _ => false,
            }
        }
    })
    .await;
    assert!(closed, "killed anchor must leave list-clients");
    // The anchor-closed watcher (armed at store_anchor) must close the
    // viewers promptly on the is_closed() transition, with NO further
    // RPC of any kind: poll has_viewer until it reports gone.
    let gone = poll_until(Duration::from_secs(10), || async {
        !tr.runner.has_viewer(&id, "web").await
    })
    .await;
    let reason = tr.runner.anchor_close_reason(&id).await;
    assert!(
        gone,
        "anchor death must close viewers promptly without any RPC (close reason: {reason:?})"
    );
}
/// Process-env guard: sets vars now and removes them on drop, so a
/// mid-test panic never leaks dirty env into a later test (this binary
/// runs under `cargo test`, i.e. as threads of one process).
struct EnvGuard(Vec<&'static str>);

impl EnvGuard {
    fn set(vars: &[(&'static str, &'static str)]) -> Self {
        for (k, v) in vars {
            std::env::set_var(k, v);
        }
        EnvGuard(vars.iter().map(|(k, _)| *k).collect())
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for k in &self.0 {
            std::env::remove_var(k);
        }
    }
}

/// A dirty runner env (`KITTY_WINDOW_ID`, `TERM_PROGRAM`, `GHOSTTY_FOO`)
/// must not reach the pane through the production dispatch path. This
/// pins the whole path (holder and tmux exec `env_clear`, plus the
/// wrapper's unset prelude); it is NOT a prelude-only pin. The prelude
/// itself is pinned by the executed-script unit test in `launch.rs`.
/// The pane shell is the non-login `/bin/sh -c`.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_server_env_defence_via_dispatch() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let _env = EnvGuard::set(&[
        ("KITTY_WINDOW_ID", "1"),
        ("TERM_PROGRAM", "x"),
        ("GHOSTTY_FOO", "1"),
    ]);
    let tr = TestRunner::new(tmux_bin.clone());
    // `-c` is a forbidden argv element even under the verbatim probe, so
    // the fixture program is a script file run by `/bin/sh`.
    let script = tr.dir.path().join("env_then_sleep.sh");
    std::fs::write(&script, "/usr/bin/env; exec sleep 300\n").unwrap();
    let (id, _pid) = tr
        .launch(vec![
            "/bin/sh".to_string(),
            script.to_string_lossy().into_owned(),
        ])
        .await;
    let sock = tr.sock(&id);
    let mut captured = String::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        let (ok, out) = tr.tmux(&sock, &["capture-pane", "-p", "-t", "kb"]);
        if ok {
            captured = out;
            if captured.contains("KB_TERM_ID=") {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    for name in ["KITTY_WINDOW_ID=", "TERM_PROGRAM=", "GHOSTTY_FOO="] {
        assert!(
            !captured.contains(name),
            "defence leaked {name} via dispatch; pane env:\n{captured}"
        );
    }
    assert!(
        captured.contains(&format!("KB_TERM_ID={id}")),
        "KB_TERM_ID present; pane env:\n{captured}"
    );
    assert!(
        captured.contains("TMUX="),
        "TMUX present; pane env:\n{captured}"
    );
    assert!(
        captured.contains("TERM="),
        "TERM present; pane env:\n{captured}"
    );
}

/// Dirty-runner holder cleanliness (Spec 2b): seed the runner process
/// env with `KITTY_WINDOW_ID`, `WEZTERM_PANE` and a `SECRET` value,
/// launch via dispatch, and assert the pane env equals the plan env
/// plus tmux-supplied `TMUX`/`TERM` — no secret, no outer-terminal
/// identity leaks through the holder or the tmux exec path (both
/// `env_clear` + `LANG`/`HOME`).
#[tokio::test(flavor = "multi_thread")]
async fn term_int_dirty_runner_env_does_not_leak_to_pane() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let _env = EnvGuard::set(&[
        ("KITTY_WINDOW_ID", "dirty"),
        ("WEZTERM_PANE", "dirty"),
        ("KB_SYNTH_SECRET", "synthetic-secret-value"),
    ]);
    let tr = TestRunner::new(tmux_bin.clone());
    // `-c` is a forbidden argv element even under the verbatim probe, so
    // the fixture program is a script file run by `/bin/sh`.
    let script = tr.dir.path().join("env_then_sleep.sh");
    std::fs::write(&script, "/usr/bin/env; exec sleep 300\n").unwrap();
    let (id, _pid) = tr
        .launch(vec![
            "/bin/sh".to_string(),
            script.to_string_lossy().into_owned(),
        ])
        .await;
    let sock = tr.sock(&id);
    let mut captured = String::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        let (ok, out) = tr.tmux(&sock, &["capture-pane", "-p", "-t", "kb"]);
        if ok {
            captured = out;
            if captured.contains("KB_TERM_ID=") {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        !captured.contains("synthetic-secret-value"),
        "secret leaked to pane; pane env:\n{captured}"
    );
    assert!(
        !captured.contains("KB_SYNTH_SECRET"),
        "secret name leaked; pane env:\n{captured}"
    );
    assert!(
        !captured.contains("WEZTERM_PANE="),
        "WEZTERM_PANE leaked; pane env:\n{captured}"
    );
    // The pane carries the plan identity and the allowlisted HOME.
    assert!(
        captured.contains(&format!("KB_TERM_ID={id}")),
        "KB_TERM_ID present; pane env:\n{captured}"
    );
    assert!(
        captured.contains("HOME="),
        "HOME (allowlisted) present; pane env:\n{captured}"
    );
    // tmux supplies these itself — never stripped.
    assert!(captured.contains("TMUX="), "TMUX present;\n{captured}");
    assert!(captured.contains("TERM="), "TERM present;\n{captured}");
}

/// The display reaches the program through a real tmux, which by itself takes
/// `WAYLAND_DISPLAY` away from every pane (`update-environment`).
#[tokio::test(flavor = "multi_thread")]
async fn term_int_a_program_in_the_pane_gets_the_desk() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let mut tr = TestRunner::new(tmux_bin);
    let socket = tr.dir.path().join("w");
    let _open = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let systemctl = tr.dir.path().join("systemctl");
    write_script(
        &systemctl,
        format!(
            "#!/bin/sh\necho OTHER=synthetic\necho WAYLAND_DISPLAY={}\n",
            socket.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&systemctl, std::fs::Permissions::from_mode(0o755)).unwrap();
    tr.runner.cfg.desktop_windows = true;
    tr.runner.cfg.systemctl_bin = systemctl;
    let script = tr.dir.path().join("env_to_file.sh");
    let (part, seen) = (tr.dir.path().join("part"), tr.dir.path().join("seen"));
    std::fs::write(
        &script,
        format!(
            "/usr/bin/env > {0}; mv {0} {1}; exec sleep 300\n",
            part.display(),
            seen.display()
        ),
    )
    .unwrap();
    tr.launch(vec![
        "/bin/sh".to_string(),
        script.to_string_lossy().into_owned(),
    ])
    .await;
    assert!(poll_until(Duration::from_secs(10), || async { seen.exists() }).await);
    let env = std::fs::read_to_string(&seen).unwrap();
    let has = |line: String| env.lines().any(|l| l == line);
    assert!(
        has(format!("WAYLAND_DISPLAY={}", socket.display())),
        "{env}"
    );
    assert!(has("XDG_SESSION_TYPE=wayland".to_string()), "{env}");
    assert!(!env.contains("OTHER="), "{env}");
}

/// FUATTACHOWN: the runner's input gate. A viewer that is a local attach
/// (`local:<pid>`) may type only while it owns the grid or nobody does; once
/// another owner (the web relay) holds the grid its keys and pastes are
/// refused `grid-owned`. A web viewer is never refused, whoever owns the grid.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_a_local_viewer_never_types_over_another_grid_owner() {
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    let (id, log) = launch_probe(&tr, "raw").await;
    for viewer in ["web", "local:4242"] {
        dispatch_ok(
            &tr,
            Request::ViewerOpen {
                id: id.clone(),
                viewer: viewer.to_string(),
            },
        )
        .await;
    }
    let keys = |viewer: &str, bytes: &[u8]| Request::Keys {
        id: id.clone(),
        viewer: viewer.to_string(),
        input: kb_term::wire::KeyInput::Bytes {
            bytes_b64: base64::engine::general_purpose::STANDARD.encode(bytes),
        },
    };
    let take = |owner: &str| Request::TakeSize {
        id: id.clone(),
        cols: 100,
        rows: 30,
        owner: owner.to_string(),
        force: false,
    };
    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
    let seen = |bytes: &[u8]| {
        let want = hex(bytes);
        let log = log.clone();
        async move {
            poll_log(&log, Duration::from_secs(10), |t| {
                t.lines().collect::<String>().contains(&want)
            })
            .await
        }
    };

    // No owner at all: a local viewer's keys pass (grid-free behaviour).
    dispatch_ok(&tr, keys("local:4242", b"AAAA")).await;
    assert!(seen(b"AAAA").await, "free grid: {}", read_log(&log));

    // The local viewer owns the grid: its keys pass.
    dispatch_ok(&tr, take("local:4242")).await;
    dispatch_ok(&tr, keys("local:4242", b"BBBB")).await;
    assert!(seen(b"BBBB").await, "own grid: {}", read_log(&log));

    // The web takes it: the local viewer is refused, the web viewer passes.
    dispatch_ok(&tr, take("kb-term")).await;
    for req in [
        keys("local:4242", b"CCCC"),
        Request::Paste {
            id: id.clone(),
            viewer: "local:4242".to_string(),
            text: "PPPP".to_string(),
        },
    ] {
        match rpc::dispatch(&tr.runner, &req).await {
            Response::Err { code, message } => {
                assert_eq!(code, "grid-owned", "{message}");
                assert!(
                    message.contains("kb-term"),
                    "owner in the message: {message}"
                );
            }
            Response::Ok { .. } => panic!("a local viewer typed over the web owner: {req:?}"),
        }
    }
    dispatch_ok(&tr, keys("web", b"DDDD")).await;
    assert!(seen(b"DDDD").await, "web viewer: {}", read_log(&log));
    let text = read_log(&log).lines().collect::<String>();
    assert!(
        !text.contains(&hex(b"CCCC")),
        "the refused key never reached the pane: {text}"
    );
}

/// What a `look` probe read so far: how often it was told light and dark, and
/// how often it was answered with the light and the dark background.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Heard {
    told: [usize; 2],
    answered: [usize; 2],
}

fn heard(log: &std::path::Path) -> Heard {
    // A sequence may be split between two reads, which are two lines.
    let bytes: String = read_log(log).lines().collect();
    let count = |text: &str| {
        let hex: String = text.bytes().map(|b| format!("{b:02x}")).collect();
        bytes.matches(&hex).count()
    };
    Heard {
        told: [count("[?997;2n"), count("[?997;1n")],
        answered: [
            count("]11;rgb:f3f3/f1f1/ecec"),
            count("]11;rgb:1e1e/1e1e/1e1e"),
        ],
    }
}

/// TERMLOOK: a program in a light terminal is answered light from its first
/// question, a change reaches it exactly once with the right answer behind it,
/// and both hold after another runner took over.
#[tokio::test(flavor = "multi_thread")]
async fn term_int_the_look_is_answered_from_the_start_and_said_once_per_change() {
    use kb_term::runner::tmux::Tmux;
    use kb_term::wire::Look;
    let Some(tmux_bin) = require_tmux() else {
        return;
    };
    let tr = TestRunner::new(tmux_bin);
    boot_runner(&tr).await;
    let log = probe_log(tr.dir.path(), "look");
    let argv = vec![
        python3_bin(),
        "-I".to_string(),
        fixture("pane_probe.py").to_string_lossy().into_owned(),
        "look".to_string(),
        log.to_string_lossy().into_owned(),
    ];
    let mut req = common::launch_req(argv, tr.dir.path().to_string_lossy().into_owned());
    if let Request::Launch { look, .. } = &mut req {
        *look = Some(Look::Light);
    }
    let launched = dispatch_ok(&tr, req).await;
    let id = launched["id"].as_str().unwrap().to_string();
    let answered = poll_until(Duration::from_secs(5), || async {
        heard(&log).answered[0] > 0
    })
    .await;
    assert!(answered, "the first question has a light answer");

    dispatch_ok(
        &tr,
        Request::ViewerOpen {
            id: id.clone(),
            viewer: "web".to_string(),
        },
    )
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut want = heard(&log);
    assert_eq!((want.told[1], want.answered[1]), (0, 0), "never dark");

    let set = |look: Look| Request::SetLook {
        id: id.clone(),
        look,
    };
    for look in [Look::Dark, Look::Light, Look::Dark, Look::Light] {
        let data = dispatch_ok(&tr, set(look)).await;
        assert_eq!(
            data,
            serde_json::json!({"look": look.as_str(), "changed": true})
        );
        let kind = usize::from(look == Look::Dark);
        want.told[kind] += 1;
        want.answered[kind] += 1;
        poll_until(Duration::from_secs(5), || async { heard(&log) == want }).await;
        assert_eq!(heard(&log), want, "after {look:?}");
    }
    // The look it already has is no message.
    let data = dispatch_ok(&tr, set(Look::Light)).await;
    assert_eq!(data["changed"], false);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(heard(&log), want);

    // Another runner takes over, as after an update.
    tr.runner.close_viewers_for_all().await;
    drop(tr.runner.take_anchor(&id).await);
    let next = kb_term::runner::Runner::direct(tr.runner.cfg.clone());
    adopt_anchors(&next).await.unwrap();
    let row = discovery::list_sessions(&next)
        .await
        .into_iter()
        .find(|e| e.id == id)
        .unwrap();
    // The probe runs under omp's name, which follows.
    assert_eq!((row.look, row.look_follows), (Some(Look::Light), true));
    assert!(!next.client_colours(&id).await.dark, "the anchor is light");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let before = heard(&log);
    assert_eq!(
        (before.told[1], before.answered[1]),
        (want.told[1], want.answered[1]),
        "the change of runner says nothing dark"
    );
    match rpc::dispatch(&next, &set(Look::Dark)).await {
        Response::Ok { data } => assert_eq!(data["changed"], true),
        Response::Err { code, message } => panic!("set_look failed ({code}): {message}"),
    }
    want = before;
    want.told[1] += 1;
    want.answered[1] += 1;
    poll_until(Duration::from_secs(5), || async { heard(&log) == want }).await;
    assert_eq!(heard(&log), want);

    // Without its anchor nobody can tell the program: an error, no new word.
    next.close_viewers_for_all().await;
    drop(next.take_anchor(&id).await);
    match rpc::dispatch(&next, &set(Look::Light)).await {
        Response::Err { code, .. } => assert_eq!(code, "tmux-failed"),
        Response::Ok { data } => panic!("nobody was told, but: {data}"),
    }
    let sock = next.holder_socket(&id);
    let word = next
        .tmux
        .run(&sock, &["show-options", "-gqv", "@kb_look"], None)
        .await
        .unwrap();
    assert_eq!(word.stdout.trim(), "dark");

    // A pane that kept the report of the other look is put right when a
    // runner starts: the pane's report would win over the new anchor.
    let word = ["set-option", "-g", "@kb_look", "light"];
    assert!(next.tmux.run(&sock, &word, None).await.unwrap().ok);
    let third = kb_term::runner::Runner::direct(tr.runner.cfg.clone());
    adopt_anchors(&third).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let before = heard(&log);
    let asked = third
        .tmux
        .run(&sock, &["send-keys", "-t", "kb", "q"], None)
        .await
        .unwrap();
    assert!(asked.ok, "{}", asked.stderr);
    poll_until(Duration::from_secs(5), || async {
        heard(&log).answered != before.answered
    })
    .await;
    assert_eq!(
        heard(&log).answered,
        [before.answered[0] + 1, want.answered[1]],
        "light, and never dark again"
    );
}
