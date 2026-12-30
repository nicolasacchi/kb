use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use super::*;
use crate::runner::composer::tests as screens;
use crate::runner::supervisor::fake::FakeSupervisor;

const SID: &str = "0b8d6c1e-aaaa-4bbb-8ccc-1234567890ab";
/// What the two real screens hold after it was typed.
const CLAUDES: &str = "aaaaaaa3-0000-4000-8000-000000000003";
const OMPS: &str = "00000003-0000-7000-8000-000000000003";

/// A tmux stand-in with one terminal `abcd1234`. It shows the screen in `facts`,
/// and the one in `after` as soon as text was typed.
const SCRIPT: &str = r##"#!/bin/sh
all="$*"
case "$all" in
  *send-keys*)
    printf '%s\n' "${all#*send-keys }" >> '__DIR__/keys'
    case "$*" in *' -l '*)
      if [ -e '__DIR__/after' ]; then cp '__DIR__/after' '__DIR__/facts'; fi ;;
    esac
    exit 0 ;;
  *'#{session_activity}'*) cat '__DIR__/facts'; exit 0 ;;
  *'set-option'*'@kb_resume_sid'*) printf '%s\n' "${all##* }" >> '__DIR__/resume'; exit 0 ;;
  *'#{pane_dead} #{pane_dead_status}'*) printf '0 \n'; exit 0 ;;
  *set-option*) exit 0 ;;
esac
shift 2
cmd=
for word in "$@" ';'; do
  if [ "$word" != ';' ]; then cmd="$cmd $word"; continue; fi
  case "$cmd" in
    ' show-options -gqv @kb_harness') echo '__HARNESS__' ;;
    ' show-options -gqv @kb_cwd') echo '__DIR__' ;;
    ' display-message -p -t kb #{pane_pid}') echo 4242 ;;
    ' display-message -p #{pid}') echo 4343 ;;
    *'#{pane_pid}'*'#{pane_dead}'*) printf '4242\t0\t\t120\t40\t1\n' ;;
    ' display-message -p '*) printf '%s\n' "${cmd# display-message -p }" ;;
  esac
  cmd=
done
exit 0
"##;

struct Host {
    runner: Runner<FakeSupervisor>,
    dir: tempfile::TempDir,
}

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

impl Host {
    fn new(harness: &str, before: &str, after: Option<&str>) -> Host {
        let dir = tempfile::tempdir().unwrap();
        let body = SCRIPT
            .replace("__DIR__", &dir.path().display().to_string())
            .replace("__HARNESS__", harness);
        let tmux = script(dir.path(), "tmux.sh", &body);
        std::fs::write(dir.path().join("facts"), before).unwrap();
        if let Some(after) = after {
            std::fs::write(dir.path().join("after"), after).unwrap();
        }
        let cfg = crate::runner::config::RunnerConfig::test_config(
            dir.path().join("run"),
            tmux.to_string_lossy().into_owned(),
            PathBuf::from("/dev/null"),
        );
        let runner = Runner::with_supervisor(cfg, FakeSupervisor::new());
        let sessions = runner.sessions_dir();
        std::fs::create_dir_all(sessions.join("abcd1234")).unwrap();
        std::fs::write(sessions.join("abcd1234.sock"), b"").unwrap();
        Host { runner, dir }
    }

    fn lines(&self, name: &str) -> Vec<String> {
        let text = std::fs::read_to_string(self.dir.path().join(name)).unwrap_or_default();
        text.lines().map(str::to_string).collect()
    }

    fn keys(&self) -> Vec<String> {
        self.lines("keys")
    }

    async fn swap(&self, to: &str) -> Result<(), String> {
        let done = swap(&self.runner, "abcd1234", to).await;
        done.map_err(|e| e.code().to_string())
    }
}

#[tokio::test]
async fn an_empty_prompt_gets_the_command_and_then_enter() {
    for (harness, before, after, to) in [
        (
            "claude",
            screens::CLAUDE_EMPTY,
            screens::CLAUDE_RESUME,
            CLAUDES,
        ),
        ("omp", screens::OMP_EMPTY, screens::OMP_RESUME, OMPS),
    ] {
        let host = Host::new(harness, before, Some(after));
        assert_eq!(host.swap(to).await, Ok(()), "{harness}");
        let typed = format!("-t kb -l /resume {to}");
        assert_eq!(host.keys(), [typed.as_str(), "-t kb Enter"], "{harness}");
        // The conversation is not known to be open, so the fact stays.
        assert!(host.lines("resume").is_empty(), "{harness}");
    }
}

