//! The link between a session and the documents it wrote, through a real
//! daemon: a transcript names folders of the host, `[host_paths]` says where
//! this daemon sees them, and both directions answer from that.
//!
//! The mount table is one per process, so the daemons here run one at a time.

mod common;

use common::{capture_html, poll_until, wrap_transcript, Captured};
use kb_core::config::{
    DaemonSection, DefaultsSection, KbConfig, KbSection, ProjectSection, UiSection,
};
use kb_core::ids::ArtifactId;
use kb_core::paths::KbPaths;
use kb_core::sessions::{corpus_mounts, host_roots_for, set_corpus_mounts, CorpusMount};
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;

static ONE_DAEMON: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 2025-03-01, long before any move this test makes.
const DAY: i64 = 1_740_823_200;
const HOST: &str = "/home/me/project/papers";

struct Fx {
    _one: tokio::sync::MutexGuard<'static, ()>,
    tmp: tempfile::TempDir,
    addr: SocketAddr,
}

fn section(path: PathBuf) -> KbSection {
    KbSection {
        path,
        skip_patterns: Vec::new(),
        ui: UiSection::default(),
        embedding_model: None,
        reranker_model: None,
        chunked_embeddings: false,
        graph_boost: None,
        outbound: None,
        atlas: None,
        templates: BTreeMap::new(),
        memory_scope: None,
        project_slugs: Vec::new(),
        default_search_category: None,
        code_url: None,
        code_repos: Default::default(),
        decay_policy: None,
        versions: None,
        git_dir: None,
        git_prefix: None,
        reading_progress: None,
        search: Default::default(),
        indexable_extensions: None,
        reconcile_secs: Some(0),
        capture_dir: None,
        resurface: None,
        slo: None,
        id_patterns: Vec::new(),
    }
}

