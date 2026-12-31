//! Launch-profile tests (`profiles_*`). No harness is ever run; all
//! fixtures synthetic. The tmux-needing login-defence test lives in
//! the `integration` binary (`term_int_login_profile_...`), the only
//! test binary the term-int CI job runs with a real tmux.

use kb_term::profiles::{self, PlanError, PlanRequest};
use kb_term::wire::Renderer;

fn base_env() -> Vec<(String, String)> {
    vec![
        ("HOME".into(), "/home/x".into()),
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("LANG".into(), "C.UTF-8".into()),
        ("USER".into(), "u".into()),
    ]
}

/// A plan request in a (created-but-empty) run dir.
fn request<'a>(
    harness: &'a str,
    run_dir: &'a std::path::Path,
    env: &'a [(String, String)],
) -> PlanRequest<'a> {
    PlanRequest {
        harness,
        term_id: "abc123",
        resume_sid: None,
        handoff_from: None,
        renderer: None,
        cwd: "/w/x",
        job_ulid: None,
        run_dir,
        base_env: env,
        extra_passthrough: &[],
        rules: None,
        model: None,
        auto_theme: false,
    }
}

#[test]
fn profiles_env_is_allowlist_only() {
    let dir = tempfile::tempdir().unwrap();
    let env: Vec<(String, String)> = vec![
        ("KITTY_WINDOW_ID".into(), "1".into()),
        ("GHOSTTY_RESOURCES_DIR".into(), "/r".into()),
        ("WEZTERM_PANE".into(), "2".into()),
        ("TERM_PROGRAM".into(), "x".into()),
        ("LC_TERMINAL".into(), "t".into()),
        ("ZELLIJ_SESSION_NAME".into(), "z".into()),
        ("TMUX".into(), "/t,1,2".into()),
        ("TERM".into(), "tmux-256color".into()),
        ("FOO_SECRET".into(), "s".into()),
        ("HOME".into(), "/home/u".into()),
    ];
    let plan = profiles::plan(&request("claude", dir.path(), &env)).unwrap();
    assert_eq!(
        plan.env,
        vec![
            (
                "CLAUDE_CODE_DISABLE_ALTERNATE_SCREEN".to_string(),
                "1".to_string()
            ),
            ("CLAUDE_CODE_TMUX_TRUECOLOR".to_string(), "1".to_string()),
            ("HOME".to_string(), "/home/u".to_string()),
            ("KB_TERM_ID".to_string(), "abc123".to_string()),
        ]
    );
    // TMUX/TERM absent from the plan env (tmux supplies them); the
    // LC_TERMINAL prefix trap did not forward anything.
    assert!(plan.env.iter().all(|(k, _)| k != "TMUX" && k != "TERM"));
}

#[test]
fn profiles_extra_passthrough_rejects_forbidden_names() {
    let dir = tempfile::tempdir().unwrap();
    let env = base_env();
    for bad in [
        "GHOSTTY_X",
        "lowercase",
        "TERM_PROGRAM",
        "TMUX",
        "KB_SESSION_ID",
        "PI_FORCE_IMAGE_PROTOCOL",
        "PI_CONFIG_FILES",
        "PI_IMAGE_PROTOCOL",
        "CLAUDE_CODE_DISABLE_ALTERNATE_SCREEN",
        "CLAUDE_CODE_NO_FLICKER",
        "CLAUDE_CODE_TMUX_TRUECOLOR",
        "PLAYWRIGHT_MCP_CDP_ENDPOINT",
        "KB_TERM_AUTO_THEME",
    ] {
        let mut req = request("claude", dir.path(), &env);
        let names = vec![bad.to_string()];
        req.extra_passthrough = &names;
        assert!(
            matches!(profiles::plan(&req), Err(PlanError::ForbiddenEnvName(name)) if name == bad),
            "passthrough {bad}"
        );
    }
    // An allowed name is copied from base_env.
    let mut env = base_env();
    env.push(("KB_CAPTURE_SPOOL".into(), "/spool".into()));
    let names = vec!["KB_CAPTURE_SPOOL".to_string()];
    let mut req = request("claude", dir.path(), &env);
    req.extra_passthrough = &names;
    let plan = profiles::plan(&req).unwrap();
    assert!(plan
        .env
        .contains(&("KB_CAPTURE_SPOOL".to_string(), "/spool".to_string())));
    // A missing name is skipped silently.
    let names = vec!["KB_BIN_DIR".to_string()];
    let mut req = request("claude", dir.path(), &env);
    req.extra_passthrough = &names;
    let plan = profiles::plan(&req).unwrap();
    assert!(plan.env.iter().all(|(k, _)| k != "KB_BIN_DIR"));
}

