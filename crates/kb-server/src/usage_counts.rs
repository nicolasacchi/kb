//! Which routes of this daemon are used: requests per UTC day, per registered
//! route and per kind of caller, kept across restarts (`GET /api/metrics/usage`,
//! `kb metrics --days N`).
//!
//! Nothing here leaves the machine. The counts are read by whoever may read
//! `/api`, and by nobody else.
//!
//! What is kept is a number under a route as it was registered
//! (`GET /api/kb/{kb}/docs`) and a caller word from [`CALLERS`]. Never a path as
//! it was asked for, a query, an id, a user or an address.
//!
//! The pages of the web app are counted too, because a route cannot say which
//! page was opened (`POST /api/metrics/page`). A page is kept as `PAGE <word>`
//! with a word from [`PAGES`], in the same map, and one from [`DEVICES`] where a
//! route has its caller: the file stays `kb-usage/1`. A report gives them as
//! `pages`, never among `routes` or `unused`.
//!
//! A request costs one lookup in a map that never changes and one atomic add.
//! A task takes the numbers over once a minute and writes them every ten
//! minutes, and only if there are new ones; the last write is after the last
//! request of a clean stop. A crash loses what came since the last write.
//!
//! One file per day, `<state>/usage-counts/<YYYY-MM-DD>.json`, so that a write
//! rewrites one small file. Files older than [`KEEP_DAYS`] are deleted.

use crate::state::KbHandles;
use axum::extract::MatchedPath;
use axum::http::{header, HeaderMap, Request};
use chrono::{Days, NaiveDate};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

pub const SCHEMA: &str = "kb-usage/1";

/// Days a count is kept, and the longest window that can be asked for.
pub const KEEP_DAYS: u32 = 400;

/// Who asked, as far as the request itself says. Anything that is neither the
/// `kb` command nor a browser is `unknown`: hooks and other programs send
/// nothing that tells them apart.
pub const CALLERS: [&str; 3] = ["web", "cli", "unknown"];
const WEB: usize = 0;
const CLI: usize = 1;
const UNKNOWN: usize = 2;

/// The pages of the web app that are counted. A closed list: a beacon with any
/// other word counts nothing. `web/src/lib/pageCount.ts` says which address is
/// which word.
pub const PAGES: [&str; 20] = [
    "front",
    "library",
    "document",
    "search",
    "memory",
    "worklog",
    "session",
    "day",
    "slates",
    "slate",
    "terminals",
    "terminal",
    "lists",
    "list",
    "notes",
    "inbox",
    "dispatch",
    "guests",
    "settings",
    "other",
];

/// What a page was opened on.
pub const DEVICES: [&str; 2] = ["phone", "computer"];

/// What stands before a page word in a day file. No route starts so.
const PAGE_KEY: &str = "PAGE ";

/// Beacons a minute for one caller that is not on this machine.
pub const PAGE_POSTS_PER_MIN: u32 = 60;

const TICK: Duration = Duration::from_secs(60);
const TICKS_PER_WRITE: u32 = 10;

/// route -> caller -> requests, and `PAGE <word>` -> device -> openings
type Counts = BTreeMap<String, BTreeMap<String, u64>>;

#[derive(Debug, Serialize, Deserialize)]
struct DayFile {
    schema: String,
    day: NaiveDate,
    counts: Counts,
}

#[derive(Debug)]
struct Day {
    date: NaiveDate,
    counts: Counts,
    /// `counts` holds something the file does not.
    unsaved: bool,
}

/// Where one request is counted.
#[derive(Debug, Clone, Copy)]
pub struct Slot {
    route: usize,
    caller: usize,
}

/// Where one opening of a page is counted.
#[derive(Debug, Clone, Copy)]
pub struct PageSlot {
    page: usize,
    device: usize,
}

impl PageSlot {
    /// `None` for a word that is not in [`PAGES`] or [`DEVICES`].
    pub fn of(page: &str, device: &str) -> Option<Self> {
        Some(PageSlot {
            page: PAGES.iter().position(|p| *p == page)?,
            device: DEVICES.iter().position(|d| *d == device)?,
        })
    }
}

