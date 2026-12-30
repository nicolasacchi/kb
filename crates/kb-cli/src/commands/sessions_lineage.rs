//! `kb sessions backfill-tree` — host-side tree walk into
//! `POST /api/sessions/backfill-tree` (V0047).
//!
//! Walks `--sessions-dir` (default `~/.omp/agent/sessions`) recursively
//! for `*.jsonl`, reads each file's `session` header (`id`,
//! `parentSession`, `cwd`), folds `(parent, root)` with the Rust
//! `kb_core::sessions::lineage::fold_lineage`, computes `project_slug`
//! via `current_repo_slug_in(cwd)` only when the header cwd is absolute
//! and a directory, and posts throttled batches (default 200, 50 ms
//! sleep). Default is DRY-RUN (`?apply=false`); `--apply` writes. There
//! is no offline path: with no daemon the command refuses with a clear
//! error. Unresolved parents stay NULL.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::http;

/// One folded item to post: `(session_id, parent, root, project_slug)`.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeItem {
    pub session_id: String,
    pub parent_session_id: Option<String>,
    pub root_session_id: Option<String>,
    pub project_slug: Option<String>,
}
/// One parsed session header: `(id, parentSession, cwd)`.
type Header = (Option<String>, Option<String>, Option<String>);
/// The per-request cap the route enforces (at most 500 items per
/// request). `--batch` is clamped to it client-side so a large value
/// never exceeds the server cap mid-run (the route 400s the chunk).
pub(crate) const BACKFILL_TREE_BATCH_CAP: usize = 500;

/// Clamp a `--batch` value into `1..=BACKFILL_TREE_BATCH_CAP`.
pub(crate) fn clamp_batch(batch: usize) -> usize {
    batch.clamp(1, BACKFILL_TREE_BATCH_CAP)
}

/// `(would_change, changed, unmatched)` summed out of one chunk's route
/// reply (pure: pinned by a unit test). `would_change`/`changed` count
/// ROWS; `unmatched` counts ITEMS (see `Db::sessions_backfill_tree`'s
/// docstring).
pub(crate) fn backfill_tree_chunk_totals(v: &Value) -> (u64, u64, u64) {
    let num = |k: &str| v.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
    (num("would_change"), num("changed"), num("unmatched"))
}

/// The capture slug charset the server enforces
/// (`[a-z0-9._-]{1,64}` — the same rule as
/// `kb_core::sessions::meta_project_slug`). A repo basename long enough
/// to slugify past 64 chars must yield `None` here, never an over-cap
/// slug that makes `check_slug` 400 the whole batch (the capture path
/// drops such a slug to NULL the same way).
fn valid_project_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

/// The route + query for one run (PURE: pinned by a unit test).
pub(crate) fn backfill_tree_path(apply: bool) -> String {
    format!("/api/sessions/backfill-tree?apply={apply}")
}

/// Read one `session` header line from a JSONL file: `(id, parentSession,
/// cwd)` — first `type:"session"` record, head-capped like the hook (only
/// the first 262144 bytes are read; the rest is never loaded).
fn read_header(path: &Path) -> Header {
    let Some(v) = header_line(path) else {
        return (None, None, None);
    };
    let field = |key: &str| v.get(key).and_then(|x| x.as_str()).map(str::to_string);
    (field("id"), field("parentSession"), field("cwd"))
}

/// The `session` header itself.
fn header_line(path: &Path) -> Option<Value> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    let _ = f.by_ref().take(262144).read_to_end(&mut bytes);
    let text = String::from_utf8_lossy(&bytes);
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v.get("type").and_then(|x| x.as_str()) == Some("session") {
            return Some(v);
        }
    }
    None
}

