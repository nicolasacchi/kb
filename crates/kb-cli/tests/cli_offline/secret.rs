//! `kb secret` from the outside, with a fake `pass-cli` on PATH and fake keys:
//! what the program gets, what anybody sees, and how it ends.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Every value in these tests holds this.
const FAKE: &str = "FAKEVALUE";

struct Place {
    tmp: tempfile::TempDir,
}

impl Place {
    /// A configuration, an empty vault, and the fake on PATH.
    fn new(more: &str) -> Self {
        let place = Self {
            tmp: tempfile::tempdir().unwrap(),
        };
        for dir in ["config", "vault"] {
            std::fs::create_dir(place.tmp.path().join(dir)).unwrap();
        }
        let vault = place.vault().display().to_string();
        place.config(&format!("[proton-pass]\nsession_dir = {vault:?}\n{more}"));
        place
    }

    fn vault(&self) -> PathBuf {
        self.tmp.path().join("vault")
    }

    fn config(&self, text: &str) {
        std::fs::write(self.tmp.path().join("config/secret.toml"), text).unwrap();
    }

    /// Makes the fake behave in another way.
    fn mark(&self, file: &str, text: &str) {
        std::fs::write(self.vault().join(file), text).unwrap();
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/secret");
        let path = std::env::var_os("PATH").unwrap();
        let path = std::env::join_paths(std::iter::once(fake).chain(std::env::split_paths(&path)));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kb"));
        cmd.env("PATH", path.unwrap())
            .env("KB_HOME", self.tmp.path().join("home"))
            .env("KB_CONFIG_DIR", self.tmp.path().join("config"))
            .env_remove("KB_STATE_DIR")
            .env_remove("KB_CACHE_DIR")
            .arg("secret")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    fn kb(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }

    fn save(&self, name: &str, value: &str, more: &[&str]) -> Output {
        let args = [&["save", name][..], more].concat();
        let mut child = self.cmd(&args).stdin(Stdio::piped()).spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(value.as_bytes()).unwrap();
        drop(stdin);
        child.wait_with_output().unwrap()
    }

    /// Every command line the fake was called with.
    fn calls(&self) -> String {
        std::fs::read_to_string(self.vault().join("calls")).unwrap_or_default()
    }
}

/// Exit code, stdout, stderr; and no fake value in what anybody sees.
fn seen(out: &Output) -> (i32, String, String) {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert!(!format!("{stdout}{stderr}").contains(FAKE), "{out:?}");
    (out.status.code().unwrap_or(-1), stdout, stderr)
}

#[test]
fn the_program_gets_the_value_and_nobody_sees_it() {
    let place = Place::new("");
    let value = format!("{FAKE}/\"a b\"+è");
    let (code, stdout, stderr) = seen(&place.save("shop test", &format!("{value}\n"), &[]));
    assert_eq!(
        (code, stdout.as_str()),
        (0, "Saved: shop test\n"),
        "{stderr}"
    );

    // It has the value: the length is right. And it prints it in every way,
    // also slowly and in two halves.
    let script = r#"
        printf '%s' "$KEY" | wc -c | tr -d ' '
        echo "out $KEY."; echo "err $KEY." >&2
        printf '%s' "$KEY" | base64
        printf '%s' "${KEY%b*}"; sleep 0.3; printf '%s\n' "b${KEY#*b}"
        read -r line; echo "stdin $line"
        exit 7"#;
    let args = ["run", "KEY=shop test", "--", "sh", "-c", script];
    let mut child = place.cmd(&args).stdin(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"hello\n").unwrap();
    let (code, stdout, stderr) = seen(&child.wait_with_output().unwrap());
    assert_eq!(code, 7);
    let length = value.len();
    let want = format!("{length}\nout [hidden].\n[hidden]\n[hidden]\nstdin hello\n");
    assert_eq!(stdout, want);
    assert_eq!(stderr, "err [hidden].\n");
    assert!(
        !place.calls().contains(FAKE),
        "a value was on a command line"
    );
}

#[test]
fn several_keys_and_fields_go_to_their_own_variables() {
    let place = Place::new("");
    seen(&place.save("db", &format!("{FAKE}-db"), &[]));
    seen(&place.save("mail", &format!("{FAKE}-mail"), &[]));
    let script = r#"[ "$A" = "$C" ] && [ "$A" != "$B" ] && [ -n "$B" ] && echo right"#;
    let args = [
        "run",
        "A=db",
        "B=mail",
        "C=db/password",
        "--",
        "sh",
        "-c",
        script,
    ];
    assert_eq!(seen(&place.kb(&args)).1, "right\n");
    let (code, stdout, _) = seen(&place.kb(&["ls"]));
    assert_eq!(
        (code, stdout.as_str()),
        (0, "db: password\nmail: password\n")
    );
}

#[test]
fn a_new_key_is_saved_and_only_its_name_is_printed() {
    let place = Place::new("");
    let (code, stdout, stderr) = seen(&place.kb(&["new", "webhook"]));
    assert_eq!((code, stdout.as_str()), (0, "Saved: webhook\n"), "{stderr}");
    let length = ["run", "K=webhook", "--", "sh", "-c", "echo ${#K}"];
    assert_eq!(seen(&place.kb(&length)).1, "40\n");

    let (code, _, stderr) = seen(&place.kb(&["new", "webhook"]));
    assert_eq!(code, 119, "{stderr}");
    assert!(stderr.contains("--replace"));
    assert_eq!(seen(&place.kb(&["new", "webhook", "--replace"])).0, 0);
    assert_eq!(seen(&place.kb(&["ls"])).1, "webhook: password\n");
}

#[test]
fn what_cannot_be_kept_right_is_not_called_saved() {
    let place = Place::new("");
    seen(&place.save("db", &format!("{FAKE}-old"), &[]));
    place.mark("forgets", "");
    let (code, stdout, _) = seen(&place.save("db", &format!("{FAKE}-new"), &["--replace"]));
    assert_eq!((code, stdout.as_str()), (125, ""));
    let (code, stdout, _) = seen(&place.save("other", &format!("{FAKE}-new"), &[]));
    assert_eq!((code, stdout.as_str()), (125, ""));
    std::fs::remove_file(place.vault().join("forgets")).unwrap();
    // The old key is still the one.
    let length = ["run", "K=db", "--", "sh", "-c", "echo ${#K}"];
    assert_eq!(seen(&place.kb(&length)).1, format!("{}\n", FAKE.len() + 4));

    // An error of the password manager that holds the value is shown without it.
    place.mark("leaks", "");
    let (code, _, stderr) = seen(&place.save("third", &format!("{FAKE}-3"), &[]));
    assert_eq!(code, 125);
    assert!(
        stderr.contains("Error creating login item: [hidden]"),
        "{stderr}"
    );
    assert_eq!(seen(&place.save("empty", "\n", &[])).0, 125);
}

/// A crash writes the memory or the environment of a program to the disk, unless
/// its core limit is 1. And nobody else of this user looks into kb.
#[test]
fn a_crash_leaves_no_key_behind() {
    let place = Place::new("");
    assert_eq!(seen(&place.save("db", FAKE, &[])).0, 0);
    let limits = [
        "run",
        "K=db",
        "--",
        "grep",
        "core file",
        "/proc/self/limits",
    ];
    let (_, stdout, _) = seen(&place.kb(&limits));
    let words: Vec<&str> = stdout.split_whitespace().collect();
    assert_eq!(words, ["Max", "core", "file", "size", "1", "1", "bytes"]);
    let guard = std::fs::read_to_string(place.vault().join("guard")).unwrap();
    assert!(guard.lines().count() > 3);
    for call in guard.lines() {
        assert_eq!(call, "(1, 1) 0");
    }
}

/// The place with a key "db", and another one that is being saved when the fake
/// starts to behave as `mark` says.
fn replaced_while(mark: &str) -> (Place, i32, String) {
    let place = Place::new("");
    seen(&place.save("db", &format!("{FAKE}-old"), &[]));
    let vault = place.vault().display().to_string();
    place.config(&format!(
        "timeout_secs = 6\n[proton-pass]\nsession_dir = {vault:?}\n"
    ));
    place.mark(mark, "");
    let (code, stdout, stderr) = seen(&place.save("db", &format!("{FAKE}-newer"), &["--replace"]));
    assert_eq!(stdout, "", "not saved");
    for mark in [mark, "offline"] {
        let _ = std::fs::remove_file(place.vault().join(mark));
    }
    (place, code, stderr)
}

#[test]
fn a_replace_that_stops_half_way_is_undone_or_says_so() {
    // It can be undone: the old key is the one, and another try is fine.
    let (place, code, text) = replaced_while("hangs-after-create");
    assert_eq!(code, 117);
    assert!(text.contains("Try again later"), "{text}");
    let length = ["run", "K=db", "--", "sh", "-c", "echo ${#K}"];
    assert_eq!(seen(&place.kb(&length)).1, format!("{}\n", FAKE.len() + 4));

    // It cannot: nobody is told to just try again.
    for (mark, known) in [
        ("offline-after-create", "The old key was not touched"),
        ("trash-offline", "The new key is saved"),
    ] {
        let (place, code, text) = replaced_while(mark);
        assert_eq!(code, 117, "{text}");
        assert!(text.contains(known) && text.contains("Do not just try again"));
        assert!(!text.contains("Try again later"), "{text}");
        assert_eq!(seen(&place.kb(&["ls"])).1, "db: password\n".repeat(2));
    }
}

#[test]
fn a_new_key_that_was_not_checked_is_not_called_unsaved() {
    let place = Place::new("");
    place.mark("offline-after-create", "");
    let (code, stdout, text) = seen(&place.kb(&["new", "fresh"]));
    assert_eq!((code, stdout.as_str()), (117, ""));
    assert!(text.contains("may have been saved") && text.contains("--replace"));
    assert!(!text.contains("Try again later"), "{text}");
    for mark in ["offline", "offline-after-create"] {
        std::fs::remove_file(place.vault().join(mark)).unwrap();
    }
    assert_eq!(seen(&place.kb(&["new", "fresh", "--replace"])).0, 0);
    assert_eq!(seen(&place.kb(&["ls"])).1, "fresh: password\n");
}

#[test]
fn a_folder_and_a_title_of_two_lines_are_seen() {
    let place = Place::new("");
    let login = r#"{"Login": {"password": "FAKEVALUE-1", "urls": []}}"#;
    for (file, more, title) in [
        ("a.json", "", r"two\nlines"),
        ("b.json", r#""folder": "Work", "#, "db"),
    ] {
        place.mark(
            file,
            &format!(
                r#"{{"state": "Active", {more}"content": {{"title": "{title}", "note": "",
                "extra_fields": [], "content": {login}}}}}"#
            ),
        );
    }
    let (_, stdout, _) = seen(&place.kb(&["ls"]));
    assert_eq!(stdout, "db: password\ntwo lines: password\n");
    // The new entry would be outside of the folder.
    let (code, _, stderr) = seen(&place.kb(&["new", "db", "--replace"]));
    assert_eq!(code, 125);
    assert!(stderr.contains("its place in a folder"), "{stderr}");
}

