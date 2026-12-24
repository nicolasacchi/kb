//! `kb reader issue | list | set | revoke` end to end, offline: a temp kb.toml and a
//! temp token directory, no daemon.

use assert_cmd::Command;
use serde_json::Value;

struct Fx {
    d: tempfile::TempDir,
}

fn fixture() -> Fx {
    fixture_with("comment_corpora = [\"docs\"]\n")
}

/// `extra` is appended to the `[reader]` table.
fn fixture_with(extra: &str) -> Fx {
    let d = tempfile::tempdir().unwrap();
    for k in ["docs", "notes", "mem"] {
        std::fs::create_dir_all(d.path().join(k)).unwrap();
    }
    std::fs::write(
        d.path().join("kb.toml"),
        format!(
            "[kb.docs]\npath = {:?}\n[kb.notes]\npath = {:?}\n\
             [kb.mem]\npath = {:?}\nmemory_scope = \"global\"\n\
             [server.capture]\ndefault_kb = \"notes\"\n\
             [reader]\nenabled = true\nhostname = \"reader.example.com\"\n\
             corpora = [\"docs\"]\ntokens_dir = {:?}\n{extra}",
            d.path().join("docs"),
            d.path().join("notes"),
            d.path().join("mem"),
            d.path().join("tokens"),
        ),
    )
    .unwrap();
    Fx { d }
}

fn kb(fx: &Fx, args: &[&str]) -> std::process::Output {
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

fn issue_json(fx: &Fx, extra: &[&str]) -> Value {
    let mut a = vec!["issue", "--label", "ereader", "--kb", "docs", "--json"];
    a.extend_from_slice(extra);
    let o = kb(fx, &a);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    serde_json::from_slice(&o.stdout).unwrap()
}

#[test]
fn issue_prints_the_link_once_and_stores_only_a_hash() {
    let fx = fixture();
    let v = issue_json(&fx, &[]);
    let token = v["token"].as_str().unwrap();
    assert!(token.starts_with("kbr_") && token.len() == 47);
    assert_eq!(
        v["url"].as_str().unwrap(),
        format!("https://reader.example.com/r/{token}/")
    );
    let mut files = 0;
    for e in std::fs::read_dir(fx.d.path().join("tokens")).unwrap() {
        let body = std::fs::read_to_string(e.unwrap().path()).unwrap();
        assert!(
            !body.contains(token),
            "the cleartext token must not be stored"
        );
        files += 1;
    }
    assert_eq!(files, 1);
    let l = kb(&fx, &["list"]);
    let out = String::from_utf8_lossy(&l.stdout);
    assert!(out.contains("ereader") && out.contains("live") && !out.contains(token));
}

#[test]
fn issue_refuses_memory_unlisted_unknown_and_long_expiry() {
    let fx = fixture();
    for (kbs, exp) in [
        ("mem", "90d"),
        ("notes", "90d"),
        ("nope", "90d"),
        ("docs", "366d"),
        ("docs", "0d"),
    ] {
        let o = kb(
            &fx,
            &["issue", "--label", "x", "--kb", kbs, "--expires", exp],
        );
        assert_eq!(o.status.code(), Some(2), "{kbs} {exp}");
        assert!(o.stdout.is_empty(), "nothing is printed on refusal");
    }
    assert!(
        !fx.d.path().join("tokens").exists()
            || std::fs::read_dir(fx.d.path().join("tokens"))
                .unwrap()
                .count()
                == 0
    );
}

#[test]
fn revoke_by_id_is_idempotent_and_shows_in_list() {
    let fx = fixture();
    let id = issue_json(&fx, &[])["id"].as_str().unwrap().to_string();
    assert_eq!(kb(&fx, &["revoke", &id]).status.code(), Some(0));
    assert_eq!(kb(&fx, &["revoke", &id]).status.code(), Some(0));
    let l = kb(&fx, &["list", "--json"]);
    let rows: Value = serde_json::from_slice(&l.stdout).unwrap();
    assert_eq!(rows[0]["state"], "revoked");
    assert_eq!(kb(&fx, &["revoke", "zzzzzzzz"]).status.code(), Some(2));
}

fn rows(fx: &Fx) -> Value {
    let l = kb(fx, &["list", "--json"]);
    serde_json::from_slice(&l.stdout).unwrap()
}

#[test]
fn issue_with_comments_records_the_grant_and_list_shows_it() {
    let fx = fixture();
    let plain = issue_json(&fx, &[]);
    assert_eq!(plain["comments"], false);
    let v = issue_json(&fx, &["--comments"]);
    assert_eq!(v["comments"], true);
    let id = v["id"].as_str().unwrap();
    let rec =
        std::fs::read_to_string(fx.d.path().join("tokens").join(format!("{id}.json"))).unwrap();
    assert!(rec.contains("\"comments\": true"), "{rec}");
    let plain_rec = std::fs::read_to_string(
        fx.d.path()
            .join("tokens")
            .join(format!("{}.json", plain["id"].as_str().unwrap())),
    )
    .unwrap();
    assert!(
        !plain_rec.contains("comments"),
        "off is the absent key: {plain_rec}"
    );
    let rows = rows(&fx);
    let by_id = |i: &str| {
        rows.as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == i)
            .unwrap()
            .clone()
    };
    assert_eq!(by_id(id)["comments"], true);
    assert_eq!(by_id(plain["id"].as_str().unwrap())["comments"], false);
    let human = String::from_utf8_lossy(&kb(&fx, &["list"]).stdout).into_owned();
    assert!(
        human.contains("COMMENTS") && human.contains("write"),
        "{human}"
    );
    // The human output of issue names where comments work.
    let o = kb(
        &fx,
        &["issue", "--label", "x", "--kb", "docs", "--comments"],
    );
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.contains("Comments: can read and add comments in docs"),
        "{out}"
    );
}

