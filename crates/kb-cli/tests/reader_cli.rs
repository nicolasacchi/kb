//! `kb reader issue | list | revoke` end to end, offline: a temp kb.toml and a
//! temp token directory, no daemon.

use assert_cmd::Command;
use serde_json::Value;

struct Fx {
    d: tempfile::TempDir,
}

fn fixture() -> Fx {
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
             corpora = [\"docs\"]\ntokens_dir = {:?}\n",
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