#[derive(Debug)]
pub struct UsageCounts {
    dir: PathBuf,
    /// `GET /api/kb/{kb}/docs`, every route of the `/api` tree.
    routes: Vec<String>,
    /// path template -> its methods, each with its place in `routes`.
    by_path: HashMap<String, Vec<(String, usize)>>,
    /// Requests since the last [`UsageCounts::tick`], one row per route.
    fresh: Vec<[AtomicU64; CALLERS.len()]>,
    /// The same for pages, one row per word of [`PAGES`].
    fresh_pages: [[AtomicU64; DEVICES.len()]; PAGES.len()],
    /// Never taken by a request.
    day: Mutex<Day>,
}

#[derive(Debug, Serialize)]
pub struct UsageReport {
    pub schema: &'static str,
    /// `[daemon] name`, or `default` when none is set.
    pub daemon: String,
    /// `[server] usage_counts`. When it is off, everything below is empty.
    pub enabled: bool,
    /// First and last UTC day asked for, both included.
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// The oldest day there is a count for. A route is only known to be unused
    /// from here on.
    pub counted_since: Option<NaiveDate>,
    /// Routes that were called, most called first.
    pub routes: Vec<RouteUsage>,
    /// Registered routes nobody called on these days.
    pub unused: Vec<String>,
    /// Pages of the web app that were opened, most opened first.
    pub pages: Vec<PageUsage>,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct PageUsage {
    /// A word of [`PAGES`].
    pub page: String,
    pub opens: u64,
    pub devices: DeviceOpens,
    /// By UTC day, only days with an opening.
    pub days: BTreeMap<NaiveDate, u64>,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct DeviceOpens {
    pub phone: u64,
    pub computer: u64,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct RouteUsage {
    pub route: String,
    pub calls: u64,
    /// By caller word, only those that called.
    pub callers: BTreeMap<String, u64>,
    /// By UTC day, only days with a call.
    pub days: BTreeMap<NaiveDate, u64>,
}

impl UsageReport {
    pub fn off(daemon: String, days: u32, today: NaiveDate) -> Self {
        UsageReport {
            schema: SCHEMA,
            daemon,
            enabled: false,
            from: first_day(days, today),
            to: today,
            counted_since: None,
            routes: Vec::new(),
            unused: Vec::new(),
            pages: Vec::new(),
        }
    }
}

pub fn today() -> NaiveDate {
    chrono::Utc::now().date_naive()
}

/// The first day of a window of `days` that ends with `today`.
fn first_day(days: u32, today: NaiveDate) -> NaiveDate {
    let back = days.clamp(1, KEEP_DAYS) - 1;
    today
        .checked_sub_days(Days::new(u64::from(back)))
        .unwrap_or(today)
}

/// Every route of the `/api` tree, read from the router's own source: axum
/// does not list what was registered. `tests/http_extra/usage_counts.rs` holds
/// this against the generated `docs/api-routes.md`.
pub fn api_routes() -> Vec<String> {
    let method = regex::Regex::new(r"\b(get|post|put|patch|delete)\s*\(").expect("fixed pattern");
    let mut routes = BTreeSet::new();
    let mut rest = include_str!("router.rs");
    while let Some(at) = rest.find(".route(") {
        let call = &rest[at + ".route(".len()..];
        let mut depth = 1usize;
        let end = call
            .bytes()
            .position(|b| {
                match b {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                depth == 0
            })
            .unwrap_or(call.len());
        let (declared, after) = call.split_at(end);
        rest = after;
        let mut parts = declared.splitn(3, '"').skip(1);
        let (Some(path), Some(handlers)) = (parts.next(), parts.next()) else {
            continue;
        };
        // Mounted beside `/api`, not in it.
        if matches!(path, "/healthz" | "/capture") {
            continue;
        }
        for m in method.captures_iter(handlers) {
            routes.insert(format!("{} /api{path}", m[1].to_uppercase()));
        }
    }
    routes.into_iter().collect()
}

fn caller(headers: &HeaderMap) -> usize {
    let bytes = |name: &str| headers.get(name).map(|v| v.as_bytes());
    match bytes("x-requested-by") {
        Some(b"kb-cli") => return CLI,
        Some(b"kb-spa") => return WEB,
        _ => {}
    }
    let browser = headers.contains_key("sec-fetch-site")
        || bytes(header::USER_AGENT.as_str()).is_some_and(|ua| ua.starts_with(b"Mozilla/"));
    if browser {
        WEB
    } else {
        UNKNOWN
    }
}

impl UsageCounts {
    pub fn open(dir: PathBuf, today: NaiveDate) -> Self {
        let routes = api_routes();
        let mut by_path: HashMap<String, Vec<(String, usize)>> = HashMap::new();
        for (i, route) in routes.iter().enumerate() {
            if let Some((method, path)) = route.split_once(' ') {
                let methods = by_path.entry(path.to_string()).or_default();
                methods.push((method.to_string(), i));
            }
        }
        let day = open_day(&dir, today);
        UsageCounts {
            fresh: routes.iter().map(|_| Default::default()).collect(),
            fresh_pages: Default::default(),
            dir,
            routes,
            by_path,
            day: Mutex::new(day),
        }
    }

    /// `None` for a request no registered route answers.
    pub fn slot<B>(&self, req: &Request<B>) -> Option<Slot> {
        let template = req.extensions().get::<MatchedPath>()?.as_str();
        let methods = self.by_path.get(template)?;
        let (_, route) = methods.iter().find(|(m, _)| m == req.method().as_str())?;
        Some(Slot {
            route: *route,
            caller: caller(req.headers()),
        })
    }

    pub fn count(&self, slot: Slot) {
        self.fresh[slot.route][slot.caller].fetch_add(1, Ordering::Relaxed);
    }

    pub fn count_page(&self, slot: PageSlot) {
        self.fresh_pages[slot.page][slot.device].fetch_add(1, Ordering::Relaxed);
    }

    /// Take over what was counted since the last call, write it when asked to or
    /// when the day is over, and start a new day when it is. Reads and writes
    /// files: not for an async thread.
    pub fn tick(&self, today: NaiveDate, write: bool) {
        let mut day = self.lock();
        self.take_fresh(&mut day);
        let over = day.date != today;
        if day.unsaved && (write || over) {
            match save_day(&self.dir, &day) {
                Ok(()) => day.unsaved = false,
                Err(e) => tracing::warn!(error = %e, "the usage counts could not be saved"),
            }
        }
        if over {
            *day = open_day(&self.dir, today);
        }
    }

    /// Reads files: not for an async thread.
    pub fn report(&self, daemon: String, days: u32, today: NaiveDate) -> UsageReport {
        self.tick(today, false);
        let mut report = UsageReport::off(daemon, days, today);
        report.enabled = true;
        let mut routes: BTreeMap<String, RouteUsage> = BTreeMap::new();
        let mut pages: BTreeMap<String, PageUsage> = BTreeMap::new();
        let mut add = |date: NaiveDate, counts: &Counts| {
            for (route, callers) in counts {
                if let Some(page) = route.strip_prefix(PAGE_KEY) {
                    let usage = pages.entry(page.to_string()).or_default();
                    for (device, n) in callers {
                        match device.as_str() {
                            "phone" => usage.devices.phone += n,
                            "computer" => usage.devices.computer += n,
                            _ => {}
                        }
                        usage.opens += n;
                        *usage.days.entry(date).or_default() += n;
                    }
                    continue;
                }
                let usage = routes.entry(route.clone()).or_default();
                for (caller, n) in callers {
                    usage.calls += n;
                    *usage.callers.entry(caller.clone()).or_default() += n;
                    *usage.days.entry(date).or_default() += n;
                }
            }
        };
        let mut stored = day_files(&self.dir);
        stored.remove(&today);
        report.counted_since = stored.keys().next().copied();
        for (date, path) in stored.range(report.from..report.to) {
            match read_day(path) {
                Ok(counts) => add(*date, &counts),
                Err(e) => {
                    tracing::warn!(path = %path.display(), error = %e, "usage counts of a day left out");
                }
            }
        }
        {
            let day = self.lock();
            if !day.counts.is_empty() {
                report.counted_since.get_or_insert(day.date);
            }
            add(today, &day.counts);
        }
        report.unused = self
            .routes
            .iter()
            .filter(|r| !routes.contains_key(*r))
            .cloned()
            .collect();
        report.routes = routes
            .into_iter()
            .map(|(route, usage)| RouteUsage { route, ..usage })
            .collect();
        // Stable, so equal counts stay in the order of their routes.
        report.routes.sort_by_key(|r| std::cmp::Reverse(r.calls));
        report.pages = pages
            .into_iter()
            .map(|(page, usage)| PageUsage { page, ..usage })
            .collect();
        report.pages.sort_by_key(|p| std::cmp::Reverse(p.opens));
        report
    }

    fn lock(&self) -> MutexGuard<'_, Day> {
        self.day.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn take_fresh(&self, day: &mut Day) {
        for (route, row) in self.routes.iter().zip(&self.fresh) {
            take_row(day, || route.clone(), &CALLERS, row);
        }
        for (page, row) in PAGES.iter().zip(&self.fresh_pages) {
            take_row(day, || format!("{PAGE_KEY}{page}"), &DEVICES, row);
        }
    }
}

/// Move one row of counters into the day, under `key`. The key is only made
/// when there is something to keep.
fn take_row(day: &mut Day, key: impl Fn() -> String, words: &[&str], row: &[AtomicU64]) {
    for (word, n) in words.iter().zip(row) {
        let n = n.swap(0, Ordering::Relaxed);
        if n > 0 {
            let kept = day.counts.entry(key()).or_default();
            *kept.entry(word.to_string()).or_default() += n;
            day.unsaved = true;
        }
    }
}

fn day_path(dir: &Path, date: NaiveDate) -> PathBuf {
    dir.join(format!("{date}.json"))
}

/// The stored days, oldest first. A folder that is not there holds none.
fn day_files(dir: &Path) -> BTreeMap<NaiveDate, PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            let date = name.strip_suffix(".json")?.parse().ok()?;
            Some((date, path))
        })
        .collect()
}

fn read_day(path: &Path) -> anyhow::Result<Counts> {
    let file: DayFile = serde_json::from_slice(&std::fs::read(path)?)?;
    anyhow::ensure!(file.schema == SCHEMA, "schema {}", file.schema);
    Ok(file.counts)
}

fn save_day(dir: &Path, day: &Day) -> anyhow::Result<()> {
    kb_core::fsx::create_private_dir_all(dir)?;
    let file = DayFile {
        schema: SCHEMA.to_string(),
        day: day.date,
        counts: day.counts.clone(),
    };
    let bytes = serde_json::to_vec(&file)?;
    kb_core::fsx::write_atomic_private(&day_path(dir, day.date), &bytes)?;
    Ok(())
}

/// Go on with the counts `date` already has, and delete the days that are too
/// old.
fn open_day(dir: &Path, date: NaiveDate) -> Day {
    let stored = day_files(dir);
    let oldest = first_day(KEEP_DAYS, date);
    for (_, path) in stored.range(..oldest) {
        if let Err(e) = std::fs::remove_file(path) {
            tracing::warn!(path = %path.display(), error = %e, "old usage counts not deleted");
        }
    }
    let counts = match stored.get(&date).map(|path| read_day(path)) {
        Some(Ok(counts)) => counts,
        Some(Err(e)) => {
            tracing::warn!(day = %date, error = %e, "the usage counts of today are unreadable; counting from zero");
            Counts::default()
        }
        None => Counts::default(),
    };
    Day {
        date,
        counts,
        unsaved: false,
    }
}

/// Nothing when the counts are off. The last write is not here but in
/// `serve_with_paths`, after the last request was answered.
pub fn spawn_task(handles: Arc<KbHandles>) -> Option<tokio::task::JoinHandle<()>> {
    handles.metrics.usage.as_ref()?;
    let metrics = handles.metrics.clone();
    let mut shutdown = handles.shutdown.subscribe();
    drop(handles);
    Some(tokio::spawn(async move {
        let mut minute = tokio::time::interval(TICK);
        let mut since_write = 0;
        loop {
            tokio::select! {
                _ = shutdown.wait_for(|&down| down) => break,
                _ = minute.tick() => {}
            }
            since_write += 1;
            let write = since_write >= TICKS_PER_WRITE;
            if write {
                since_write = 0;
            }
            let metrics = metrics.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if let Some(usage) = &metrics.usage {
                    usage.tick(today(), write);
                }
            })
            .await;
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn count(usage: &UsageCounts, route: &str, caller: usize, times: usize) {
        let route = usage.routes.iter().position(|r| r == route).unwrap();
        for _ in 0..times {
            usage.count(Slot { route, caller });
        }
    }

    fn calls(report: &UsageReport) -> Vec<(&str, u64)> {
        let row = report.routes.iter();
        row.map(|r| (r.route.as_str(), r.calls)).collect()
    }

    #[test]
    fn the_caller_is_what_the_request_says_or_unknown() {
        let with = |pairs: &[(&'static str, &'static str)]| {
            let mut h = HeaderMap::new();
            for (k, v) in pairs {
                h.insert(*k, v.parse().unwrap());
            }
            CALLERS[caller(&h)]
        };
        assert_eq!(with(&[("x-requested-by", "kb-cli")]), "cli");
        assert_eq!(with(&[("x-requested-by", "kb-spa")]), "web");
        assert_eq!(with(&[("sec-fetch-site", "same-origin")]), "web");
        assert_eq!(with(&[("user-agent", "Mozilla/5.0 (X11)")]), "web");
        assert_eq!(with(&[("user-agent", "curl/8.9.0")]), "unknown");
        assert_eq!(with(&[("x-requested-by", "someone")]), "unknown");
        assert_eq!(with(&[]), "unknown");
    }

    #[test]
    fn counts_outlive_a_restart_and_add_up_over_days() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("usage-counts");
        let (first, second) = (day("2026-03-01"), day("2026-03-02"));

        let usage = UsageCounts::open(dir.clone(), first);
        count(&usage, "GET /api/kbs", WEB, 2);
        // Taken over, not written: this much a crash loses.
        usage.tick(first, false);
        assert!(!dir.exists());
        usage.tick(first, true);
        count(&usage, "GET /api/kbs", CLI, 1);
        // The day is over: written without being asked.
        usage.tick(second, false);
        count(&usage, "GET /api/users", UNKNOWN, 1);
        count(&usage, "GET /api/kbs", WEB, 1);
        usage.tick(second, true);
        drop(usage);

        let again = UsageCounts::open(dir, second);
        count(&again, "GET /api/users", UNKNOWN, 4);
        let report = again.report("d".into(), 30, second);
        assert_eq!(
            calls(&report),
            [("GET /api/users", 5), ("GET /api/kbs", 4)],
            "most called first"
        );
        let kbs = &report.routes[1];
        assert_eq!(
            kbs.callers,
            BTreeMap::from([("cli".into(), 1), ("web".into(), 3)])
        );
        assert_eq!(kbs.days, BTreeMap::from([(first, 3), (second, 1)]));
        assert_eq!(report.counted_since, Some(first));
        assert!(report.unused.contains(&"GET /api/stats".to_string()));
        assert!(!report.unused.contains(&"GET /api/kbs".to_string()));
        // One day is the last one alone; the start of the counts stays known.
        let last = again.report("d".into(), 1, second);
        assert_eq!(calls(&last), [("GET /api/users", 5), ("GET /api/kbs", 1)]);
        assert_eq!(last.counted_since, Some(first));
    }

    #[test]
    fn nothing_new_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let today = day("2026-03-01");
        let usage = UsageCounts::open(tmp.path().to_path_buf(), today);
        usage.tick(today, true);
        assert!(day_files(tmp.path()).is_empty());
        count(&usage, "GET /api/kbs", WEB, 1);
        usage.tick(today, true);
        let path = day_path(tmp.path(), today);
        std::fs::remove_file(&path).unwrap();
        usage.tick(today, true);
        assert!(!path.exists(), "an unchanged day was written again");
    }

    #[test]
    fn old_days_go_and_other_files_stay() {
        let tmp = tempfile::tempdir().unwrap();
        let today = day("2026-03-01");
        let oldest = first_day(KEEP_DAYS, today);
        for name in [
            format!("{}.json", oldest.pred_opt().unwrap()),
            format!("{oldest}.json"),
            "2020-01-01.json".to_string(),
            "notes.json".to_string(),
        ] {
            std::fs::write(tmp.path().join(name), "{}").unwrap();
        }
        UsageCounts::open(tmp.path().to_path_buf(), today);
        let mut left: Vec<String> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, [format!("{oldest}.json"), "notes.json".to_string()]);
    }