#[test]
fn set_comments_on_and_off_round_trips_and_is_idempotent() {
    let fx = fixture();
    let id = issue_json(&fx, &[])["id"].as_str().unwrap().to_string();
    let on = kb(&fx, &["set", &id[..4], "--comments", "on"]);
    assert_eq!(
        on.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&on.stderr)
    );
    assert!(String::from_utf8_lossy(&on.stdout).contains("comments on"));
    assert_eq!(rows(&fx)[0]["comments"], true);
    let again = kb(&fx, &["set", &id, "--comments", "on"]);
    assert_eq!(again.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&again.stdout).contains("already on"));
    let off = kb(&fx, &["set", &id, "--comments", "off"]);
    assert_eq!(off.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&off.stdout).contains("comments off"));
    assert_eq!(rows(&fx)[0]["comments"], false);
}

#[test]
fn set_refuses_unknown_ambiguous_and_dead_tokens() {
    let fx = fixture();
    assert_eq!(
        kb(&fx, &["set", "zzzzzzzz", "--comments", "on"])
            .status
            .code(),
        Some(2)
    );
    // Ambiguous: issue until two ids share a first hex digit.
    let mut ids = Vec::new();
    loop {
        ids.push(issue_json(&fx, &[])["id"].as_str().unwrap().to_string());
        let first: Vec<char> = ids.iter().map(|i| i.chars().next().unwrap()).collect();
        if let Some(c) = first
            .iter()
            .find(|c| first.iter().filter(|d| d == c).count() > 1)
        {
            let o = kb(&fx, &["set", &c.to_string(), "--comments", "on"]);
            assert_eq!(o.status.code(), Some(2));
            assert!(String::from_utf8_lossy(&o.stderr).contains("ambiguous"));
            break;
        }
        assert!(ids.len() < 40);
    }
    let dead = ids[0].clone();
    assert_eq!(kb(&fx, &["revoke", &dead]).status.code(), Some(0));
    let o = kb(&fx, &["set", &dead, "--comments", "on"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(o.stdout.is_empty());
}

#[test]
fn comments_grant_is_refused_when_no_corpus_allows_it() {
    let fx = fixture_with("");
    let o = kb(
        &fx,
        &["issue", "--label", "x", "--kb", "docs", "--comments"],
    );
    assert_eq!(o.status.code(), Some(2));
    assert!(o.stdout.is_empty(), "nothing is printed on refusal");
    assert!(String::from_utf8_lossy(&o.stderr).contains("comment_corpora"));
    assert!(
        !fx.d.path().join("tokens").exists()
            || std::fs::read_dir(fx.d.path().join("tokens"))
                .unwrap()
                .count()
                == 0,
        "nothing is written"
    );
    // And `set ... on` is refused the same way.
    let id = issue_json(&fx, &[])["id"].as_str().unwrap().to_string();
    let o = kb(&fx, &["set", &id, "--comments", "on"]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(rows(&fx)[0]["comments"], false);
}

#[test]
fn a_link_reads_as_a_listed_user_and_can_stop() {
    let fx = fixture_with("comment_corpora = [\"docs\"]\nreading_users = [\"alice\"]\n");
    let v = issue_json(&fx, &["--reads-as", "alice"]);
    assert_eq!(v["reads_as"], "alice");
    let id = v["id"].as_str().unwrap().to_string();
    let list = kb(&fx, &["list"]);
    let human = String::from_utf8_lossy(&list.stdout).into_owned();
    assert!(
        human.contains("READS AS") && human.contains("alice"),
        "{human}"
    );
    // One grant at a time leaves the other alone.
    let on = kb(&fx, &["set", &id, "--comments", "on"]);
    assert_eq!(on.status.code(), Some(0));
    assert_eq!(rows(&fx)[0]["reads_as"], "alice");
    let off = kb(&fx, &["set", &id, "--reads-as", "off"]);
    assert_eq!(off.status.code(), Some(0));
    assert!(rows(&fx)[0]["reads_as"].is_null());
    assert_eq!(rows(&fx)[0]["comments"], true);
    // Without a grant to change there is nothing to do.
    assert_eq!(kb(&fx, &["set", &id]).status.code(), Some(2));
}

#[test]
fn reading_as_somebody_the_operator_did_not_list_is_refused() {
    let fx = fixture_with("reading_users = [\"alice\"]\n");
    let o = kb(
        &fx,
        &["issue", "--label", "x", "--kb", "docs", "--reads-as", "bob"],
    );
    assert_eq!(o.status.code(), Some(2));
    assert!(o.stdout.is_empty(), "nothing is printed on refusal");
    assert!(String::from_utf8_lossy(&o.stderr).contains("reading_users"));
    let id = issue_json(&fx, &[])["id"].as_str().unwrap().to_string();
    let o = kb(&fx, &["set", &id, "--reads-as", "bob"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(rows(&fx)[0]["reads_as"].is_null());
}

#[test]
fn issue_never_writes_a_reader_link_into_the_guest_directory() {
    use kb_core::reader_tokens::{self, GUEST};
    use std::io::Write as _;
    let append_guest = |fx: &Fx, dir: &std::path::Path| {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(fx.d.path().join("kb.toml"))
            .unwrap();
        write!(f, "\n[guest]\ntokens_dir = {dir:?}\n").unwrap();
    };
    let stderr = |o: &std::process::Output| String::from_utf8_lossy(&o.stderr).into_owned();

    // Through config: `[guest] tokens_dir` is the reader's own directory.
    let fx = fixture();
    let shared = fx.d.path().join("tokens");
    append_guest(&fx, &shared);
    let o = kb(&fx, &["issue", "--label", "e", "--kb", "docs"]);
    assert_eq!(o.status.code(), Some(2), "{}", stderr(&o));
    assert!(o.stdout.is_empty());
    assert!(
        stderr(&o).contains("guest token directory"),
        "{}",
        stderr(&o)
    );
    assert!(!shared.exists() || std::fs::read_dir(&shared).unwrap().count() == 0);

    // Through --tokens-dir: the guest's directory holds a live key.
    let fx = fixture();
    let gdir = fx.d.path().join("gtokens");
    append_guest(&fx, &gdir);
    let now = chrono::Utc::now().timestamp();
    let (_, rec) =
        reader_tokens::issue(&GUEST, "g", vec!["docs".into()], now, now + 86_400, false).unwrap();
    reader_tokens::write_record(&gdir, &rec).unwrap();
    let o = kb(
        &fx,
        &[
            "issue",
            "--label",
            "e",
            "--kb",
            "docs",
            "--tokens-dir",
            gdir.to_str().unwrap(),
        ],
    );
    assert_eq!(o.status.code(), Some(2), "{}", stderr(&o));
    assert!(o.stdout.is_empty());
    assert_eq!(reader_tokens::read_all(&GUEST, &gdir).unwrap().len(), 1);
    // The guest side still lists its key.
    let g = Command::cargo_bin("kb")
        .unwrap()
        .env("KB_HOME", fx.d.path().join("home"))
        .arg("--config")
        .arg(fx.d.path().join("kb.toml"))
        .args(["guest", "list", "--json"])
        .output()
        .unwrap();
    assert_eq!(g.status.code(), Some(0), "{}", stderr(&g));
    let rows: Value = serde_json::from_slice(&g.stdout).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
}
