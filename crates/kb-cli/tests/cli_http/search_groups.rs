//! `kb search` over the four kinds and `kb show`, against a real daemon: what
//! one prints, the other opens. Every text here is made up.
use crate::common;
use crate::guest_live::fake;

use assert_cmd::Command;
use kb_core::paths::KbPaths;
use kb_core::sessions::{
    parse_subagent_jsonl, render_sidecar_text_block, replace_sidecar_text_block,
    replace_subagents_block,
};
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;

const TALK: &str = "0b1b1b1b-2222-3333-4444-555555555555";
const HELPED: &str = "0b1b1b1b-7777-3333-4444-555555555555";

struct Fixture {
    _tmp: tempfile::TempDir,
    url: String,
    home: PathBuf,
}

impl Fixture {
    fn kb(&self, args: &[&str]) -> std::process::Output {
        run(&self.url, &self.home, args)
    }

    /// What a successful command prints.
    fn ok(&self, args: &[&str]) -> String {
        let out = self.kb(args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {err}");
        String::from_utf8(out.stdout).unwrap()
    }
}

fn command(home: &std::path::Path) -> Command {
    let mut cmd = Command::cargo_bin("kb").unwrap();
    cmd.env("KB_TEST_HTTP_TIMEOUT_SECS", common::http_timeout_secs())
        .env("KB_HOME", home)
        .env("XDG_CACHE_HOME", home)
        .env_remove("KB_SESSION_ID")
        .env_remove("KB_HARNESS")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("GROK_SESSION_ID");
    cmd
}

fn run(url: &str, home: &std::path::Path, args: &[&str]) -> std::process::Output {
    let mut cmd = command(home);
    cmd.args(args).args(["--daemon", url]);
    cmd.output().unwrap()
}

fn page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title></head>\
         <body><h1>{title}</h1>{body}</body></html>"
    )
}

/// One message of `sid`; `n` makes its id.
fn message(sid: &str, n: u32, role: &str, content: Value) -> Value {
    json!({
        "type": role, "sessionId": sid, "promptSource": "typed",
        "uuid": format!("{n:08x}-0000-4000-8000-000000000000"), "cwd": "/work/proj",
        "timestamp": format!("2026-06-01T10:{n:02}:00Z"),
        "message": {"id": format!("m{n}"), "role": role, "content": content},
    })
}

fn capture(sid: &str, records: &[Value]) -> (String, String) {
    let jsonl: String = records.iter().map(|r| format!("{r}\n")).collect();
    let escaped = jsonl
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let html = format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>Session transcript {sid}</title>\
         <meta name=\"kb-category\" content=\"memory-session\">\
         <meta name=\"kb-session\" content=\"{sid}\"></head><body>\
         <h1>Session transcript {sid}</h1><pre>{escaped}</pre></body></html>"
    );
    (format!("session-20260601T100000Z-{sid}.html"), html)
}

/// A conversation whose helper has its text beside it in the capture.
fn helped() -> (String, String) {
    let call = json!([{"type": "tool_use", "id": "call", "name": "Task", "input": {
        "description": "Look at the hinge", "prompt": "go and look"}}]);
    let mut done = message(
        HELPED,
        13,
        "user",
        json!([{"type": "tool_result", "tool_use_id": "call", "content": "seen"}]),
    );
    done["toolUseResult"] = json!({"agentId": "a1", "status": "completed"});
    let mut asked = message(HELPED, 14, "user", json!("oil the walrus hinge"));
    asked["isSidechain"] = json!(true);
    asked["agentId"] = json!("a1");
    let texts = [("a1".to_string(), format!("{asked}\n"))];
    let rows = [parse_subagent_jsonl(&texts[0].1, "a1")];
    let (name, html) = capture(
        HELPED,
        &[
            message(HELPED, 11, "user", json!("ask somebody")),
            message(HELPED, 12, "assistant", call),
            done,
        ],
    );
    let html = replace_subagents_block(&html, &rows);
    let html = replace_sidecar_text_block(&html, render_sidecar_text_block(&texts));
    (name, html)
}

