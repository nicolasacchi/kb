//! `sort=` and `cursor=` on `GET /api/memory/recall`: every memory, one page
//! at a time, over HTTP. The orders themselves are unit-tested beside the
//! route (`routes/memory/list.rs`).
use crate::common;
use crate::slo::{boot_with_memory, get_json, url};

const LIST: &str = "/api/memory/recall?sort=strongest&limit=3";

fn memory_doc(title: &str, salience: &str, extra: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
         <meta name=\"kb-category\" content=\"memory-user\">\
         <meta name=\"kb-salience\" content=\"{salience}\">{extra}</head>\
         <body><h1>{title}</h1><p>one fact</p></body></html>"
    )
}

/// Seven memories recall may return, one forgotten and one under the floor.
async fn boot_nine() -> (tempfile::TempDir, std::net::SocketAddr) {
    let forgotten = "<meta name=\"kb-status\" content=\"forgotten\">";
    boot_with_memory(
        "facts",
        Some("global"),
        &[
            ("a.html", memory_doc("A", "0.9", "")),
            ("b.html", memory_doc("B", "0.8", "")),
            ("c.html", memory_doc("C", "0.7", "")),
            ("d.html", memory_doc("D", "0.6", "")),
            ("e.html", memory_doc("E", "0.5", "")),
            ("f.html", memory_doc("F", "0.4", "")),
            ("g.html", memory_doc("G", "0.3", "")),
            ("gone.html", memory_doc("Gone", "0.95", forgotten)),
            ("faint.html", memory_doc("Faint", "0.05", "")),
        ],
        None,
        Default::default(),
    )
    .await
}

fn titles(page: &serde_json::Value) -> Vec<String> {
    page["hits"]
        .as_array()
        .unwrap_or_else(|| panic!("no hits in {page}"))
        .iter()
        .map(|h| h["title"].as_str().unwrap().to_string())
        .collect()
}

fn after(page: &serde_json::Value) -> String {
    let cursor = page["next_cursor"].as_str().expect("a next page");
    format!("{LIST}&cursor={cursor}")
}

#[tokio::test]
async fn a_memory_added_between_two_pages_repeats_and_hides_nothing() {
    let (tmp, addr) = boot_nine().await;
    let client = reqwest::Client::new();
    let first = common::poll_until("the seven memories", || async {
        let page = get_json(&client, addr, LIST).await;
        (page["total"] == 7).then_some(page)
    })
    .await;
    assert_eq!(titles(&first), ["A", "B", "C"]);

    std::fs::write(
        tmp.path().join("corpus/new.html"),
        memory_doc("New", "1.0", ""),
    )
    .unwrap();
    common::poll_until("the added memory", || async {
        let page = get_json(&client, addr, LIST).await;
        (page["total"] == 8 && titles(&page)[0] == "New").then_some(())
    })
    .await;

    let second = get_json(&client, addr, &after(&first)).await;
    assert_eq!(titles(&second), ["D", "E", "F"]);
    let third = get_json(&client, addr, &after(&second)).await;
    assert_eq!(titles(&third), ["G"]);
    assert!(third.get("next_cursor").is_none(), "{third}");
}

/// What agents get: no list field reaches it, and its score is still the
/// product with the position in the corpus.
#[tokio::test]
async fn recall_without_the_list_parameters_is_unchanged() {
    let (_tmp, addr) = boot_nine().await;
    let client = reqwest::Client::new();
    let plain = common::poll_until("the seven memories", || async {
        let page = get_json(&client, addr, "/api/memory/recall?limit=50").await;
        (titles(&page).len() == 7).then_some(page)
    })
    .await;
    let mut fields: Vec<&String> = plain.as_object().unwrap().keys().collect();
    fields.sort();
    assert_eq!(fields, ["hits", "ms"]);
    let mut ranks = Vec::new();
    for hit in plain["hits"].as_array().unwrap() {
        let n = |key: &str| {
            hit[key]
                .as_f64()
                .unwrap_or_else(|| panic!("{key} in {hit}"))
        };
        let relevance = hit["relevance_factor"].as_f64().unwrap_or(1.0);
        let product = n("rel") * n("salience") * n("decay") * relevance;
        assert!((n("score") - product).abs() < 1e-6, "{hit}");
        ranks.push(n("rank") as u32);
    }
    ranks.sort_unstable();
    ranks.dedup();
    assert_eq!(ranks.len(), 7, "each hit keeps its own position");
    let default = get_json(&client, addr, "/api/memory/recall").await;
    assert_eq!(titles(&default).len(), 5, "agents still get five");
}