#[test]
fn profiles_unset_lists_never_name_tmux_owned_vars() {
    let dir = tempfile::tempdir().unwrap();
    let env: Vec<(String, String)> = vec![
        ("GHOSTTY_RESOURCES_DIR".into(), "/r".into()),
        ("ZELLIJ_SESSION_NAME".into(), "z".into()),
        ("TERM_PROGRAM".into(), "x".into()),
        ("TMUX".into(), "/t,1,2".into()),
        ("TMUX_PANE".into(), "%1".into()),
        ("HOME".into(), "/home/u".into()),
    ];
    let plan = profiles::plan(&request("omp", dir.path(), &env)).unwrap();
    // Every forbidden exact name is present.
    for name in profiles::env::FORBIDDEN_EXACT {
        assert!(
            plan.unset_after_login.contains(&name.to_string()),
            "unset list missing {name}"
        );
    }
    // Concrete forbidden-prefixed names in base_env are present.
    assert!(plan
        .unset_after_login
        .contains(&"GHOSTTY_RESOURCES_DIR".to_string()));
    assert!(plan
        .unset_after_login
        .contains(&"ZELLIJ_SESSION_NAME".to_string()));
    // Never a tmux-owned name.
    for name in ["TMUX", "TMUX_PANE", "TERM"] {
        assert!(
            !plan.unset_after_login.contains(&name.to_string()),
            "unset list must not name {name}"
        );
    }
}

#[test]
fn profiles_unset_prelude_covers_login_reintroduction() {
    let names = vec!["KITTY_WINDOW_ID".to_string(), "TERM_PROGRAM".to_string()];
    let prelude = profiles::env::shell_unset_prelude(&names).unwrap();
    assert_eq!(prelude, "unset KITTY_WINDOW_ID TERM_PROGRAM; ");
    // A non-identifier is rejected, never emitted as shell.
    assert!(profiles::env::shell_unset_prelude(&["9BAD".to_string()]).is_err());
    assert!(profiles::env::shell_unset_prelude(&["A;rm".to_string()]).is_err());
    // The prefix snippet names all seven forbidden prefixes.
    let snippet = profiles::env::shell_unset_prefixes_snippet();
    for prefix in profiles::env::FORBIDDEN_PREFIX {
        assert!(snippet.contains(prefix), "snippet missing {prefix}");
    }
    assert!(snippet.contains("unset \"$v\""));
}

/// The exact sorted env every harness shares (`HOME`/`LANG`/`PATH`/
/// `USER` from `base_env()`, plus `KB_TERM_ID` from `request()`).
/// Per-harness profile env is inserted in sorted position.
/// One golden case: (harness, exact argv, exact sorted env).
type GoldenCase = (&'static str, Vec<&'static str>, Vec<(String, String)>);
fn shared_env() -> Vec<(String, String)> {
    vec![
        ("HOME".to_string(), "/home/x".to_string()),
        ("KB_TERM_ID".to_string(), "abc123".to_string()),
        ("LANG".to_string(), "C.UTF-8".to_string()),
        ("PATH".to_string(), "/usr/bin:/bin".to_string()),
        ("USER".to_string(), "u".to_string()),
    ]
}

/// Insert `(k, v)` into a sorted env vector (test helper).
fn with_entry(mut env: Vec<(String, String)>, k: &str, v: String) -> Vec<(String, String)> {
    env.push((k.to_string(), v));
    env.sort_by(|a, b| a.0.cmp(&b.0));
    env
}

