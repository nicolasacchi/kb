//! What the owner says about a memory, over HTTP: `useful` moves nothing,
//! `wrong` and `not_here` keep a memory from the agents, and every press and
//! every correction can be taken back without a trace.
use crate::common;
use crate::slo::{get_json, url};
use kb_core::config::KbConfig;
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use serde_json::{json, Value};
use std::net::SocketAddr;

const HERON: &str = "Heron ledger";
const OTTER: &str = "Otter ledger";
const STOAT: &str = "Stoat ledger";
const TAGGED: &str = "<meta name=\"kb-linked-kbs\" content=\"alpha,beta,gamma\">\
                      <meta name=\"kb-tags\" content=\"infra,ports\">";
const LINKED: &str = "<meta name=\"kb-linked-kbs\" content=\"alpha,beta,gamma\">";

/// Written in the future: its age, and with it its score, does not move
/// between two requests.
fn memory(title: &str, salience: &str, metas: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
         <meta name=\"kb-category\" content=\"memory-user\">\
         <meta name=\"kb-created\" content=\"4102444800\">\
         <meta name=\"kb-salience\" content=\"{salience}\">{metas}</head>\
         <body><h1>{title}</h1><p>{body}</p></body></html>"
    )
}

fn id_of(file: &str) -> String {
    kb_core::ids::ArtifactId::from_path(file).to_string()
}

struct Daemon {
    tmp: tempfile::TempDir,
    addr: SocketAddr,
    paths: KbPaths,
    client: reqwest::Client,
}

impl Daemon {
    async fn get(&self, path: &str) -> Value {
        get_json(&self.client, self.addr, path).await
    }

    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
        let mut ask = self.client.request(method, url(self.addr, path));
        if let Some(body) = &body {
            ask = ask.json(body);
        }
        let answer = ask.send().await.unwrap();
        let status = answer.status().as_u16();
        (status, answer.json().await.unwrap_or_default())
    }

    async fn say(&self, kb: &str, id: &str, body: Value) -> Value {
        let path = format!("/api/kb/{kb}/memories/{id}/verdict");
        let (status, said) = self.send("PUT", &path, Some(body)).await;
        assert_eq!(status, 200, "{said}");
        said
    }

    async fn unsay(&self, kb: &str, id: &str, query: &str) {
        let path = format!("/api/kb/{kb}/memories/{id}/verdict?{query}");
        let (status, said) = self.send("DELETE", &path, None).await;
        assert_eq!(status, 200, "{said}");
    }

    async fn recall(&self, asks: &str) -> Value {
        self.get(&format!("/api/memory/recall?q=ledger&limit=10&{asks}"))
            .await
    }

    async fn titles(&self, asks: &str) -> Vec<String> {
        titles(&self.recall(asks).await)
    }
}