/// Two corpora of documents that both have a `plan.html`, one of memories, one
/// of conversations, and one board.
async fn boot() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let shed = "<p>first words</p><h2 id=\"walls\">Walls</h2>\
                <p>the walrus paint is for the walls</p>";
    let corpora = [
        (
            "notes",
            vec![
                ("shed.html".to_string(), page("Shed", shed)),
                ("plan.html".to_string(), page("Plan A", "<p>one</p>")),
            ],
        ),
        (
            "ops",
            vec![("plan.html".to_string(), page("Plan B", "<p>two</p>"))],
        ),
        (
            "memory",
            vec![(
                "paint.html".to_string(),
                page("Paint", "<p>walrus paint dries slowly</p>"),
            )],
        ),
        (
            "sessions",
            vec![
                capture(
                    TALK,
                    &[
                        message(TALK, 1, "user", json!("which walrus paint for the shed?")),
                        message(
                            TALK,
                            2,
                            "assistant",
                            json!([{"type": "text", "text": "the green one, from /home/painter/tins"}]),
                        ),
                    ],
                ),
                helped(),
            ],
        ),
    ];
    let mut kb_map = BTreeMap::new();
    let mut counts = Vec::new();
    for (name, files) in corpora {
        let dir = tmp.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, html) in &files {
            std::fs::write(dir.join(file), html).unwrap();
        }
        counts.push((name, files.len()));
        let mut section = common::kb_section(dir);
        if matches!(name, "memory" | "sessions") {
            section.memory_scope = Some("global".into());
        }
        kb_map.insert(KbName::new(name).unwrap(), section);
    }
    let daemon_name = format!(
        "cli-groups-{}",
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let cfg = common::base_config(&daemon_name, kb_map);
    let paths = KbPaths::rooted_at(tmp.path(), daemon_name);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    let url = format!("http://{addr}");
    for (name, count) in counts {
        let list = format!("{url}/api/kb/{name}/docs?limit=50");
        common::poll_until("the corpora to be read", || {
            let list = list.clone();
            async move {
                let said: Value = reqwest::get(list).await.ok()?.json().await.ok()?;
                let docs = said["docs"].as_array().or(said.as_array())?.len();
                // The list of a corpus leaves transcripts out.
                (docs >= count || name == "sessions").then_some(())
            }
        })
        .await;
    }
    for sid in [TALK, HELPED] {
        let row = format!("{url}/api/sessions/{sid}");
        common::poll_until("the conversations to be known", || {
            let row = row.clone();
            async move {
                let said = reqwest::get(row).await.ok()?;
                said.status().is_success().then_some(())
            }
        })
        .await;
    }
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let f = Fixture {
        _tmp: tmp,
        url,
        home,
    };
    f.ok(&[
        "slate",
        "tried",
        "walrus paint in the rain",
        "--failed",
        "it came off",
        "--slate",
        "shed",
        "--session-id",
        "sess-a",
    ]);
    f
}

/// The `kb show …` commands in `text`.
fn opens(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.trim_start().strip_prefix("open: "))
        .map(str::to_string)
        .collect()
}

