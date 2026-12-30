//! `kb chores` (v0.44 F10) — one derived agenda of due agent-layer upkeep.
//!
//! A THIN COMPOSITION of reads that already exist: the distill queue
//! (`GET /api/sessions?undistilled=1`), the project slate's counts
//! (`GET /api/slates`), the memory triage queue (`GET /api/memory/triage`),
//! the resurface queue (`GET /api/kb/{kb}/resurface`), the paused flag of the
//! memory corpora (`GET /api/kbs?counts=false`) and a local count of
//! the hook state `kb doctor --hooks --fix` would remove. It prints one line per DUE chore, naming the
//! skill to run and why, and stores nothing: the daemon schedules and runs
//! nothing, the skills stay agent-layer (no in-daemon LLM, #10/#26), and a
//! lane that cannot be read is reported as unavailable rather than guessed.
//! Thresholds are the constants below (config comes later).
//!
//! `--line` prints a single counts-only line (nothing when nothing is due)
//! and prints it at most once per UTC day, so a SessionStart hook can call it
//! without becoming noise. Both answers are remembered under the cache dir
//! (a shown line: for the day; nothing due: for an hour) and read BEFORE
//! anything is asked of the daemon, so most session starts send no request at
//! all. `kb-wake.sh` (SessionStart) calls it; a daemon that is down or a CLI
//! without the verb stays silent there.

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::time::Instant;

use crate::http;

/// Undistilled sessions above this are a chore (any debt at all).
pub const DISTILL_DUE_MIN: usize = 1;
/// Page cap for the distill queue read; a full page prints as `N+`.
const DISTILL_PAGE: usize = 50;
/// Time all the daemon reads get together under `--line`. The hook gives the
/// call 3 s and kills it there, which would lose the line AND leave the day
/// unstamped, so every session start would pay again: a lane that is not done
/// by then is named in the line as not checked instead, like one that failed.
const LINE_BUDGET: Duration = Duration::from_millis(2_400);
/// Per-request timeout of the full `kb chores`.
const FULL_REQUEST_SECS: u64 = 10;
/// `found + idea` posts that make a tidy due (mirrors the slate's own
/// per-session nudge, `kb_core::slate::NUDGE_THRESHOLD`).
pub const SLATE_TIDY_FOUNDS: u64 = 8;
/// Posts in a slate's CURRENT generation at which a distill + rotate is due.
pub const SLATE_ROTATE_POSTS: u64 = 300;
/// Memory triage items (the queue is bounded ~10) at which a pass is due.
pub const TRIAGE_DUE_MIN: usize = 5;
/// Resurface items at which a look is due.
pub const RESURFACE_DUE_MIN: usize = 10;
/// This many hook state files that `kb doctor --hooks --fix` would remove
/// (idle for its 30 days) make a prune due.
pub const STALE_MARKER_DUE_MIN: usize = 2_000;

/// Days since the newest `weekly-review` note (what `/kb-weekly` writes) at
/// which another review is due. Only a note that EXISTS can age: a user who
/// never ran the skill is not nagged to start.
pub const WEEKLY_NOTE_DUE_DAYS: u64 = 10;
/// Tag `/kb-weekly` stamps on the note it saves.
pub const WEEKLY_NOTE_TAG: &str = "weekly-review";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlateFacts {
    pub slug: String,
    pub found_idea: u64,
    pub generation_posts: u64,
    pub hand_unack: u64,
}