/// `memory` holds what is shared by links, `memory-alpha` what is alpha's own;
/// the project gamma has the corpus of alpha by an alias. beta has no kb.
async fn boot(more: &[(&str, &str, String)]) -> Daemon {
    let tmp = tempfile::tempdir().unwrap();
    let mut files = vec![
        (
            "memory",
            "heron.html",
            memory(HERON, "0.9", TAGGED, "the heron ledger is on 2222"),
        ),
        (
            "memory",
            "stoat.html",
            memory(STOAT, "0.7", LINKED, "the stoat ledger is on 4444"),
        ),
        (
            "memory-alpha",
            "otter.html",
            memory(OTTER, "0.8", "", "the otter ledger is on 3333"),
        ),
    ];
    files.extend(more.iter().cloned());
    std::fs::create_dir_all(tmp.path().join("sessions")).unwrap();
    for (kb, name, html) in &files {
        let dir = tmp.path().join(kb);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), html).unwrap();
    }
    let root = tmp.path().display();
    let daemon = format!("test-{}", tmp.path().file_name().unwrap().to_string_lossy());
    let cfg = KbConfig::from_toml_str(&format!(
        "[daemon]\nname = \"{daemon}\"\n\
         [defaults]\ndisable_embedder_fallback = true\n\
         [kb.memory]\npath = \"{root}/memory\"\nmemory_scope = \"global\"\n\
         [kb.memory-alpha]\npath = \"{root}/memory-alpha\"\nmemory_scope = \"project\"\n\
         project_slugs = [\"gamma\"]\n\
         [kb.sessions]\npath = \"{root}/sessions\"\n"
    ))
    .unwrap();
    let paths = KbPaths::rooted_at(tmp.path(), daemon);
    let (addr, _task) = kb_server::serve_on_random_port_with_paths(cfg, paths.clone())
        .await
        .expect("serve");
    let d = Daemon {
        tmp,
        addr,
        paths,
        client: reqwest::Client::new(),
    };
    // Every memory by its words and with its links, and the same answer twice.
    let last = std::cell::RefCell::new(Value::Null);
    let wanted = files.iter().filter(|f| f.2.contains("ledger")).count();
    common::poll_until("the memories to be found and linked", || async {
        let asks = "/api/memory/recall?q=ledger&scope=all&no_floor=true&limit=50";
        let page = d.get(asks).await;
        let linked = |title: &str| {
            let hits = page["hits"].as_array().unwrap();
            hits.iter()
                .any(|h| h["title"] == title && h["linked_kbs"].as_array().unwrap().len() == 3)
        };
        let ready = linked(HERON) && linked(STOAT) && titles(&page).len() == wanted;
        let same = *last.borrow() == page["hits"];
        *last.borrow_mut() = page["hits"].clone();
        (ready && same).then_some(())
    })
    .await;
    d
}

fn titles(page: &Value) -> Vec<String> {
    let hits = page["hits"].as_array();
    let hits = hits.unwrap_or_else(|| panic!("no hits in {page}"));
    let title = |h: &Value| h["title"].as_str().unwrap().to_string();
    hits.iter().map(title).collect()
}

fn row<'a>(page: &'a Value, title: &str) -> &'a Value {
    let mut hits = page["hits"].as_array().unwrap().iter();
    hits.find(|h| h["title"] == title)
        .unwrap_or_else(|| panic!("no {title} in {page}"))
}

/// What the agents of a project ask.
fn of(slug: &str, corpus: &str) -> String {
    format!("scope=all&project={corpus}&visible_to={slug},{corpus}&here={slug}")
}

const ALPHA: (&str, &str) = ("alpha", "memory-alpha");
const GAMMA: (&str, &str) = ("gamma", "memory-alpha");

// invariant:10 a verdict of use, a flag and a note reach no score
#[tokio::test]
async fn useful_and_a_report_move_no_rank_and_a_comment_is_no_verdict() {
    let d = boot(&[]).await;
    let alpha = of(ALPHA.0, ALPHA.1);
    let before = d.recall(&alpha).await["hits"].clone();
    let stoat = id_of("stoat.html");
    for private in [false, true] {
        let path = format!("/api/kb/memory/review/{stoat}/comments");
        let body = json!({"body": "[kb-flag] wrong, set this aside", "anchor": {"kind": "file"},
            "author": "you", "private": private});
        let (status, said) = d.send("POST", &path, Some(body)).await;
        assert!((200..300).contains(&status), "{said}");
    }
    let listed = d.get("/api/memory/verdicts").await;
    assert_eq!(listed["total"], 0, "a comment is no verdict: {listed}");
    let said = d
        .say(
            "memory",
            &stoat,
            json!({"verdict": "useful", "note": " yes "}),
        )
        .await;
    assert_eq!(said["verdicts"][0]["note"], "yes");

    let mut after = d.recall(&alpha).await["hits"].clone();
    let marked = after
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|h| h["title"] == STOAT)
        .unwrap()
        .as_object_mut()
        .unwrap();
    assert_eq!(marked.remove("flagged"), Some(json!(true)));
    assert_eq!(marked.remove("verdicts").unwrap()[0]["verdict"], "useful");
    assert!(!marked.contains_key("set_aside"));
    assert_eq!(after, before);
}