#[test]
fn profiles_golden_plan_per_harness_fresh() {
    let dir = tempfile::tempdir().unwrap();
    let env = base_env();
    let overlay = dir.path().join("omp-overlay.yml");
    let cases: Vec<GoldenCase> = vec![
        (
            "omp",
            vec!["omp"],
            with_entry(
                with_entry(
                    shared_env(),
                    "PI_CONFIG_FILES",
                    overlay.to_string_lossy().into_owned(),
                ),
                "PI_FORCE_IMAGE_PROTOCOL",
                "kitty".to_string(),
            ),
        ),
        (
            "claude",
            vec!["claude"],
            with_entry(
                with_entry(
                    shared_env(),
                    "CLAUDE_CODE_DISABLE_ALTERNATE_SCREEN",
                    "1".to_string(),
                ),
                "CLAUDE_CODE_TMUX_TRUECOLOR",
                "1".to_string(),
            ),
        ),
        ("codex", vec!["codex", "--no-alt-screen"], shared_env()),
        (
            "grok",
            vec!["grok", "--minimal", "--no-alt-screen"],
            shared_env(),
        ),
        ("opencode", vec!["opencode", "--mini"], shared_env()),
    ];
    for (harness, want_argv, want_env) in cases {
        let plan = profiles::plan(&request(harness, dir.path(), &env)).unwrap();
        let want: Vec<String> = want_argv.iter().map(|s| s.to_string()).collect();
        assert_eq!(plan.argv, want, "fresh argv for {harness}");
        assert_eq!(plan.env, want_env, "fresh env for {harness}");
    }
}

#[test]
fn profiles_golden_plan_per_harness_resume() {
    let dir = tempfile::tempdir().unwrap();
    let env = base_env();
    let overlay = dir.path().join("omp-overlay.yml");
    let cases: Vec<GoldenCase> = vec![
        (
            "omp",
            vec!["omp", "-r", "sid-1"],
            with_entry(
                with_entry(
                    shared_env(),
                    "PI_CONFIG_FILES",
                    overlay.to_string_lossy().into_owned(),
                ),
                "PI_FORCE_IMAGE_PROTOCOL",
                "kitty".to_string(),
            ),
        ),
        (
            "claude",
            vec!["claude", "-r", "sid-1"],
            with_entry(
                with_entry(
                    shared_env(),
                    "CLAUDE_CODE_DISABLE_ALTERNATE_SCREEN",
                    "1".to_string(),
                ),
                "CLAUDE_CODE_TMUX_TRUECOLOR",
                "1".to_string(),
            ),
        ),
        (
            "codex",
            vec!["codex", "--no-alt-screen", "resume", "sid-1"],
            shared_env(),
        ),
        (
            "grok",
            vec![
                "grok",
                "--minimal",
                "--no-alt-screen",
                "-r",
                "sid-1",
                "--cwd",
                "/w/x",
            ],
            shared_env(),
        ),
        (
            "opencode",
            vec!["opencode", "--mini", "--session", "sid-1"],
            shared_env(),
        ),
    ];
    for (harness, want_argv, want_env) in cases {
        let mut req = request(harness, dir.path(), &env);
        req.resume_sid = Some("sid-1");
        let plan = profiles::plan(&req).unwrap();
        let want: Vec<String> = want_argv.iter().map(|s| s.to_string()).collect();
        assert_eq!(plan.argv, want, "resume argv for {harness}");
        assert_eq!(plan.env, want_env, "resume env for {harness}");
    }
}