/// Walk `sessions_dir` and fold every `*.jsonl` file into [`TreeItem`]s.
/// Reads the parent/sibling header for `parent_header_id` so the Oct
/// `parentSession` path and the Sep sibling-directory fallback both
/// resolve through the same `fold_lineage`. Sorting is deterministic
/// (path order) so the posted batches are stable.
pub fn collect_tree_items(sessions_dir: &Path) -> Vec<TreeItem> {
    let mut files: Vec<PathBuf> = Vec::new();
    collect_jsonl(sessions_dir, &mut files);
    files.sort();

    // Two passes: first every header, so a parent file's id is known
    // before any child folds.
    let mut headers: HashMap<PathBuf, Header> = HashMap::new();
    for f in &files {
        headers.insert(f.clone(), read_header(f));
    }
    let by_path: HashMap<String, Header> = headers
        .iter()
        .map(|(p, h)| (p.to_string_lossy().into_owned(), h.clone()))
        .collect();

    let mut items = Vec::new();
    for f in &files {
        let (id, parent_session, cwd) = headers.get(f).cloned().unwrap_or((None, None, None));
        let header_id = id.as_deref().unwrap_or("");
        // Resolve the parent file's header id: the file named by the
        // header's `parentSession` if present, else the sibling
        // `<dir>/<Name>.jsonl` for a nested `<Name>/<Name>.<Child>.jsonl`.
        let parent_header_id: Option<String> = if let Some(ps) = parent_session.as_deref() {
            by_path.get(ps).and_then(|h| h.0.clone()).or_else(|| {
                let p = PathBuf::from(ps);
                read_header(&p).0
            })
        } else {
            nested_sibling_id(f)
        };
        let folded = kb_core::sessions::lineage::fold_lineage(
            &f.to_string_lossy(),
            header_id,
            parent_session.as_deref(),
            parent_header_id.as_deref(),
        );
        if header_id.is_empty() {
            continue;
        }
        let project_slug = cwd
            .as_deref()
            .filter(|c| Path::new(c).is_absolute() && Path::new(c).is_dir())
            .map(|c| super::memory::current_repo_slug_in(Path::new(c)))
            .filter(|s| valid_project_slug(s));
        items.push(TreeItem {
            session_id: header_id.to_string(),
            parent_session_id: folded.parent,
            root_session_id: folded.root,
            project_slug,
        });
    }
    items
}

/// The sibling `<dir>/<Name>.jsonl` header id for a nested
/// `<dir>/<Name>/<Name>.<Child>.jsonl` file, if it exists: the parent
/// session file lives in the dir AROUND the `<Name>` dir, named by that
/// dir (brief step 4). Also resolves depth-1 files to the top session's
/// file, whose id folds to the same parent as the depth-1 fallback.
fn nested_sibling_id(file: &Path) -> Option<String> {
    let dir = file.parent()?;
    let name = dir.file_name()?.to_string_lossy();
    let sibling = dir.parent()?.join(format!("{name}.jsonl"));
    if sibling == *file {
        return None;
    }
    read_header(&sibling).0
}

fn collect_jsonl(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_jsonl(&p, out);
        } else if p.extension().map(|x| x == "jsonl").unwrap_or(false) {
            out.push(p);
        }
    }
}

fn items_to_json(items: &[TreeItem]) -> Value {
    json!({
        "items": items.iter().map(|it| {
            let mut o = serde_json::Map::new();
            o.insert("session_id".into(), json!(it.session_id));
            if let Some(p) = &it.parent_session_id {
                o.insert("parent_session_id".into(), json!(p));
            }
            if let Some(r) = &it.root_session_id {
                o.insert("root_session_id".into(), json!(r));
            }
            if let Some(s) = &it.project_slug {
                o.insert("project_slug".into(), json!(s));
            }
            Value::Object(o)
        }).collect::<Vec<_>>()
    })
}