// invariant:10 set aside = a filter before scoring, undone without a trace
#[tokio::test]
async fn a_wrong_memory_reaches_no_agent_and_comes_back_as_it_was() {
    let d = boot(&[]).await;
    let alpha = of(ALPHA.0, ALPHA.1);
    let before = d.recall(&alpha).await["hits"].clone();
    assert_eq!(titles(&json!({"hits": before})).len(), 3);
    let heron = id_of("heron.html");
    // His word goes before a pin.
    let pin = format!("/api/kb/memory/memories/{heron}/pin");
    assert!(d.send("POST", &pin, None).await.0 < 300);
    let pinned = d.recall(&alpha).await["hits"].clone();
    d.say("memory", &heron, json!({"verdict": "wrong"})).await;

    let lanes = [
        format!("/api/memory/recall?q=ledger&{alpha}"),
        // The start of a session asks without words.
        format!("/api/memory/recall?{alpha}"),
        "/api/memory/recall?q=ledger&scope=all".to_string(),
        format!("/api/turn?q=ledger&{alpha}"),
        "/api/context?q=ledger&memory_project=memory-alpha&memory_visible_to=alpha,memory-alpha"
            .to_string(),
    ];
    for lane in &lanes {
        let said = d.get(lane).await.to_string();
        assert!(!said.contains(HERON), "{lane}: {said}");
        assert!(said.contains(STOAT), "{lane}: {said}");
    }
    for asks in ["no_floor=true", "with_set_aside=true"] {
        let page = d.recall(&format!("{alpha}&{asks}")).await;
        assert_eq!(row(&page, HERON)["set_aside"], true, "{asks}");
        assert!(row(&page, STOAT).get("set_aside").is_none(), "{asks}");
    }
    let check = "/api/context?q=ledger&no_floor=true&here=alpha";
    let pack = d.get(check).await;
    let packed = |title: &str| {
        let mut rows = pack["memories"].as_array().unwrap().iter();
        rows.find(|m| m["title"] == title).unwrap().clone()
    };
    assert_eq!(packed(HERON)["set_aside"], true, "{pack}");
    assert!(packed(STOAT).get("set_aside").is_none(), "{pack}");
    let list = d.get("/api/memory/recall?sort=newest").await;
    assert_eq!(row(&list, HERON)["set_aside"], true, "the page keeps it");

    d.unsay("memory", &heron, "verdict=wrong").await;
    assert_eq!(d.recall(&alpha).await["hits"], pinned);
    assert!(d.send("DELETE", &pin, None).await.0 < 300);
    assert_eq!(d.recall(&alpha).await["hits"], before);
}

#[tokio::test]
async fn not_here_is_for_one_project_only() {
    let d = boot(&[]).await;
    let (heron, otter) = (id_of("heron.html"), id_of("otter.html"));
    let not_in = |project: &str| json!({"verdict": "not_here", "project": project});
    // beta has no kb at all; `memory-beta` is the same project.
    d.say("memory", &heron, not_in("memory-beta")).await;
    let beta = "scope=global&visible_to=beta,memory-beta&here=beta";
    assert_eq!(d.titles(beta).await, [STOAT]);
    let older = "scope=global&visible_to=beta,memory-beta";
    assert_eq!(d.titles(older).await, [STOAT], "an older client");
    // `--scope all`, and a list of the kbs that could not be read.
    let all = d.titles("scope=all&here=beta").await;
    assert!(!all.contains(&HERON.to_string()), "{all:?}");
    let turn = d.get("/api/turn?q=ledger&here=beta").await.to_string();
    assert!(!turn.contains(HERON) && turn.contains(STOAT), "{turn}");
    let context = d.get("/api/context?q=ledger&here=beta").await.to_string();
    assert!(!context.contains(HERON) && context.contains(STOAT));
    let alpha = of(ALPHA.0, ALPHA.1);
    assert!(d.titles(&alpha).await.contains(&HERON.to_string()));
    assert!(d.titles("scope=all").await.contains(&HERON.to_string()));

    // gamma reads the corpus of alpha: only gamma asked for it to stop.
    d.say("memory-alpha", &otter, not_in("gamma")).await;
    let gamma = of(GAMMA.0, GAMMA.1);
    assert!(!d.titles(&gamma).await.contains(&OTTER.to_string()));
    assert!(d.titles(&alpha).await.contains(&OTTER.to_string()));

    let listed = d.get("/api/memory/verdicts?project=gamma").await;
    assert_eq!(listed["total"], 1, "{listed}");
    assert_eq!(listed["memories"][0]["title"], OTTER);
    assert_eq!(listed["memories"][0]["verdict"]["project"], "gamma");
    d.unsay("memory-alpha", &otter, "verdict=not_here&project=gamma")
        .await;
    assert!(d.titles(&gamma).await.contains(&OTTER.to_string()));
    // Wrong is said to every project that got it, by an alias too.
    d.say("memory-alpha", &otter, json!({"verdict": "wrong"}))
        .await;
    for (project, wanted) in [("alpha", 1), ("Gamma", 1), ("delta", 0)] {
        let path = format!("/api/memory/verdicts?project={project}");
        let listed = d.get(&path).await;
        assert_eq!(listed["total"], wanted, "{project}: {listed}");
    }
}

