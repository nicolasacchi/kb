//! `kb memory dupes --exact [--apply]` — memories that are copies of each
//! other, and which of each set to soft-forget.
//!
//! Composed from reads that exist: the census of every memory corpus and the
//! text of the memories that share a title. A memory is only ever forgotten
//! through the ordinary `DELETE …/artifacts/{id}` without `?purge`, so it
//! stays on disk. Nothing here ranks anything.
//!
//! A daemon may limit how often a caller asks. So the open comments of a corpus
//! are read in one request, and a 429 is waited out as long as `Retry-After`
//! says, up to [`WAIT_BUDGET_SECS`] in one run.

use super::memory::{memory_scoped_kbs, require_daemon};
use crate::http;
use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

/// The census route's own page cap.
const CENSUS_PAGE: usize = 200;

/// The longest a run waits for the daemon's rate limit, all waits together.
const WAIT_BUDGET_SECS: u64 = 300;
/// The wait for a 429 that does not say how long.
const WAIT_UNSAID_SECS: u64 = 10;

/// The waiting a run may still do, and whether it has said that it waits.
struct Patience {
    left: u64,
    said: bool,
}

impl Patience {
    fn new() -> Self {
        Self {
            left: WAIT_BUDGET_SECS,
            said: false,
        }
    }

    /// Send, and send again after each 429 the budget can wait out. A refused
    /// request has done nothing, so this is safe for a delete too. A 429 past
    /// the budget comes back as it is.
    async fn send(
        &mut self,
        request: reqwest::RequestBuilder,
    ) -> reqwest::Result<reqwest::Response> {
        loop {
            let Some(again) = request.try_clone() else {
                return request.send().await;
            };
            let resp = again.send().await?;
            if resp.status() != reqwest::StatusCode::TOO_MANY_REQUESTS {
                return Ok(resp);
            }
            let secs = resp
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok()?.trim().parse::<u64>().ok())
                .unwrap_or(WAIT_UNSAID_SECS)
                .max(1);
            if secs > self.left {
                eprintln!("the daemon still limits requests after all the waiting one run may do");
                return Ok(resp);
            }
            self.left -= secs;
            if !self.said {
                eprintln!("the daemon limits requests: waiting {secs}s, then going on");
                self.said = true;
            }
            tokio::time::sleep(Duration::from_secs(secs)).await;
        }
    }
}

/// One thing the owner said about a memory, as the census gives it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Said {
    verdict: String,
    /// The project a `not_here` is about; absent on the others.
    project: Option<String>,
    note: Option<String>,
}

/// The verdicts in a census row or in the answer of the verdict route, sorted.
fn said(value: &Value) -> Vec<Said> {
    let text = |v: &Value, k: &str| v[k].as_str().map(str::to_string);
    let list = value.as_array().map(Vec::as_slice).unwrap_or_default();
    let mut out: Vec<Said> = list
        .iter()
        .map(|v| Said {
            verdict: text(v, "verdict").unwrap_or_default(),
            project: text(v, "project"),
            note: text(v, "note"),
        })
        .collect();
    out.sort();
    out
}

/// One live memory: its census row and the text read for it.
#[derive(Debug, Clone, Default)]
struct Memory {
    kb: String,
    id: String,
    title: String,
    /// Everything that must be equal for one copy to stand in for another:
    /// who is served it, and how strongly.
    settings: String,
    /// The one-line summary recall shows. It lives in the head of the page,
    /// not in the body.
    summary: Option<String>,
    pinned: bool,
    /// The memory this one replaced. It stays hidden only while a live memory
    /// names it.
    supersedes: Option<String>,
    commented: bool,
    verdicts: Vec<Said>,
    recalls: u64,
    last_recalled_at: i64,
    created: i64,
    body: String,
}

impl Memory {
    fn from_row(kb: &str, row: &Value) -> Self {
        let text = |k: &str| row[k].as_str().unwrap_or("").to_string();
        let sorted = |k: &str| {
            let mut v: Vec<&str> = row[k]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            v.sort_unstable();
            v
        };
        let settings = json!([
            text("category"),
            text("memory_type"),
            row["global"],
            sorted("linked_kbs"),
            sorted("tags"),
            row["failed"].as_bool().unwrap_or(false),
            text("decay_bucket"),
            row["salience"],
            // The trust tag and the origin are shown with a recall hit.
            row["source"],
            row["author"],
            row["source_kb"],
            row["source_artifact"],
            row["source_anchor"],
        ])
        .to_string();
        Memory {
            kb: kb.to_string(),
            id: text("id"),
            title: text("title"),
            settings,
            summary: None,
            pinned: row["pinned"].as_bool().unwrap_or(false),
            supersedes: row["supersedes"].as_str().map(str::to_string),
            commented: false,
            verdicts: said(&row["verdicts"]),
            recalls: row["recall_count"].as_u64().unwrap_or(0),
            last_recalled_at: row["last_recalled_at"].as_i64().unwrap_or(0),
            created: row["created_unix"].as_i64().unwrap_or(0),
            body: String::new(),
        }
    }