#[test]
fn profiles_never_emit_kb_off_or_bare_continue() {
    let dir = tempfile::tempdir().unwrap();
    let env = base_env();
    for harness in profiles::HARNESSES {
        for resume in [None, Some("sid-1")] {
            let mut req = request(harness, dir.path(), &env);
            req.resume_sid = resume;
            let plan = profiles::plan(&req).unwrap();
            for arg in &plan.argv {
                assert!(
                    !profiles::table::FORBIDDEN_ARGV.contains(&arg.as_str()),
                    "{harness} resume={resume:?} emitted forbidden `{arg}`"
                );
            }
        }
    }
    // Fresh argv carries no resume token.
    let plan = profiles::plan(&request("omp", dir.path(), &env)).unwrap();
    assert!(!plan.argv.iter().any(|a| a == "-r" || a == "resume"));
}

#[test]
fn profiles_omp_overlay_written_0600_absolute() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let env = base_env();
    let plan = profiles::plan(&request("omp", dir.path(), &env)).unwrap();
    let path = plan.overlay_path.clone().unwrap();
    assert!(path.is_absolute());
    assert_eq!(path, dir.path().join("omp-overlay.yml"));
    let meta = std::fs::metadata(&path).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, profiles::OMP_OVERLAY);
    assert!(!content.contains("keepRecentTokens"));
    // PI_CONFIG_FILES points at exactly that absolute path.
    assert!(plan.env.contains(&(
        "PI_CONFIG_FILES".to_string(),
        path.to_string_lossy().into_owned()
    )));
    // Non-omp plans never produce an overlay path.
    let plan = profiles::plan(&request("claude", dir.path(), &env)).unwrap();
    assert_eq!(plan.overlay_path, None);
}

#[test]
fn profiles_rejects_bad_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let env = base_env();
    let req = request("zzz", dir.path(), &env);
    assert!(matches!(
        profiles::plan(&req),
        Err(PlanError::UnknownHarness)
    ));
    for sid in ["-x", "a b", &"a".repeat(129)] {
        let mut req = request("omp", dir.path(), &env);
        req.resume_sid = Some(sid);
        assert!(
            matches!(
                profiles::plan(&req),
                Err(PlanError::UnsafeToken("resume_sid"))
            ),
            "sid {sid:?}"
        );
    }
    // Relative cwd and cwd with a newline.
    let mut req = request("omp", dir.path(), &env);
    req.cwd = "relative";
    assert!(matches!(profiles::plan(&req), Err(PlanError::BadCwd)));
    let mut req = request("omp", dir.path(), &env);
    req.cwd = "/w/x\ny";
    assert!(matches!(profiles::plan(&req), Err(PlanError::BadCwd)));
    // Bad term ids.
    for tid in ["AB", "a-b", "", &"a".repeat(17)] {
        let mut req = request("omp", dir.path(), &env);
        req.term_id = tid;
        assert!(
            matches!(profiles::plan(&req), Err(PlanError::BadTermId)),
            "term {tid:?}"
        );
    }
}

/// Overlay write failures are host state (`PlanError::Io`), not a bad
/// request: an unwritable run dir (here: a run dir under a plain file,
/// so `create_dir_all` fails) yields `Io` and creates no file.
#[test]
fn profiles_overlay_io_failure_is_io_error() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"x").unwrap();
    let run_dir = blocker.join("run");
    let env = base_env();
    let req = request("omp", &run_dir, &env);
    let result = profiles::plan(&req);
    assert!(
        matches!(result, Err(PlanError::Io(_))),
        "unwritable run dir must be Io, not BadCwd: {result:?}"
    );
    assert!(!run_dir.join("omp-overlay.yml").exists());
}

#[test]
fn profiles_experimental_marker() {
    let dir = tempfile::tempdir().unwrap();
    let env = base_env();
    for (harness, want) in [
        ("grok", true),
        ("opencode", true),
        ("omp", false),
        ("claude", false),
        ("codex", false),
    ] {
        let plan = profiles::plan(&request(harness, dir.path(), &env)).unwrap();
        assert_eq!(plan.experimental, want, "experimental for {harness}");
    }
}