/// Run a printed command as an agent would: as a line in a shell.
fn in_shell(shell: &str, line: &str, home: &std::path::Path) -> std::process::Output {
    let kb = assert_cmd::cargo::cargo_bin("kb");
    let dir = kb.parent().unwrap();
    let path = std::env::var("PATH").unwrap_or_default();
    std::process::Command::new(shell)
        .args(["-c", line])
        .env("PATH", format!("{}:{path}", dir.display()))
        .env("KB_TEST_HTTP_TIMEOUT_SECS", common::http_timeout_secs())
        .env("KB_HOME", home)
        .output()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_kind_is_found_and_every_printed_command_opens_its_place() {
    let f = boot().await;
    let text = f.ok(&["search", "walrus paint"]);
    for kind in ["DOCUMENTS", "CONVERSATIONS", "MEMORIES", "BOARDS"] {
        assert!(text.lines().any(|l| l == kind), "{kind}: {text}");
    }
    let last = text.lines().last().unwrap();
    assert!(last.starts_with("Searched: documents, "), "{last}");
    assert!(last.contains("1 board"), "{last}");
    assert!(last.ends_with("Not searched: open terminals."), "{last}");
    assert!(text.chars().count() <= 4000, "{text}");

    let commands = opens(&text);
    assert!(commands.len() >= 4, "{text}");
    let mut shells = vec!["sh"];
    // Where `#` is a pattern when it stands bare.
    if std::process::Command::new("zsh")
        .args(["-c", "true"])
        .output()
        .is_ok()
    {
        shells.push("zsh");
    }
    let mut shown = String::new();
    for command in &commands {
        for shell in &shells {
            let line = match *shell {
                "zsh" => format!("setopt extendedglob; {command}"),
                _ => command.clone(),
            };
            let out = in_shell(shell, &line, &f.home);
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{shell} {command}: {err}");
            shown.push_str(&String::from_utf8_lossy(&out.stdout));
        }
    }
    for said in [
        "the walrus paint is for the walls",
        "which walrus paint for the shed?",
        "walrus paint dries slowly",
        "failed: it came off",
    ] {
        assert!(shown.contains(said), "{said}: {shown}");
    }
    // The answer after it is there too, without the name of the account.
    assert!(shown.contains("the green one"), "{shown}");
    assert!(!shown.contains("/home/painter"), "{shown}");
    // The document opened at its section, not at its beginning.
    assert!(!shown.contains("first words"), "{shown}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_helpers_own_message_is_shown_and_its_conversation_is_named() {
    let f = boot().await;
    let text = f.ok(&["search", "walrus hinge", "--kind", "conversations"]);
    let command = opens(&text).into_iter().find(|c| c.contains("--helper"));
    let command = command.unwrap_or_else(|| panic!("{text}"));
    let out = in_shell("sh", &command, &f.home);
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{command}");
    assert!(shown.contains("oil the walrus hinge"), "{shown}");
    assert!(shown.contains(&format!("kb show '{HELPED}'")), "{shown}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_that_two_documents_have_opens_none() {
    let f = boot().await;
    let out = f.kb(&["show", "plan.html"]);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty(), "nothing is opened");
    let said = String::from_utf8_lossy(&out.stderr);
    for title in ["Plan A", "Plan B"] {
        assert!(said.contains(title), "{said}");
    }
    let commands = opens(&said);
    assert_eq!(commands.len(), 2, "{said}");
    let out = in_shell("sh", &commands[0], &f.home);
    assert!(out.status.success(), "{}", commands[0]);

    let out = f.kb(&["show", "no-such-page.html"]);
    assert!(!out.status.success());
    let out = f.kb(&["show", "just words"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("kb search 'just words'"), "{said}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn json_has_the_four_kinds_and_hits_as_before() {
    let f = boot().await;
    let plain: Value = serde_json::from_str(&f.ok(&["search", "walrus paint", "--json"])).unwrap();
    // `--scope all` is the older search, the one a bare search was here.
    let before: Value =
        serde_json::from_str(&f.ok(&["search", "walrus paint", "--json", "--scope", "all"]))
            .unwrap();
    assert!(!before["hits"].as_array().unwrap().is_empty(), "{before}");
    assert_eq!(plain["hits"], before["hits"]);
    assert_eq!(plain["source"], before["source"]);
    assert!(plain["ms"].is_u64());
    assert!(before.get("groups").is_none(), "{before}");
    let kinds: Vec<&str> = plain["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| {
            assert!(!g["hits"].as_array().unwrap().is_empty(), "{g}");
            g["kind"].as_str().unwrap()
        })
        .collect();
    assert_eq!(kinds, ["documents", "conversations", "memories", "boards"]);
    assert_eq!(plain["late"], json!([]));
    assert_eq!(plain["not_searched"], json!(["open terminals"]));

    // An older flag: documents only, printed as ever.
    let text = f.ok(&[
        "search",
        "walrus paint",
        "--kb",
        "notes",
        "--mode",
        "keyword",
    ]);
    assert!(text.lines().next().unwrap().contains(" hits in "), "{text}");
    assert!(!text.contains("kb show"), "{text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_choice_narrows_and_what_it_cannot_narrow_is_named() {
    let f = boot().await;
    let text = f.ok(&["search", "walrus paint", "--project", "shed"]);
    assert!(text.contains("BOARDS\n"), "{text}");
    // No corpus is called like it: documents are named, never shown unfiltered.
    assert!(
        text.contains("documents (kb knows no corpus of this project)"),
        "{text}"
    );
    assert!(!text.contains("DOCUMENTS"), "{text}");

    // The project of the conversations, by the folder they show.
    let text = f.ok(&["search", "walrus paint", "--project", "proj"]);
    assert!(text.contains("CONVERSATIONS\n"), "{text}");
    assert!(text.contains(&format!("kb show '{TALK}")), "{text}");
    // A corpus with the name of the project is its corpus.
    let text = f.ok(&["search", "walrus paint", "--project", "notes"]);
    assert!(text.contains("DOCUMENTS\n1. Shed"), "{text}");
    assert!(
        text.contains("no conversation (no project has this name)"),
        "{text}"
    );

    // What was written long ago is not of today; the documents changed now.
    let text = f.ok(&["search", "walrus paint", "--since", "today"]);
    assert!(text.contains("DOCUMENTS\n1. Shed"), "{text}");
    assert!(!text.contains("CONVERSATIONS"), "{text}");
    let out = f.kb(&[
        "search",
        "walrus",
        "--kind",
        "documents",
        "--project",
        "shed",
    ]);
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("kb knows no corpus"), "{said}");
    // An empty name is a mistake, not an old daemon and not every project.
    let out = f.kb(&["search", "walrus paint", "--project", " "]);
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("--project is empty"), "{said}");

    // `slates` is another name of the boards.
    let text = f.ok(&["search", "walrus paint", "--kind", "slates"]);
    assert!(text.starts_with("BOARDS\n"), "{text}");
    assert!(!text.contains("CONVERSATIONS"), "{text}");

    let out = f.kb(&["search", "walrus", "--kind", "documents", "--tool", "omp"]);
    assert!(!out.status.success(), "nothing is left to ask");
    let out = f.kb(&["search", "walrus", "--kb", "notes", "--project", "shed"]);
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("--kb") && said.contains("--project"),
        "{said}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_found_is_an_answer() {
    let f = boot().await;
    let text = f.ok(&["search", "zzyzx"]);
    assert!(text.starts_with("Nothing with these words.\n"), "{text}");
    assert!(text.contains("--also"), "{text}");
    assert!(text.lines().last().unwrap().starts_with("Searched: "));
}

/// `walrsu` is nowhere. What could be meant is offered, and not searched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_word_with_a_typing_error_is_named_and_the_nearest_one_offered() {
    let f = boot().await;
    let text = f.ok(&["search", "walrsu"]);
    assert!(text.starts_with("Nothing with these words.\n"), "{text}");
    let line = format!(
        "\"walrsu\" finds nothing. Did you mean \"walrus\"? Not searched; to search it: \
         kb search 'walrus' --daemon '{}'",
        f.url
    );
    assert!(text.lines().any(|l| l == line), "{text}");
    assert!(
        !text.contains("kb show"),
        "nothing else was searched: {text}"
    );

    let said: Value = serde_json::from_str(&f.ok(&["search", "walrsu", "--json"])).unwrap();
    assert_eq!(said["words"]["missing"], json!(["walrsu"]), "{said}");
    assert_eq!(said["words"]["near"]["text"], "walrus", "{said}");
    let found: Value = serde_json::from_str(&f.ok(&["search", "walrus", "--json"])).unwrap();
    assert!(found.get("words").is_none(), "enough was found: {found}");

    // The search over one corpus says it too, for that corpus.
    let one = f.ok(&["search", "walrsu", "--kb", "notes", "--mode", "keyword"]);
    assert!(one.contains("kb search 'walrus' --kb 'notes'"), "{one}");
    let wide = f.ok(&["search", "walrsu", "--scope", "all"]);
    assert!(wide.contains("kb search 'walrus' --scope 'all'"), "{wide}");
    let other = f.ok(&["search", "walrsu plan", "--kb", "ops", "--mode", "keyword"]);
    assert!(
        other.contains("\"walrsu\" is the word that finds nothing."),
        "{other}"
    );
}

/// `--daemon` sends the token, so no printed command may name an address that
/// the token was kept from. One with a user in it is not trusted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_printed_command_does_not_name_an_address_the_token_was_kept_from() {
    let f = boot().await;
    let token = f.home.join("config/token");
    std::fs::create_dir_all(token.parent().unwrap()).unwrap();
    std::fs::write(&token, "made-up-token").unwrap();
    for (address, trusted) in [
        (f.url.clone(), true),
        (f.url.replace("http://", "http://somebody@"), false),
    ] {
        for form in [&[][..], &["--scope", "all"]] {
            let mut cmd = command(&f.home);
            cmd.env("KB_DAEMON_URL", &address)
                .args(["search", "walrsu"]);
            let out = cmd.args(form).output().unwrap();
            let said = String::from_utf8(out.stdout).unwrap();
            let note = String::from_utf8(out.stderr).unwrap();
            assert!(out.status.success(), "{address} {form:?}: {note}");
            assert!(said.contains("kb search 'walrus'"), "{said}");
            assert_eq!(said.contains("--daemon"), trusted, "{said}");
            assert_eq!(note.contains("the token is not sent"), !trusted, "{note}");
        }
    }
}