    #[test]
    fn an_unreadable_day_is_left_out_and_the_rest_is_answered() {
        let tmp = tempfile::tempdir().unwrap();
        let (bad, good, today) = (day("2026-02-01"), day("2026-02-02"), day("2026-02-03"));
        std::fs::write(day_path(tmp.path(), bad), "half a fi").unwrap();
        let usage = UsageCounts::open(tmp.path().to_path_buf(), good);
        count(&usage, "GET /api/kbs", WEB, 1);
        usage.tick(today, false);
        let report = usage.report("d".into(), 30, today);
        assert_eq!(calls(&report), [("GET /api/kbs", 1)]);
    }

    #[test]
    fn a_page_is_counted_by_device_and_is_not_a_route() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let (first, second) = (day("2026-03-01"), day("2026-03-02"));
        // A day written before pages were counted.
        let usage = UsageCounts::open(dir.clone(), first);
        count(&usage, "GET /api/kbs", WEB, 1);
        usage.tick(first, true);
        drop(usage);

        let usage = UsageCounts::open(dir.clone(), second);
        for device in ["computer", "computer", "phone"] {
            usage.count_page(PageSlot::of("worklog", device).unwrap());
        }
        usage.count_page(PageSlot::of("library", "phone").unwrap());
        usage.tick(second, true);
        drop(usage);

