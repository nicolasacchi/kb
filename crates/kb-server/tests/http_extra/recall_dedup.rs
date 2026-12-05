//! SG-Q3 — `dedup_session=1` on `GET /api/memory/recall` and `GET /api/turn`.
//!
//! The contract under test: the exclusion runs AFTER scoring and BEFORE the
//! limit, so every survivor's score decomposition is byte-identical to the
//! same request without dedup (with and without `scoring_v2_relevance`), the
//! excluded hit is replaced by the next one, an absent parameter is today's
//! response, and a missing ledger degrades loudly instead of failing.
use crate::common;
use crate::slo::{boot_with_memory, get_json, url};
use kb_core::config::MemorySection;

const SID: &str = "sid-dedup-0001";

fn memory_doc(title: &str, salience: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
         <meta name=\"kb-category\" content=\"memory-user\">\
         <meta name=\"kb-salience\" content=\"{salience}\"></head>\
         <body><h1>{title}</h1><p>quokkaword is served here</p></body></html>"
    )
}

fn transcript(sid: &str) -> (String, String) {
    let now = chrono::Utc::now();
    let ts = now.format("%Y%m%dT%H%M%SZ").to_string();
    let iso = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let jsonl = format!(
        "{{\"type\":\"user\",\"sessionId\":\"{sid}\",\"timestamp\":\"{iso}\",\"promptSource\":\"typed\",\"message\":{{\"role\":\"user\",\"content\":\"hello\"}}}}\n"
    )
    .replace('&', "&amp;")
    .replace('<', "&lt;")
    .replace('>', "&gt;");
    let html = format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>Session transcript {ts}</title>\
         <meta name=\"kb-category\" content=\"memory-session\">\
         <meta name=\"kb-session\" content=\"{sid}\"></head><body>\
         <h1>Session transcript {ts}</h1><pre>{jsonl}</pre></body></html>"
    );
    (format!("session-{ts}-{sid}.html"), html)
}

async fn boot_sessions(relevance: bool) -> (tempfile::TempDir, std::net::SocketAddr) {
    let (tname, thtml) = transcript(SID);
    let memory = MemorySection {
        scoring_v2_relevance: relevance,
        ..Default::default()
    };
    boot_with_memory(
        "sessions",
        Some("global"),
        &[
            ("mem-a.html", memory_doc("Quokka alpha", "0.9")),
            ("mem-b.html", memory_doc("Quokka bravo", "0.8")),
            ("mem-c.html", memory_doc("Quokka charlie", "0.7")),
            (tname.as_str(), thtml),
        ],
        None,
        memory,
    )
    .await
}

