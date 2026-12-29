//! `kb-code shrink` works on the file alone. What it keeps and what it leaves
//! out is tested in `kb-code-server`'s own `store/shrink.rs`.

use assert_cmd::Command;
use kb_code_server::store::Store;
use predicates::str::contains;

fn shrink(db: &std::path::Path) -> Command {
    let mut command = Command::cargo_bin("kb-code").unwrap();
    command.args(["shrink", "--db", db.to_str().unwrap()]);
    command
}

#[test]
fn shrink_swaps_only_when_asked_and_not_under_a_daemon() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("index.db");
    let store = Store::open(&db).unwrap();
    store.upsert_repo("r", "/tmp/r").unwrap();
    shrink(&db)
        .arg("--swap")
        .assert()
        .failure()
        .stderr(contains("in use"));
    drop(store);

    shrink(&db)
        .assert()
        .success()
        .stdout(contains("Nothing was swapped"));
    let out = shrink(&db)
        .args(["--swap", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let report: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(report["schema"], "kbc-shrink/1");
    let original = report["original"].as_str().unwrap();
    assert!(std::path::Path::new(original).is_file());
    let store = Store::open(&db).unwrap();
    assert!(store.repo_id("r").unwrap().is_some());
}
