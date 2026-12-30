//! `kb metrics` — print the daemon's `GET /api/metrics` snapshot.
//!
//! The coarse per-route latency table is always shown. The detailed tables
//! (search stages / per-kb / slowest routes / ingest pipeline) appear only when the daemon was
//! started with `[server] metrics = true`; otherwise a hint is printed.
//! Percentiles are bucket-approximated — indicative, not exact.
//!
//! `kb metrics --days N` prints `GET /api/metrics/usage` instead: which routes
//! were called in the last N days and which were not, and which pages of the web
//! app were opened.

use crate::http::client_with_timeout_and_bearer;
use anyhow::{anyhow, Result};
use serde_json::Value;

const DEFAULT_DAEMON: &str = "http://127.0.0.1:4000";

fn base_url(daemon: Option<&str>) -> String {
    daemon
        .unwrap_or(DEFAULT_DAEMON)
        .trim_end_matches('/')
        .to_string()
}

pub async fn run(
    daemon: Option<&str>,
    bearer: Option<&str>,
    memory: bool,
    json: bool,
) -> Result<()> {
    let base = base_url(daemon);
    let ask = if memory { "?memory=1" } else { "" };
    let body = fetch(&base, bearer, &format!("/api/metrics{ask}")).await?;

    if json {
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }
    print_human(&base, &body);
    if memory {
        println!("\n{}", memory_line(&body));
    }
    Ok(())
}

async fn fetch(base: &str, bearer: Option<&str>, path: &str) -> Result<Value> {
    let client = client_with_timeout_and_bearer(5, bearer)?;
    let url = format!("{base}{path}");
    let resp =
        client.get(&url).send().await.map_err(|e| {
            anyhow!("daemon not reachable at {base} ({e}); start it with `kb daemon`")
        })?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(anyhow!(
            "daemon at {base} does not have {path}: it runs an older build"
        ));
    }
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(anyhow!("daemon returned {status}: {body}"));
    }
    // A daemon running an OLDER build has no `/api/metrics` route, so the SPA
    // fallback answers 200 text/html. Detect that and give a clear hint
    // rather than a raw JSON-decode error (binary/bundle drift is a known
    // footgun — `kb daemon` with the current binary fixes it).
    let is_json = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("application/json"));
    if !is_json {
        return Err(anyhow!(
            "daemon at {base} responded with non-JSON — it's likely running an \
             older build without /api/metrics. Restart it with the current binary \
             (`kb daemon`)."
        ));
    }
    Ok(resp.json().await?)
}

/// `kb metrics --days N`.
pub async fn usage(
    daemon: Option<&str>,
    bearer: Option<&str>,
    days: u32,
    json: bool,
) -> Result<()> {
    let base = base_url(daemon);
    let mut body = fetch(&base, bearer, &format!("/api/metrics/usage?days={days}")).await?;
    // A daemon without a `[daemon] name` calls itself `default`, like every
    // other one, so the answer also says where it came from.
    if let Some(body) = body.as_object_mut() {
        body.insert("url".to_string(), Value::from(base));
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&body)?);
    } else {
        print!("{}", usage_text(&body));
    }
    Ok(())
}

fn usage_text(body: &Value) -> String {
    use std::fmt::Write;
    let s = |v: &Value, key: &str| v[key].as_str().unwrap_or("?").to_string();
    let mut out = format!(
        "daemon {} at {}, {} to {} (UTC)\n",
        s(body, "daemon"),
        s(body, "url"),
        s(body, "from"),
        s(body, "to"),
    );
    if body["enabled"] != true {
        out.push_str("Usage is not counted here: `[server] usage_counts` is off.\n");
        return out;
    }
    let Some(since) = body["counted_since"].as_str() else {
        out.push_str("Nothing counted yet.\n");
        return out;
    };
    let _ = writeln!(out, "counted since {since}\n");
    let empty = Vec::new();
    let list = |key: &str| body[key].as_array().unwrap_or(&empty);
    let _ = writeln!(
        out,
        "{:>9} {:>9} {:>9} {:>9}  {:<10}  route",
        "requests", "web", "cli", "unknown", "last day"
    );
    for r in list("routes") {
        let by = |caller: &str| u(&r["callers"], caller);
        let last = r["days"].as_object().and_then(|d| d.keys().max());
        let _ = writeln!(
            out,
            "{:>9} {:>9} {:>9} {:>9}  {:<10}  {}",
            u(r, "calls"),
            by("web"),
            by("cli"),
            by("unknown"),
            last.map_or("?", String::as_str),
            s(r, "route"),
        );
    }
    // An older daemon sends no `pages`, and then nothing is said of them.
    if !list("pages").is_empty() {
        let _ = writeln!(
            out,
            "\nPages opened:\n{:>9} {:>9} {:>9}  page",
            "opens", "computer", "phone"
        );
        for p in list("pages") {
            let _ = writeln!(
                out,
                "{:>9} {:>9} {:>9}  {}",
                u(p, "opens"),
                u(&p["devices"], "computer"),
                u(&p["devices"], "phone"),
                s(p, "page"),
            );
        }
    }
    let unused = list("unused");
    let _ = writeln!(out, "\nno request ({}):", unused.len());
    for route in unused {
        let _ = writeln!(out, "  {}", route.as_str().unwrap_or("?"));
    }
    out
}