/// What each lane read, `None` = the lane could not be read.
#[derive(Debug, Clone, Default)]
pub struct ChoreInputs {
    /// Undistilled sessions on the first page.
    pub undistilled: Option<usize>,
    /// The cwd's slate, when one exists (lane readable, no slate = `Some(None)`).
    pub slate: Option<Option<SlateFacts>>,
    pub triage_items: Option<usize>,
    pub resurface_items: Option<usize>,
    pub stale_markers: Option<usize>,
    /// Age in days of the newest weekly-review note (lane readable, no such
    /// note = `Some(None)`).
    pub weekly_note_age_days: Option<Option<u64>>,
    /// `(cli_sha, daemon_sha)` when both stamps are known and name different
    /// commits (lane readable, no skew = `Some(None)`).
    pub cli_skew: Option<Option<(String, String)>>,
    /// Names of the paused memory corpora (empty also for a daemon that does
    /// not say).
    pub paused_memory: Option<Vec<String>>,
    /// Lanes that ran out of [`LINE_BUDGET`] or failed, sorted; not the ones
    /// that are off by configuration.
    pub unchecked: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chore {
    pub id: &'static str,
    pub skill: String,
    pub reason: String,
}

/// Pure: inputs in, due chores out (stable order). Every threshold above is
/// exercised by a unit test.
pub fn decide(i: &ChoreInputs) -> Vec<Chore> {
    let mut out = Vec::new();
    if let Some(names) = i.paused_memory.as_ref().filter(|n| !n.is_empty()) {
        let resume: Vec<String> = names
            .iter()
            .map(|n| format!("`kb resume --kb {n}`"))
            .collect();
        out.push(Chore {
            id: "paused-memory",
            skill: resume.join(", "),
            reason: format!(
                "memory corpus {} paused: new memories there are not found by search or recall",
                names.join(", ")
            ),
        });
    }
    if let Some(n) = i.undistilled.filter(|n| *n >= DISTILL_DUE_MIN) {
        let shown = if n >= DISTILL_PAGE {
            format!("{DISTILL_PAGE}+")
        } else {
            n.to_string()
        };
        out.push(Chore {
            id: "distill",
            skill: "/kb-distill --pending".into(),
            reason: format!("{shown} session(s) committed work but wrote no memory"),
        });
    }
    if let Some(Some(s)) = &i.slate {
        if s.found_idea >= SLATE_TIDY_FOUNDS {
            out.push(Chore {
                id: "slate-tidy",
                skill: "/kb-slate-tidy".into(),
                reason: format!(
                    "slate {}: {} undropped found/idea posts",
                    s.slug, s.found_idea
                ),
            });
        }
        if s.generation_posts >= SLATE_ROTATE_POSTS {
            out.push(Chore {
                id: "slate-rotate",
                skill: "/kb-slate-distill, then `kb slate rotate`".into(),
                reason: format!(
                    "slate {}: {} posts in the current generation",
                    s.slug, s.generation_posts
                ),
            });
        }
        if s.hand_unack > 0 {
            out.push(Chore {
                id: "slate-hand",
                skill: "`kb slate open`".into(),
                reason: format!("slate {}: {} unacknowledged hand(s)", s.slug, s.hand_unack),
            });
        }
    }
    if let Some(n) = i.triage_items.filter(|n| *n >= TRIAGE_DUE_MIN) {
        out.push(Chore {
            id: "memory-triage",
            skill: "`kb memory triage`".into(),
            reason: format!("{n} memories queued for a hygiene pass"),
        });
    }
    if let Some(n) = i.resurface_items.filter(|n| *n >= RESURFACE_DUE_MIN) {
        out.push(Chore {
            id: "resurface",
            skill: "`kb resurface`".into(),
            reason: format!("{n} artifacts waiting (open comments / unfinished reads)"),
        });
    }
    if let Some(n) = i.stale_markers.filter(|n| *n >= STALE_MARKER_DUE_MIN) {
        out.push(Chore {
            id: "stale-markers",
            skill: "`kb doctor --hooks --fix`".into(),
            reason: format!("{n} hook state files nobody has used for 30d"),
        });
    }
    if let Some(Some(days)) = i
        .weekly_note_age_days
        .filter(|d| d.is_some_and(|d| d >= WEEKLY_NOTE_DUE_DAYS))
    {
        out.push(Chore {
            id: "weekly-note",
            skill: "/kb-weekly".into(),
            reason: format!("the newest weekly review is {days} day(s) old"),
        });
    }
    if let Some(Some((cli, daemon))) = &i.cli_skew {
        out.push(Chore {
            id: "cli-skew",
            skill: "`kb doctor --hooks`".into(),
            reason: format!("this CLI ({cli}) and the daemon ({daemon}) are different builds"),
        });
    }
    out
}

/// Pure: do two build stamps name different commits? `None` when either is
/// unknown (a missing stamp is reported by `kb doctor --hooks`, not guessed
/// at here). Prefix-equal shas and a `-dirty` suffix count as the same commit.
pub fn skew_between(cli_sha: &str, daemon_sha: &str) -> Option<(String, String)> {
    use super::doctor::sha_unknown;
    if sha_unknown(cli_sha) || sha_unknown(daemon_sha) {
        return None;
    }
    let c = cli_sha.strip_suffix("-dirty").unwrap_or(cli_sha);
    let d = daemon_sha.strip_suffix("-dirty").unwrap_or(daemon_sha);
    if c.starts_with(d) || d.starts_with(c) {
        None
    } else {
        Some((cli_sha.to_string(), daemon_sha.to_string()))
    }
}

/// Pure: age in whole days of the newest note tagged [`WEEKLY_NOTE_TAG`] in
/// a `/api/notes` body; `None` when no such note carries a timestamp.
pub fn weekly_note_age_days(notes: &Value, now_unix: i64) -> Option<u64> {
    let newest = notes["notes"]
        .as_array()?
        .iter()
        .filter(|n| {
            n["tags"]
                .as_array()
                .is_some_and(|t| t.iter().any(|t| t.as_str() == Some(WEEKLY_NOTE_TAG)))
        })
        .filter_map(|n| n["updated_at"].as_i64())
        .max()?;
    Some((now_unix - newest).max(0) as u64 / 86_400)
}

/// Chores the one-line SessionStart form names. `cli-skew` (this CLI's build
/// vs the daemon's) and the hook's own daily notice (CLI older than the hook
/// contract) are DIFFERENT conditions, so the chore is dropped only when the
/// hook says it just printed its notice (`skew_shown`, from `KB_SKEW_SHOWN=1`
/// on the call); otherwise the line is the only SessionStart report of
/// CLI-vs-daemon build skew and keeps it.
pub fn line_due(due: &[Chore], skew_shown: bool) -> Vec<Chore> {
    due.iter()
        .filter(|c| !(skew_shown && c.id == "cli-skew"))
        .cloned()
        .collect()
}

/// The `--line` form: counts only, one line, nothing when nothing is due.
/// `unchecked` lanes are named, so a slow or failing daemon neither hides a chore
/// nor makes the next session start wait for the same answer again.
pub fn count_line(due: &[Chore], unchecked: &[&str]) -> Option<String> {
    if due.is_empty() && unchecked.is_empty() {
        return None;
    }
    let mut line = format!("kb chores: {} due", due.len());
    if !due.is_empty() {
        let ids: Vec<&str> = due.iter().map(|c| c.id).collect();
        line.push_str(&format!(" ({})", ids.join(", ")));
    }
    if !unchecked.is_empty() {
        line.push_str(&format!("; not checked: {}", unchecked.join(", ")));
    }
    line.push_str(" — run `kb chores`");
    Some(line)
}

/// How long a "nothing is due" answer of `--line` stands, also one with a lane
/// that ran out of time. Short, because a chore can become due at any time and
/// must still show the same day.
pub const NOTHING_DUE_SECS: i64 = 3_600;

/// Does `stamp` (unix seconds, a line end, the directory it was asked from)
/// still say that nothing is due here? The directory counts because the slate
/// chores belong to the project one stands in.
pub fn still_nothing_due(stamp: Option<&str>, cwd: &str, now_unix: i64) -> bool {
    let Some((at, dir)) = stamp.and_then(|s| s.split_once('\n')) else {
        return false;
    };
    let age = at.parse().ok().and_then(|at| now_unix.checked_sub(at));
    dir == cwd && age.is_some_and(|age| (0..NOTHING_DUE_SECS).contains(&age))
}

/// Rate limit for `--line`: emit unless the last emission was today (UTC).
pub fn should_emit(last_day: Option<&str>, today: &str) -> bool {
    last_day.map(str::trim) != Some(today)
}

fn cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("kb"))
}