#[test]
fn an_entry_with_more_than_a_key_is_not_replaced() {
    let place = Place::new("");
    place.mark(
        "a.json",
        r#"{"state": "Active", "content": {"title": "db", "note": "", "extra_fields": [],
            "content": {"Login": {"username": "me", "password": "FAKEVALUE-1", "urls": []}}}}"#,
    );
    let (code, _, stderr) = seen(&place.kb(&["new", "db", "--replace"]));
    assert_eq!(code, 125);
    assert!(stderr.contains("(username)"), "{stderr}");
    assert_eq!(seen(&place.kb(&["ls"])).1, "db: password, username\n");
    let user = ["run", "U=db/username", "--", "sh", "-c", "echo ${#U}"];
    assert_eq!(seen(&place.kb(&user)).1, "2\n");
}

#[test]
fn each_failure_has_its_code_and_says_what_to_do() {
    let place = Place::new("");
    let run = |place: &Place| {
        let (code, stdout, stderr) = seen(&place.kb(&["run", "K=db", "--", "echo", "started"]));
        assert_eq!(stdout, "", "the program was started");
        assert_eq!(stderr.lines().count(), 1, "{stderr}");
        (code, stderr)
    };
    let (code, text) = run(&place);
    assert_eq!(code, 118);
    assert!(text.contains("create it there") && text.contains("not ask for the key in the chat"));

    place.mark("offline", "");
    assert_eq!(run(&place).0, 117);
    place.mark("logged-out", "");
    let (code, text) = run(&place);
    assert_eq!(code, 116);
    assert!(text.contains("pass-cli login"), "{text}");

    place.config("vault = \"Other\"\nprovider = \"abacus\"\n");
    assert_eq!(run(&place).0, 115);
    place.config("[proton-pass]\ncommand = \"/nonexistent/pass-cli\"\n");
    assert_eq!(run(&place).0, 115);

    let usage = place.kb(&["run", "not-a-key", "--", "echo", "started"]);
    assert_eq!(seen(&usage).0, 2);
}