        let again = UsageCounts::open(dir, second);
        again.count_page(PageSlot::of("worklog", "phone").unwrap());
        let report = again.report("d".into(), 30, second);
        assert_eq!(
            report.pages,
            [
                PageUsage {
                    page: "worklog".into(),
                    opens: 4,
                    devices: DeviceOpens {
                        phone: 2,
                        computer: 2
                    },
                    days: BTreeMap::from([(second, 4)]),
                },
                PageUsage {
                    page: "library".into(),
                    opens: 1,
                    devices: DeviceOpens {
                        phone: 1,
                        computer: 0
                    },
                    days: BTreeMap::from([(second, 1)]),
                },
            ]
        );
        assert_eq!(calls(&report), [("GET /api/kbs", 1)]);
        assert!(!report.unused.iter().any(|r| r.starts_with(PAGE_KEY)));
        assert_eq!(report.counted_since, Some(first));
    }

    #[test]
    fn a_word_outside_the_lists_has_no_place() {
        for (page, device) in [
            ("/a/kb/private.html", "phone"),
            ("worklog?q=words", "phone"),
            ("Worklog", "phone"),
            ("", "computer"),
            ("worklog", "tablet"),
            ("worklog", ""),
        ] {
            assert!(PageSlot::of(page, device).is_none(), "{page} {device}");
        }
        assert!(PageSlot::of("other", "computer").is_some());
    }
}