/// The capture lock directory to count idle sets in. Not for `--line`: it can
/// hold 100,000 files, one `stat` each, and on a cold disk that alone outlasts
/// the session-start hook's 3 s, which then loses the whole line, at every start.
fn counted_lock_dir(line: bool) -> Option<PathBuf> {
    if line {
        return None;
    }
    super::sessions_capture::publish_lock_dir()
}

async fn get_json(client: &reqwest::Client, url: &str) -> reqwest::Result<Value> {
    let answer = client.get(url).send().await?;
    answer.error_for_status()?.json().await
}

/// The daemon refused the request, which it will do every day: an older daemon
/// without the route, a missing permission. Not a 408 or a 429: those pass.
fn refused(e: &reqwest::Error) -> bool {
    e.status()
        .is_some_and(|s| s.is_client_error() && !matches!(s.as_u16(), 408 | 429))
}

/// The deadline of one [`gather`] (none for the full form) and what became of
/// its lanes.
struct Lanes {
    deadline: Option<Instant>,
    /// The lanes that missed the deadline or failed.
    unchecked: RefCell<Vec<&'static str>>,
    /// Some lane got an answer, whatever it was, or ran out of time: the daemon
    /// is still there.
    alive: Cell<bool>,
}

impl Lanes {
    /// One lane's read (`Ok(None)` = an answer of an unexpected shape): `None`
    /// when it fails, is refused or misses the deadline.
    async fn read<T>(
        &self,
        id: &'static str,
        read: impl Future<Output = reqwest::Result<Option<T>>>,
    ) -> Option<T> {
        let answer = match self.deadline {
            Some(deadline) => tokio::time::timeout_at(deadline, read).await.ok(),
            None => Some(read.await),
        };
        if !matches!(&answer, Some(Err(e)) if e.status().is_none()) {
            self.alive.set(true);
        }
        match answer {
            Some(Ok(Some(v))) => return Some(v),
            Some(Err(e)) if refused(&e) => {}
            _ => self.unchecked.borrow_mut().push(id),
        }
        None
    }
}

