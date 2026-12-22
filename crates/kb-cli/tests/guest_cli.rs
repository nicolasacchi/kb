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
fn issue_json_is_one_object_with_exactly_the_documented_keys() {
    let fx = fixture();
    let o = kb(&fx, &["issue", "--label", "muse", "--kb", "docs", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_slice(&o.stdout).expect("stdout is exactly one JSON value");
    let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["base_url", "drop", "expires", "id", "kbs", "label", "token"]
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
fn the_guest_command_has_exactly_four_verbs() {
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
        ["connector", "help", "issue", "list", "revoke"],
        "{help}"
    );
}