#[tokio::test]
async fn what_cannot_be_listed_is_refused() {
    let (_tmp, addr) = boot_nine().await;
    let client = reqwest::Client::new();
    for query in [
        "sort=loudest",
        "sort=newest&q=fact",
        "cursor=nonsense",
        "sort=newest&cursor=strongest:1:2:3:facts:abc",
        "sort=newest&scope=nowhere",
    ] {
        let answer = client
            .get(url(addr, &format!("/api/memory/recall?{query}")))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), 400, "{query}");
    }
}

/// The Memory page: everybody's memories first, then each project with its
/// number and its newest few; one group is a list of its own.
#[tokio::test]
async fn memories_by_project_count_all_and_show_the_newest() {
    let doc = |title: &str, created: i64, links: &str| {
        let mut extra = format!("<meta name=\"kb-created\" content=\"{created}\">");
        if !links.is_empty() {
            extra.push_str(&format!(
                "<meta name=\"kb-linked-kbs\" content=\"{links}\">"
            ));
        }
        memory_doc(title, "0.5", &extra)
    };
    let (_tmp, addr) = boot_with_memory(
        "facts",
        Some("global"),
        &[
            ("a.html", doc("A", 1_700_000_100, "alpha")),
            ("b.html", doc("B", 1_700_000_200, "alpha")),
            ("c.html", doc("C", 1_700_000_300, "alpha,memory-beta")),
            ("d.html", doc("D", 1_700_000_400, "beta")),
            ("e.html", doc("E", 1_600_000_000, "")),
        ],
        None,
        Default::default(),
    )
    .await;
    let client = reqwest::Client::new();
    let said = |page: &serde_json::Value| -> Vec<(String, u64, Vec<String>)> {
        let groups = page["groups"].as_array().expect("groups");
        groups
            .iter()
            .map(|g| {
                (
                    g["name"].as_str().unwrap().to_string(),
                    g["total"].as_u64().unwrap(),
                    titles(g),
                )
            })
            .collect()
    };
    let wanted = |rows: &[(&str, u64, &[&str])]| -> Vec<(String, u64, Vec<String>)> {
        rows.iter()
            .map(|(name, total, titles)| {
                let titles = titles.iter().map(|t| t.to_string()).collect();
                (name.to_string(), *total, titles)
            })
            .collect()
    };
    let by_project = wanted(&[
        ("*", 1, &["E"]),
        ("beta", 2, &["D", "C"]),
        ("alpha", 3, &["C", "B"]),
    ]);
    common::poll_until("the five memories by project", || async {
        let page = get_json(&client, addr, "/api/memory/groups?each=2").await;
        (page["total"] == 5 && said(&page) == by_project).then_some(())
    })
    .await;

    for (group, all) in [("alpha", vec!["C", "B", "A"]), ("*", vec!["E"])] {
        let path = format!("/api/memory/recall?sort=newest&group={group}");
        let page = get_json(&client, addr, &path).await;
        assert_eq!(titles(&page), all, "{group}");
        assert_eq!(page["total"], all.len(), "{group}");
    }
    let refused = client
        .get(url(addr, "/api/memory/groups?sort=loudest"))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), 400);
}