/// Read every lane. The daemon reads are independent GETs and run at the same
/// time, except the triage queue: it is by far the heaviest (seconds on a large
/// memory corpus) and slows whatever the daemon answers beside it, the distill
/// queue above all, so it goes last and alone.
async fn gather(
    daemon: Option<&str>,
    bearer: Option<&str>,
    cwd: &Path,
    cache: Option<&Path>,
    line: bool,
) -> Result<ChoreInputs> {
    let lanes = Lanes {
        deadline: line.then(|| Instant::now() + LINE_BUDGET),
        unchecked: RefCell::default(),
        alive: Cell::default(),
    };
    let base = http::detect_daemon(daemon, bearer).await.ok_or_else(|| {
        anyhow!(
            "daemon not reachable{} — start it with `kb daemon`",
            daemon.map(|d| format!(" at {d}")).unwrap_or_default()
        )
    })?;
    let client = http::client_with_timeout_and_bearer(FULL_REQUEST_SECS, bearer)?;
    let slug = super::memory::current_repo_slug_in(cwd);
    let now_unix = chrono::Utc::now().timestamp();

    let undistilled = lanes.read("distill", async {
        get_json(
            &client,
            &format!("{base}/api/sessions?undistilled=1&limit={DISTILL_PAGE}"),
        )
        .await
        .map(|v| v["sessions"].as_array().map(Vec::len))
    });

    let slate = lanes.read("slate", async {
        get_json(&client, &format!("{base}/api/slates"))
            .await
            .map(|v| {
                let row = v
                    .as_array()?
                    .iter()
                    .find(|r| r["slug"].as_str() == Some(slug.as_str()))
                    .map(|r| SlateFacts {
                        slug: slug.clone(),
                        found_idea: r["counts"]["found"].as_u64().unwrap_or(0)
                            + r["counts"]["idea"].as_u64().unwrap_or(0),
                        generation_posts: r["generation_posts"].as_u64().unwrap_or(0),
                        hand_unack: r["counts"]["hand_unack"].as_u64().unwrap_or(0),
                    });
                Some(row)
            })
    });

    let resurface_items = async {
        let kb = lanes.read("resurface", async {
            match http::resolve_default_kb(None, daemon, bearer).await {
                Ok(kb) => Ok(Some(Some(kb))),
                // No single kb to ask is configuration, not a failed read.
                Err(e) => e.downcast::<reqwest::Error>().map_or(Ok(Some(None)), Err),
            }
        });
        // Off by configuration: nothing to report, and nothing unavailable.
        let Some(kb) = kb.await? else {
            return Some(0);
        };
        let url = format!(
            "{base}/api/kb/{}/resurface?limit=50",
            http::encode_path_segment(&kb)
        );
        lanes
            .read("resurface", async {
                get_json(&client, &url)
                    .await
                    .map(|v| v["items"].as_array().map(Vec::len))
            })
            .await
    };

    // `GET /api/notes` lists the whole fleet's notes: far too heavy for the
    // SessionStart hook's 3 s cap. The one-line form skips this lane (the
    // weekly-note chore is then simply not evaluated there); the full
    // `kb chores` still reads it.
    let weekly_note_age_days = async {
        if line {
            return None;
        }
        lanes
            .read("weekly-note", async {
                get_json(&client, &format!("{base}/api/notes"))
                    .await
                    .map(|v| Some(weekly_note_age_days(&v, now_unix)))
            })
            .await
    };

    let cli_skew = lanes.read("cli-skew", async {
        get_json(&client, &format!("{base}/api/identity"))
            .await
            .map(|v| {
                let (describe, sha) = super::version::stamp();
                if super::version::stamp_missing(describe, sha) {
                    return Some(None);
                }
                Some(v["build_sha"].as_str().and_then(|d| skew_between(sha, d)))
            })
    });

    let paused_memory = lanes.read("paused", async {
        get_json(&client, &format!("{base}/api/kbs?counts=false"))
            .await
            .map(|v| Some(paused_memory_names(v.as_array()?)))
    });

    let (paused_memory, undistilled, slate, resurface_items, weekly_note_age_days, cli_skew) = tokio::join!(
        paused_memory,
        undistilled,
        slate,
        resurface_items,
        weekly_note_age_days,
        cli_skew
    );
    let triage_items = lanes
        .read("memory-triage", async {
            get_json(&client, &format!("{base}/api/memory/triage"))
                .await
                .map(|v| v["items"].as_array().map(Vec::len))
        })
        .await;
    if line && !lanes.alive.get() {
        // It went away after it was detected: as silent as one that was down.
        return Err(anyhow!("the daemon stopped answering"));
    }

    let stale_markers = cache.filter(|d| d.is_dir()).map(|d| {
        super::doctor::stale_hook_state(
            d,
            counted_lock_dir(line).as_deref(),
            chrono::Utc::now().timestamp(),
        )
    });
    let mut unchecked = lanes.unchecked.take();
    unchecked.sort_unstable();
    Ok(ChoreInputs {
        undistilled,
        slate,
        triage_items,
        resurface_items,
        stale_markers,
        weekly_note_age_days,
        cli_skew,
        paused_memory,
        unchecked,
    })
}