#[test]
fn profiles_exit_steps_omp_verified_sequence() {
    use kb_term::profiles::ExitStep;
    let dir = tempfile::tempdir().unwrap();
    let env = base_env();
    let plan = profiles::plan(&request("omp", dir.path(), &env)).unwrap();
    assert_eq!(
        plan.exit_steps,
        &[
            ExitStep::Keys(&["C-c"]),
            ExitStep::WaitMs(300),
            ExitStep::Keys(&["C-c"]),
            ExitStep::WaitMs(300),
            ExitStep::Keys(&["C-d"]),
        ]
    );
    // Every harness has a non-empty exit sequence with no tmux-meta
    // chars besides named keys.
    for harness in profiles::HARNESSES {
        let plan = profiles::plan(&request(harness, dir.path(), &env)).unwrap();
        assert!(!plan.exit_steps.is_empty(), "exit steps for {harness}");
        for step in plan.exit_steps {
            match step {
                ExitStep::Keys(keys) => {
                    for k in *keys {
                        assert!(
                            (1..=16).contains(&k.len())
                                && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
                            "bad key `{k}`"
                        );
                    }
                }
                ExitStep::Text(t) => assert!(!t.is_empty()),
                ExitStep::WaitMs(_) => {}
            }
        }
    }
}

#[test]
fn profiles_job_ulid_optional() {
    let dir = tempfile::tempdir().unwrap();
    let env = base_env();
    let plan = profiles::plan(&request("omp", dir.path(), &env)).unwrap();
    assert!(plan.env.iter().all(|(k, _)| k != "KB_JOB_ULID"));
    let mut req = request("omp", dir.path(), &env);
    req.job_ulid = Some("job-01ABC");
    let plan = profiles::plan(&req).unwrap();
    assert!(plan
        .env
        .contains(&("KB_JOB_ULID".to_string(), "job-01ABC".to_string())));
    // An unsafe job ulid is rejected.
    let mut req = request("omp", dir.path(), &env);
    req.job_ulid = Some("a b");
    assert!(matches!(
        profiles::plan(&req),
        Err(PlanError::UnsafeToken("job_ulid"))
    ));
}

#[test]
fn profiles_harness_set_is_the_pinned_five() {
    assert_eq!(
        profiles::HARNESSES,
        ["claude", "codex", "opencode", "grok", "omp"]
    );
    // kimi support was removed: planning a launch for it is an unknown harness.
    let env = base_env();
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        profiles::plan(&request("kimi", dir.path(), &env)).unwrap_err(),
        profiles::PlanError::UnknownHarness
    );
}

// ------------------------------------------------------------ FSR2: renderer

/// Classic is byte-for-byte what it always was: an absent renderer and an
/// explicit `classic` plan identically, with the disable switch and no
/// NO_FLICKER.
#[test]
fn profiles_claude_classic_renderer_is_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let env = base_env();
    let absent = profiles::plan(&request("claude", dir.path(), &env)).unwrap();
    let mut req = request("claude", dir.path(), &env);
    req.renderer = Some(Renderer::Classic);
    let classic = profiles::plan(&req).unwrap();
    assert_eq!(absent.env, classic.env);
    assert_eq!(absent.argv, classic.argv);
    assert_eq!(absent.unset_after_login, classic.unset_after_login);
    assert!(absent.env.contains(&(
        "CLAUDE_CODE_DISABLE_ALTERNATE_SCREEN".to_string(),
        "1".to_string()
    )));
    assert!(absent
        .env
        .iter()
        .all(|(k, _)| k != "CLAUDE_CODE_NO_FLICKER"));
    assert!(!absent
        .unset_after_login
        .contains(&"CLAUDE_CODE_DISABLE_ALTERNATE_SCREEN".to_string()));
}