/// Without its `hits` a script must not go on; the rest is printed all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn json_without_its_hits_is_not_a_success() {
    let boards = json!({"posts": [], "some": [], "more": false, "boards": 3,
        "unreadable": [], "late": [], "ms": 1})
    .to_string();
    let broken = fake(vec![("post /api/slates-search", 200, boards)]).await;
    let home = tempfile::tempdir().unwrap();
    let out = run(&broken.url, home.path(), &["search", "paint", "--json"]);
    assert!(!out.status.success());
    let said: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(said["error"].is_string(), "{said}");
    assert!(said.get("hits").is_none(), "{said}");
    assert_eq!(said["groups"][0]["kind"], "boards", "{said}");

    // As text the boards were an answer, and the rest is named.
    let out = run(&broken.url, home.path(), &["search", "paint"]);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("documents (this daemon is too old)"),
        "{text}"
    );

    // Nothing at all answers.
    let silent = fake(Vec::new()).await;
    let out = run(&silent.url, home.path(), &["search", "paint"]);
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("no part of the search answered"), "{said}");
}

/// The board's own route has the present board only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_post_of_an_archive_is_shown_whole() {
    let thing = json!({"asked": "post", "more": false, "not_asked": [], "degraded": [],
        "hits": [{"kind": "post", "ref": "slate:shed#7", "id": "7", "title": "rain",
            "board": "shed", "tool": "omp", "at_unix": 1_764_590_400}]});
    let found = json!({"posts": [{"board": "shed", "seq": 7, "kind": "tried", "line": "rain",
        "failed": "it came off", "who": {"tag": "omp/4489"}}], "some": []});
    let daemon = fake(vec![
        ("post /api/lookup", 200, thing.to_string()),
        ("post /api/slates-search", 200, found.to_string()),
    ])
    .await;
    let home = tempfile::tempdir().unwrap();
    let out = run(&daemon.url, home.path(), &["show", "slate:shed#7"]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success());
    assert!(text.contains("archived"), "{text}");
    assert!(text.contains("#7 tried [omp/4489] rain"), "{text}");
    assert!(text.contains("failed: it came off"), "{text}");
}

/// A look-up knows the line of a post; when nothing gives the rest, that is said.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_post_of_which_only_the_line_is_known_says_so() {
    let thing = json!({"asked": "post", "more": false, "not_asked": [], "degraded": [],
        "hits": [{"kind": "post", "ref": "slate:shed#7", "id": "7", "title": "rain",
            "board": "shed", "tool": "omp", "at_unix": 1_764_590_400}]});
    let daemon = fake(vec![
        ("post /api/lookup", 200, thing.to_string()),
        (
            "post /api/slates-search",
            200,
            json!({"posts": [], "some": []}).to_string(),
        ),
    ])
    .await;
    let home = tempfile::tempdir().unwrap();
    let out = run(&daemon.url, home.path(), &["show", "slate:shed#7"]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success());
    assert!(text.contains("only its line could be read"), "{text}");
}