#[test]
fn a_call_that_hangs_ends_at_the_limit() {
    let place = Place::new("");
    let vault = place.vault().display().to_string();
    place.config(&format!(
        "timeout_secs = 1\n[proton-pass]\nsession_dir = {vault:?}\n"
    ));
    place.mark("slow", "");
    let start = Instant::now();
    assert_eq!(seen(&place.kb(&["ls"])).0, 117);
    assert!(start.elapsed() < Duration::from_secs(40));
}

#[test]
fn a_login_that_is_over_is_renewed_from_the_token_file() {
    let token = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(token.path(), format!("{FAKE}-token\n")).unwrap();
    let place = Place::new(&format!(
        "token_file = {:?}\n",
        token.path().display().to_string()
    ));
    place.mark("logged-out", "");
    place.mark("token", &format!("{FAKE}-token"));
    assert_eq!(seen(&place.kb(&["new", "db"])).0, 0);
    assert!(
        !place.calls().contains(FAKE),
        "the token was on a command line"
    );

    place.mark("logged-out", "");
    place.mark("token", "another");
    assert_eq!(seen(&place.kb(&["ls"])).0, 116);

    // The token itself where its file should be: agents read this error.
    let wrong = Place::new(&format!("token_file = \"pst_{FAKE}\"\n"));
    wrong.mark("logged-out", "");
    let (code, _, stderr) = seen(&wrong.kb(&["ls"]));
    assert_eq!(code, 115);
    assert!(stderr.contains("token_file"), "{stderr}");
}