/// Fullscreen sets NO_FLICKER=1, OMITS the disable switch, and unsets a
/// server-inherited disable switch in the wrapper prelude. The rest of the
/// plan (argv, other env) equals classic.
#[test]
fn profiles_claude_fullscreen_renderer_golden() {
    let dir = tempfile::tempdir().unwrap();
    let env = base_env();
    let classic = profiles::plan(&request("claude", dir.path(), &env)).unwrap();
    let mut req = request("claude", dir.path(), &env);
    req.renderer = Some(Renderer::Fullscreen);
    let full = profiles::plan(&req).unwrap();
    assert_eq!(
        full.env,
        vec![
            ("CLAUDE_CODE_NO_FLICKER".to_string(), "1".to_string()),
            ("CLAUDE_CODE_TMUX_TRUECOLOR".to_string(), "1".to_string()),
            ("HOME".to_string(), "/home/x".to_string()),
            ("KB_TERM_ID".to_string(), "abc123".to_string()),
            ("LANG".to_string(), "C.UTF-8".to_string()),
            ("PATH".to_string(), "/usr/bin:/bin".to_string()),
            ("USER".to_string(), "u".to_string()),
        ]
    );
    assert_eq!(full.argv, classic.argv);
    assert!(full
        .unset_after_login
        .contains(&"CLAUDE_CODE_DISABLE_ALTERNATE_SCREEN".to_string()));
    let prelude = profiles::env::shell_unset_prelude(&full.unset_after_login).unwrap();
    assert!(
        prelude.contains("CLAUDE_CODE_DISABLE_ALTERNATE_SCREEN"),
        "{prelude}"
    );
    // The names stay profile-owned: no caller can set either one.
    assert!(profiles::env::is_profile_owned("CLAUDE_CODE_NO_FLICKER"));
    assert!(profiles::env::is_profile_owned(
        "CLAUDE_CODE_DISABLE_ALTERNATE_SCREEN"
    ));
}

/// A full-screen omp gets three more keys in kb's own overlay and nothing
/// else: argv, env and what is unset equal a classic launch, whose overlay
/// stays the pinned file. A handoff into omp gets the same overlay.
#[test]
fn profiles_omp_fullscreen_renderer_is_three_overlay_keys() {
    let dir = tempfile::tempdir().unwrap();
    let env = base_env();
    let mut req = request("omp", dir.path(), &env);
    req.renderer = Some(Renderer::Classic);
    let classic = profiles::plan(&req).unwrap();
    let written = |plan: &profiles::LaunchPlan| {
        std::fs::read_to_string(plan.overlay_path.as_ref().unwrap()).unwrap()
    };
    assert_eq!(written(&classic), profiles::OMP_OVERLAY);

    let pins = profiles::OMP_OVERLAY.strip_prefix("tui:\n").unwrap();
    let keys = "  screen: fullscreen\n  fullscreenMouse: true\n  exitTranscript: true\n";
    let want = format!("tui:\n{keys}{pins}");
    for handoff in [None, Some("sid-1")] {
        let mut req = request("omp", dir.path(), &env);
        req.renderer = Some(Renderer::Fullscreen);
        req.handoff_from = handoff;
        let full = profiles::plan(&req).unwrap();
        assert_eq!(written(&full), want);
        assert_eq!(full.env, classic.env);
        assert_eq!(full.unset_after_login, classic.unset_after_login);
        if handoff.is_none() {
            assert_eq!(full.argv, classic.argv);
        }
    }
    // The approved pins are still all there, under their own sections.
    assert!(kb_term::doctor::overlay_missing_keys(&want).is_empty());
}