fn ids(v: &serde_json::Value) -> Vec<String> {
    v["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["id"].as_str().unwrap().to_string())
        .collect()
}

/// Serve the current top hit to `SID` and wait until the ledger shows it.
async fn seed_one_serve(client: &reqwest::Client, addr: std::net::SocketAddr) -> String {
    let top = get_json(client, addr, "/api/memory/recall?q=quokkaword&limit=3").await;
    assert_eq!(ids(&top).len(), 3, "three memories indexed: {top}");
    let first = ids(&top)[0].clone();
    common::poll_until("the three memories to rank stably", || async {
        let b = get_json(client, addr, "/api/memory/recall?q=quokkaword&limit=3").await;
        (ids(&b).first() == Some(&first)).then_some(())
    })
    .await;
    let _ = client
        .get(url(
            addr,
            &format!("/api/memory/recall?q=quokkaword&limit=1&session={SID}"),
        ))
        .send()
        .await
        .unwrap();
    common::poll_until("the served row in the ledger", || async {
        let r = client
            .get(url(addr, &format!("/api/sessions/{SID}/recalls")))
            .send()
            .await
            .ok()?;
        if !r.status().is_success() {
            return None;
        }
        let b: serde_json::Value = r.json().await.ok()?;
        (!b["recalls"].as_array()?.is_empty()).then_some(())
    })
    .await;
    first
}

/// Upper bound on the wall-clock skew between the baseline request and the
/// deduped request. The route reads `SystemTime::now()` per request (there is
/// no injectable clock and recall has no as-of parameter), so the two
/// requests, issued a few milliseconds apart, can straddle a second boundary:
/// that tick is the only legitimate difference between a survivor and its
/// baseline hit. 5 s leaves room for a loaded runner.
const CLOCK_SKEW_DAYS: f64 = 5.0 / 86_400.0;

/// Compare a deduped survivor with its baseline hit.
///
/// Exactly three fields derive from the request's `now`:
/// - `age_days`: `(now - mtime) / 86400`;
/// - `decay`: `exp(-decay_k * age_days)`;
/// - `score`: `rel * salience * decay` (times `relevance_factor` when
///   relevance scoring is on), so it moves with `decay`.
///
/// Those are removed from both sides, everything else must be byte-equal,
/// and the removed fields are checked separately: present on both sides,
/// `age_days` within the skew, `decay` within the slope bound `decay_k` times
/// the skew, and each side's `score` consistent with its OWN decay.
fn check_survivor(
    got: &serde_json::Value,
    base: &serde_json::Value,
    relevance: bool,
) -> Result<(), String> {
    const CLOCK_FIELDS: [&str; 3] = ["age_days", "decay", "score"];
    let num = |v: &serde_json::Value, side: &str, f: &str| -> Result<f64, String> {
        v.get(f)
            .and_then(|x| x.as_f64())
            .ok_or_else(|| format!("{side} hit has no numeric `{f}`: {v}"))
    };
    let mut g = got.clone();
    let mut b = base.clone();
    for f in CLOCK_FIELDS {
        // Presence is asserted below; a missing field must fail, not skip.
        num(got, "deduped", f)?;
        num(base, "baseline", f)?;
        g.as_object_mut().ok_or("hit is not an object")?.remove(f);
        b.as_object_mut().ok_or("hit is not an object")?.remove(f);
    }
    if g != b {
        return Err(format!("non-clock fields differ:\n got {g}\nbase {b}"));
    }
    let age_delta = (num(got, "deduped", "age_days")? - num(base, "baseline", "age_days")?).abs();
    if age_delta > CLOCK_SKEW_DAYS {
        return Err(format!("age_days differ by {age_delta} days (> skew)"));
    }
    let k = num(base, "baseline", "decay_k")?;
    let decay_delta = (num(got, "deduped", "decay")? - num(base, "baseline", "decay")?).abs();
    if decay_delta > k * CLOCK_SKEW_DAYS + 1e-6 {
        return Err(format!("decay differ by {decay_delta} (> k * skew)"));
    }
    for (side, v) in [("deduped", got), ("baseline", base)] {
        let mut expect = num(v, side, "rel")? * num(v, side, "salience")? * num(v, side, "decay")?;
        if relevance {
            expect *= num(v, side, "relevance_factor")?;
        }
        let score = num(v, side, "score")?;
        if (score - expect).abs() > expect.abs() * 1e-4 + 1e-12 {
            return Err(format!(
                "{side} score {score} is not its own rel*salience*decay {expect}"
            ));
        }
    }
    Ok(())
}

fn assert_survivor(got: &serde_json::Value, base: &serde_json::Value, relevance: bool) {
    if let Err(e) = check_survivor(got, base, relevance) {
        panic!("relevance={relevance}: {e}");
    }
}

async fn survivors_match_baseline(relevance: bool) {
    let (_tmp, addr) = boot_sessions(relevance).await;
    let client = reqwest::Client::new();
    let first = seed_one_serve(&client, addr).await;

    let baseline = get_json(&client, addr, "/api/memory/recall?q=quokkaword&limit=3").await;
    let base_hits = baseline["hits"].as_array().unwrap().clone();
    assert_eq!(base_hits[0]["id"], first.as_str());
    assert!(
        baseline.get("dedup_removed").is_none(),
        "parameter absent: no new field: {baseline}"
    );

    // limit=2 with dedup: the served top hit is excluded and the next one
    // takes its place; each survivor equals its baseline hit byte for byte.
    let deduped = get_json(
        &client,
        addr,
        &format!("/api/memory/recall?q=quokkaword&limit=2&session={SID}&dedup_session=1"),
    )
    .await;
    assert_eq!(deduped["dedup_removed"], 1, "{deduped}");
    let got = deduped["hits"].as_array().unwrap();
    assert_eq!(got.len(), 2, "replaced, not shortened: {deduped}");
    assert_survivor(&got[0], &base_hits[1], relevance);
    assert_survivor(&got[1], &base_hits[2], relevance);
    assert!(!ids(&deduped).contains(&first));
}

#[tokio::test]
async fn dedup_survivors_are_byte_identical_with_relevance_on() {
    survivors_match_baseline(true).await;
}

#[tokio::test]
async fn dedup_survivors_are_byte_identical_with_relevance_off() {
    survivors_match_baseline(false).await;
}

#[tokio::test]
async fn dedup_needs_session_and_served_after_resets_the_window() {
    let (_tmp, addr) = boot_sessions(true).await;
    let client = reqwest::Client::new();
    let first = seed_one_serve(&client, addr).await;

    // dedup_session without session= is not meaningful: today's response.
    let no_session = get_json(
        &client,
        addr,
        "/api/memory/recall?q=quokkaword&limit=3&dedup_session=1",
    )
    .await;
    assert!(ids(&no_session).contains(&first));
    assert!(no_session.get("dedup_removed").is_none());

    // served_after in the future: nothing counts as served any more (the
    // compact reset), so nothing is removed and the top hit is back.
    let future = chrono::Utc::now().timestamp() + 3600;
    let reset = get_json(
        &client,
        addr,
        &format!(
            "/api/memory/recall?q=quokkaword&limit=3&session={SID}&dedup_session=1&served_after={future}"
        ),
    )
    .await;
    assert!(ids(&reset).contains(&first), "{reset}");
    assert!(reset.get("dedup_removed").is_none(), "{reset}");
}

#[tokio::test]
async fn turn_route_drops_served_hits_too() {
    let (_tmp, addr) = boot_sessions(true).await;
    let client = reqwest::Client::new();
    let first = seed_one_serve(&client, addr).await;

    let plain = get_json(
        &client,
        addr,
        &format!("/api/turn?q=quokkaword&lanes=recall&session={SID}x"),
    )
    .await;
    assert!(plain.get("dedup_removed").is_none());
    assert_eq!(plain["recalled"].as_array().unwrap().len(), 3, "{plain}");

    let deduped = get_json(
        &client,
        addr,
        &format!("/api/turn?q=quokkaword&lanes=recall&session={SID}&dedup_session=1"),
    )
    .await;
    assert_eq!(deduped["dedup_removed"], 1, "{deduped}");
    let rec = deduped["recalled"].as_array().unwrap();
    assert_eq!(rec.len(), 2, "{deduped}");
    assert!(rec.iter().all(|h| h["id"] != first.as_str()));
}

#[tokio::test]
async fn missing_ledger_degrades_loudly_and_dedups_nothing() {
    // A kb that is neither `sessions` nor `memory-session`-categorised: the
    // route has no ledger to read.
    let (_tmp, addr) = boot_with_memory(
        "smoke",
        Some("global"),
        &[
            ("mem-a.html", memory_doc("Quokka alpha", "0.9")),
            ("mem-b.html", memory_doc("Quokka bravo", "0.8")),
        ],
        None,
        MemorySection::default(),
    )
    .await;
    let client = reqwest::Client::new();
    let body = common::poll_until("memories indexed", || async {
        let b = get_json(
            &client,
            addr,
            "/api/memory/recall?q=quokkaword&limit=5&session=s1&dedup_session=1",
        )
        .await;
        (b["hits"].as_array().is_some_and(|h| h.len() == 2)).then_some(b)
    })
    .await;
    assert!(body.get("dedup_removed").is_none(), "{body}");
    let degraded = body["degraded"].as_array().expect("degraded[] names it");
    assert!(
        degraded.iter().any(|d| d["lane"] == "recall.dedup"),
        "{body}"
    );
}

#[cfg(test)]
mod survivor_helper {
    use super::*;
    use serde_json::{json, Value};

    fn hit(age: f64, relevance: bool) -> Value {
        let (rel, sal, k) = (1.0 / 62.0, 0.8, 0.01);
        let decay = (-k * age).exp();
        let rf = 0.7;
        let mut score = rel * sal * decay;
        let mut h = json!({"id": "x", "rank": 2, "rel": rel, "salience": sal,
            "decay_k": k, "title": "t"});
        if relevance {
            score *= rf;
            h["relevance_factor"] = json!(rf);
        }
        h["age_days"] = json!(age);
        h["decay"] = json!(decay);
        h["score"] = json!(score);
        h
    }

    #[test]
    fn identical_hits_pass() {
        let h = hit(0.0, true);
        assert!(check_survivor(&h, &h.clone(), true).is_ok());
    }

    #[test]
    fn one_second_tick_passes() {
        // The observed CI failure shape: age 0 vs 1 s, consistent scores.
        for rel in [true, false] {
            let (a, b) = (hit(1.0 / 86_400.0, rel), hit(0.0, rel));
            assert_ne!(a, b, "the old exact comparison would fail");
            assert!(check_survivor(&a, &b, rel).is_ok());
        }
    }

    #[test]
    fn large_skew_fails() {
        assert!(check_survivor(&hit(1.0 / 24.0, true), &hit(0.0, true), true).is_err());
    }

    #[test]
    fn non_clock_field_difference_fails() {
        for (f, v) in [
            ("salience", json!(0.5)),
            ("rank", json!(3)),
            ("relevance_factor", json!(0.6)),
        ] {
            let mut a = hit(0.0, true);
            a[f] = v;
            assert!(check_survivor(&a, &hit(0.0, true), true).is_err(), "{f}");
        }
    }

    #[test]
    fn inconsistent_score_fails() {
        let mut a = hit(0.0, true);
        a["score"] = json!(a["score"].as_f64().unwrap() * 1.01);
        assert!(check_survivor(&a, &hit(0.0, true), true).is_err());
    }

    #[test]
    fn missing_clock_field_fails() {
        for f in ["age_days", "decay", "score"] {
            let mut a = hit(0.0, true);
            a.as_object_mut().unwrap().remove(f);
            assert!(
                check_survivor(&a, &hit(0.0, true), true).is_err(),
                "got {f}"
            );
            assert!(
                check_survivor(&hit(0.0, true), &a, true).is_err(),
                "base {f}"
            );
        }
    }
}