#[test]
fn a_program_that_does_not_start_has_the_codes_of_a_shell() {
    let place = Place::new("");
    seen(&place.kb(&["new", "db"]));
    assert_eq!(
        seen(&place.kb(&["run", "K=db", "--", "no-such-program-kb"])).0,
        127
    );
    assert_eq!(seen(&place.kb(&["run", "K=db", "--", "/"])).0, 126);
}

#[test]
fn signals_reach_the_program_and_its_end_is_kbs_end() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::ExitStatusExt;
    let place = Place::new("");
    seen(&place.kb(&["new", "db"]));
    let killed = place.kb(&["run", "K=db", "--", "sh", "-c", "kill -KILL $$"]);
    assert_eq!(killed.status.signal(), Some(libc::SIGKILL));

    for (script, code, signal) in [
        (
            "trap 'echo bye; exit 5' TERM; echo up; while :; do sleep 0.05; done",
            Some(5),
            None,
        ),
        ("echo up; exec sleep 60", None, Some(libc::SIGTERM)),
    ] {
        let mut child = place
            .cmd(&["run", "K=db", "--", "sh", "-c", script])
            .spawn()
            .unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        assert_eq!(line, "up\n");
        // SAFETY: a plain kill(2) of a child that is not reaped yet.
        unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
        let status = child.wait().unwrap();
        assert_eq!((status.code(), status.signal()), (code, signal), "{script}");
    }
}

/// The session-start hook prints this line as it is.
#[test]
fn the_hint_is_there_only_with_a_password_manager() {
    let place = Place::new("");
    let (code, stdout, _) = seen(&place.kb(&["ls", "--hint"]));
    assert_eq!((code, stdout.lines().count()), (0, 1));
    assert!(stdout.contains("kb secret run ENV=NAME -- COMMAND"));
    assert!(stdout.contains("\"Agents\"") && stdout.contains("never to paste it"));
    assert_eq!(place.calls(), "", "the hint asks nobody");

    for mistake in ["valt = \"Agents\"\n", "provider = \"abacus\"\n"] {
        place.config(mistake);
        let (code, stdout, _) = seen(&place.kb(&["ls", "--hint"]));
        assert_eq!((code, stdout.lines().count()), (0, 1));
        assert!(stdout.contains("with a mistake"), "{stdout}");
    }

    std::fs::remove_file(place.tmp.path().join("config/secret.toml")).unwrap();
    assert_ne!(seen(&place.kb(&["ls", "--hint"])).1, "");
    let mut none = place.cmd(&["ls", "--hint"]);
    let none = none.env("PATH", "/nonexistent").output().unwrap();
    assert_eq!(seen(&none), (0, String::new(), String::new()));
}