/// `kb sessions backfill-tree [--apply] [--sessions-dir DIR] [--batch N]`
/// — dry-run by default; prints `would_change=<n> changed=<n>
/// unmatched=<n>` (rows; rows; items). Refuses with a clear error when no
/// daemon answers.
pub async fn backfill_tree(
    apply: bool,
    sessions_dir: Option<&PathBuf>,
    batch: usize,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let dir = sessions_dir.cloned().unwrap_or_else(default_sessions_dir);
    let items = collect_tree_items(&dir);
    let Some(url) = http::detect_daemon(daemon, bearer).await else {
        bail!(
            "backfill-tree: no kb daemon answers — start the daemon first \
             (there is no offline path; the daemon's storage actor stays the \
             single writer of index.db)"
        );
    };
    let client = http::client_with_timeout_and_bearer(120, bearer)?;
    let batch = clamp_batch(batch);
    let mut would_change = 0u64;
    let mut changed = 0u64;
    let mut unmatched = 0u64;
    for chunk in items.chunks(batch) {
        let body = items_to_json(chunk);
        let resp = client
            .post(format!("{url}{}", backfill_tree_path(apply)))
            .json(&body)
            .send()
            .await
            .with_context(|| format!("POST {url}/api/sessions/backfill-tree"))?
            .error_for_status()?;
        let v: Value = resp.json().await?;
        let (w, c, u) = backfill_tree_chunk_totals(&v);
        would_change += w;
        changed += c;
        unmatched += u;
        if let Some(d) = v.get("degraded").and_then(|d| d.as_array()) {
            for lane in d {
                eprintln!(
                    "warning: backfill failed for kb {} ({})",
                    lane["kb"].as_str().unwrap_or("?"),
                    lane["error_class"].as_str().unwrap_or("other")
                );
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    println!("would_change={would_change} changed={changed} unmatched={unmatched}");
    Ok(())
}

/// What the headers of the omp files say about where each session was copied
/// from. Only the sessions themselves: a file in a folder of its own below one
/// belongs to a subagent.
fn omp_links(sessions_dir: &Path) -> Vec<Value> {
    let mut files: Vec<PathBuf> = Vec::new();
    collect_jsonl(sessions_dir, &mut files);
    files.sort();
    let is_session = |f: &PathBuf| {
        let below = f.strip_prefix(sessions_dir).ok();
        below.is_some_and(|p| p.components().count() <= 2)
    };
    files
        .iter()
        .filter(|f| is_session(f))
        .filter_map(|f| {
            let header = header_line(f)?;
            let from = kb_core::sessions::links::omp_origin(&header)?;
            let id = header.get("id")?.as_str()?;
            Some(json!({ "session_id": id, "kind": from.kind, "from": from.session_id }))
        })
        .collect()
}

/// Captures one request reads. Each is compared with others of its folder, so a
/// page can take a while.
const LINKS_PAGE: u32 = 5;
const LINKS_TIMEOUT_SECS: u64 = 600;

/// `kb sessions backfill-tree --links [--apply]` — read the saved sessions once
/// for which one each is from. Prints every link it finds; without `--apply`
/// nothing is written.
pub async fn backfill_links(
    apply: bool,
    sessions_dir: Option<&PathBuf>,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let dir = sessions_dir.cloned().unwrap_or_else(default_sessions_dir);
    let Some(url) = http::detect_daemon(daemon, bearer).await else {
        bail!("backfill-tree: no kb daemon answers — start the daemon first");
    };
    let client = http::client_with_timeout_and_bearer(LINKS_TIMEOUT_SECS, bearer)?;
    let mut body = json!({ "omp": omp_links(&dir) });
    let mut from: Option<(String, String)> = None;
    // Each of the two captures of a pair tells it.
    let mut found = std::collections::HashSet::new();
    let mut read = 0u64;
    loop {
        let mut query = vec![
            ("apply", apply.to_string()),
            ("limit", LINKS_PAGE.to_string()),
        ];
        if let Some((kb, after)) = from.take() {
            query.push(("kb", kb));
            query.push(("after", after));
        }
        let v: Value = client
            .post(format!("{url}/api/sessions/backfill-links"))
            .query(&query)
            .json(&body)
            .send()
            .await
            .with_context(|| format!("POST {url}/api/sessions/backfill-links"))?
            .error_for_status()?
            .json()
            .await?;
        body = json!({});
        read += v["read"].as_u64().unwrap_or(0);
        for link in v["links"].as_array().into_iter().flatten() {
            if found.insert(link["session_id"].to_string()) {
                println!("{}", link_line(link));
            }
        }
        let next = |key: &str| v["next"][key].as_str().map(str::to_string);
        match (next("kb"), next("after")) {
            (Some(kb), Some(after)) => from = Some((kb, after)),
            _ => break,
        }
    }
    let wrote = if apply { "written" } else { "nothing written" };
    println!("read={read} links={} ({wrote})", found.len());
    Ok(())
}

/// `<session> <kind> <from> [message <n>] (<proof>)`.
fn link_line(link: &Value) -> String {
    let field = |key: &str| link[key].as_str().unwrap_or("?");
    let at = link["n"].as_u64();
    let at = at.map_or(String::new(), |n| format!(" message {n}"));
    format!(
        "{} {} {}{at} ({})",
        field("session_id"),
        field("kind"),
        field("from"),
        field("proof")
    )
}

fn default_sessions_dir() -> PathBuf {
    super::import::expand_tilde(PathBuf::from("~/.omp/agent/sessions"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backfill_tree_path_is_dry_run_by_default() {
        assert_eq!(
            backfill_tree_path(false),
            "/api/sessions/backfill-tree?apply=false"
        );
        assert_eq!(
            backfill_tree_path(true),
            "/api/sessions/backfill-tree?apply=true"
        );
    }

    #[test]
    fn omp_links_are_the_forks_and_never_a_subagent() {
        let dir = tempfile::tempdir().unwrap();
        let bucket = dir.path().join("-work-demo");
        let write = |name: &str, header: Value| {
            let path = bucket.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("{header}\n")).unwrap();
        };
        let old = "0197a000-0000-7000-8000-000000000001";
        let new = "0197a000-0000-7000-8000-000000000002";
        write("a.jsonl", json!({"type": "session", "id": old}));
        let fork = json!({
            "type": "session", "id": new, "parentSession": old, "forkTrigger": "fork",
        });
        write("b.jsonl", fork.clone());
        write("b/worker.jsonl", fork);
        assert_eq!(
            omp_links(dir.path()),
            [json!({"session_id": new, "kind": "way", "from": old})]
        );
    }

    #[test]
    fn a_link_is_one_line() {
        let link = json!({"session_id": "b", "kind": "back", "from": "a", "n": 7,
            "proof": "shared-messages"});
        assert_eq!(link_line(&link), "b back a message 7 (shared-messages)");
    }

    #[test]
    fn clamp_batch_stays_within_the_route_cap() {
        assert_eq!(clamp_batch(0), 1);
        assert_eq!(clamp_batch(1), 1);
        assert_eq!(clamp_batch(200), 200);
        assert_eq!(clamp_batch(500), 500);
        assert_eq!(clamp_batch(BACKFILL_TREE_BATCH_CAP + 1), 500);
        assert_eq!(clamp_batch(1000), 500);
    }

    #[test]
    fn backfill_tree_chunk_totals_sums_a_canned_reply() {
        let v = json!({"apply": true, "would_change": 3, "changed": 2, "unmatched": 1});
        assert_eq!(backfill_tree_chunk_totals(&v), (3, 2, 1));
        assert_eq!(backfill_tree_chunk_totals(&Value::Null), (0, 0, 0));
        assert_eq!(backfill_tree_chunk_totals(&json!({})), (0, 0, 0));
    }

    #[test]
    fn valid_project_slug_matches_the_server_cap() {
        assert!(valid_project_slug("my-proj_1.2"));
        assert!(valid_project_slug(&"a".repeat(64)));
        assert!(!valid_project_slug(""));
        assert!(!valid_project_slug("UPPER"));
        assert!(!valid_project_slug(&"a".repeat(65)));
    }

    #[test]
    fn collect_tree_items_drops_an_over_cap_repo_slug() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let short_dir = root.join("my-proj");
        let long_name = "a".repeat(70);
        let long_dir = root.join(&long_name);
        std::fs::create_dir_all(&short_dir).unwrap();
        std::fs::create_dir_all(&long_dir).unwrap();
        std::fs::create_dir_all(root.join("bucket")).unwrap();
        let write = |p: &Path, id: &str, cwd: &Path| {
            let v = json!({"type":"session","id":id,"cwd": cwd.to_string_lossy()});
            std::fs::write(p, format!("{}\n", serde_json::to_string(&v).unwrap())).unwrap();
        };
        write(&root.join("bucket/a.jsonl"), "short1", &short_dir);
        write(&root.join("bucket/b.jsonl"), "long1", &long_dir);
        let items = collect_tree_items(root);
        let find = |sid: &str| items.iter().find(|i| i.session_id == sid).unwrap().clone();
        assert_eq!(find("short1").project_slug.as_deref(), Some("my-proj"));
        assert_eq!(
            find("long1").project_slug,
            None,
            "an over-64-char slug must post None, never 400 the batch"
        );
        // `tmp` (TempDir) removes the tree on drop, including on failure.
    }

    #[test]
    fn collect_tree_items_folds_a_synthetic_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("bucket")).unwrap();
        let top = root.join("bucket/2026-09-01T10-00-00-000Z_root0001.jsonl");
        let depth1 = root.join("bucket/2026-09-01T10-00-00-000Z_root0001/child0001.jsonl");
        // Sep depth-1 child WITHOUT parentSession: the directory fallback
        // (depth-1 => parent = root) must resolve it.
        let sep = root.join("bucket/2026-09-01T10-00-00-000Z_root0001/sep0001.jsonl");
        std::fs::create_dir_all(depth1.parent().unwrap()).unwrap();
        let nested_dir = root.join("bucket/2026-09-01T10-00-00-000Z_root0001/Worker");
        std::fs::create_dir_all(&nested_dir).unwrap();
        // The parent session file for the nested child is `<dir>/<Name>.jsonl`
        // (in the root stem dir, next to the `<Name>` dir).
        let sibling = root.join("bucket/2026-09-01T10-00-00-000Z_root0001/Worker.jsonl");
        let nested = nested_dir.join("Worker.child0003.jsonl");
        let write = |p: &Path, id: &str, parent: Option<&str>| {
            let mut v = json!({"type":"session","id":id});
            if let Some(ps) = parent {
                v["parentSession"] = json!(ps);
            }
            std::fs::write(p, format!("{}\n", serde_json::to_string(&v).unwrap())).unwrap();
        };
        write(&top, "root0001", None);
        write(&depth1, "child0001", Some(&top.to_string_lossy()));
        write(&sep, "sep0001", None);
        write(&sibling, "child0002", None);
        write(&nested, "child0003", None);

        let items = collect_tree_items(root);
        let find = |sid: &str| items.iter().find(|i| i.session_id == sid).unwrap().clone();
        let top_it = find("root0001");
        assert_eq!(
            (top_it.parent_session_id, top_it.root_session_id),
            (None, None)
        );
        let child = find("child0001");
        assert_eq!(
            (
                child.parent_session_id.as_deref(),
                child.root_session_id.as_deref()
            ),
            (Some("root0001"), Some("root0001"))
        );
        let sep_it = find("sep0001");
        assert_eq!(
            (
                sep_it.parent_session_id.as_deref(),
                sep_it.root_session_id.as_deref()
            ),
            (Some("root0001"), Some("root0001")),
            "Sep depth-1 child without parentSession falls back to parent=root"
        );
        let nested_it = find("child0003");
        assert_eq!(
            (
                nested_it.parent_session_id.as_deref(),
                nested_it.root_session_id.as_deref()
            ),
            (Some("child0002"), Some("root0001")),
            "nested with sibling header"
        );
        // `tmp` (TempDir) removes the tree on drop, including on failure.
    }
}
