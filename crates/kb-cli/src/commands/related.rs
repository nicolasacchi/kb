//! `kb related <id|path> [--depth N]` — print outbound link graph for an
//! artifact. Pulls from `/api/kb/{kb}/graph/{id}?depth=N` (the v0.3
//! F2 cross-artifact extension). Output is an ASCII tree suitable
//! for piping into `claude code -- ...`.

use crate::http::{
    client_with_timeout_and_bearer, encode_path_segment, resolve_artifact_target, send_json,
};
use anyhow::Result;

pub async fn run(
    target: &str,
    kb: Option<&str>,
    depth: u32,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let base = daemon
        .unwrap_or("http://127.0.0.1:4000")
        .trim_end_matches('/');
    let (kb, id) = &resolve_artifact_target(kb, target, daemon, bearer).await?;
    let url = format!(
        "{base}/api/kb/{}/graph/{}?depth={depth}",
        encode_path_segment(kb),
        encode_path_segment(id),
    );

    let client = client_with_timeout_and_bearer(10, bearer)?;
    let resp = send_json(client.get(&url), "related").await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }
    print_ascii(&resp);
    Ok(())
}

fn print_ascii(graph: &serde_json::Value) {
    let id = graph["artifact_id"].as_str().unwrap_or("?");
    println!("{id}");
    let edges = graph["edges"].as_array().cloned().unwrap_or_default();
    if edges.is_empty() {
        println!("  (no outbound links)");
        return;
    }
    let last = edges.len() - 1;
    for (i, e) in edges.iter().enumerate() {
        let connector = if i == last { " └ " } else { " ├ " };
        let from = e["from"].as_str().unwrap_or("?");
        let to = e["to"].as_str().unwrap_or("?");
        let kind = e["kind"].as_str().unwrap_or("?");
        let depth = e["depth"].as_u64().unwrap_or(0);
        println!("{connector}{from} → {to} (kind={kind}, depth={depth})");
    }
}