/// The two lines are a draft whose last line is empty.
#[tokio::test]
async fn nothing_is_typed_unless_the_prompt_is_empty_and_in_front() {
    let shell = screens::CLAUDE_EMPTY.replacen("\tclaude\t", "\tbash\t", 1);
    let split = screens::CLAUDE_EMPTY.replacen("\tclaude\t1\t", "\tclaude\t2\t", 1);
    for (name, harness, screen, code) in [
        ("a draft", "claude", screens::CLAUDE_TWO_LINES, "way:text"),
        ("a draft", "omp", screens::OMP_TWO_LINES, "way:text"),
        (
            "a question",
            "claude",
            screens::CLAUDE_QUESTION,
            "way:unread",
        ),
        ("a question", "omp", screens::OMP_QUESTION, "way:text"),
        ("a shell", "claude", &shell, "way:foreground"),
        ("two panes", "claude", &split, "way:foreground"),
        ("no answer", "claude", "", "way:foreground"),
    ] {
        let host = Host::new(harness, screen, None);
        assert_eq!(host.swap(CLAUDES).await, Err(code.into()), "{name}");
        assert!(host.keys().is_empty(), "{harness}: {name}");
    }
}

#[tokio::test]
async fn text_that_came_in_between_stops_it_and_is_kept() {
    let more = screens::CLAUDE_RESUME
        .replace("\t46\t", "\t48\t")
        .replace("/resume", "hi/resume");
    let host = Host::new("claude", screens::CLAUDE_EMPTY, Some(&more));
    assert_eq!(host.swap(CLAUDES).await, Err("way:changed".into()));
    // `/resume ` and the 36 characters of the id, and no Enter.
    assert_eq!(host.keys()[1..], ["-t kb -N 44 BSpace"]);
}

#[tokio::test]
async fn a_prompt_that_does_not_show_the_command_gets_no_enter() {
    let host = Host::new("claude", screens::CLAUDE_EMPTY, None);
    assert_eq!(host.swap(CLAUDES).await, Err("way:left".into()));
    assert_eq!(host.keys().len(), 1, "typed, and nothing after it");
}

#[tokio::test]
async fn a_pause_an_end_and_another_operation_refuse() {
    let host = Host::new(
        "claude",
        screens::CLAUDE_EMPTY,
        Some(screens::CLAUDE_RESUME),
    );
    let busy = || Err("way:busy".to_string());
    {
        let _mark = host.runner.begin_pausing("abcd1234").unwrap();
        assert_eq!(host.swap(CLAUDES).await, busy());
    }
    {
        let lock = host.runner.id_lock("abcd1234").await;
        let _held = lock.lock().await;
        assert_eq!(host.swap(CLAUDES).await, busy());
    }
    let exit = host.runner.sessions_dir().join("abcd1234/exit.json");
    std::fs::write(&exit, b"{}").unwrap();
    assert_eq!(host.swap(CLAUDES).await, busy());
    std::fs::remove_file(&exit).unwrap();
    assert!(host.keys().is_empty());
    assert_eq!(host.swap(CLAUDES).await, Ok(()));
}

#[tokio::test]
async fn only_the_two_tools_and_only_plain_ids() {
    let host = Host::new("codex", screens::CLAUDE_EMPTY, None);
    assert_eq!(host.swap(CLAUDES).await, Err("bad-request".into()));
    let host = Host::new("claude", screens::CLAUDE_EMPTY, None);
    for to in ["", "a b", "-p", "a;b", "a\nb"] {
        assert_eq!(host.swap(to).await, Err("bad-request".into()), "{to:?}");
        let fact = swapped(&host.runner, "abcd1234", to).await;
        assert_eq!(fact.unwrap_err().code(), "bad-request", "{to:?}");
    }
    assert!(host.keys().is_empty() && host.lines("resume").is_empty());
}

