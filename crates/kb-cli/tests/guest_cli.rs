//! `kb guest issue | list | revoke | connector` end to end, offline: a temp
//! kb.toml and a temp token directory, no daemon.

use assert_cmd::Command;
use kb_core::reader_tokens::{self, GUEST, READER};
use serde_json::Value;

struct Fx {
    d: tempfile::TempDir,
}

const DEFAULT_GUEST: &str = "enabled = true\nhostname = \"guest.example.com\"\n";

fn fixture() -> Fx {
    fixture_with(DEFAULT_GUEST, "")
}

/// `guest_extra` is appended to the `[guest]` table, `reader_extra` to the
/// `[reader]` table. The guest ceiling names `docs` and `mem` on purpose: a
/// refusal of `mem` must come from the floor, not from the ceiling.
fn fixture_with(guest_extra: &str, reader_extra: &str) -> Fx {
    let d = tempfile::tempdir().unwrap();
    for k in ["docs", "notes", "mem", "other"] {
        std::fs::create_dir_all(d.path().join(k)).unwrap();
    }
    std::fs::write(
        d.path().join("kb.toml"),
        format!(
            "[kb.docs]\npath = {:?}\n[kb.notes]\npath = {:?}\n\
             [kb.other]\npath = {:?}\n\
             [kb.mem]\npath = {:?}\nmemory_scope = \"global\"\n\
             [server.capture]\ndefault_kb = \"notes\"\n\
             [reader]\nenabled = true\nhostname = \"reader.example.com\"\n\
             corpora = [\"docs\", \"mem\"]\ntokens_dir = {:?}\n{reader_extra}\
             [guest]\ncorpora = [\"docs\", \"mem\", \"notes\"]\n\
             tokens_dir = {:?}\n{guest_extra}",
            d.path().join("docs"),
            d.path().join("notes"),
            d.path().join("other"),
            d.path().join("mem"),
            d.path().join("reader-tokens"),
            d.path().join("tokens"),
        ),
    )
    .unwrap();
    Fx { d }
}

fn tokens(fx: &Fx) -> std::path::PathBuf {
    fx.d.path().join("tokens")
}

fn kb(fx: &Fx, args: &[&str]) -> std::process::Output {
    Command::cargo_bin("kb")
        .unwrap()
        .env("KB_HOME", fx.d.path().join("home"))
        .arg("--config")
        .arg(fx.d.path().join("kb.toml"))
        .arg("guest")
        .args(args)
        .output()
        .unwrap()
}