/// Pure: the paused memory corpora among `GET /api/kbs` rows.
fn paused_memory_names(rows: &[Value]) -> Vec<String> {
    rows.iter()
        .filter(|k| k["paused"] == true && k["memory_scope"].is_string())
        .filter_map(|k| k["name"].as_str().map(str::to_string))
        .collect()
}

fn unavailable(i: &ChoreInputs) -> Vec<&'static str> {
    let mut v = Vec::new();
    if i.paused_memory.is_none() {
        v.push("paused");
    }
    if i.undistilled.is_none() {
        v.push("distill");
    }
    if i.slate.is_none() {
        v.push("slate");
    }
    if i.triage_items.is_none() {
        v.push("memory-triage");
    }
    if i.resurface_items.is_none() {
        v.push("resurface");
    }
    if i.stale_markers.is_none() {
        v.push("stale-markers");
    }
    if i.weekly_note_age_days.is_none() {
        v.push("weekly-note");
    }
    if i.cli_skew.is_none() {
        v.push("cli-skew");
    }
    v
}

fn read_stamp(path: Option<&Path>) -> Option<String> {
    std::fs::read_to_string(path?).ok()
}

fn write_stamp(path: Option<&Path>, text: &str) {
    if let Some(path) = path {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, text);
    }
}

/// What `--line` makes of the lanes it read.
#[derive(Debug, PartialEq, Eq)]
enum LineAnswer {
    Say(String),
    /// Nothing is due in what was read, but a lane ran out of time or failed.
    /// Said, and asked again after [`NOTHING_DUE_SECS`]: it must not hide that
    /// lane's chore for the rest of the day.
    SayUnchecked(String),
    /// Every queue was read and none is due.
    NothingDue,
    /// Nothing to say, but not known to be nothing: a queue the daemon refuses
    /// to give, or a build skew the hook just reported itself.
    Unknown,
}

/// Pure. A lane that ran out of time or failed is always named, so such an
/// answer is never taken for "nothing is due".
fn line_answer(inputs: &ChoreInputs, skew_shown: bool) -> LineAnswer {
    let due = decide(inputs);
    let shown = line_due(&due, skew_shown);
    if let Some(text) = count_line(&shown, &inputs.unchecked) {
        return if shown.is_empty() {
            LineAnswer::SayUnchecked(text)
        } else {
            LineAnswer::Say(text)
        };
    }
    let queues_read =
        inputs.undistilled.is_some() && inputs.triage_items.is_some() && inputs.slate.is_some();
    if due.is_empty() && queues_read {
        LineAnswer::NothingDue
    } else {
        LineAnswer::Unknown
    }
}

