//! `kb lint` end to end, offline: a temp kb.toml + a small tree, no daemon.

use assert_cmd::Command;
use serde_json::Value;
use std::path::Path;

const META: &str = r#"<meta name="kb-category" content="c"><meta name="kb-tags" content="t">"#;

fn page(body: &str) -> String {
    format!("<html><head><title>t</title>{META}</head><body>\n{body}\n</body></html>")
}

fn write(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

/// A kb named `docs` over `<tmp>/docs`, plus its kb.toml; returns the tmp dir.
fn fixture() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("docs");
    write(&root, "ok.html", &page(""));
    write(
        &root,
        "a.html",
        &page(
            "<a href=\"ok.html\">ok</a>\n<a href=\"gone.html\">dead</a>\n\
             <a href=\"archive/old.html\">skipped</a>\n<h2 id=\"x\">1</h2><h2 id=\"x\">2</h2>",
        ),
    );
    write(&root, "archive/old.html", &page(""));
    write(&root, "bare.html", "<html><body>no metas</body></html>");
    write(&root, "sub/n.md", "[dead](nope.md)\n");
    std::fs::write(
        d.path().join("kb.toml"),
        format!(
            "[kb.docs]\npath = {:?}\nskip_patterns = [\"**/archive/**\"]\n",
            root.to_str().unwrap()
        ),
    )
    .unwrap();
    d
}

fn lint(d: &tempfile::TempDir, args: &[&str]) -> std::process::Output {
    Command::cargo_bin("kb")
        .unwrap()
        .env("KB_HOME", d.path().join("home"))
        .arg("--config")
        .arg(d.path().join("kb.toml"))
        .arg("lint")
        .args(args)
        .output()
        .unwrap()
}

fn json(o: &std::process::Output) -> Value {
    serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("json: {e}: {}", String::from_utf8_lossy(&o.stdout)))
}

#[test]
fn reports_every_class_and_exits_1() {
    let d = fixture();
    let o = lint(&d, &["--json"]);
    assert_eq!(o.status.code(), Some(1));
    let v = json(&o);
    assert_eq!(v["kb"], "docs");
    assert_eq!(v["counts"]["dead-link"], 2);
    assert_eq!(v["counts"]["not-indexed"], 1);
    assert_eq!(v["counts"]["missing-meta"], 2);
    assert_eq!(v["counts"]["duplicate-id"], 1);
    assert_eq!(v["total"], 6);
    // Skipped folder is not linted: no finding names it.
    assert!(v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .all(|f| !f["file"].as_str().unwrap().starts_with("archive/")));
    let dead: Vec<(&str, u64, &str)> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["class"] == "dead-link")
        .map(|f| {
            (
                f["file"].as_str().unwrap(),
                f["line"].as_u64().unwrap(),
                f["target"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        dead,
        vec![("a.html", 3, "gone.html"), ("sub/n.md", 1, "nope.md")]
    );
}

#[test]
fn human_summary_groups_by_class_and_caps_the_list() {
    let d = fixture();
    let o = lint(&d, &["--limit", "1"]);
    assert_eq!(o.status.code(), Some(1));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("kb lint: docs (4 files scanned)"), "{out}");
    assert!(out.contains("dead-link (2)"), "{out}");
    assert!(out.contains("... and 1 more"), "{out}");
    assert!(out.contains("6 finding(s)"), "{out}");
}

#[test]
fn class_filter_path_and_include_skipped() {
    let d = fixture();
    let v = json(&lint(&d, &["--json", "--class", "dead-link", "--advisory"]));
    assert_eq!(v["total"], 2);
    assert!(v["counts"].get("not-indexed").is_none());

    let v = json(&lint(&d, &["--json", "--path", "sub", "--advisory"]));
    assert_eq!(v["total"], 1);
    assert_eq!(v["files_scanned"], 1);

    // The skipped page carries its metas, so it adds files but no findings.
    let v = json(&lint(&d, &["--json", "--include-skipped", "--advisory"]));
    assert_eq!(v["files_scanned"], 5);
    assert_eq!(v["total"], 6);
}

#[test]
fn exit_status_advisory_and_ceiling() {
    let d = fixture();
    assert_eq!(lint(&d, &["--advisory"]).status.code(), Some(0));
    assert_eq!(lint(&d, &["--max-findings", "5"]).status.code(), Some(1));
    assert_eq!(lint(&d, &["--max-findings", "6"]).status.code(), Some(0));
    // A clean selection exits 0.
    assert_eq!(
        lint(&d, &["--path", "archive", "--include-skipped"])
            .status
            .code(),
        Some(0)
    );
}

#[test]
fn usage_errors_exit_2() {
    let d = fixture();
    for args in [
        &["--kb", "nope"][..],
        &["--class", "bogus"],
        &["--path", "../x"],
        &["--path", "missing-dir"],
    ] {
        let o = lint(&d, args);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert!(!o.stderr.is_empty());
    }
}

#[test]
fn run_errors_exit_2_not_1() {
    let d = tempfile::tempdir().unwrap();
    // Missing source folder: must not look like a clean pass.
    std::fs::write(
        d.path().join("kb.toml"),
        format!(
            "[kb.g]\npath = {:?}\n",
            d.path().join("gone").to_str().unwrap()
        ),
    )
    .unwrap();
    let o = lint(&d, &["--kb", "g"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(!o.stderr.is_empty());
    // Unparseable config.
    std::fs::write(d.path().join("kb.toml"), "[kb.g\n").unwrap();
    let o = lint(&d, &["--kb", "g"]);
    assert_eq!(o.status.code(), Some(2));
}