fn u(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// The size of the daemon and what it is made of.
fn memory_line(body: &Value) -> String {
    let Some(m) = body.get("memory") else {
        return "memory: this daemon does not say".to_string();
    };
    let mb = |key: &str| u(m, key) / (1024 * 1024);
    format!(
        "memory: {} MB, of it {} MB data    in use: {} MB    freed but kept: {} MB",
        mb("resident_bytes"),
        mb("anonymous_bytes"),
        mb("in_use_bytes"),
        mb("kept_free_bytes"),
    )
}

fn print_human(base: &str, body: &Value) {
    println!("daemon: {base}");
    println!(
        "requests total: {}    storage queue: {}/{}",
        u(body, "requests_total"),
        u(body, "storage_channel_depth"),
        u(body, "storage_channel_capacity"),
    );
    // v0.24 T1 — embedder health (1 Hz ticker probe; absent on an older
    // daemon → skip rather than print a misleading default).
    if let Some(degraded) = body.get("embedder_degraded").and_then(Value::as_bool) {
        let state = if degraded {
            "DEGRADED (semantic search down — keyword-only)"
        } else {
            "ok"
        };
        println!(
            "embedder: {state}    respawns: {}",
            u(body, "embedder_respawn_count")
        );
    }

    // Coarse per-route latency (always present).
    println!("\nroutes (end-to-end request latency):");
    println!(
        "  {:<10} {:>8} {:>7} {:>7} {:>7}",
        "kind", "count", "p50", "p95", "p99"
    );
    if let Some(routes) = body.get("routes").and_then(Value::as_array) {
        for r in routes {
            println!(
                "  {:<10} {:>8} {:>7} {:>7} {:>7}",
                r.get("kind").and_then(Value::as_str).unwrap_or("?"),
                u(r, "count"),
                ms(u(r, "p50_ms")),
                ms(u(r, "p95_ms")),
                ms(u(r, "p99_ms")),
            );
        }
    }

    let detailed = body.get("detailed");
    if !body
        .get("detailed_enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || detailed.map(Value::is_null).unwrap_or(true)
    {
        println!(
            "\n(detailed metrics off — set `[server] metrics = true` in kb.toml to enable\n \
             per-search-stage, per-kb, per-route, and ingest-pipeline timing.)"
        );
        return;
    }
    let detailed = detailed.unwrap();

    // Search stages.
    println!("\nsearch stages:");
    println!(
        "  {:<10} {:>8} {:>7} {:>7} {:>7}",
        "stage", "count", "p50", "p95", "p99"
    );
    print_latency_rows(detailed.get("search_stages"));

    // Per-kb request latency.
    println!("\nper-kb request latency:");
    println!(
        "  {:<10} {:>8} {:>7} {:>7} {:>7}",
        "kb", "count", "p50", "p95", "p99"
    );
    print_latency_rows(detailed.get("per_kb"));

    // Absent from a daemon that predates the list.
    if let Some(routes) = detailed.get("slowest_routes").and_then(Value::as_array) {
        println!("\nroutes by total time:");
        println!(
            "  {:>8} {:>8} {:>7} {:>7} {:>9}  route",
            "total", "count", "p50", "p95", "max"
        );
        for r in routes {
            println!(
                "  {:>8} {:>8} {:>7} {:>7} {:>9}  {}",
                format!("{:.1}s", u(r, "total_ms") as f64 / 1000.0),
                u(r, "count"),
                ms(u(r, "p50_ms")),
                ms(u(r, "p95_ms")),
                format!("{}ms", u(r, "max_ms")),
                r.get("route").and_then(Value::as_str).unwrap_or("?"),
            );
        }
    }

    // Ingest pipeline.
    if let Some(p) = detailed.get("pipeline") {
        println!("\npipeline:");
        if let Some(i) = p.get("indexer") {
            println!(
                "  indexer:  files={:<6} p50={} p95={} p99={}",
                u(i, "files_indexed"),
                ms(u(i, "p50_ms")),
                ms(u(i, "p95_ms")),
                ms(u(i, "p99_ms")),
            );
        }
        if let Some(e) = p.get("embed_index") {
            println!(
                "  embed:    calls={:<6} docs={:<6} p50={} p95={} p99={}",
                u(e, "calls"),
                u(e, "docs"),
                ms(u(e, "p50_ms")),
                ms(u(e, "p95_ms")),
                ms(u(e, "p99_ms")),
            );
        }
        if let Some(storage) = p.get("storage").and_then(Value::as_array) {
            println!("  storage actor (handler / queue-wait):");
            println!(
                "    {:<11} {:>7} {:>16} {:>16}",
                "kind", "count", "handler p50/95/99", "queue p50/95/99"
            );
            for s in storage {
                println!(
                    "    {:<11} {:>7} {:>16} {:>16}",
                    s.get("kind").and_then(Value::as_str).unwrap_or("?"),
                    u(s, "count"),
                    trio(
                        u(s, "handler_p50_ms"),
                        u(s, "handler_p95_ms"),
                        u(s, "handler_p99_ms")
                    ),
                    trio(
                        u(s, "queue_wait_p50_ms"),
                        u(s, "queue_wait_p95_ms"),
                        u(s, "queue_wait_p99_ms")
                    ),
                );
            }
        }
    }
}

fn print_latency_rows(rows: Option<&Value>) {
    if let Some(arr) = rows.and_then(Value::as_array) {
        for r in arr {
            println!(
                "  {:<10} {:>8} {:>7} {:>7} {:>7}",
                r.get("label").and_then(Value::as_str).unwrap_or("?"),
                u(r, "count"),
                ms(u(r, "p50_ms")),
                ms(u(r, "p95_ms")),
                ms(u(r, "p99_ms")),
            );
        }
    }
}

/// Format a millisecond value; the >10s overflow bucket reports `10001`.
fn ms(v: u64) -> String {
    if v > 10_000 {
        ">10s".to_string()
    } else {
        format!("{v}ms")
    }
}

fn trio(p50: u64, p95: u64, p99: u64) -> String {
    format!("{}/{}/{}", ms(p50), ms(p95), ms(p99))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn usage_lists_calls_and_the_routes_without_any() {
        let text = usage_text(&json!({
            "daemon": "default", "url": "http://desk:4000", "enabled": true,
            "from": "2026-03-01", "to": "2026-03-30",
            "counted_since": "2026-03-10",
            "routes": [{
                "route": "GET /api/kbs", "calls": 7,
                "callers": {"web": 5, "cli": 2},
                "days": {"2026-03-10": 3, "2026-03-12": 4},
            }],
            "unused": ["GET /api/tags"],
        }));
        let lines: Vec<Vec<&str>> = text
            .lines()
            .map(|l| l.split_whitespace().collect())
            .collect();
        assert!(
            text.starts_with("daemon default at http://desk:4000, 2026-03-01 to"),
            "{text}"
        );
        assert!(text.contains("counted since 2026-03-10"), "{text}");
        assert!(
            lines.contains(&vec!["7", "5", "2", "0", "2026-03-12", "GET", "/api/kbs"]),
            "{text}"
        );
        assert!(
            text.ends_with("no request (1):\n  GET /api/tags\n"),
            "{text}"
        );
    }

    #[test]
    fn usage_lists_the_pages_opened() {
        let body = json!({
            "enabled": true, "counted_since": "2026-03-10",
            "pages": [{
                "page": "worklog", "opens": 3,
                "devices": {"phone": 1, "computer": 2},
                "days": {"2026-03-10": 3},
            }],
        });
        let text = usage_text(&body);
        assert!(text.contains("Pages opened:"), "{text}");
        let row = |l: &str| l.split_whitespace().collect::<Vec<_>>() == ["3", "2", "1", "worklog"];
        assert!(text.lines().any(row), "{text}");
        let without = usage_text(&json!({"enabled": true, "counted_since": "2026-03-10"}));
        assert!(!without.contains("Pages opened"), "{without}");
    }

    #[test]
    fn usage_says_when_it_is_off_or_empty() {
        let off = usage_text(&json!({"enabled": false}));
        assert!(off.contains("usage_counts` is off"), "{off}");
        let none = usage_text(&json!({"enabled": true, "counted_since": null}));
        assert!(none.contains("Nothing counted yet"), "{none}");
    }
}