#[tokio::test]
async fn memories_that_are_set_aside_take_no_place_of_the_query() {
    // Twenty places are asked of one corpus for a small page.
    const LOUD: usize = 24;
    let names: Vec<String> = (0..LOUD).map(|n| format!("loud-{n}.html")).collect();
    let mut more: Vec<(&str, &str, String)> = names
        .iter()
        .map(|name| {
            let body = format!("weasel weasel weasel ledger {name}");
            (
                "memory",
                name.as_str(),
                memory("Weasel", "0.9", LINKED, &body),
            )
        })
        .collect();
    let long = format!("{} weasel", "a plain word that says nothing ".repeat(40));
    more.push((
        "memory",
        "quiet.html",
        memory("Quiet", "0.9", LINKED, &long),
    ));
    let d = boot(&more).await;
    let asks = "/api/memory/recall?q=weasel&limit=3&scope=all&here=beta";
    common::poll_until("the loud ones to fill the page", || async {
        let page = d.get(asks).await;
        (titles(&page) == ["Weasel", "Weasel", "Weasel"]).then_some(())
    })
    .await;
    for name in &names {
        d.say("memory", &id_of(name), json!({"verdict": "wrong"}))
            .await;
    }
    assert_eq!(titles(&d.get(asks).await), ["Quiet"]);
}

#[tokio::test]
async fn unreadable_verdicts_filter_nothing_and_are_named() {
    let d = boot(&[]).await;
    let heron = id_of("heron.html");
    d.say("memory", &heron, json!({"verdict": "wrong"})).await;
    let kb = KbName::new("memory").unwrap();
    let db = rusqlite::Connection::open(d.paths.kb_sqlite(&kb)).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(10)).unwrap();
    db.execute_batch("DROP TABLE memory_verdicts").unwrap();
    let list = "/api/memory/recall?sort=newest&scope=all";
    for page in [d.recall(&of(ALPHA.0, ALPHA.1)).await, d.get(list).await] {
        assert!(titles(&page).contains(&HERON.to_string()), "{page}");
        let named = page["degraded"].as_array().expect("degraded");
        let lanes: Vec<_> = named.iter().map(|d| (&d["kb"], &d["lane"])).collect();
        assert_eq!(lanes, [(&json!("memory"), &json!("recall.verdicts"))]);
    }
}