    /// Why this memory is never forgotten, whatever else is kept.
    fn guarded(&self) -> Option<&'static str> {
        if self.pinned {
            Some("pinned")
        } else if self.commented {
            Some("has an open comment or flag")
        } else {
            None
        }
    }

    /// Is each thing the owner said of this memory also said of a kept copy?
    /// A note of his counts: the same verdict without those words is not it.
    fn judgement_carried(&self, kept: &[&Memory]) -> bool {
        self.verdicts.iter().all(|mine| {
            kept.iter().flat_map(|k| &k.verdicts).any(|theirs| {
                theirs.verdict == mine.verdict
                    && theirs.project == mine.project
                    && (mine.note.is_none() || theirs.note == mine.note)
            })
        })
    }

    /// Why this memory stays beside `kept`, when it does. A verdict of the
    /// owner that no kept copy carries would be lost with it. A copy that
    /// replaced an older memory is needed only while no kept copy replaced the
    /// same one: forgetting the last of them would bring the older memory back.
    fn protected(&self, kept: &[&Memory]) -> Option<&'static str> {
        self.guarded()
            .or_else(|| {
                (!self.judgement_carried(kept))
                    .then_some("has a verdict of the owner that no kept copy has")
            })
            .or_else(|| {
                (self.supersedes.is_some() && !kept.iter().any(|k| k.supersedes == self.supersedes))
                    .then_some("supersedes another memory")
            })
    }

    fn named(&self) -> Value {
        json!({"kb": self.kb, "id": self.id, "title": self.title})
    }
}

/// The live memories that share a title with at least one other: the only
/// ones whose text is worth reading. A superseded memory is left out: recall
/// already hides it, so it must neither be kept in place of a live copy nor
/// be touched.
fn candidates(rows: &[(String, Value)], only_kb: Option<&str>) -> Vec<Memory> {
    let superseded: HashSet<&str> = rows
        .iter()
        .filter_map(|(_, r)| r["supersedes"].as_str())
        .collect();
    let mut by_title: BTreeMap<String, Vec<Memory>> = BTreeMap::new();
    for (kb, row) in rows {
        let m = Memory::from_row(kb, row);
        if row["forgotten"].as_bool().unwrap_or(false) || superseded.contains(m.id.as_str()) {
            continue;
        }
        by_title
            .entry(m.title.trim().to_string())
            .or_default()
            .push(m);
    }
    by_title
        .into_values()
        .filter(|g| g.len() > 1 && only_kb.is_none_or(|k| g.iter().any(|m| m.kb == k)))
        .flatten()
        .collect()
}