fn out(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn issue_json(fx: &Fx, extra: &[&str]) -> Value {
    let mut a = vec!["issue", "--label", "muse", "--kb", "docs", "--json"];
    a.extend_from_slice(extra);
    let o = kb(fx, &a);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    serde_json::from_slice(&o.stdout).unwrap()
}

fn nothing_written(fx: &Fx) {
    assert!(
        !tokens(fx).exists() || std::fs::read_dir(tokens(fx)).unwrap().count() == 0,
        "nothing is written on a refusal"
    );
}

fn refused(fx: &Fx, args: &[&str], needle: &str) {
    let o = kb(fx, args);
    assert_eq!(o.status.code(), Some(2), "{args:?}");
    assert!(
        o.stdout.is_empty(),
        "nothing is printed on refusal {args:?}"
    );
    assert!(err(&o).contains(needle), "{args:?}: {}", err(&o));
    nothing_written(fx);
}

#[test]
fn issue_refuses_an_unknown_corpus() {
    let fx = fixture();
    refused(
        &fx,
        &["issue", "--label", "x", "--kb", "nope"],
        "not a configured",
    );
}

#[test]
fn issue_refuses_a_memory_corpus_even_when_the_reader_waives_its_own_floor() {
    // `mem` is in the guest ceiling AND the reader waiver is on: only the
    // guest floor can refuse it.
    let fx = fixture_with(DEFAULT_GUEST, "unsafe_allow_personal_corpora = true\n");
    refused(
        &fx,
        &["issue", "--label", "x", "--kb", "mem"],
        "cannot be exposed to guests",
    );
}

#[test]
fn issue_refuses_the_capture_corpus_though_it_is_in_the_ceiling() {
    let fx = fixture();
    refused(
        &fx,
        &["issue", "--label", "x", "--kb", "notes"],
        "cannot be exposed to guests",
    );
}

#[test]
fn issue_refuses_a_corpus_outside_the_guest_ceiling() {
    let fx = fixture();
    refused(
        &fx,
        &["issue", "--label", "x", "--kb", "other"],
        "`[guest] corpora`",
    );
}

#[test]
fn issue_refuses_an_expiry_above_the_maximum() {
    let fx = fixture();
    refused(
        &fx,
        &["issue", "--label", "x", "--kb", "docs", "--expires", "91d"],
        "max_expiry_days",
    );
    // The hard limit holds even when the config asks for more.
    let fx = fixture_with("max_expiry_days = 400\n", "");
    refused(
        &fx,
        &["issue", "--label", "x", "--kb", "docs", "--expires", "366d"],
        "hard limit 90",
    );
}

#[test]
fn issue_refuses_drop_when_drops_are_off_and_names_the_key() {
    let fx = fixture();
    refused(
        &fx,
        &["issue", "--label", "x", "--kb", "docs", "--drop"],
        "[guest] drops",
    );
    // With drops on it is granted and recorded.
    let fx = fixture_with("drops = true\n", "");
    assert_eq!(issue_json(&fx, &["--drop"])["drop"], true);
    assert_eq!(issue_json(&fx, &[])["drop"], false);
}

#[test]
fn issue_refuses_an_empty_label_and_a_missing_kb() {
    let fx = fixture();
    refused(
        &fx,
        &["issue", "--label", "  ", "--kb", "docs"],
        "--label must be",
    );
    let o = kb(&fx, &["issue", "--label", "x"]);
    assert_eq!(o.status.code(), Some(2), "--kb is required");
    nothing_written(&fx);
}

#[test]
fn issue_writes_one_guest_family_record_holding_only_the_hash() {
    let fx = fixture();
    let v = issue_json(&fx, &[]);
    let token = v["token"].as_str().unwrap();
    assert!(token.starts_with(GUEST.prefix) && token.len() == reader_tokens::TOKEN_LEN);
    let recs = reader_tokens::read_all(&GUEST, &tokens(&fx)).unwrap();
    assert_eq!(recs.len(), 1);
    assert_eq!(recs[0].id, v["id"].as_str().unwrap());
    assert_eq!(recs[0].sha256, reader_tokens::hash_token(token));
    assert_eq!(recs[0].kbs, vec!["docs".to_string()]);
    assert!(
        reader_tokens::read_all(&READER, &tokens(&fx)).is_err(),
        "the same directory read as the reader family yields no usable record"
    );
    for e in std::fs::read_dir(tokens(&fx)).unwrap() {
        let body = std::fs::read_to_string(e.unwrap().path()).unwrap();
        assert!(!body.contains(token), "the cleartext token is not stored");
    }
}

#[test]
fn issue_prints_the_token_once_after_a_setup_block_that_holds_no_secret() {
    let fx = fixture_with(&format!("{DEFAULT_GUEST}drops = true\n"), "");
    let o = kb(
        &fx,
        &[
            "issue",
            "--label",
            "muse",
            "--kb",
            "docs",
            "--drop",
            "--expires",
            "7d",
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let text = out(&o);
    let token = reader_tokens::read_all(&GUEST, &tokens(&fx)).unwrap();
    assert_eq!(token.len(), 1);
    let lines: Vec<&str> = text.lines().collect();
    let tok_lines: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with(GUEST.prefix))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(tok_lines.len(), 1, "{text}");
    let tok = lines[tok_lines[0]];
    assert_eq!(
        text.matches(tok).count(),
        1,
        "the token occurs exactly once"
    );
    assert_eq!(reader_tokens::hash_token(tok), token[0].sha256);
    assert!(!err(&o).contains(tok));
    let warn = lines
        .iter()
        .position(|l| *l == kb_cli_warning())
        .expect("the one-line warning");
    assert!(warn < tok_lines[0], "the warning comes before the token");
    assert!(
        lines[warn - 1].is_empty(),
        "a blank line before the warning"
    );
    assert!(lines[warn].contains("Never paste it into a chat"));
    assert_eq!(tok_lines[0], warn + 1, "the token is on a line of its own");
    let setup = lines[..warn].join("\n");
    assert!(!setup.contains(tok) && !setup.contains(GUEST.prefix));
    let id = &token[0].id;
    for want in [
        "https://guest.example.com/g/v1/",
        "muse",
        "docs",
        "Drops: yes",
        "Authorization: Bearer <key>",
        &format!("kb guest revoke {id}"),
        "Daily limits",
    ] {
        assert!(setup.contains(want), "setup lacks {want:?}: {setup}");
    }
}

/// The warning line the command prints (the constant lives in the binary
/// crate, which an integration test cannot import).
fn kb_cli_warning() -> &'static str {
    "KEY (shown once, not stored): put it in the agent platform's secret field. Never paste it into a chat or a prompt. Anyone holding it can read the corpora above until it expires or is revoked."
}

#[test]
fn issue_refuses_sessions_when_no_root_is_listed_and_records_it_when_one_is() {
    let fx = fixture();
    refused(
        &fx,
        &["issue", "--label", "x", "--kb", "docs", "--sessions"],
        "[guest] session_roots",
    );
    let fx = fixture_with(
        "session_roots = [\"/home/op/alpha\", \"/home/op/beta\"]\n",
        "",
    );
    assert_eq!(issue_json(&fx, &["--sessions"])["sessions"], true);
    assert_eq!(issue_json(&fx, &[])["sessions"], false);
    let o = kb(
        &fx,
        &["issue", "--label", "y", "--kb", "docs", "--sessions"],
    );
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(
        out(&o).contains("Sessions: alpha, beta (read the conversation)"),
        "{}",
        out(&o)
    );
    let l = kb(&fx, &["list", "--json"]);
    let rows: Value = serde_json::from_slice(&l.stdout).unwrap();
    let n = rows
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["sessions"] == true)
        .count();
    assert_eq!(n, 2);
}