#[tokio::test]
async fn a_correction_keeps_the_reach_and_its_undo_brings_the_old_back() {
    let d = boot(&[]).await;
    let heron = id_of("heron.html");
    let alpha = of(ALPHA.0, ALPHA.1);
    let pin = format!("/api/kb/memory/memories/{heron}/pin");
    assert!(d.send("POST", &pin, None).await.0 < 300);
    d.say("memory", &heron, json!({"verdict": "wrong"})).await;
    let marked = format!("{alpha}&with_set_aside=true");
    let standing = |page: Value| -> Vec<(Value, Value, Value)> {
        let hits = page["hits"].as_array().unwrap().iter();
        hits.map(|h| {
            (
                h["title"].clone(),
                h["pinned"].clone(),
                h["set_aside"].clone(),
            )
        })
        .collect()
    };
    let before = standing(d.recall(&marked).await);

    // What `kb remember --supersedes` sends when nobody names a reach.
    let new = json!({"title": "Heron moved", "body": "the heron ledger is on 5555",
        "category": "memory-user", "global": true, "tags": [], "supersedes": heron,
        "by_default": ["reach", "tags"]});
    let (status, saved) = d.send("POST", "/api/kb/memory/artifacts", Some(new)).await;
    assert_eq!(status, 201, "{saved}");
    let new_id = saved["id"].as_str().unwrap().to_string();
    let page = common::poll_until("the correction to be given", || async {
        let page = d.recall(&alpha).await;
        titles(&page)
            .contains(&"Heron moved".to_string())
            .then_some(page)
    })
    .await;
    let given = row(&page, "Heron moved");
    assert_eq!(given["linked_kbs"], json!(["alpha", "beta", "gamma"]));
    assert_eq!(given["global"], false);
    assert_eq!(given["pinned"], true);
    assert!((given["salience"].as_f64().unwrap() - 0.9).abs() < 1e-6);
    assert!(!titles(&page).contains(&HERON.to_string()));
    let file = std::fs::read_dir(d.tmp.path().join("memory"))
        .unwrap()
        .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
        .find(|html| html.contains("5555"))
        .unwrap();
    assert!(file.contains("infra") && file.contains("ports"), "{file}");

    let replaces = format!("/api/kb/memory/memories/{new_id}/replaces");
    let (status, undone) = d.send("DELETE", &replaces, None).await;
    assert_eq!(status, 200, "{undone}");
    assert_eq!(undone["restored"], heron.as_str());
    // As it was before, the set-aside included.
    common::poll_until("the old memory to stand again", || async {
        (standing(d.recall(&marked).await) == before).then_some(())
    })
    .await;
    let (status, again) = d.send("DELETE", &replaces, None).await;
    assert_eq!(status, 200, "{again}");
    assert!(again.get("restored").is_none(), "{again}");
}

/// `kb forget` of a correction is no undo, and a web page gets no wider reach.
#[tokio::test]
async fn a_forgotten_correction_brings_nothing_back_and_the_web_gets_no_pin() {
    let d = boot(&[]).await;
    let heron = id_of("heron.html");
    let pin = format!("/api/kb/memory/memories/{heron}/pin");
    assert!(d.send("POST", &pin, None).await.0 < 300);
    let new = json!({"title": "Heron of the web", "body": "the heron ledger is on 5555",
        "category": "memory-user", "supersedes": heron, "source": "fetched-web"});
    let (status, saved) = d.send("POST", "/api/kb/memory/artifacts", Some(new)).await;
    assert_eq!(status, 201, "{saved}");
    let alpha = of(ALPHA.0, ALPHA.1);
    let page = common::poll_until("the correction to be given", || async {
        let page = d.recall(&alpha).await;
        let has = titles(&page).contains(&"Heron of the web".to_string());
        has.then_some(page)
    })
    .await;
    let given = row(&page, "Heron of the web");
    assert_eq!(given["pinned"], false);
    assert_eq!(given["global"], false);
    assert_eq!(given["linked_kbs"], json!(["alpha", "beta", "gamma"]));

    let new_id = saved["id"].as_str().unwrap();
    let forget = format!("/api/kb/memory/artifacts/{new_id}");
    assert!(d.send("DELETE", &forget, None).await.0 < 300);
    let left = common::poll_until("the correction to be forgotten", || async {
        let said = d.titles(&alpha).await;
        (!said.contains(&"Heron of the web".to_string())).then_some(said)
    })
    .await;
    assert!(!left.contains(&HERON.to_string()), "{left:?}");
}