/// The `--line` answer, `None` for silence. It runs in every session start,
/// so the stamps come first: only when neither holds is the daemon asked.
async fn line_text(
    daemon: Option<&str>,
    bearer: Option<&str>,
    cwd: &Path,
    cache: Option<&Path>,
    now: chrono::DateTime<chrono::Utc>,
    skew_shown: bool,
) -> Option<String> {
    let day_stamp = cache.map(|d| d.join("chores-line-day"));
    let quiet_stamp = cache.map(|d| d.join("chores-line-quiet"));
    let today = now.format("%Y-%m-%d").to_string();
    if !should_emit(read_stamp(day_stamp.as_deref()).as_deref(), &today) {
        return None;
    }
    let here = cwd.to_string_lossy();
    let quiet = read_stamp(quiet_stamp.as_deref());
    if still_nothing_due(quiet.as_deref(), &here, now.timestamp()) {
        return None;
    }
    // An unreachable daemon must stay silent, not print an error into the
    // session.
    let inputs = gather(daemon, bearer, cwd, cache, true).await.ok()?;
    let keep_quiet = || {
        let stamp = format!("{}\n{here}", now.timestamp());
        write_stamp(quiet_stamp.as_deref(), &stamp);
    };
    match line_answer(&inputs, skew_shown) {
        LineAnswer::Say(text) => {
            write_stamp(day_stamp.as_deref(), &today);
            Some(text)
        }
        LineAnswer::SayUnchecked(text) => {
            keep_quiet();
            Some(text)
        }
        LineAnswer::NothingDue => {
            keep_quiet();
            None
        }
        LineAnswer::Unknown => None,
    }
}