#[test]
fn issue_json_is_one_object_with_exactly_the_documented_keys() {
    let fx = fixture();
    let o = kb(&fx, &["issue", "--label", "muse", "--kb", "docs", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_slice(&o.stdout).expect("stdout is exactly one JSON value");
    let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["base_url", "drop", "expires", "id", "kbs", "label", "sessions", "token"]
    );
    assert_eq!(v["base_url"], "https://guest.example.com/g/v1/");
    assert_eq!(v["kbs"], serde_json::json!(["docs"]));
}

#[test]
fn issue_notes_a_disabled_surface_and_a_missing_hostname_on_stderr_not_as_refusals() {
    let fx = fixture_with("enabled = false\n", "");
    let o = kb(&fx, &["issue", "--label", "x", "--kb", "docs"]);
    assert_eq!(o.status.code(), Some(0));
    assert!(err(&o).contains("enabled"), "{}", err(&o));
    assert!(err(&o).contains("hostname"), "{}", err(&o));
    assert!(out(&o).contains("<guest-host>"));
}

#[test]
fn list_shows_live_expired_and_revoked_and_never_a_token_or_a_hash() {
    let fx = fixture();
    let live = issue_json(&fx, &[]);
    let to_revoke = issue_json(&fx, &[]);
    let rid = to_revoke["id"].as_str().unwrap();
    assert_eq!(kb(&fx, &["revoke", rid]).status.code(), Some(0));
    let now = chrono::Utc::now().timestamp();
    let (etok, erec) = reader_tokens::issue(
        &GUEST,
        "old",
        vec!["docs".into()],
        now - 40 * 86_400,
        now - 10 * 86_400,
        false,
    )
    .unwrap();
    reader_tokens::write_record(&tokens(&fx), &erec).unwrap();

    let o = kb(&fx, &["list", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let rows: Value = serde_json::from_slice(&o.stdout).unwrap();
    let state = |id: &str| {
        rows.as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id)
            .unwrap()["state"]
            .clone()
    };
    assert_eq!(rows.as_array().unwrap().len(), 3);
    assert_eq!(state(live["id"].as_str().unwrap()), "live");
    assert_eq!(state(rid), "revoked");
    assert_eq!(state(&erec.id), "expired");

    let human = kb(&fx, &["list"]);
    let human = out(&human);
    for secret in [
        live["token"].as_str().unwrap(),
        to_revoke["token"].as_str().unwrap(),
        etok.as_str(),
        &reader_tokens::hash_token(live["token"].as_str().unwrap()),
        &erec.sha256,
        "kbg_",
    ] {
        assert!(!human.contains(secret), "list leaks {secret}");
        assert!(!String::from_utf8_lossy(&o.stdout).contains(secret));
    }
    assert!(human.contains("DROP") && human.contains("live") && human.contains("expired"));
}

#[test]
fn list_of_a_directory_that_does_not_exist_is_empty_not_an_error() {
    let fx = fixture();
    let o = kb(&fx, &["list", "--json"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(
        serde_json::from_slice::<Value>(&o.stdout).unwrap(),
        serde_json::json!([])
    );
    assert_eq!(kb(&fx, &["list"]).status.code(), Some(0));
}

#[test]
fn revoke_by_full_id_and_by_prefix_is_idempotent() {
    let fx = fixture();
    let a = issue_json(&fx, &[])["id"].as_str().unwrap().to_string();
    assert_eq!(kb(&fx, &["revoke", &a]).status.code(), Some(0));
    let again = kb(&fx, &["revoke", &a]);
    assert_eq!(again.status.code(), Some(0));
    let text = out(&again);
    assert!(text.contains("calls already waiting"), "{text}");
    assert!(text.contains("has left this machine"), "{text}");
    let b = issue_json(&fx, &[])["id"].as_str().unwrap().to_string();
    let by_prefix = kb(&fx, &["revoke", &b[..7]]);
    assert_eq!(by_prefix.status.code(), Some(0), "{}", err(&by_prefix));
    let recs = reader_tokens::read_all(&GUEST, &tokens(&fx)).unwrap();
    assert!(recs.iter().all(|r| r.revoked && r.revoked_at.is_some()));
}

#[test]
fn revoke_refuses_an_ambiguous_prefix_and_an_unknown_id() {
    let fx = fixture();
    let mut ids: Vec<String> = Vec::new();
    loop {
        ids.push(issue_json(&fx, &[])["id"].as_str().unwrap().to_string());
        let firsts: Vec<char> = ids.iter().map(|i| i.chars().next().unwrap()).collect();
        if let Some(c) = firsts
            .iter()
            .find(|c| firsts.iter().filter(|d| d == c).count() > 1)
        {
            let o = kb(&fx, &["revoke", &c.to_string()]);
            assert_eq!(o.status.code(), Some(2));
            assert!(err(&o).contains("ambiguous"), "{}", err(&o));
            break;
        }
        assert!(ids.len() < 40);
    }
    let o = kb(&fx, &["revoke", "zzzzzzzz"]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(kb(&fx, &["revoke", ""]).status.code(), Some(2));
    assert!(reader_tokens::read_all(&GUEST, &tokens(&fx))
        .unwrap()
        .iter()
        .all(|r| !r.revoked));
}

#[test]
fn revoke_never_touches_a_reader_token() {
    let fx = fixture();
    issue_json(&fx, &[]);
    let rdir = fx.d.path().join("reader-tokens");
    let now = chrono::Utc::now().timestamp();
    let (_, rrec) = reader_tokens::issue(
        &READER,
        "ereader",
        vec!["docs".into()],
        now,
        now + 30 * 86_400,
        false,
    )
    .unwrap();
    reader_tokens::write_record(&rdir, &rrec).unwrap();
    // The reader's id is unknown to the guest directory.
    let o = kb(&fx, &["revoke", &rrec.id]);
    assert_eq!(o.status.code(), Some(2));
    // Even when pointed at the reader's directory, a guest revoke is refused.
    let o = kb(
        &fx,
        &["revoke", &rrec.id, "--tokens-dir", rdir.to_str().unwrap()],
    );
    assert_eq!(o.status.code(), Some(2));
    let after = reader_tokens::read_all(&READER, &rdir).unwrap();
    assert_eq!(after.len(), 1);
    assert!(
        !after[0].revoked,
        "a guest revoke must not revoke a reader token"
    );
}

#[test]
fn connector_prints_the_renderer_text_byte_for_byte_and_never_a_key() {
    let fx = fixture();
    let want = kb_core::guest::render::connector_markdown("https://example.org").unwrap();
    let o = kb(&fx, &["connector", "--url", "https://example.org"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(o.stdout, want.as_bytes());
    let want = kb_core::guest::render::connector_markdown("https://guest.example.com").unwrap();
    let o = kb(&fx, &["connector"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(o.stdout, want.as_bytes());
    assert!(!out(&o).contains(GUEST.prefix));
    // Issuing a key first does not put it in the connector text.
    let tok = issue_json(&fx, &[])["token"].as_str().unwrap().to_string();
    assert!(!out(&kb(&fx, &["connector"])).contains(&tok));
}

#[test]
fn connector_refuses_with_neither_a_url_nor_a_hostname() {
    let fx = fixture_with("hostname = \"\"\n", "");
    let o = kb(&fx, &["connector"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(o.stdout.is_empty());
    assert!(err(&o).contains("--url"), "{}", err(&o));
}

#[test]
fn the_guest_command_has_exactly_seven_verbs() {
    let fx = fixture();
    let o = kb(&fx, &["--help"]);
    assert_eq!(o.status.code(), Some(0));
    let help = out(&o);
    let mut verbs: Vec<String> = help
        .lines()
        .skip_while(|l| !l.starts_with("Commands:"))
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        .filter(|l| l.starts_with("  ") && !l.starts_with("   "))
        .filter_map(|l| l.split_whitespace().next().map(str::to_string))
        .collect();
    verbs.sort();
    assert_eq!(
        verbs,
        [
            "connector",
            "drops",
            "help",
            "issue",
            "list",
            "log",
            "pause",
            "reject",
            "revoke",
            "status"
        ],
        "{help}"
    );
}

// ---- Review round (GCLI1R) -------------------------------------------------

fn edit_config(fx: &Fx, from: &str, to: &str) {
    let p = fx.d.path().join("kb.toml");
    let s = std::fs::read_to_string(&p).unwrap();
    assert!(s.contains(from), "{from:?} not in the config");
    std::fs::write(&p, s.replace(from, to)).unwrap();
}

fn reader_dir(fx: &Fx) -> std::path::PathBuf {
    fx.d.path().join("reader-tokens")
}

fn kb_reader(fx: &Fx, args: &[&str]) -> std::process::Output {
    Command::cargo_bin("kb")
        .unwrap()
        .env("KB_HOME", fx.d.path().join("home"))
        .arg("--config")
        .arg(fx.d.path().join("kb.toml"))
        .arg("reader")
        .args(args)
        .output()
        .unwrap()
}

/// One live reader link in the reader's own directory.
fn seed_reader_link(fx: &Fx) {
    let now = chrono::Utc::now().timestamp();
    let (_, rec) = reader_tokens::issue(
        &READER,
        "ereader",
        vec!["docs".into()],
        now,
        now + 30 * 86_400,
        false,
    )
    .unwrap();
    reader_tokens::write_record(&reader_dir(fx), &rec).unwrap();
}

/// After a refusal the reader's links still work: `kb reader list` succeeds
/// and the directory holds exactly the one reader record.
fn reader_still_works(fx: &Fx) {
    let o = kb_reader(fx, &["list", "--json"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let rows: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(
        reader_tokens::read_all(&READER, &reader_dir(fx))
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn issue_never_writes_a_guest_key_into_the_readers_directory_set_by_config() {
    let fx = fixture();
    seed_reader_link(&fx);
    edit_config(
        &fx,
        &format!("tokens_dir = {:?}\n", tokens(&fx)),
        &format!("tokens_dir = {:?}\n", reader_dir(&fx)),
    );
    let o = kb(&fx, &["issue", "--label", "x", "--kb", "docs"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(o.stdout.is_empty());
    assert!(err(&o).contains("reader's token directory"), "{}", err(&o));
    reader_still_works(&fx);
}

#[test]
fn issue_never_writes_a_guest_key_into_the_readers_directory_given_by_tokens_dir() {
    let fx = fixture();
    seed_reader_link(&fx);
    let rdir = reader_dir(&fx);
    let o = kb(
        &fx,
        &[
            "issue",
            "--label",
            "x",
            "--kb",
            "docs",
            "--tokens-dir",
            rdir.to_str().unwrap(),
        ],
    );
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(o.stdout.is_empty());
    assert!(err(&o).contains("reader's token directory"), "{}", err(&o));
    // The same directory spelled with a dot segment and a trailing slash.
    let alias = format!("{}/./", rdir.display());
    let o = kb(
        &fx,
        &[
            "issue",
            "--label",
            "x",
            "--kb",
            "docs",
            "--tokens-dir",
            &alias,
        ],
    );
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    reader_still_works(&fx);
}

#[test]
fn issue_never_writes_a_guest_key_into_the_readers_default_state_directory() {
    let fx = fixture();
    // No `[reader] tokens_dir`: the reader's directory is `<state>/reader-tokens`.
    edit_config(&fx, &format!("tokens_dir = {:?}\n", reader_dir(&fx)), "");
    let state = kb_core::paths::KbPaths::rooted_at(&fx.d.path().join("home"), "default").state;
    let rdir = state.join("reader-tokens");
    let o = kb(
        &fx,
        &[
            "issue",
            "--label",
            "x",
            "--kb",
            "docs",
            "--tokens-dir",
            rdir.to_str().unwrap(),
        ],
    );
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(err(&o).contains("reader's token directory"), "{}", err(&o));
    assert!(!rdir.exists() || std::fs::read_dir(&rdir).unwrap().count() == 0);
}

#[test]
fn issue_refuses_a_directory_holding_a_record_the_daemon_would_refuse_and_names_the_file() {
    let fx = fixture();
    issue_json(&fx, &[]);
    // A damaged file.
    std::fs::write(tokens(&fx).join("deadbeef.json"), "{ not json").unwrap();
    let o = kb(&fx, &["issue", "--label", "x", "--kb", "docs"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(o.stdout.is_empty());
    assert!(err(&o).contains("deadbeef.json"), "{}", err(&o));
    std::fs::remove_file(tokens(&fx).join("deadbeef.json")).unwrap();
    // A record of the other family.
    let now = chrono::Utc::now().timestamp();
    let (_, rrec) =
        reader_tokens::issue(&READER, "r", vec!["docs".into()], now, now + 86_400, false).unwrap();
    reader_tokens::write_record(&tokens(&fx), &rrec).unwrap();
    let o = kb(&fx, &["issue", "--label", "x", "--kb", "docs"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(
        err(&o).contains(&format!("{}.json", rrec.id)),
        "{}",
        err(&o)
    );
    // Nothing was added: the first key and the foreign record only.
    assert_eq!(std::fs::read_dir(tokens(&fx)).unwrap().count(), 2);
}

#[test]
fn list_of_a_directory_that_exists_but_cannot_be_read_is_an_error_not_an_empty_list() {
    use std::os::unix::fs::PermissionsExt as _;
    let fx = fixture();
    issue_json(&fx, &[]);
    let dir = tokens(&fx);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
    let readable = std::fs::read_dir(&dir).is_ok();
    let o = kb(&fx, &["list"]);
    let o_json = kb(&fx, &["list", "--json"]);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    if readable {
        return; // running as a user that reads through mode 000
    }
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    assert!(!out(&o).contains("No guest tokens"), "{}", out(&o));
    assert_eq!(o_json.status.code(), Some(2));
}

#[test]
fn the_guest_help_names_the_capture_waiver_and_not_an_unconditional_capture_refusal() {
    let fx = fixture();
    let o = kb(&fx, &["issue", "--help"]);
    let help = out(&o);
    assert!(help.contains("acknowledge_capture_corpora"), "{help}");
    assert!(!help.contains("capture corpus is always"), "{help}");
}

#[test]
fn issue_notes_every_hard_guest_problem_that_keeps_the_daemon_from_mounting() {
    let fx = fixture_with(&format!("{DEFAULT_GUEST}max_expiry_days = 120\n"), "");
    let o = kb(&fx, &["issue", "--label", "x", "--kb", "docs"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(err(&o).contains("will not start"), "{}", err(&o));
    assert!(err(&o).contains("max_expiry_days"), "{}", err(&o));
    // A sound config gets no such note.
    let ok = fixture();
    let o = kb(&ok, &["issue", "--label", "x", "--kb", "docs"]);
    assert_eq!(o.status.code(), Some(0));
    assert!(!err(&o).contains("will not start"), "{}", err(&o));
}

#[test]
fn issue_builds_the_base_url_from_the_hostname_as_the_daemon_normalises_it() {
    let fx = fixture_with(
        "enabled = true\nhostname = \"https://guest.example.com\"\n",
        "",
    );
    let o = kb(&fx, &["issue", "--label", "x", "--kb", "docs", "--json"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["base_url"], "https://<guest-host>/g/v1/");
    assert!(err(&o).contains("/guest/hostname"), "{}", err(&o));
    // A spelling the daemon accepts: upper case and a trailing dot.
    let fx = fixture_with("enabled = true\nhostname = \"Guest.Example.com.\"\n", "");
    let v = issue_json(&fx, &[]);
    assert_eq!(v["base_url"], "https://guest.example.com/g/v1/");
}

#[test]
fn connector_accepts_the_spelling_the_daemon_accepts_and_names_the_key_when_it_refuses() {
    let fx = fixture_with("enabled = true\nhostname = \"Guest.Example.com.\"\n", "");
    let want = kb_core::guest::render::connector_markdown("https://guest.example.com").unwrap();
    let o = kb(&fx, &["connector"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(o.stdout, want.as_bytes());
    let fx = fixture_with(
        "enabled = true\nhostname = \"https://guest.example.com\"\n",
        "",
    );
    let o = kb(&fx, &["connector"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("`[guest] hostname`"), "{}", err(&o));
    assert!(!err(&o).contains("--url `"), "{}", err(&o));
}

#[test]
fn issue_notes_the_directory_a_relative_tokens_dir_resolves_to() {
    let fx = fixture();
    edit_config(
        &fx,
        &format!("tokens_dir = {:?}\n", tokens(&fx)),
        "tokens_dir = \"rel-tokens\"\n",
    );
    let o = Command::cargo_bin("kb")
        .unwrap()
        .env("KB_HOME", fx.d.path().join("home"))
        .current_dir(fx.d.path())
        .arg("--config")
        .arg(fx.d.path().join("kb.toml"))
        .args(["guest", "issue", "--label", "x", "--kb", "docs"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let abs = fx.d.path().canonicalize().unwrap().join("rel-tokens");
    assert!(err(&o).contains(&abs.display().to_string()), "{}", err(&o));
    assert!(abs.exists());
}

#[test]
fn the_printed_revoke_command_carries_tokens_dir_when_the_key_was_issued_with_it() {
    let fx = fixture();
    let alt = fx.d.path().join("alt-tokens");
    let o = kb(
        &fx,
        &[
            "issue",
            "--label",
            "x",
            "--kb",
            "docs",
            "--tokens-dir",
            alt.to_str().unwrap(),
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let id = reader_tokens::read_all(&GUEST, &alt).unwrap()[0].id.clone();
    assert!(
        out(&o).contains(&format!(
            "kb guest revoke {id} --tokens-dir {}",
            alt.display()
        )),
        "{}",
        out(&o)
    );
    let o = kb(&fx, &["issue", "--label", "x", "--kb", "docs"]);
    assert!(!out(&o).contains("--tokens-dir"), "{}", out(&o));
}

#[test]
fn list_marks_a_record_created_in_the_future_not_yet_valid_as_the_daemon_refuses_it() {
    let fx = fixture();
    let now = chrono::Utc::now().timestamp();
    let (_, rec) = reader_tokens::issue(
        &GUEST,
        "later",
        vec!["docs".into()],
        now + 3_600,
        now + 86_400,
        false,
    )
    .unwrap();
    reader_tokens::write_record(&tokens(&fx), &rec).unwrap();
    let o = kb(&fx, &["list", "--json"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let rows: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(rows[0]["state"], "not-yet-valid");
    assert!(out(&kb(&fx, &["list"])).contains("not-yet-valid"));
}

#[test]
fn the_expiry_ceiling_comes_from_the_configured_max_expiry_days() {
    let fx = fixture_with(&format!("{DEFAULT_GUEST}max_expiry_days = 14\n"), "");
    refused(
        &fx,
        &["issue", "--label", "x", "--kb", "docs", "--expires", "30d"],
        "max_expiry_days",
    );
    let v = issue_json(&fx, &["--expires", "14d"]);
    assert!(v["expires"].as_i64().is_some());
}

#[test]
fn the_default_expiry_is_the_guests_not_the_readers() {
    let fx = fixture_with(
        &format!("{DEFAULT_GUEST}default_expiry_days = 9\n"),
        "default_expiry_days = 60\n",
    );
    issue_json(&fx, &[]);
    let rec = &reader_tokens::read_all(&GUEST, &tokens(&fx)).unwrap()[0];
    assert_eq!(rec.expires - rec.created, 9 * 86_400);
}

#[test]
fn without_a_tokens_dir_the_record_lands_in_the_guest_tokens_of_the_configured_daemon_state() {
    let fx = fixture();
    edit_config(&fx, &format!("tokens_dir = {:?}\n", tokens(&fx)), "");
    let mut s = std::fs::read_to_string(fx.d.path().join("kb.toml")).unwrap();
    s.push_str("\n[daemon]\nname = \"gd\"\n");
    std::fs::write(fx.d.path().join("kb.toml"), s).unwrap();
    issue_json(&fx, &[]);
    let paths = kb_core::paths::KbPaths::rooted_at(&fx.d.path().join("home"), "gd");
    assert_eq!(
        reader_tokens::read_all(&GUEST, &paths.guest_tokens_dir())
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn list_reads_the_guest_last_use_file_not_the_readers() {
    let fx = fixture();
    let id = issue_json(&fx, &[])["id"].as_str().unwrap().to_string();
    let state = kb_core::paths::KbPaths::rooted_at(&fx.d.path().join("home"), "default").state;
    let map = |t: i64| std::collections::BTreeMap::from([(id.clone(), t)]);
    reader_tokens::write_last_used(&GUEST, &state, &map(1_700_000_000)).unwrap();
    reader_tokens::write_last_used(&READER, &state, &map(1_600_000_000)).unwrap();
    let o = kb(&fx, &["list", "--json"]);
    let rows: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(rows[0]["last_used"], 1_700_000_000);
}

#[test]
fn the_setup_block_holds_the_expiry_date_and_the_configured_limits() {
    let fx = fixture_with(
        &format!(
            "{DEFAULT_GUEST}drops = true\ndocs_per_day = 77\nbytes_per_day = 5000000\n\
             rate_per_minute = 33\ndrops_per_day = 7\nmax_pending_drops = 3\nmax_drop_bytes = 1000\n"
        ),
        "",
    );
    let o = kb(&fx, &["issue", "--label", "x", "--kb", "docs", "--drop"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let text = out(&o);
    let setup = text.split(kb_cli_warning()).next().unwrap();
    let rec = &reader_tokens::read_all(&GUEST, &tokens(&fx)).unwrap()[0];
    let date = chrono::DateTime::from_timestamp(rec.expires, 0)
        .unwrap()
        .format("%Y-%m-%d")
        .to_string();
    for want in [
        format!("Expires: {date}"),
        "Daily limits: 77 documents, 5000000 bytes read; 33 requests a minute".to_string(),
        "Drops: at most 7 a day, 3 pending, 1000 bytes each".to_string(),
    ] {
        assert!(setup.contains(&want), "setup lacks {want:?}: {setup}");
    }
}