/// A running session that nobody captured yet has its list, whole rows, and
/// the event that says it grew names no memory.
#[tokio::test]
async fn a_live_session_says_what_it_was_given() {
    let d = boot(&[]).await;
    let sid = "aaaa1111-0000-4000-8000-000000000009";
    let recalls = format!("/api/sessions/{sid}/recalls");
    assert_eq!(d.send("GET", &recalls, None).await.0, 404);
    let sse = common::Sse::start(d.addr).await;
    d.get(&format!("/api/turn?q=ledger&here=beta&session={sid}"))
        .await;
    let given = common::poll_until("the rows of the session", || async {
        let (status, said) = d.send("GET", &recalls, None).await;
        (status == 200).then_some(said)
    })
    .await;
    let heron = id_of("heron.html");
    let rows = given["recalls"].as_array().unwrap();
    let about = &rows.iter().find(|r| r["id"] == heron.as_str()).unwrap()["about"];
    assert_eq!(about["sentence"], "the heron ledger is on 2222");
    let reach = json!({"every_project": false, "projects": ["alpha", "beta", "gamma"]});
    assert_eq!(about["reach"], reach);

    for _ in 0..2 {
        d.say(
            "memory",
            &heron,
            json!({"verdict": "wrong", "note": "it moved"}),
        )
        .await;
    }
    let after = d.get(&recalls).await;
    let mut judged = after["recalls"].as_array().unwrap().iter();
    let judged = judged.find(|r| r["id"] == heron.as_str()).unwrap();
    assert_eq!(judged["about"]["verdicts"][0]["note"], "it moved");
    let (served, said) = common::poll_until("both events", || async {
        let served = sse.payloads_of("session.memory_served");
        let said = sse.payloads_of("memory.verdict");
        (!served.is_empty() && !said.is_empty()).then_some((served, said))
    })
    .await;
    assert_eq!(served, [json!({"session_id": sid, "n": rows.len()})]);
    let once = [json!({"kb": "memory", "id": heron})];
    assert_eq!(said, once, "a second press changes nothing");
}

/// A search answers what exists, and says what is set aside.
#[tokio::test]
async fn a_search_and_a_look_up_still_find_it_and_say_so() {
    let d = boot(&[]).await;
    let (heron, stoat) = (id_of("heron.html"), id_of("stoat.html"));
    d.say("memory", &heron, json!({"verdict": "wrong"})).await;
    let here = json!({"verdict": "not_here", "project": "alpha"});
    d.say("memory", &stoat, here).await;
    let aside = |page: &Value, title: &str| row(page, title).get("set_aside").cloned();
    for path in [
        "/api/search?q=ledger&mode=keyword&scope=all&holds=memory",
        "/api/search?q=&scope=all&holds=memory",
        "/api/search?q=ledger&mode=keyword&kb=memory",
        "/api/search?q=&kb=memory",
    ] {
        let page = d.get(path).await;
        assert_eq!(aside(&page, HERON), Some(json!(true)), "{path}: {page}");
        assert_eq!(aside(&page, STOAT), None, "{path}");
    }
    let named = "/api/search?q=ledger&mode=keyword&scope=all&holds=memory&project=alpha";
    assert_eq!(aside(&d.get(named).await, STOAT), Some(json!(true)));

    for (id, wrong) in [(&heron, Some(json!(true))), (&stoat, None)] {
        let ask = json!({"text": format!("memory/{id}")});
        let (_, found) = d.send("POST", "/api/lookup", Some(ask)).await;
        assert_eq!(found["hits"][0]["id"], id.as_str(), "{found}");
        assert_eq!(found["hits"][0].get("set_aside").cloned(), wrong);
    }
}