/// The keys of a person wait for the change and are not lost.
#[tokio::test]
async fn keys_wait_while_the_runner_types() {
    let host = Host::new("claude", screens::CLAUDE_EMPTY, None);
    let short = Duration::from_millis(60);
    let held = host.runner.hold_keys("abcd1234").expect("free");
    assert!(host.runner.hold_keys("abcd1234").is_none());
    let waits = tokio::time::timeout(short, host.runner.keys_free("abcd1234")).await;
    assert!(waits.is_err(), "they wait");
    assert!(host.runner.keys_free("efgh5678").await.is_ok());
    drop(held);
    assert!(host.runner.keys_free("abcd1234").await.is_ok());
}

#[tokio::test]
async fn the_resume_fact_follows_when_the_conversation_is_open() {
    let host = Host::new("claude", screens::CLAUDE_EMPTY, None);
    let dir = host.runner.sessions_dir().join("abcd1234");
    let launch = records::LaunchRecord {
        schema: records::LAUNCH_SCHEMA.to_string(),
        harness: "claude".to_string(),
        cwd: "/w".to_string(),
        started_unix: 1,
        resume_sid: Some(SID.to_string()),
        renderer: None,
        look: None,
        own_theme: false,
    };
    records::write_launch(&dir, &launch).unwrap();
    swapped(&host.runner, "abcd1234", CLAUDES).await.unwrap();
    assert_eq!(host.lines("resume"), [CLAUDES]);
    let now = records::read_launch(&dir).unwrap();
    assert_eq!(now.resume_sid.as_deref(), Some(CLAUDES));
    assert!(host.keys().is_empty());
}

// ---- the copy ----------------------------------------------------------

#[test]
fn the_arguments_of_a_copy_are_fixed_and_plain() {
    let argv = copy_argv(SID, CLAUDES, Some("t-0123456789ab")).unwrap();
    let want = format!(
        "sessions handoff {SID} --exact --json --session-id {CLAUDES} --before t-0123456789ab"
    );
    assert_eq!(argv.join(" "), want);
    assert!(!copy_argv(SID, CLAUDES, None)
        .unwrap()
        .contains(&"--before".to_string()));
    for (sid, to, turn) in [
        ("--help", CLAUDES, None),
        (SID, "../x", None),
        (SID, CLAUDES, Some("--help")),
        (SID, CLAUDES, Some("t-")),
        (SID, CLAUDES, Some("t-0123 4")),
    ] {
        let refused = copy_argv(sid, to, turn).unwrap_err();
        assert_eq!(refused.code(), "bad-request", "{sid} {to} {turn:?}");
    }
}

/// Runs `body` as the host's kb and gives the code or the id of the copy.
async fn kb(body: &str, limit: Duration) -> Result<String, String> {
    let dir = tempfile::tempdir().unwrap();
    let path = script(dir.path(), "kb", &format!("#!/bin/sh\n{body}\n"));
    let env = vec![("PATH".into(), "/usr/bin:/bin".into())];
    match copy_with(&path, &["sessions".to_string()], env, limit).await {
        Ok(made) => Ok(made.session_id),
        Err(e) => Err(e.code().to_string()),
    }
}

#[tokio::test]
async fn the_answer_of_the_hosts_kb_is_read_and_an_old_one_is_named() {
    let long = Duration::from_secs(20);
    let made = r#"{"schema":"kb-exact-copy/1","harness":"omp","from":"a","session_id":"b","message_key":null,"from_last_step":false,"reused":true}"#;
    assert_eq!(kb(&format!("echo '{made}'"), long).await, Ok("b".into()));
    let no = r#"{"schema":"kb-exact-copy/1","error":{"code":"ambiguous","message":"x"}}"#;
    for (body, code) in [
        (format!("echo '{no}'; exit 1"), "copy:ambiguous"),
        (
            format!("echo '{}'; exit 1", no.replace("ambiguous", "new")),
            "copy:failed",
        ),
        ("exit 2".to_string(), TOO_OLD),
        ("echo no; exit 0".to_string(), "copy:failed"),
        (
            format!("echo '{}'", made.replace("copy/1", "copy/9")),
            "copy:failed",
        ),
    ] {
        assert_eq!(kb(&body, long).await, Err(code.into()), "{body}");
    }
    let slow = kb("exec sleep 30", Duration::from_millis(100)).await;
    assert_eq!(slow, Err("copy:timeout".into()));
}