/// What to do with one set of copies inside one corpus.
#[derive(Debug)]
struct Set {
    keep: Memory,
    forget: Vec<Memory>,
    /// Copies that stay beside `keep` because they are protected, and why.
    also_kept: Vec<(Memory, &'static str)>,
}

impl Set {
    /// Every copy that stays.
    fn kept(&self) -> impl Iterator<Item = &Memory> {
        std::iter::once(&self.keep).chain(self.also_kept.iter().map(|(m, _)| m))
    }
}

#[derive(Debug, Default)]
struct Plan {
    sets: Vec<Set>,
    /// Same text in more than one corpus: listed only.
    cross_corpus: Vec<Vec<Memory>>,
    /// Same text in one corpus, but the settings differ: listed only.
    differ: Vec<Vec<Memory>>,
}

/// Pure. `members` carry their body and summary. The copy kept is the first by: pinned
/// or commented, most verdicts of the owner (then most with his words),
/// supersedes another memory, most recalls, latest recall, newest, smallest id.
fn plan(members: Vec<Memory>, only_kb: Option<&str>) -> Plan {
    let in_scope = |g: &[Memory]| only_kb.is_none_or(|k| g.iter().any(|m| m.kb == k));
    let mut by_text: BTreeMap<(String, String), Vec<Memory>> = BTreeMap::new();
    for m in members {
        by_text
            .entry((m.title.trim().to_string(), m.body.clone()))
            .or_default()
            .push(m);
    }
    let mut out = Plan::default();
    for mut copies in by_text.into_values() {
        copies.sort_by(|a, b| (&a.kb, &a.id).cmp(&(&b.kb, &b.id)));
        if copies.len() < 2 || !in_scope(&copies) {
            continue;
        }
        if copies.iter().any(|m| m.kb != copies[0].kb) {
            out.cross_corpus.push(copies.clone());
        }
        let mut by_kb: BTreeMap<String, Vec<Memory>> = BTreeMap::new();
        for m in copies {
            by_kb.entry(m.kb.clone()).or_default().push(m);
        }
        for (kb, group) in by_kb {
            if group.len() < 2 || only_kb.is_some_and(|k| k != kb) {
                continue;
            }
            let mut by_settings: BTreeMap<(String, Option<String>), Vec<Memory>> = BTreeMap::new();
            for m in &group {
                by_settings
                    .entry((m.settings.clone(), m.summary.clone()))
                    .or_default()
                    .push(m.clone());
            }
            if by_settings.len() > 1 {
                out.differ.push(group);
            }
            for mut same in by_settings.into_values() {
                if same.len() < 2 {
                    continue;
                }
                same.sort_by_cached_key(|m| {
                    (
                        m.guarded().is_none(),
                        Reverse(m.verdicts.len()),
                        Reverse(m.verdicts.iter().filter(|v| v.note.is_some()).count()),
                        m.supersedes.is_none(),
                        Reverse(m.recalls),
                        Reverse(m.last_recalled_at),
                        Reverse(m.created),
                        m.id.clone(),
                    )
                });
                let keep = same.remove(0);
                let mut also_kept: Vec<(Memory, &'static str)> = Vec::new();
                let mut forget = Vec::new();
                for m in same {
                    let kept: Vec<&Memory> = std::iter::once(&keep)
                        .chain(also_kept.iter().map(|(k, _)| k))
                        .collect();
                    match m.protected(&kept) {
                        Some(why) => also_kept.push((m, why)),
                        None => forget.push(m),
                    }
                }
                out.sets.push(Set {
                    keep,
                    forget,
                    also_kept,
                });
            }
        }
    }
    out
}

/// The part of a served page that is the memory's text. The head is left out:
/// it holds the write time and session, which differ between any two copies.
/// A page without a body element is compared whole.
fn body_of(html: &str) -> &str {
    let start = html
        .find("<body")
        .and_then(|i| html[i..].find('>').map(|j| i + j + 1));
    match (start, html.rfind("</body>")) {
        (Some(s), Some(e)) if s <= e => html[s..e].trim(),
        _ => html.trim(),
    }
}

fn kb_url(base: &str, kb: &str, rest: &str, id: &str) -> String {
    format!(
        "{base}/api/kb/{}/{rest}/{}",
        http::encode_path_segment(kb),
        http::encode_path_segment(id)
    )
}

async fn get_ok(
    client: &reqwest::Client,
    patience: &mut Patience,
    url: &str,
) -> Result<reqwest::Response> {
    let resp = patience
        .send(client.get(url))
        .await
        .with_context(|| format!("GET {url}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(anyhow!("GET {url}: HTTP {status}: {body}"));
    }
    Ok(resp)
}

/// Every census row of every corpus in `kbs`. One corpus that cannot be read
/// ends the run: its memories may supersede some in the others.
async fn census_rows(
    client: &reqwest::Client,
    patience: &mut Patience,
    base: &str,
    kbs: &[String],
) -> Result<Vec<(String, Value)>> {
    let mut rows = Vec::new();
    for kb in kbs {
        let mut offset = 0;
        loop {
            let url = format!(
                "{base}/api/memory/census?kb={}&offset={offset}&limit={CENSUS_PAGE}",
                http::encode_path_segment(kb)
            );
            let body: Value = get_ok(client, patience, &url).await?.json().await?;
            let page = body["rows"]
                .as_array()
                .ok_or_else(|| anyhow!("GET {url}: expected rows"))?;
            offset += page.len();
            rows.extend(page.iter().map(|r| (kb.clone(), r.clone())));
            if page.is_empty() || offset as u64 >= body["total"].as_u64().unwrap_or(0) {
                break;
            }
        }
    }
    Ok(rows)
}

/// What reading one candidate's text found.
enum Read {
    Text {
        body: String,
        summary: Option<String>,
    },
    /// Redacted for this caller, so it cannot be compared.
    Masked,
    /// Already forgotten in its source; the index has not caught up.
    Forgotten,
}

async fn read_text(
    client: &reqwest::Client,
    patience: &mut Patience,
    base: &str,
    m: &Memory,
) -> Result<Read> {
    let url = kb_url(base, &m.kb, "artifact", &m.id);
    let resp = get_ok(client, patience, &url).await?;
    match resp.headers().get("x-kb-masked").map(|v| v.as_bytes()) {
        Some(b"0") => {}
        Some(_) => return Ok(Read::Masked),
        None => {
            return Err(anyhow!(
                "this daemon cannot say if it redacts what it serves; upgrade it for --exact"
            ))
        }
    }
    // A rendered Markdown page does not carry its status; the header does.
    let source_forgotten = resp.headers().contains_key("x-kb-forgotten");
    let html = resp.text().await?;
    let doc = kb_core::parser::extract(&html);
    if source_forgotten || doc.kb_status.as_deref() == Some("forgotten") {
        return Ok(Read::Forgotten);
    }
    Ok(Read::Text {
        body: body_of(&html).to_string(),
        summary: doc.kb_summary,
    })
}

/// The ids of the corpus's documents with an open comment, which is also how a
/// flag is stored. One request for the whole corpus: the route for one document
/// is rate limited. Private notes are in neither.
async fn open_comments(
    client: &reqwest::Client,
    patience: &mut Patience,
    base: &str,
    kb: &str,
) -> Result<HashSet<String>> {
    let url = format!(
        "{base}/api/kb/{}/reviews?status=open",
        http::encode_path_segment(kb)
    );
    let body: Value = get_ok(client, patience, &url).await?.json().await?;
    Ok(body["comments"]
        .as_array()
        .ok_or_else(|| anyhow!("GET {url}: expected comments"))?
        .iter()
        .filter_map(|c| c["artifact_id"].as_str().map(str::to_string))
        .collect())
}

/// The list leaves out a review file it cannot read, so right before a memory is
/// forgotten its own file is asked for: an error there, or an open comment,
/// ends the run.
async fn still_uncommented(
    client: &reqwest::Client,
    patience: &mut Patience,
    base: &str,
    m: &Memory,
) -> Result<()> {
    let url = kb_url(base, &m.kb, "review", &m.id);
    let file: Value = get_ok(client, patience, &url).await?.json().await?;
    let open = file["comments"]
        .as_array()
        .is_some_and(|c| c.iter().any(|c| c["status"].as_str() == Some("open")));
    if open {
        return Err(anyhow!(
            "{} {} has an open comment now and is kept; run again",
            m.kb,
            m.id
        ));
    }
    Ok(())
}

/// Does this daemon give the verdicts with each census row? `false`: it is from
/// before verdicts, so there are none. A daemon that has verdicts and does not
/// give them (it could not read them) ends the run.
async fn census_has_verdicts(
    client: &reqwest::Client,
    patience: &mut Patience,
    base: &str,
    rows: &[(String, Value)],
) -> Result<bool> {
    if rows.iter().all(|(_, r)| r["verdicts"].is_array()) {
        return Ok(true);
    }
    let url = format!("{base}/api/memory/verdicts?limit=1");
    let resp = patience
        .send(client.get(&url))
        .await
        .with_context(|| format!("GET {url}"))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(false);
    }
    Err(anyhow!(
        "this daemon cannot say which memories carry a verdict of the owner, \
         so no copy can be chosen; see its log, or upgrade it"
    ))
}

/// The owner may have pressed since the census was read: his verdicts on `m` are
/// asked once more right before it is forgotten. What he said of `m` goes on only
/// in the copies that stay, so those are asked too when he said anything.
async fn still_judged_as_planned(
    client: &reqwest::Client,
    patience: &mut Patience,
    base: &str,
    set: &Set,
    m: &Memory,
) -> Result<()> {
    let relied_on = set
        .kept()
        .filter(|k| !m.verdicts.is_empty() && !k.verdicts.is_empty());
    for m in std::iter::once(m).chain(relied_on) {
        let url = format!("{}/verdict", kb_url(base, &m.kb, "memories", &m.id));
        let now: Value = get_ok(client, patience, &url).await?.json().await?;
        if !now["verdicts"].is_array() {
            return Err(anyhow!("GET {url}: expected verdicts"));
        }
        if said(&now["verdicts"]) != m.verdicts {
            return Err(anyhow!(
                "{} {} has other verdicts of the owner now, so nothing more is forgotten; \
                 run again",
                m.kb,
                m.id
            ));
        }
    }
    Ok(())
}

async fn forget(
    client: &reqwest::Client,
    patience: &mut Patience,
    base: &str,
    m: &Memory,
) -> Result<()> {
    let url = kb_url(base, &m.kb, "artifacts", &m.id);
    let resp = patience
        .send(client.delete(&url))
        .await
        .with_context(|| format!("DELETE {url}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(anyhow!("DELETE {url}: HTTP {status}: {body}"));
    }
    Ok(())
}

fn to_json(plan: &Plan, masked: usize, applied: bool) -> Value {
    let named = |ms: &[Memory]| ms.iter().map(Memory::named).collect::<Vec<_>>();
    json!({
        "applied": applied,
        "sets": plan.sets.iter().map(|s| json!({
            "keep": s.keep.named(),
            "forget": named(&s.forget),
            "also_kept": s.also_kept.iter().map(|(m, _)| m.named()).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "cross_corpus": plan.cross_corpus.iter().map(|g| named(g)).collect::<Vec<_>>(),
        "settings_differ": plan.differ.iter().map(|g| named(g)).collect::<Vec<_>>(),
        "masked": masked,
    })
}

fn render(plan: &Plan, masked: usize, applied: bool) -> String {
    let line = |label: &str, m: &Memory| format!("  {label} {} {} — {}\n", m.kb, m.id, m.title);
    let mut out = String::new();
    for set in &plan.sets {
        out.push_str(&line("keep  ", &set.keep));
        for (m, why) in &set.also_kept {
            out.push_str(&line("keep  ", m));
            out.push_str(&format!("         ({why})\n"));
        }
        for m in &set.forget {
            out.push_str(&line(if applied { "forgot" } else { "forget" }, m));
        }
    }
    for (title, groups) in [
        (
            "same text in several corpora (not touched)",
            &plan.cross_corpus,
        ),
        ("same text, different settings (not touched)", &plan.differ),
    ] {
        for group in groups {
            out.push_str(&format!("{title}:\n"));
            for m in group {
                out.push_str(&line("     ", m));
            }
        }
    }
    if masked > 0 {
        out.push_str(&format!(
            "{masked} not compared: redacted for this caller — run where the daemon treats you as local\n"
        ));
    }
    let n: usize = plan.sets.iter().map(|s| s.forget.len()).sum();
    if applied {
        out.push_str(&format!("{n} soft-forgotten (still on disk)\n"));
    } else if n > 0 {
        out.push_str(&format!(
            "{n} to soft-forget; nothing changed — add --apply\n"
        ));
    } else {
        out.push_str("no exact copies to forget\n");
    }
    out
}

pub async fn run(
    kb: Option<&str>,
    apply: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
    json_out: bool,
) -> Result<()> {
    let base = require_daemon(daemon, bearer).await?;
    let base = base.trim_end_matches('/');
    let kbs = memory_scoped_kbs(base, bearer).await?;
    if let Some(k) = kb {
        if !kbs.iter().any(|n| n == k) {
            return Err(anyhow!("kb {k} is not a memory corpus"));
        }
    }
    let client = http::client_with_timeout_and_bearer(30, bearer)?;
    let mut patience = Patience::new();
    let rows = census_rows(&client, &mut patience, base, &kbs).await?;
    let judging = census_has_verdicts(&client, &mut patience, base, &rows).await?;

    let mut members = Vec::new();
    let mut masked = 0;
    let mut commented: BTreeMap<String, HashSet<String>> = BTreeMap::new();
    for mut m in candidates(&rows, kb) {
        match read_text(&client, &mut patience, base, &m).await? {
            Read::Text { body, summary } => {
                m.body = body;
                m.summary = summary;
                let ids = match commented.entry(m.kb.clone()) {
                    Entry::Occupied(e) => e.into_mut(),
                    Entry::Vacant(e) => {
                        e.insert(open_comments(&client, &mut patience, base, &m.kb).await?)
                    }
                };
                m.commented = ids.contains(&m.id);
                members.push(m);
            }
            Read::Masked => masked += 1,
            Read::Forgotten => {}
        }
    }

    let plan = plan(members, kb);
    if apply {
        let mut done: Vec<&Memory> = Vec::new();
        let doomed = plan
            .sets
            .iter()
            .flat_map(|s| s.forget.iter().map(move |m| (s, m)));
        for (set, m) in doomed {
            // Checked one at a time, not all first: that route is rate limited,
            // and a plan too large for one run's waiting must still shrink.
            let step = async {
                still_uncommented(&client, &mut patience, base, m).await?;
                if judging {
                    still_judged_as_planned(&client, &mut patience, base, set, m).await?;
                }
                forget(&client, &mut patience, base, m).await
            };
            if let Err(e) = step.await {
                // The report is not printed, so say here what did change.
                for d in &done {
                    eprintln!("forgot {} {} — {}", d.kb, d.id, d.title);
                }
                return Err(e.context(format!(
                    "stopped after soft-forgetting {}; run again to see what is left",
                    done.len()
                )));
            }
            done.push(m);
        }
    }
    if json_out {
        let out = to_json(&plan, masked, apply);
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        print!("{}", render(&plan, masked, apply));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(kb: &str, id: &str) -> Memory {
        Memory {
            kb: kb.into(),
            id: id.into(),
            title: "t".into(),
            body: "b".into(),
            ..Memory::default()
        }
    }

    fn ids(ms: &[Memory]) -> Vec<&str> {
        ms.iter().map(|m| m.id.as_str()).collect()
    }

    fn also_kept(s: &Set) -> Vec<&str> {
        s.also_kept.iter().map(|(m, _)| m.id.as_str()).collect()
    }

    /// A daemon that answers each request with the next of `statuses`.
    fn stub(statuses: Vec<&'static str>) -> String {
        stub_saying(statuses.into_iter().map(|s| (s, "")).collect())
    }

    /// The same with a body for each answer.
    fn stub_saying(answers: Vec<(&'static str, &'static str)>) -> String {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for (stream, (status, body)) in listener.incoming().zip(answers) {
                let Ok(mut stream) = stream else { return };
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 2 {
                    line.clear();
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nretry-after: 1\r\ncontent-length: {}\r\n\
                     connection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn a_rate_limited_delete_is_waited_out_within_the_budget() {
        let client = reqwest::Client::new();
        let m = mem("a", "1");

        let url = stub(vec!["429 Too Many Requests", "200 OK"]);
        let mut patience = Patience::new();
        forget(&client, &mut patience, &url, &m).await.unwrap();
        assert_eq!(patience.left, WAIT_BUDGET_SECS - 1);
        assert!(patience.said);

        let url = stub(vec!["429 Too Many Requests"]);
        let mut patience = Patience {
            left: 0,
            said: false,
        };
        let e = forget(&client, &mut patience, &url, &m).await.unwrap_err();
        assert!(e.to_string().contains("429"), "{e}");
    }

    #[tokio::test]
    async fn a_daemon_without_verdicts_is_told_from_one_that_cannot_read_them() {
        let client = reqwest::Client::new();
        let row = |v: Value| vec![("a".to_string(), v)];
        let mut patience = Patience::new();

        let given = row(json!({"verdicts": []}));
        let has = census_has_verdicts(&client, &mut patience, "http://unused", &given).await;
        assert!(has.unwrap());

        let url = stub(vec!["404 Not Found"]);
        let has = census_has_verdicts(&client, &mut patience, &url, &row(json!({}))).await;
        assert!(!has.unwrap());

        let url = stub(vec!["200 OK"]);
        let has = census_has_verdicts(&client, &mut patience, &url, &row(json!({}))).await;
        assert!(has.unwrap_err().to_string().contains("cannot say"));
    }

    #[tokio::test]
    async fn a_verdict_that_changed_since_the_plan_stops_the_run() {
        let client = reqwest::Client::new();
        let useful = r#"{"verdicts":[{"verdict":"useful","by":"x","at":1}]}"#;
        let none = r#"{"verdicts":[]}"#;
        let marked = |id: &str| judged(id, &json!([{"verdict": "useful"}]));
        let keep = marked("9");
        // The answers in the order asked: the copy to forget, then the kept one.
        for (m, answers, stands) in [
            (mem("a", "1"), vec![none], true),
            (mem("a", "1"), vec![useful], false),
            (mem("a", "1"), vec!["{}"], false),
            (marked("2"), vec![useful, useful], true),
            (marked("2"), vec![none, useful], false),
            (marked("2"), vec![useful, none], false),
        ] {
            let set = Set {
                keep: keep.clone(),
                forget: vec![m.clone()],
                also_kept: Vec::new(),
            };
            let case = format!("{} {answers:?}", m.id);
            let url = stub_saying(answers.into_iter().map(|a| ("200 OK", a)).collect());
            let mut patience = Patience::new();
            let asked = still_judged_as_planned(&client, &mut patience, &url, &set, &m).await;
            assert_eq!(asked.is_ok(), stands, "{case}");
        }
    }

    #[test]
    fn a_group_of_three_keeps_one_by_recalls_then_age_then_id() {
        let p = plan(
            vec![
                Memory {
                    created: 9,
                    ..mem("a", "1")
                },
                Memory {
                    recalls: 2,
                    ..mem("a", "2")
                },
                mem("a", "3"),
            ],
            None,
        );
        assert_eq!(p.sets.len(), 1);
        assert_eq!(p.sets[0].keep.id, "2");
        assert_eq!(ids(&p.sets[0].forget), vec!["1", "3"]);

        let p = plan(vec![mem("a", "2"), mem("a", "1")], None);
        assert_eq!(p.sets[0].keep.id, "1");
        assert_eq!(ids(&p.sets[0].forget), vec!["2"]);
    }

    #[test]
    fn a_protected_copy_is_never_forgotten() {
        let p = plan(
            vec![
                Memory {
                    pinned: true,
                    ..mem("a", "1")
                },
                Memory {
                    supersedes: Some("old".into()),
                    ..mem("a", "2")
                },
                Memory {
                    recalls: 50,
                    ..mem("a", "3")
                },
            ],
            None,
        );
        assert_eq!(p.sets[0].keep.id, "1");
        assert_eq!(also_kept(&p.sets[0]), vec!["2"]);
        assert_eq!(ids(&p.sets[0].forget), vec!["3"]);
    }

    fn judged(id: &str, verdicts: &Value) -> Memory {
        Memory {
            verdicts: said(verdicts),
            ..mem("a", id)
        }
    }

    #[test]
    fn a_judged_copy_is_kept_for_its_unjudged_double() {
        for verdict in ["useful", "wrong"] {
            let p = plan(
                vec![
                    Memory {
                        recalls: 50,
                        created: 9,
                        ..mem("a", "1")
                    },
                    judged("2", &json!([{"verdict": verdict}])),
                ],
                None,
            );
            assert_eq!(p.sets[0].keep.id, "2", "{verdict}");
            assert_eq!(ids(&p.sets[0].forget), vec!["1"], "{verdict}");
        }
        // It also stays beside a pinned copy, which is kept anyway.
        let p = plan(
            vec![
                Memory {
                    pinned: true,
                    ..mem("a", "1")
                },
                judged("2", &json!([{"verdict": "useful"}])),
                mem("a", "3"),
            ],
            None,
        );
        assert_eq!(also_kept(&p.sets[0]), vec!["2"]);
        assert_eq!(ids(&p.sets[0].forget), vec!["3"]);
    }

    #[test]
    fn no_verdict_and_no_word_of_the_owner_is_forgotten() {
        let here = |project: &str| json!({"verdict": "not_here", "project": project});
        // Two different judgements: both stay. The same one twice: one stays.
        let p = plan(
            vec![
                judged("1", &json!([here("alpha")])),
                judged("2", &json!([here("beta")])),
                judged("3", &json!([here("alpha")])),
            ],
            None,
        );
        assert_eq!(p.sets[0].keep.id, "1");
        assert_eq!(also_kept(&p.sets[0]), vec!["2"]);
        assert_eq!(ids(&p.sets[0].forget), vec!["3"]);

        // His words go with the copy that has them.
        let p = plan(
            vec![
                judged("1", &json!([{"verdict": "useful"}])),
                judged("2", &json!([{"verdict": "useful", "note": "yes"}])),
            ],
            None,
        );
        assert_eq!(p.sets[0].keep.id, "2");
        assert_eq!(ids(&p.sets[0].forget), vec!["1"]);
        let p = plan(
            vec![
                judged("1", &json!([{"verdict": "useful", "note": "one"}])),
                judged("2", &json!([{"verdict": "useful", "note": "two"}])),
            ],
            None,
        );
        assert!(p.sets[0].forget.is_empty());
    }

    #[test]
    fn copies_that_replaced_the_same_memory_leave_one_that_did() {
        let replaced = |id: &str, old: &str| Memory {
            supersedes: Some(old.into()),
            ..mem("a", id)
        };
        // The most recalled copy goes too: only a copy that replaced the old
        // memory keeps it hidden.
        let p = plan(
            vec![
                Memory {
                    recalls: 50,
                    ..mem("a", "1")
                },
                replaced("2", "old"),
                replaced("3", "old"),
            ],
            None,
        );
        assert_eq!(p.sets[0].keep.id, "2");
        assert!(p.sets[0].also_kept.is_empty());
        assert_eq!(ids(&p.sets[0].forget), vec!["3", "1"]);

        // One of each stays when they replaced different memories.
        let p = plan(
            vec![
                replaced("1", "old"),
                replaced("2", "older"),
                replaced("3", "older"),
            ],
            None,
        );
        assert_eq!(p.sets[0].keep.id, "1");
        assert_eq!(also_kept(&p.sets[0]), vec!["2"]);
        assert_eq!(ids(&p.sets[0].forget), vec!["3"]);

        // A pin or a comment holds even beside a copy that replaced the same.
        let p = plan(
            vec![
                Memory {
                    pinned: true,
                    ..replaced("1", "old")
                },
                Memory {
                    commented: true,
                    ..replaced("2", "old")
                },
                replaced("3", "old"),
            ],
            None,
        );
        assert_eq!(p.sets[0].keep.id, "1");
        assert_eq!(also_kept(&p.sets[0]), vec!["2"]);
        assert_eq!(ids(&p.sets[0].forget), vec!["3"]);
    }

    #[test]
    fn other_corpora_and_other_settings_are_listed_not_touched() {
        let p = plan(vec![mem("a", "1"), mem("b", "2")], None);
        assert!(p.sets.is_empty());
        assert_eq!(p.cross_corpus.len(), 1);

        let p = plan(
            vec![
                mem("a", "1"),
                Memory {
                    settings: "other".into(),
                    ..mem("a", "2")
                },
            ],
            None,
        );
        assert!(p.sets.is_empty());
        assert_eq!(p.differ.len(), 1);

        let p = plan(
            vec![
                mem("a", "1"),
                Memory {
                    body: "c".into(),
                    ..mem("a", "2")
                },
            ],
            None,
        );
        assert!(p.sets.is_empty() && p.differ.is_empty());
    }

    #[test]
    fn another_summary_or_trust_tag_is_not_a_copy() {
        let p = plan(
            vec![
                mem("a", "1"),
                Memory {
                    summary: Some("s".into()),
                    ..mem("a", "2")
                },
            ],
            None,
        );
        assert!(p.sets.is_empty());
        assert_eq!(p.differ.len(), 1);

        let a = Memory::from_row("a", &json!({"source": "user-dictated"}));
        let b = Memory::from_row("a", &json!({}));
        assert_ne!(a.settings, b.settings);
    }

    #[test]
    fn a_superseded_or_forgotten_row_is_no_candidate() {
        let row = |v: Value| ("a".to_string(), v);
        let rows = vec![
            row(json!({"id": "1", "title": "t"})),
            row(json!({"id": "2", "title": "t", "forgotten": true})),
            row(json!({"id": "3", "title": "t"})),
            row(json!({"id": "4", "title": "other", "supersedes": "3"})),
        ];
        assert!(candidates(&rows, None).is_empty());
        assert_eq!(ids(&candidates(&rows[..3], None)), vec!["1", "3"]);
        assert!(candidates(&rows[..3], Some("b")).is_empty());
    }

    #[test]
    fn settings_ignore_the_order_of_tags_and_links() {
        let a = Memory::from_row("a", &json!({"tags": ["x", "y"], "linked_kbs": ["p", "q"]}));
        let b = Memory::from_row("a", &json!({"tags": ["y", "x"], "linked_kbs": ["q", "p"]}));
        let c = Memory::from_row("a", &json!({"tags": ["x"], "linked_kbs": ["p", "q"]}));
        assert_eq!(a.settings, b.settings);
        assert_ne!(a.settings, c.settings);
    }

    #[test]
    fn the_body_is_compared_without_the_head() {
        let page = |created: &str| {
            format!(
                "<html><head><meta content=\"{created}\"></head><body>\n<p>x</p>\n</body></html>"
            )
        };
        assert_eq!(body_of(&page("1")), body_of(&page("2")));
        assert_eq!(body_of(&page("1")), "<p>x</p>");
        assert_eq!(body_of(" no body "), "no body");
    }
}