#[tokio::test]
async fn one_memory_is_read_whole_and_a_bad_press_is_refused() {
    let d = boot(&[]).await;
    let heron = id_of("heron.html");
    let one = format!("/api/kb/memory/memories/{heron}");
    let read = d.get(&one).await;
    assert_eq!(read["text"], "the heron ledger is on 2222");
    assert_eq!(read["title"], HERON);
    let history = d.get("/api/kb/memory/history").await.to_string();
    assert!(!history.contains(&heron), "a look is no visit: {history}");

    let verdict = format!("{one}/verdict");
    let long = "x".repeat(281);
    for (path, body, wanted) in [
        (&verdict, json!({"verdict": "not_here"}), 400),
        (
            &verdict,
            json!({"verdict": "wrong", "project": "alpha"}),
            400,
        ),
        (&verdict, json!({"verdict": "wrong", "note": long}), 400),
        (
            &format!("/api/kb/sessions/memories/{heron}/verdict"),
            json!({"verdict": "wrong"}),
            400,
        ),
        (
            &"/api/kb/memory/memories/ffffffffffff/verdict".to_string(),
            json!({"verdict": "wrong"}),
            404,
        ),
    ] {
        let (status, said) = d.send("PUT", path, Some(body)).await;
        assert_eq!(status, wanted, "{path}: {said}");
    }
    assert_eq!(d.get("/api/memory/verdicts").await["total"], 0);
    let gone = "/api/kb/memory/memories/ffffffffffff";
    assert_eq!(d.send("GET", gone, None).await.0, 404);
    let replaces = format!("{one}/replaces");
    let (status, said) = d.send("DELETE", &replaces, None).await;
    assert_eq!(status, 409, "it replaces nothing: {said}");
}

/// The questions of triage, as `id:reason`.
async fn asked(d: &Daemon) -> Vec<String> {
    let page = d.get("/api/memory/triage?limit=50").await;
    let items = page["items"].as_array().unwrap();
    let text = |v: &Value| v.as_str().unwrap().to_string();
    let mut asked: Vec<String> = items
        .iter()
        .map(|i| format!("{}:{}", text(&i["id"]), text(&i["reason_kind"])))
        .collect();
    asked.sort();
    asked
}

// invariant:10 what the owner said is not asked again
#[tokio::test]
async fn triage_does_not_ask_what_the_owner_has_judged() {
    let newer = format!(
        "<meta name=\"kb-supersedes\" content=\"{}\">",
        id_of("older.html")
    );
    let d = boot(&[
        (
            "memory",
            "faint.html",
            memory("Faint ledger", "0.05", "", "the faint ledger"),
        ),
        (
            "memory",
            "older.html",
            memory("Older port", "0.4", "", "it is 80"),
        ),
        (
            "memory",
            "newer.html",
            memory("Newer port", "0.4", &newer, "the newer ledger port"),
        ),
    ])
    .await;
    let [heron, otter, stoat, faint, older, newer] = [
        "heron.html",
        "otter.html",
        "stoat.html",
        "faint.html",
        "older.html",
        "newer.html",
    ]
    .map(id_of);
    let dormant = |id: &str| format!("{id}:high_salience_dormant");
    let below = format!("{faint}:below_floor_now");
    let replaced = format!("{older}:superseded_not_forgotten");
    let mut before = vec![
        dormant(&heron),
        dormant(&otter),
        dormant(&stoat),
        below.clone(),
        replaced,
    ];
    before.sort();
    common::poll_until("every question", || async {
        (asked(&d).await == before).then_some(())
    })
    .await;
    let path = format!("/api/kb/memory/review/{stoat}/comments");
    let report = json!({"body": "[kb-flag] the port moved", "anchor": {"kind": "file"},
        "author": "claude"});
    let (status, said) = d.send("POST", &path, Some(report)).await;
    assert!((200..300).contains(&status), "{said}");
    assert!(d.get("/api/memory/triage").await["verdicts"].is_null());

    d.say("memory", &heron, json!({"verdict": "useful"})).await;
    d.say("memory", &faint, json!({"verdict": "useful"})).await;
    d.say("memory", &stoat, json!({"verdict": "wrong"})).await;
    d.say("memory", &newer, json!({"verdict": "wrong"})).await;
    let not_here = json!({"verdict": "not_here", "project": "alpha"});
    d.say("memory-alpha", &otter, not_here).await;

    // Useful and too faint to be given is what he must hear.
    assert_eq!(asked(&d).await, [below]);
    let page = d.get("/api/memory/triage").await;
    assert_eq!(
        page["verdicts"],
        json!({"useful": 2, "wrong": 2, "not_here": 1})
    );
    // His "wrong" confirms the report: it does not wait for an answer.
    assert_eq!(page["flags"]["confirmed"], 1, "{page}");
    assert_eq!(page["flags"]["waiting"], 0, "{page}");
}