fn write(root: &Path, rel: &str, body: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn page(title: &str) -> String {
    format!(
        "<html><head><title>{title}</title></head><body><h1>{title}</h1><p>text</p></body></html>"
    )
}

fn capture(root: &Path, s: Captured<'_>) {
    // The start of a session is read from the name of its capture.
    let start = chrono::DateTime::from_timestamp(s.at, 0).unwrap();
    let name = format!("session-{}-{}.html", start.format("%Y%m%dT%H%M%SZ"), s.sid);
    write(root, &format!("sessions/{name}"), &capture_html(&s));
}

/// A daemon over the corpora `docs`, `notes`, `memory` and `sessions`, filled
/// by `seed` before it starts. `hosts` are the `[host_paths]` lines: a host
/// folder and the corpus folder it is.
async fn boot(hosts: &[(&str, &str)], seed: impl FnOnce(&Path)) -> Fx {
    boot_with(hosts, BTreeMap::new(), seed).await
}

/// [`boot`] with declared projects.
async fn boot_with(
    hosts: &[(&str, &str)],
    projects: BTreeMap<String, ProjectSection>,
    seed: impl FnOnce(&Path),
) -> Fx {
    let one = ONE_DAEMON.lock().await;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for dir in ["papers", "notes", "memory", "sessions"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    seed(root);
    let mut kb = BTreeMap::new();
    let mut files = Vec::new();
    for name in ["papers", "notes", "memory", "sessions"] {
        let dir = root.join(name);
        files.push((name, std::fs::read_dir(&dir).unwrap().count()));
        let mut sec = section(dir);
        if name == "memory" {
            sec.memory_scope = Some("global".to_string());
        }
        kb.insert(KbName::new(name).unwrap(), sec);
    }
    let daemon = format!("documents-{}", root.file_name().unwrap().to_string_lossy());
    let cfg = KbConfig {
        daemon: DaemonSection {
            name: Some(daemon.clone()),
        },
        defaults: DefaultsSection {
            embedding_model: None,
            disable_embedder_fallback: true,
        },
        host_paths: hosts
            .iter()
            .map(|(host, dir)| {
                let served = root.join(dir).to_string_lossy().into_owned();
                (host.to_string(), served)
            })
            .collect(),
        projects,
        kb,
        ..Default::default()
    };
    let paths = KbPaths::rooted_at(root, daemon);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths)
        .await
        .expect("serve");
    common::wait_http_up(addr).await;
    for (name, n) in files {
        common::wait_docs_listed(addr, name, n).await;
    }
    Fx {
        _one: one,
        tmp,
        addr,
    }
}

impl Fx {
    async fn json(&self, req: reqwest::RequestBuilder) -> Value {
        let resp = req.send().await.unwrap();
        let status = resp.status();
        let body = resp.text().await.unwrap();
        assert!(status.is_success(), "{status} {body}");
        serde_json::from_str(&body).unwrap()
    }

    async fn get(&self, path: &str) -> Value {
        let url = format!("http://{}{path}", self.addr);
        self.json(reqwest::Client::new().get(url)).await
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let url = format!("http://{}{path}", self.addr);
        self.json(reqwest::Client::new().post(url).json(&body))
            .await
    }

    /// The card once the capture's files are stored: that happens a moment
    /// after the capture itself is listed.
    async fn card(&self, sid: &str) -> Value {
        poll_until(&format!("the files of session {sid}"), || async {
            let url = format!("http://{}/api/sessions/{sid}/card", self.addr);
            let resp = reqwest::get(url).await.ok()?;
            let card: Value = resp.json().await.ok()?;
            (card["files"]["total"].as_u64()? > 0).then_some(card)
        })
        .await
    }

    /// `(corpus, path, action)` of the documents of a session.
    async fn documents(&self, sid: &str) -> Vec<(String, String, String)> {
        let card = self.card(sid).await;
        let docs = card["files"]["documents"].as_array().unwrap();
        assert_eq!(card["files"]["documents_total"], docs.len());
        let text = |v: &Value| v.as_str().unwrap().to_string();
        docs.iter()
            .map(|d| {
                (
                    text(&d["kb"]),
                    text(&d["source_relative"]),
                    text(&d["action"]),
                )
            })
            .collect()
    }

    async fn sessions_of_id(&self, kb: &str, id: &str) -> Value {
        self.get(&format!("/api/artifacts/{kb}/{id}/sessions"))
            .await
    }

    async fn sessions_of(&self, kb: &str, rel: &str) -> Value {
        self.sessions_of_id(kb, ArtifactId::from_path(rel).as_str())
            .await
    }

    /// `(session, how, others)` of the one session named for a document.
    async fn written_by(&self, kb: &str, rel: &str) -> Option<(String, String, u64)> {
        let v = self.sessions_of(kb, rel).await;
        let w = v.get("written_by")?;
        Some((
            w["session_id"].as_str()?.to_string(),
            w["how"].as_str()?.to_string(),
            w["others"].as_u64()?,
        ))
    }
}

fn doc(kb: &str, rel: &str, action: &str) -> (String, String, String) {
    (kb.to_string(), rel.to_string(), action.to_string())
}

fn by(sid: &str, how: &str, others: u64) -> Option<(String, String, u64)> {
    Some((sid.to_string(), how.to_string(), others))
}

fn repo_file(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(rel)
        .canonicalize()
        .unwrap()
}

#[tokio::test]
async fn a_claude_transcript_with_host_paths_links_both_ways() {
    let sid = "d61e8c04-5f27-4a93-b8d2-90c1f7e3a582";
    let jsonl = std::fs::read_to_string(repo_file(
        "crates/kb-core/tests/session_fixtures/tool-heavy-research.jsonl",
    ))
    .unwrap();
    let fx = boot(
        &[("/home/user/project/demo/docs/notes", "papers")],
        |root| {
            write(root, "papers/adapter-landscape.html", &page("Landscape"));
            write(root, "papers/adapter-contract.html", &page("Contract"));
            write(root, "sessions/s.html", &wrap_transcript(sid, &jsonl));
        },
    )
    .await;

    // The fixture also edits a file outside the corpus: not a document.
    assert_eq!(
        fx.documents(sid).await,
        [
            doc("papers", "adapter-contract.html", "write"),
            doc("papers", "adapter-landscape.html", "write"),
        ]
    );
    assert_eq!(
        fx.written_by("papers", "adapter-landscape.html").await,
        by(sid, "wrote", 0)
    );
    // The capture of the session is not a document it wrote.
    assert_eq!(fx.written_by("sessions", "s.html").await, None);
}

/// Run the omp capture hook on a session file, as the omp extension does, with
/// a stand-in `kb` that only writes the file.
fn omp_hook(tmp: &Path, session: &Path) {
    let hooks = repo_file("plugins/kb-memory/hooks");
    let bin = tmp.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(
        hooks.join("tests/fixtures/fake-capture-kb.sh"),
        bin.join("kb"),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(bin.join("kb"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new("bash")
        .arg(hooks.join("kb-capture-omp.sh"))
        .arg(session)
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("HOME", tmp)
        .env("TMPDIR", tmp)
        .env("HOOKS_DIR", &hooks)
        .env("KB_SESSIONS_DIR", tmp.join("captured"))
        .env("KB_CAPTURE_SPOOL", tmp.join("spool"))
        .output()
        .expect("run kb-capture-omp.sh");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Put what the hook captured into the sessions corpus; how many files.
fn seed_captured(hooks: &Path, root: &Path) -> usize {
    let mut n = 0;
    for f in std::fs::read_dir(hooks.join("captured")).unwrap() {
        let f = f.unwrap();
        // The stand-in leaves out the category the real `kb` writes.
        let html = std::fs::read_to_string(f.path()).unwrap().replace(
            "<head>",
            "<head><meta name=\"kb-category\" content=\"memory-session\">",
        );
        let name = f.file_name();
        write(root, &format!("sessions/{}", name.to_string_lossy()), &html);
        n += 1;
    }
    n
}

/// KEEPPLANS: the real omp capture of a session that wrote a file outside every
/// corpus. omp says of no write whether the file was new.
#[tokio::test]
async fn what_an_omp_session_made_outside_kb_is_left_in_the_folder() {
    let fixtures = repo_file("plugins/kb-memory/hooks/tests/fixtures");
    let sid = "fx01a034-0000-0000-0000-000000000001";
    let raw = std::fs::read_to_string(fixtures.join("omp-session-commit.jsonl"))
        .unwrap()
        .replace("/tmp/widget.py", &format!("{HOST}/docs/plan.md"))
        .replace("/tmp/kb-omp-fixture", HOST);
    let file = format!("src/2026-08-24T11-00-00-000Z_{sid}.jsonl");
    for (tool, left) in [("write", vec!["docs/plan.md"]), ("edit", Vec::new())] {
        let hooks = tempfile::tempdir().unwrap();
        let raw = raw.replace("\"name\":\"edit\"", &format!("\"name\":\"{tool}\""));
        write(hooks.path(), &file, &raw);
        std::fs::create_dir_all(hooks.path().join("captured")).unwrap();
        omp_hook(hooks.path(), &hooks.path().join(&file));
        let fx = boot(&[], |root| {
            assert_eq!(seed_captured(hooks.path(), root), 1);
        })
        .await;
        let card = fx.card(sid).await;
        let listed: Vec<&str> = card["files"]["left"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["path"].as_str().unwrap())
            .collect();
        assert_eq!(listed, left, "{tool}");
        assert_eq!(card["files"]["left_total"], left.len());
    }
}

#[tokio::test]
async fn an_omp_session_and_its_helper_link_the_same_way() {
    let fixtures = repo_file("plugins/kb-memory/hooks/tests/fixtures");
    let root_sid = "fx01a034-0000-0000-0000-000000000001";
    let helper_sid = "sub0000-0000-0000-0000-000000000001";
    let hooks = tempfile::tempdir().unwrap();
    // omp keeps the session of a helper in a folder named after its root.
    let stem = format!("src/2026-08-24T11-00-00-000Z_{root_sid}");
    let raw = |name: &str, doc: &str| {
        std::fs::read_to_string(fixtures.join(name))
            .unwrap()
            .replace("/tmp/widget.py", &format!("{HOST}/{doc}"))
            .replace("/tmp/kb-omp-fixture", HOST)
    };
    let root_file = format!("{stem}.jsonl");
    let helper_file = format!("{stem}/Helper.jsonl");
    write(
        hooks.path(),
        &root_file,
        &raw("omp-session-commit.jsonl", "plan.html"),
    );
    write(
        hooks.path(),
        &helper_file,
        &raw("omp-subagent.jsonl", "helper.html")
            .replace("\"name\":\"read\"", "\"name\":\"write\""),
    );
    std::fs::create_dir_all(hooks.path().join("captured")).unwrap();
    for file in [&root_file, &helper_file] {
        omp_hook(hooks.path(), &hooks.path().join(file));
    }

    let fx = boot(&[(HOST, "papers")], |root| {
        write(root, "papers/plan.html", &page("Plan"));
        write(root, "papers/helper.html", &page("Helper page"));
        let n = seed_captured(hooks.path(), root);
        assert_eq!(n, 2, "one capture for the session, one for its helper");
    })
    .await;

    assert_eq!(
        fx.documents(root_sid).await,
        [doc("papers", "plan.html", "edit")]
    );
    assert_eq!(
        fx.documents(helper_sid).await,
        [doc("papers", "helper.html", "write")]
    );
    assert_eq!(
        fx.written_by("papers", "plan.html").await,
        by(root_sid, "edited", 0)
    );
    // The helper wrote it; the session the person started is the one named.
    let v = fx.sessions_of("papers", "helper.html").await;
    assert_eq!(v["sessions"][0]["session_id"], helper_sid);
    assert_eq!(v["written_by"]["session_id"], root_sid);
    assert_eq!(v["written_by"]["how"], "wrote");
    assert_eq!(v["written_by"]["harness"], "omp");
    assert_ne!(
        v["written_by"]["display_name"],
        v["sessions"][0]["display_name"]
    );
}

#[tokio::test]
async fn one_session_is_named_for_a_document() {
    let host = |rel: &str| format!("{HOST}/{rel}");
    let fx = boot(&[(HOST, "papers")], |root| {
        for rel in ["plan.html", "seen.html", "fixed.html"] {
            write(root, &format!("papers/{rel}"), &page(rel));
        }
        write(
            root,
            "papers/tagged.html",
            "<html><head><title>Tagged</title><meta name=\"kb-session\" content=\"tagger\"></head><body><p>x</p></body></html>",
        );
        // The first session of all touches 24 documents: a sweep.
        let bulk: Vec<String> = (0..21).map(|i| format!("bulk-{i:02}.html")).collect();
        for rel in &bulk {
            write(root, &format!("papers/{rel}"), &page(rel));
        }
        let swept: Vec<String> = bulk
            .iter()
            .map(String::as_str)
            .chain(["plan.html", "fixed.html", "tagged.html"])
            .map(host)
            .collect();
        let swept: Vec<(&str, &str)> = swept.iter().map(|p| ("Write", p.as_str())).collect();
        let (plan, seen) = (host("plan.html"), host("seen.html"));
        let (fixed, tagged) = (host("fixed.html"), host("tagged.html"));
        type Day<'a> = (&'a str, i64, &'a [(&'a str, &'a str)]);
        let sessions: [Day; 6] = [
            ("sweep", 0, &swept),
            ("reader", 1, &[("Read", &plan), ("Read", &seen)]),
            ("editor", 2, &[("Edit", &plan), ("Edit", &fixed)]),
            ("writer", 3, &[("Write", &plan), ("Edit", &plan)]),
            ("rewriter", 4, &[("Write", &plan), ("Write", &tagged)]),
            // It made the document in a way no tool call shows.
            ("tagger", 5, &[("Read", &plan)]),
        ];
        for (sid, day, files) in sessions {
            capture(
                root,
                Captured {
                    sid,
                    prompt: &format!("Work of the {sid}"),
                    cwd: HOST,
                    at: DAY + day * 86_400,
                    files,
                    root: None,
                },
            );
        }
    })
    .await;
    for sid in ["sweep", "reader", "editor", "writer", "rewriter", "tagger"] {
        fx.card(sid).await;
    }

    // The earliest that wrote it; the sweep does not count as the writer, but
    // it did change the document. Reads never count.
    assert_eq!(
        fx.written_by("papers", "plan.html").await,
        by("writer", "wrote", 3)
    );
    // Nobody but the sweep wrote it: the earliest that edited it.
    assert_eq!(
        fx.written_by("papers", "fixed.html").await,
        by("editor", "edited", 1)
    );
    // Its own tag wins over every file row.
    assert_eq!(
        fx.written_by("papers", "tagged.html").await,
        by("tagger", "wrote", 2)
    );
    // Only a sweep, or only a read: no session is named, both are still listed.
    for rel in ["bulk-00.html", "seen.html"] {
        assert_eq!(fx.written_by("papers", rel).await, None, "{rel}");
        let v = fx.sessions_of("papers", rel).await;
        assert_eq!(v["sessions"].as_array().unwrap().len(), 1, "{rel}");
    }
    let v = fx.sessions_of("papers", "plan.html").await;
    assert_eq!(v["written_by"]["display_name"], "Work of the writer");
    assert_eq!(v["written_by"]["at"], DAY + 3 * 86_400);

    // The list on the card stops at 20 and says how many there are.
    let sweep = fx.card("sweep").await;
    assert_eq!(sweep["files"]["documents"].as_array().unwrap().len(), 20);
    assert_eq!(sweep["files"]["documents_total"], 24);
}

#[tokio::test]
async fn the_same_path_in_two_corpora_is_two_documents() {
    let fx = boot(&[(HOST, "papers"), ("/home/me/memory", "memory")], |root| {
        write(root, "papers/plan.html", &page("Plan"));
        write(root, "notes/plan.html", &page("Another plan"));
        write(root, "memory/fact.html", &page("A fact"));
        capture(
            root,
            Captured {
                sid: "writer",
                prompt: "Write the plan",
                cwd: HOST,
                at: DAY,
                // Relative to the folder the session ran in.
                files: &[
                    ("Write", "plan.html"),
                    ("Write", "/home/me/memory/fact.html"),
                ],
                root: None,
            },
        );
    })
    .await;

    // A memory is not a document: it has its own place on the session page.
    assert_eq!(
        fx.documents("writer").await,
        [doc("papers", "plan.html", "write")]
    );
    assert_eq!(
        fx.written_by("papers", "plan.html").await,
        by("writer", "wrote", 0)
    );
    let other = fx.sessions_of("notes", "plan.html").await;
    assert_eq!(other, json!({"sessions": []}));

    let url = format!("http://{}/api/artifacts/nope/abc/sessions", fx.addr);
    assert_eq!(reqwest::get(url).await.unwrap().status(), 404);
}

#[tokio::test]
async fn a_document_that_moved_keeps_its_session() {
    let fx = boot(&[(HOST, "papers")], |root| {
        write(root, "papers/plan.html", &page("Plan"));
        capture(
            root,
            Captured {
                sid: "writer",
                prompt: "Write the plan",
                cwd: HOST,
                at: DAY,
                files: &[("Write", &format!("{HOST}/plan.html"))],
                root: None,
            },
        );
    })
    .await;
    fx.card("writer").await;
    let old = ArtifactId::from_path("plan.html");
    let moved = fx
        .post(
            &format!("/api/kb/papers/docs/{}/move", old.as_str()),
            json!({"to": "archive/plan.html"}),
        )
        .await;
    let new = moved["new_id"].as_str().unwrap();
    assert_ne!(new, old.as_str());

    for id in [new, old.as_str()] {
        let v = fx.sessions_of_id("papers", id).await;
        assert_eq!(v["written_by"]["session_id"], "writer", "{id}: {v}");
    }
    let moved_to = [doc("papers", "archive/plan.html", "write")];
    assert_eq!(fx.documents("writer").await, moved_to);

    // A new document at the old name is another one, in both directions.
    write(fx.tmp.path(), "papers/plan.html", &page("Next year"));
    common::wait_docs_listed(fx.addr, "papers", 2).await;
    assert_eq!(fx.documents("writer").await, moved_to);
    assert_eq!(fx.written_by("papers", "plan.html").await, None);
}

#[tokio::test]
async fn relink_files_repairs_what_was_stored_before_the_host_paths() {
    let fx = boot(&[], |root| {
        write(root, "papers/plan.html", &page("Plan"));
        capture(
            root,
            Captured {
                sid: "writer",
                prompt: "Write the plan",
                cwd: "/home/me/project",
                at: DAY,
                files: &[
                    ("Write", "papers/plan.html"),
                    ("Write", "papers/thrown-away.html"),
                    ("Write", "src/main.rs"),
                ],
                root: None,
            },
        );
    })
    .await;
    assert!(fx.documents("writer").await.is_empty());
    assert_eq!(fx.written_by("papers", "plan.html").await, None);

    // What a restart with the `[host_paths]` line installs.
    let served = fx.tmp.path().join("papers");
    let line = BTreeMap::from([(HOST.to_string(), served.to_string_lossy().into_owned())]);
    let mounts = corpus_mounts()
        .iter()
        .map(|m| CorpusMount {
            kb: m.kb.clone(),
            source_root: m.source_root.clone(),
            host_roots: host_roots_for(&m.source_root, &line),
        })
        .collect();
    set_corpus_mounts(mounts);

    let dry = fx.post("/api/sessions/relink-files", json!({})).await;
    assert_eq!(
        (&dry["apply"], &dry["would_change"], &dry["changed"]),
        (&json!(false), &json!(2), &json!(0)),
        "{dry}"
    );
    let docs = &dry["targets"][0];
    assert_eq!(docs["kb"], "papers");
    assert_eq!((&docs["linked"], &docs["on_disk"]), (&json!(2), &json!(1)));
    assert!(
        !dry.to_string().contains("/home/me"),
        "an answer never carries a path: {dry}"
    );
    assert!(
        fx.documents("writer").await.is_empty(),
        "a dry run changes nothing"
    );

    let apply = "/api/sessions/relink-files?apply=true";
    let done = fx.post(apply, json!({})).await;
    assert_eq!(done["changed"], 2, "{done}");
    assert_eq!(
        fx.documents("writer").await,
        [doc("papers", "plan.html", "write")]
    );
    assert_eq!(
        fx.written_by("papers", "plan.html").await,
        by("writer", "wrote", 0)
    );
    let again = fx.post(apply, json!({})).await;
    assert_eq!(
        (&again["would_change"], &again["changed"]),
        (&json!(0), &json!(0))
    );
}

/// A copy of a session repeats the message that wrote the document. The first
/// session wrote it, also when both start at the same second and the copy comes
/// first by its id.
#[tokio::test]
async fn a_copied_write_leaves_one_author() {
    let row = |uuid: &str, secs: i64, role: &str, content: Value| {
        let at = chrono::DateTime::from_timestamp(DAY + secs, 0).unwrap();
        json!({
            "type": role, "uuid": uuid, "cwd": HOST, "promptSource": "typed",
            "timestamp": at.format("%Y-%m-%dT%H:%M:%S.000Z").to_string(),
            "message": {"role": role, "id": format!("msg-{uuid}"), "content": content},
        })
        .to_string()
    };
    let write_of = |uuid: &str, secs: i64, tool: &str, rel: &str| {
        let input = json!({"file_path": format!("{HOST}/{rel}")});
        let call =
            json!({"type": "tool_use", "id": format!("call-{uuid}"), "name": tool, "input": input});
        row(uuid, secs, "assistant", json!([call]))
    };
    let common = [
        row("a1", 0, "user", json!("Write the plan")),
        write_of("a2", 30, "Write", "plan.html"),
    ];
    let first = [
        row("a3", 60, "user", json!("Thank you")),
        row("a4", 70, "assistant", json!("You are welcome.")),
    ];
    let copy = [
        row("c1", 90, "user", json!("Now the other page")),
        write_of("c2", 95, "Write", "other.html"),
    ];
    let fx = boot(&[(HOST, "papers")], |root| {
        for rel in ["plan.html", "other.html"] {
            write(root, &format!("papers/{rel}"), &page(rel));
        }
    })
    .await;
    let start = chrono::DateTime::from_timestamp(DAY, 0).unwrap();
    let save = |sid: &str, own: &[String]| {
        let name = format!("session-{}-{sid}.html", start.format("%Y%m%dT%H%M%SZ"));
        let jsonl = [&common[..], own].concat().join("\n");
        let html = wrap_transcript(sid, &jsonl);
        write(fx.tmp.path(), &format!("sessions/{name}"), &html);
    };
    save("b-first", &first);
    fx.card("b-first").await;
    save("a-copy", &copy);
    poll_until("the copy is compared", || async {
        let url = format!("http://{}/api/sessions/a-copy", fx.addr);
        let v: Value = reqwest::get(url).await.ok()?.json().await.ok()?;
        (v["shared"]["session_id"] == "b-first").then_some(())
    })
    .await;
    assert_eq!(
        fx.written_by("papers", "plan.html").await,
        by("b-first", "wrote", 0)
    );
    // What it wrote after the two parted is its own.
    assert_eq!(
        fx.written_by("papers", "other.html").await,
        by("a-copy", "wrote", 0)
    );
    // The other direction says the same.
    assert_eq!(
        fx.documents("b-first").await,
        [doc("papers", "plan.html", "write")]
    );
    assert_eq!(
        fx.documents("a-copy").await,
        [doc("papers", "other.html", "write")]
    );
    let why = |rel: &'static str| {
        let url = format!("/api/why?path={HOST}/{rel}");
        let fx = &fx;
        async move {
            let v = fx.get(&url).await;
            let ids = v["sessions"].as_array().unwrap().iter();
            ids.map(|s| s["session_id"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(why("plan.html").await, ["b-first"]);
    assert_eq!(why("other.html").await, ["a-copy"]);
}

/// The corpora of a project, from the folder its sessions ran in and from the
/// configuration, with no folder of the host in any answer.
#[tokio::test]
async fn a_project_knows_its_corpora() {
    let sid = "7a1f0c52-3d84-4b6e-9f10-5c2e8d7b6a43";
    let turn = |kind: &str, at: i64, content: Value| {
        let time = chrono::DateTime::from_timestamp(DAY + at, 0).unwrap();
        json!({
            "type": kind, "sessionId": sid, "cwd": "/home/me/project",
            "timestamp": time.to_rfc3339(), "promptSource": "typed",
            "message": {"role": kind, "content": content},
        })
        .to_string()
    };
    // Two prompts: somebody was there.
    let jsonl = [
        turn("user", 0, json!("Plan the beds")),
        turn(
            "assistant",
            10,
            json!([{"type": "text", "text": "Planned."}]),
        ),
        turn("user", 20, json!("And the paths")),
        turn("assistant", 30, json!([{"type": "text", "text": "Done."}])),
    ]
    .join("\n");
    let shed = ProjectSection {
        label: Some("The shed".into()),
        roots: vec!["/home/me/shed".into()],
        corpora: vec!["papers".into()],
        public: true,
        ..Default::default()
    };
    let fx = boot_with(
        &[(HOST, "papers"), ("/home/me/shed/notes", "notes")],
        BTreeMap::from([("shed".to_string(), shed)]),
        |root| write(root, "sessions/s.html", &wrap_transcript(sid, &jsonl)),
    )
    .await;

    let named = fx.get("/api/project-corpora?project=shed").await;
    assert_eq!(
        named,
        json!({
            "label": "The shed",
            "corpora": [
                {"kb": "papers", "why": "named"},
                {"kb": "notes", "why": "folder"},
            ],
            "outside": [
                {"kb": "notes", "readers": false, "guests": false, "public_repo": true},
            ],
        })
    );
    // No line names this one: its session is all kb has.
    let derived = poll_until("the project of the session", || async {
        let got = fx.get("/api/project-corpora?project=project").await;
        got.get("label").is_some().then_some(got)
    })
    .await;
    assert_eq!(
        derived["corpora"],
        json!([{"kb": "papers", "why": "folder"}])
    );
    let nobody = fx.get("/api/project-corpora").await;
    assert_eq!(nobody["corpora"], json!([]));
    assert_eq!(nobody.get("label"), None);
    for answer in [named, derived, nobody] {
        let text = answer.to_string();
        assert!(!text.contains("/home/"), "{text}");
        assert!(!text.contains(&*fx.tmp.path().to_string_lossy()), "{text}");
    }
}