pub async fn run(
    json_out: bool,
    line: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let cache = cache_dir();
    if line {
        let skew_shown = std::env::var("KB_SKEW_SHOWN").as_deref() == Ok("1");
        let now = chrono::Utc::now();
        let text = line_text(daemon, bearer, &cwd, cache.as_deref(), now, skew_shown).await;
        if let Some(text) = text {
            println!("{text}");
        }
        return Ok(());
    }
    let inputs = gather(daemon, bearer, &cwd, cache.as_deref(), false).await?;
    let due = decide(&inputs);
    if json_out {
        let rows: Vec<Value> = due
            .iter()
            .map(|c| json!({"id": c.id, "skill": c.skill, "reason": c.reason}))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "due": rows,
                "unavailable": unavailable(&inputs),
            }))?
        );
        return Ok(());
    }
    if due.is_empty() {
        println!("nothing due");
    }
    for c in &due {
        println!("{} → {} ({})", c.id, c.skill, c.reason);
    }
    let un = unavailable(&inputs);
    if !un.is_empty() {
        println!("unavailable: {}", un.join(", "));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slate(found_idea: u64, generation_posts: u64, hand_unack: u64) -> ChoreInputs {
        ChoreInputs {
            slate: Some(Some(SlateFacts {
                slug: "kb".into(),
                found_idea,
                generation_posts,
                hand_unack,
            })),
            ..ChoreInputs::default()
        }
    }

    #[test]
    fn nothing_known_or_nothing_over_threshold_is_nothing_due() {
        assert!(decide(&ChoreInputs::default()).is_empty());
        let i = ChoreInputs {
            undistilled: Some(0),
            triage_items: Some(TRIAGE_DUE_MIN - 1),
            resurface_items: Some(RESURFACE_DUE_MIN - 1),
            stale_markers: Some(STALE_MARKER_DUE_MIN - 1),
            slate: Some(None),
            weekly_note_age_days: Some(Some(WEEKLY_NOTE_DUE_DAYS - 1)),
            cli_skew: Some(None),
            paused_memory: Some(Vec::new()),
            unchecked: Vec::new(),
        };
        assert!(decide(&i).is_empty());
    }

    #[test]
    fn each_threshold_flips_exactly_its_own_chore() {
        let ids = |i: &ChoreInputs| decide(i).iter().map(|c| c.id).collect::<Vec<_>>();
        assert_eq!(
            ids(&ChoreInputs {
                undistilled: Some(7),
                ..ChoreInputs::default()
            }),
            vec!["distill"]
        );
        assert_eq!(ids(&slate(SLATE_TIDY_FOUNDS, 1, 0)), vec!["slate-tidy"]);
        assert!(ids(&slate(SLATE_TIDY_FOUNDS - 1, 1, 0)).is_empty());
        assert_eq!(ids(&slate(0, SLATE_ROTATE_POSTS, 0)), vec!["slate-rotate"]);
        assert_eq!(ids(&slate(0, 1, 2)), vec!["slate-hand"]);
        assert_eq!(
            ids(&ChoreInputs {
                triage_items: Some(TRIAGE_DUE_MIN),
                resurface_items: Some(RESURFACE_DUE_MIN),
                stale_markers: Some(STALE_MARKER_DUE_MIN),
                ..ChoreInputs::default()
            }),
            vec!["memory-triage", "resurface", "stale-markers"]
        );
    }

    #[test]
    fn weekly_note_is_due_only_once_an_existing_note_ages_out() {
        let ids = |i: &ChoreInputs| decide(i).iter().map(|c| c.id).collect::<Vec<_>>();
        let age = |a| ChoreInputs {
            weekly_note_age_days: Some(a),
            ..ChoreInputs::default()
        };
        assert_eq!(ids(&age(Some(WEEKLY_NOTE_DUE_DAYS))), vec!["weekly-note"]);
        assert!(ids(&age(Some(WEEKLY_NOTE_DUE_DAYS - 1))).is_empty());
        assert!(
            ids(&age(None)).is_empty(),
            "no note ever written is not a nag"
        );
    }

    #[test]
    fn weekly_note_age_reads_the_newest_tagged_note() {
        let now = 100 * 86_400;
        let body = json!({"notes": [
            {"tags": ["weekly-review"], "updated_at": now - 12 * 86_400},
            {"tags": ["weekly-review", "kb"], "updated_at": now - 3 * 86_400},
            {"tags": ["other"], "updated_at": now},
            {"tags": ["weekly-review"]},
        ]});
        assert_eq!(weekly_note_age_days(&body, now), Some(3));
        assert_eq!(
            weekly_note_age_days(&json!({"notes": [{"tags": ["x"], "updated_at": now}]}), now),
            None
        );
        assert_eq!(weekly_note_age_days(&json!({}), now), None);
    }

    #[test]
    fn cli_skew_needs_two_known_stamps_naming_different_commits() {
        assert_eq!(skew_between("abc1234", "abc1234ffff"), None);
        assert_eq!(skew_between("abc1234-dirty", "abc1234"), None);
        assert_eq!(skew_between("unknown", "abc1234"), None);
        assert_eq!(skew_between("abc1234", ""), None);
        assert_eq!(
            skew_between("abc1234", "def5678"),
            Some(("abc1234".into(), "def5678".into()))
        );
        let d = decide(&ChoreInputs {
            cli_skew: Some(skew_between("abc1234", "def5678")),
            ..ChoreInputs::default()
        });
        assert_eq!(d[0].id, "cli-skew");
        assert!(d[0].reason.contains("abc1234") && d[0].reason.contains("def5678"));
    }

    #[test]
    fn the_line_keeps_the_build_skew_unless_the_hook_just_printed_its_notice() {
        let due = decide(&ChoreInputs {
            undistilled: Some(2),
            cli_skew: Some(skew_between("abc1234", "def5678")),
            ..ChoreInputs::default()
        });
        assert_eq!(due.len(), 2);
        // Hook printed nothing about skew: this line is the only report.
        let line = count_line(&line_due(&due, false), &[]).unwrap();
        assert!(line.contains("cli-skew"), "{line}");
        // Hook already printed its own notice: do not say it twice.
        let line = count_line(&line_due(&due, true), &[]).unwrap();
        assert!(!line.contains("cli-skew"), "{line}");
        assert!(line.contains("1 due (distill)"), "{line}");
        let only = decide(&ChoreInputs {
            cli_skew: Some(skew_between("abc1234", "def5678")),
            ..ChoreInputs::default()
        });
        assert!(count_line(&line_due(&only, false), &[]).is_some());
        assert_eq!(count_line(&line_due(&only, true), &[]), None);
    }

    #[test]
    fn a_full_distill_page_prints_as_a_floor() {
        let d = decide(&ChoreInputs {
            undistilled: Some(DISTILL_PAGE),
            ..ChoreInputs::default()
        });
        assert!(d[0].reason.starts_with("50+ session(s)"), "{:?}", d[0]);
    }

    #[test]
    fn the_count_line_is_one_line_counts_only_and_empty_when_nothing_is_due() {
        assert_eq!(count_line(&[], &[]), None);
        let due = decide(&ChoreInputs {
            undistilled: Some(3),
            triage_items: Some(9),
            ..ChoreInputs::default()
        });
        let line = count_line(&due, &[]).unwrap();
        assert!(!line.contains('\n'));
        assert_eq!(
            line,
            "kb chores: 2 due (distill, memory-triage) — run `kb chores`"
        );
        assert!(
            !line.contains("session(s)"),
            "no episodic detail in the line"
        );
        assert_eq!(
            count_line(&due[..1], &["memory-triage"]).unwrap(),
            "kb chores: 1 due (distill); not checked: memory-triage — run `kb chores`"
        );
        assert_eq!(
            count_line(&[], &["memory-triage"]).unwrap(),
            "kb chores: 0 due; not checked: memory-triage — run `kb chores`"
        );
    }

    #[test]
    fn the_line_is_rate_limited_to_once_per_utc_day() {
        assert!(should_emit(None, "2026-10-03"));
        assert!(should_emit(Some("2026-10-02"), "2026-10-03"));
        assert!(!should_emit(Some("2026-10-03"), "2026-10-03"));
        assert!(!should_emit(Some("2026-10-03\n"), "2026-10-03"));
    }

    #[test]
    fn a_nothing_due_answer_stands_for_an_hour_in_one_directory() {
        let now = 1_700_000_000;
        let stamp = format!("{now}\n/p/a");
        assert!(still_nothing_due(Some(&stamp), "/p/a", now));
        assert!(still_nothing_due(Some(&stamp), "/p/a", now + 3_599));
        assert!(!still_nothing_due(Some(&stamp), "/p/a", now + 3_600));
        assert!(!still_nothing_due(Some(&stamp), "/p/b", now));
        // A clock that went back must not make the answer last longer.
        assert!(!still_nothing_due(Some(&stamp), "/p/a", now - 1));
        for bad in ["", "1700000000", "x\n/p/a", "-9223372036854775808\n/p/a"] {
            assert!(!still_nothing_due(Some(bad), "/p/a", now), "{bad:?}");
        }
        assert!(!still_nothing_due(None, "/p/a", now));
    }

    #[test]
    fn only_a_known_nothing_is_remembered_as_nothing_due() {
        let nothing = || ChoreInputs {
            undistilled: Some(0),
            triage_items: Some(0),
            slate: Some(None),
            ..ChoreInputs::default()
        };
        assert_eq!(line_answer(&nothing(), false), LineAnswer::NothingDue);
        // A queue that could not be read.
        for unread in [
            ChoreInputs {
                undistilled: None,
                ..nothing()
            },
            ChoreInputs {
                triage_items: None,
                ..nothing()
            },
            ChoreInputs {
                slate: None,
                ..nothing()
            },
        ] {
            assert_eq!(line_answer(&unread, false), LineAnswer::Unknown);
        }
        // A skew the hook reported itself is still there.
        let skewed = ChoreInputs {
            cli_skew: Some(skew_between("abc1234", "def5678")),
            ..nothing()
        };
        assert_eq!(line_answer(&skewed, true), LineAnswer::Unknown);
        assert!(matches!(line_answer(&skewed, false), LineAnswer::Say(_)));
        // A lane that was not checked is said, even when it is none of the queues.
        let unchecked = ChoreInputs {
            unchecked: vec!["resurface"],
            ..nothing()
        };
        assert_eq!(
            line_answer(&unchecked, false),
            LineAnswer::SayUnchecked(
                "kb chores: 0 due; not checked: resurface — run `kb chores`".into()
            )
        );
        // With a chore due the line has done its work for the day.
        let due_and_unchecked = ChoreInputs {
            undistilled: Some(9),
            unchecked: vec!["resurface"],
            ..nothing()
        };
        assert!(matches!(
            line_answer(&due_and_unchecked, false),
            LineAnswer::Say(_)
        ));
    }

    #[test]
    fn the_line_does_not_scan_the_capture_locks() {
        assert_eq!(counted_lock_dir(true), None);
    }
}