/// A theme that follows the look is one more setting of the session itself:
/// two arguments for Claude, one more section of kb's own overlay for omp, and
/// nothing for a harness that has no such theme.
#[test]
fn profiles_auto_theme_is_a_setting_of_the_session_alone() {
    let env = base_env();
    let settings = ["--settings", r#"{"theme":"auto"}"#].map(str::to_string);
    for harness in profiles::HARNESSES {
        let dir = tempfile::tempdir().unwrap();
        let overlay = || std::fs::read_to_string(dir.path().join("omp-overlay.yml")).ok();
        for sid in [None, Some("sid-1")] {
            let mut req = request(harness, dir.path(), &env);
            req.resume_sid = sid;
            let plain = profiles::plan(&req).unwrap();
            let pins = overlay();
            req.auto_theme = true;
            let auto = profiles::plan(&req).unwrap();
            assert_eq!(auto.env, plain.env, "{harness}");
            let added = auto.argv.strip_prefix(plain.argv.as_slice()).unwrap();
            match harness {
                "claude" => assert_eq!(added, settings),
                _ => assert!(added.is_empty(), "{harness}: {added:?}"),
            }
            let want = pins.map(|p| p + "theme:\n  dark: titanium\n  light: light\n");
            assert_eq!(overlay(), want, "{harness}");
            assert_eq!(
                profiles::follows_look(harness, false),
                matches!(harness, "claude" | "omp")
            );
        }
    }
    // The full-screen keys and the themes do not meet.
    let dir = tempfile::tempdir().unwrap();
    let mut req = request("omp", dir.path(), &env);
    req.auto_theme = true;
    req.renderer = Some(Renderer::Fullscreen);
    let plan = profiles::plan(&req).unwrap();
    let both = std::fs::read_to_string(plan.overlay_path.unwrap()).unwrap();
    assert!(both.starts_with("tui:\n  screen: fullscreen\n"), "{both}");
    assert!(both.ends_with("  light: light\n"), "{both}");
    assert!(kb_term::doctor::overlay_missing_keys(&both).is_empty());
}

/// A handoff starts `kb`, which starts the harness: omp reads the overlay as
/// ever, and Claude's `kb` is told in the environment.
#[test]
fn profiles_auto_theme_of_a_handoff_goes_through_kb() {
    let env = base_env();
    for (harness, told, promised) in [("claude", true, false), ("omp", false, true)] {
        let dir = tempfile::tempdir().unwrap();
        let mut req = request(harness, dir.path(), &env);
        req.handoff_from = Some("sid-1");
        let plain = profiles::plan(&req).unwrap();
        req.auto_theme = true;
        let auto = profiles::plan(&req).unwrap();
        assert_eq!(auto.argv, plain.argv);
        let name = profiles::AUTO_THEME_ENV;
        assert!(plain.env.iter().all(|(k, _)| k != name));
        assert_eq!(auto.env.iter().any(|(k, _)| k == name), told, "{harness}");
        assert_eq!(profiles::follows_look(harness, true), promised);
    }
}

/// A fullscreen renderer is for claude and omp, and never for a handoff into
/// claude.
#[test]
fn profiles_fullscreen_renderer_needs_a_harness_that_has_one() {
    let dir = tempfile::tempdir().unwrap();
    let env = base_env();
    for harness in ["codex", "opencode", "grok"] {
        let mut req = request(harness, dir.path(), &env);
        req.renderer = Some(Renderer::Fullscreen);
        assert_eq!(
            profiles::plan(&req).unwrap_err(),
            PlanError::RendererUnsupported,
            "{harness}"
        );
    }
    let mut req = request("claude", dir.path(), &env);
    req.renderer = Some(Renderer::Fullscreen);
    req.handoff_from = Some("sid-1");
    assert_eq!(
        profiles::plan(&req).unwrap_err(),
        PlanError::RendererUnsupported
    );
    // Classic stays valid everywhere (it is the absent value).
    for harness in ["omp", "codex"] {
        let mut req = request(harness, dir.path(), &env);
        req.renderer = Some(Renderer::Classic);
        assert!(profiles::plan(&req).is_ok(), "{harness}");
    }
}

/// The rules go into a private file that the command line names: for Claude and
/// omp each in its own way, last, whatever else is on the line. A handoff tells
/// `kb` where they are.
#[test]
fn profiles_rules_are_a_private_file_the_harness_adds_to_its_system_prompt() {
    let env = base_env();
    let text = "Answer in Italian.\nRun nothing heavy here.";
    for (harness, option) in [
        ("claude", "--append-system-prompt-file"),
        ("omp", "--append-system-prompt="),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rules.md");
        let named = file.to_string_lossy().into_owned();
        let mut req = request(harness, dir.path(), &env);
        for sid in [None, Some("s-1")] {
            req.resume_sid = sid;
            req.rules = None;
            let plain = profiles::plan(&req).unwrap();
            req.rules = Some(text);
            let plan = profiles::plan(&req).unwrap();
            let added = plan.argv.strip_prefix(plain.argv.as_slice()).unwrap();
            match harness {
                "claude" => assert_eq!(added, [option.to_string(), named.clone()]),
                _ => assert_eq!(added, [format!("{option}{named}")]),
            }
            assert_eq!(plan.env, plain.env);
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        req.resume_sid = None;
        req.rules = None;
        req.handoff_from = Some("s-1");
        let plain = profiles::plan(&req).unwrap();
        req.rules = Some(text);
        let plan = profiles::plan(&req).unwrap();
        assert_eq!(plan.argv, plain.argv);
        assert!(plan.env.contains(&(profiles::RULES_ENV.to_string(), named)));
    }
}

#[test]
fn profiles_rules_need_a_harness_that_takes_them() {
    let env = base_env();
    let dir = tempfile::tempdir().unwrap();
    for harness in profiles::HARNESSES {
        let mut req = request(harness, dir.path(), &env);
        req.rules = Some("x");
        let refused = matches!(profiles::plan(&req), Err(PlanError::RulesUnsupported));
        assert_eq!(refused, !matches!(harness, "claude" | "omp"), "{harness}");
    }
}

#[test]
fn profiles_model_is_two_arguments_of_a_fresh_session() {
    let env = base_env();
    let dir = tempfile::tempdir().unwrap();
    for harness in profiles::HARNESSES {
        let mut req = request(harness, dir.path(), &env);
        let plain = profiles::plan(&req).unwrap();
        req.model = Some("opus");
        match profiles::plan(&req) {
            Ok(plan) => {
                let added = plan.argv.strip_prefix(plain.argv.as_slice()).unwrap();
                assert_eq!(added, ["--model", "opus"], "{harness}");
                assert_eq!(plan.env, plain.env);
            }
            Err(e) => assert_eq!((harness, e), ("opencode", PlanError::UnsafeToken("model"))),
        }
        req.model = Some("--kb-off");
        assert!(profiles::plan(&req).is_err(), "{harness}");
    }
    let mut req = request("omp", dir.path(), &env);
    req.model = Some("opus");
    req.resume_sid = Some("s-1");
    assert!(
        profiles::plan(&req).is_err(),
        "a resumed session keeps its own"
    );
}

/// From 100 pasted lines on omp asks in a menu, which the Enter of a message
/// answers: the message stays on the prompt. Every overlay kb writes switches
/// the menu off, and stays one mapping with no key twice.
#[test]
fn profiles_omp_overlay_switches_the_paste_menu_off() {
    let env = base_env();
    for (fullscreen, auto_theme) in [(false, false), (false, true), (true, false), (true, true)] {
        let dir = tempfile::tempdir().unwrap();
        let mut req = request("omp", dir.path(), &env);
        req.renderer = fullscreen.then_some(Renderer::Fullscreen);
        req.auto_theme = auto_theme;
        let plan = profiles::plan(&req).unwrap();
        let text = std::fs::read_to_string(plan.overlay_path.unwrap()).unwrap();
        assert!(text.ends_with('\n'), "{text}");
        // The overlay is flat: sections at the margin, their keys two in.
        let mut values = std::collections::BTreeMap::new();
        let mut section = String::new();
        for line in text.lines() {
            let line = line.split('#').next().unwrap().trim_end();
            if line.is_empty() {
                continue;
            }
            let (key, value) = line.split_once(':').expect("a `key:` line");
            let value = value.trim().to_string();
            let path = match key.strip_prefix("  ") {
                Some(key) => {
                    assert!(!key.starts_with(' ') && !value.is_empty(), "{line}");
                    format!("{section}.{key}")
                }
                None => {
                    assert!(!key.starts_with(' ') && value.is_empty(), "{line}");
                    section = key.to_string();
                    section.clone()
                }
            };
            assert!(values.insert(path, value).is_none(), "twice: {line}");
        }
        assert_eq!(values["paste.largeMenuThreshold"], "0", "{text}");
        assert_eq!(text.matches("largeMenuThreshold").count(), 1, "{text}");
    }
}
