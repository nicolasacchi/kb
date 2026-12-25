//! The `usage_limits` op: how much of each plan signed in on this host is
//! used, and when it resets.
//!
//! **What runs.** omp already knows every signed-in account of every
//! provider, so the runner asks it: `omp usage --json --redact`, a fixed
//! argv with no shell and nothing taken from the caller. The program is
//! `--omp-bin`, else the one a launch would find. It starts in `/` (so no
//! project configuration is read) with the environment a launched pane gets
//! ([`exec::pane_env`]), no stdin and no stderr.
//!
//! **Limits.** Only when somebody asks, and at most once in
//! [`MIN_INTERVAL`], failures included: askers in between get the reading
//! that is held, and askers during a run wait for that run. One run may take
//! [`RUN_TIMEOUT`] and print [`OUTPUT_MAX_BYTES`]; past either its whole
//! process group is killed. `--usage-limits false` switches the op off.
//!
//! **What leaves this module.** omp's report also names accounts,
//! organisations and the text of provider errors. [`parse_omp_usage`] copies
//! the few fields of [`UsageWindowRow`] and drops the rest here, so none of
//! it crosses the runner socket, and nothing of it is logged. An account is
//! named only when its provider has several, by omp's own mask.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::doctor;
use crate::runner::config::RunnerConfig;
use crate::runner::exec;
use crate::runner::kill::now_unix;
use crate::wire::{
    UsageLimitsData, UsageLimitsState, UsagePlanRow, UsageWindowRow, UsageWindowStatus,
};

/// The whole command line after the program.
const OMP_ARGS: [&str; 3] = ["usage", "--json", "--redact"];

/// Least time between two runs.
pub const MIN_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// Longest one run may take.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(20);

/// Most output one run may print.
pub const OUTPUT_MAX_BYTES: usize = 256 * 1024;

/// Most plans, and most windows of one plan, that are passed on.
const MAX_PLANS: usize = 32;
const MAX_WINDOWS: usize = 16;

/// Longest label passed on, in characters.
const LABEL_MAX_CHARS: usize = 40;

/// The last reading, and the lock that makes everybody share one run.
#[derive(Debug, Default)]
pub struct UsageLimits(Mutex<Option<(Instant, UsageLimitsData)>>);

impl UsageLimits {
    /// Answer the op: the held reading while it is fresh, else a new one.
    pub async fn answer(&self, cfg: &RunnerConfig) -> UsageLimitsData {
        if !cfg.usage_limits {
            return nothing(UsageLimitsState::Off);
        }
        // Looked up at every request: an omp that was just installed counts
        // at once, and a lookup costs a few `stat` calls.
        let bin = match &cfg.omp_bin {
            Some(p) => Some(p.clone()).filter(|p| doctor::is_executable(p)),
            None => doctor::harness_bin_path("omp"),
        };
        let Some(bin) = bin else {
            return nothing(UsageLimitsState::NotInstalled);
        };
        self.shared(|| read(bin, exec::pane_env(), RUN_TIMEOUT))
            .await
    }

    /// `run`, unless the held reading is younger than [`MIN_INTERVAL`]. The
    /// lock is held across the run, so askers meanwhile wait for its answer
    /// instead of starting their own.
    async fn shared<F, Fut>(&self, run: F) -> UsageLimitsData
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = UsageLimitsData>,
    {
        let mut held = self.0.lock().await;
        if let Some((at, data)) = held.as_ref() {
            if at.elapsed() < MIN_INTERVAL {
                return data.clone();
            }
        }
        let mut data = run().await;
        // A run that failed says nothing about the plans: the last figures
        // stay, with the time they were read.
        if data.state != UsageLimitsState::Ok {
            if let Some((_, last)) = held.as_ref() {
                data.providers = last.providers.clone();
            }
        }
        *held = Some((Instant::now(), data.clone()));
        data
    }
}

/// An answer for a request that ran nothing.
fn nothing(state: UsageLimitsState) -> UsageLimitsData {
    UsageLimitsData {
        state,
        checked_unix: None,
        providers: Vec::new(),
    }
}

/// Run omp once and read its answer.
async fn read(bin: PathBuf, env: Vec<(OsString, OsString)>, limit: Duration) -> UsageLimitsData {
    let (state, providers) = match capture(&bin, env, limit).await {
        Ok(out) => match parse_omp_usage(&out) {
            Some(plans) => (UsageLimitsState::Ok, plans),
            None => (UsageLimitsState::Unreadable, Vec::new()),
        },
        Err(state) => (state, Vec::new()),
    };
    tracing::debug!(?state, plans = providers.len(), "plan limits read");
    UsageLimitsData {
        state,
        checked_unix: i64::try_from(now_unix()).ok(),
        providers,
    }
}

/// Kills a process group when dropped, unless its leader was collected
/// (from then on the number may belong to somebody else).
struct Group(Option<libc::pid_t>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pgid) = self.0 {
            // SAFETY: plain `kill(2)`; the leader is not collected yet, so
            // its pid still names this group.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
}

/// The stdout of one run, or why there is none. Dropping the future ends
/// the run too.
async fn capture(
    bin: &Path,
    env: Vec<(OsString, OsString)>,
    limit: Duration,
) -> Result<Vec<u8>, UsageLimitsState> {
    let mut child = Command::new(bin)
        .args(OMP_ARGS)
        .env_clear()
        .envs(env)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| UsageLimitsState::Failed)?;
    // Declared after `child`, so dropped before it.
    let mut group = Group(child.id().and_then(|p| libc::pid_t::try_from(p).ok()));
    let stdout = child.stdout.take().ok_or(UsageLimitsState::Failed)?;
    let run = async {
        let mut out = Vec::new();
        // One byte more than allowed tells "exactly full" from "too much".
        stdout
            .take(OUTPUT_MAX_BYTES as u64 + 1)
            .read_to_end(&mut out)
            .await
            .map_err(|_| UsageLimitsState::Failed)?;
        if out.len() > OUTPUT_MAX_BYTES {
            return Err(UsageLimitsState::Unreadable);
        }
        let status = child.wait().await.map_err(|_| UsageLimitsState::Failed)?;
        Ok((out, status))
    };
    let (out, status) = tokio::time::timeout(limit, run)
        .await
        .map_err(|_| UsageLimitsState::TimedOut)??;
    group.0 = None;
    if status.success() {
        Ok(out)
    } else {
        Err(UsageLimitsState::Failed)
    }
}

/// Read omp's report. `None` when it is not one; a plan or a window that
/// lacks what is needed is left out, a provider nobody here knows is kept.
pub fn parse_omp_usage(raw: &[u8]) -> Option<Vec<UsagePlanRow>> {
    let doc: Value = serde_json::from_slice(raw).ok()?;
    let mut plans = Vec::new();
    for report in doc.get("reports")?.as_array()? {
        let Some(provider) = report.get("provider").and_then(token) else {
            continue;
        };
        let limits: Vec<UsageWindowRow> = report
            .get("limits")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|l| window_row(&provider, l))
            .take(MAX_WINDOWS)
            .collect();
        if limits.is_empty() {
            continue;
        }
        plans.push(UsagePlanRow {
            provider,
            account: account_mask(report),
            fetched_unix: report.get("fetchedAt").and_then(unix_secs),
            limits,
        });
        if plans.len() == MAX_PLANS {
            break;
        }
    }
    name_accounts(&mut plans);
    Some(plans)
}

/// One entry of a report's `limits`.
fn window_row(provider: &str, limit: &Value) -> Option<UsageWindowRow> {
    let scope = |key: &str| limit.get("scope").and_then(|s| s.get(key));
    let span = |key: &str| limit.get("window").and_then(|w| w.get(key));
    let base = scope("windowId")
        .and_then(token)
        .or_else(|| span("id").and_then(token))
        .unwrap_or_else(|| "plan".to_string());
    let tier = scope("tier").and_then(token);
    let used = limit.get("amount").and_then(used_fraction);
    // omp's word wins over the figure: a provider can let requests through
    // at 100% (credits pay for them), or refuse them before.
    let status = match (limit.get("status").and_then(Value::as_str), used) {
        (Some("exhausted"), _) => UsageWindowStatus::Exhausted,
        (Some("ok" | "warning"), _) => UsageWindowStatus::Ok,
        (_, Some(f)) if f >= 1.0 => UsageWindowStatus::Exhausted,
        (_, Some(_)) => UsageWindowStatus::Ok,
        (_, None) => return None,
    };
    let label = limit
        .get("label")
        .and_then(label_text)
        .or_else(|| span("label").and_then(label_text))
        .unwrap_or_else(|| base.clone());
    Some(UsageWindowRow {
        // Codex marks the separate allowance of one model as shared too.
        shared: scope("shared") == Some(&Value::Bool(true))
            && (tier.is_none() || provider != "openai-codex"),
        window: match tier {
            Some(t) => format!("{base}:{t}"),
            None => base,
        },
        label,
        used_pct: used
            .map(whole_percent)
            .or((status == UsageWindowStatus::Exhausted).then_some(100)),
        resets_unix: span("resetsAt").and_then(unix_secs),
        status,
    })
}

/// The used part of an amount (1.0 = all of it), from whichever fields the
/// provider filled, in the order omp itself prefers them.
fn used_fraction(amount: &Value) -> Option<f64> {
    let num = |key: &str| {
        amount
            .get(key)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n >= 0.0)
    };
    if let Some(f) = num("usedFraction") {
        return Some(f);
    }
    if let (Some(used), Some(limit)) = (num("used"), num("limit")) {
        if limit > 0.0 {
            return Some(used / limit);
        }
    }
    if amount.get("unit").and_then(Value::as_str) == Some("percent") {
        if let Some(used) = num("used") {
            return Some(used / 100.0);
        }
    }
    num("remainingFraction").map(|left| (1.0 - left).max(0.0))
}

/// A fraction as whole percent. 100 is kept for "all of it": 99.6% is 99.
fn whole_percent(fraction: f64) -> u8 {
    if fraction >= 1.0 {
        100
    } else {
        (fraction * 100.0).round().clamp(0.0, 99.0) as u8
    }
}

/// omp's millisecond instants as unix seconds, when plausible.
fn unix_secs(ms: &Value) -> Option<i64> {
    let secs = ms.as_f64()? / 1000.0;
    (1e9..1e10).contains(&secs).then_some(secs as i64)
}

/// A short machine word: a provider, window or tier id.
fn token(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    let ok = !s.is_empty()
        && s.len() <= LABEL_MAX_CHARS
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    ok.then(|| s.to_string())
}

/// omp's words for a window, on one short line. Words with an `@` could be
/// an address and are dropped whole.
fn label_text(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    if s.contains('@') {
        return None;
    }
    let line: String = s
        .chars()
        .filter(|c| !c.is_control())
        .take(LABEL_MAX_CHARS)
        .collect();
    let line = line.trim();
    (!line.is_empty()).then(|| line.to_string())
}

/// omp's mask of a report's account (`ab*`, `ab*7*`). A value that is not a
/// mask is never passed on: an omp that stopped masking must not turn this
/// into a list of addresses.
fn account_mask(report: &Value) -> Option<String> {
    let meta = report.get("metadata")?;
    ["email", "accountId"].iter().find_map(|key| {
        let s = meta.get(*key)?.as_str()?;
        let ok = s.ends_with('*')
            && s.len() <= 12
            && s.bytes().all(|b| b.is_ascii_graphic() && b != b'@');
        ok.then(|| s.to_string())
    })
}

/// Keep an account's name only where one is needed: its provider has
/// several plans. One without a mask of its own is numbered.
fn name_accounts(plans: &mut [UsagePlanRow]) {
    let mut by_provider: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, plan) in plans.iter().enumerate() {
        by_provider
            .entry(plan.provider.clone())
            .or_default()
            .push(i);
    }
    for same in by_provider.values() {
        let mut taken: BTreeSet<String> = BTreeSet::new();
        for (n, &i) in same.iter().enumerate() {
            let mask = plans[i].account.take();
            if same.len() == 1 {
                continue;
            }
            let name = mask
                .filter(|m| !taken.contains(m))
                .unwrap_or_else(|| format!("account {}", n + 1));
            taken.insert(name.clone());
            plans[i].account = Some(name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn window(id: &str, used: f64, status: &str) -> Value {
        json!({
            "id": format!("synthetic:{id}"),
            "label": format!("Window {id}"),
            "scope": {"windowId": id, "shared": true},
            "window": {"id": id, "label": id, "resetsAt": 1_800_000_000_500u64},
            "amount": {"usedFraction": used, "unit": "percent"},
            "status": status,
        })
    }

    fn plans_of(reports: Value) -> Vec<UsagePlanRow> {
        let doc = json!({"generatedAt": 1, "reports": reports}).to_string();
        parse_omp_usage(doc.as_bytes()).expect("a report")
    }

    #[test]
    fn a_report_becomes_plans_with_their_windows() {
        let plans = plans_of(json!([
            {"provider": "anthropic", "fetchedAt": 1_799_999_000_250u64, "limits": [
                window("5h", 0.424, "ok"),
                window("7d", 1.0, "exhausted"),
            ]},
            {"provider": "a-new-one", "fetchedAt": 1_799_999_000_250u64, "limits": [window("30d", 0.0, "ok")]},
            {"provider": "no-limits", "limits": []},
        ]));
        let names: Vec<&str> = plans.iter().map(|p| p.provider.as_str()).collect();
        assert_eq!(
            names,
            ["anthropic", "a-new-one"],
            "an unknown provider stays"
        );
        assert_eq!(plans[0].fetched_unix, Some(1_799_999_000));
        assert_eq!(
            plans[0].limits[0],
            UsageWindowRow {
                window: "5h".to_string(),
                label: "Window 5h".to_string(),
                shared: true,
                used_pct: Some(42),
                resets_unix: Some(1_800_000_000),
                status: UsageWindowStatus::Ok,
            }
        );
        assert_eq!(plans[0].limits[1].status, UsageWindowStatus::Exhausted);
        assert_eq!(plans[0].limits[1].used_pct, Some(100));
    }

    #[test]
    fn missing_parts_are_left_out_and_never_guessed() {
        let plans = plans_of(json!([
            {"limits": [window("5h", 0.5, "ok")]},
            {"provider": "p", "limits": [
                {"label": "nothing known"},
                {"amount": {"used": 30, "limit": 40}},
                {"scope": {"windowId": "7d", "tier": "big"}, "amount": {"remainingFraction": 0.25}},
                {"scope": {"windowId": "x"}, "status": "exhausted"},
            ]},
        ]));
        assert_eq!(plans.len(), 1);
        let got: Vec<_> = plans[0]
            .limits
            .iter()
            .map(|w| {
                (
                    w.window.as_str(),
                    w.label.as_str(),
                    w.shared,
                    w.used_pct,
                    w.resets_unix,
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("plan", "plan", false, Some(75), None),
                ("7d:big", "7d", false, Some(75), None),
                ("x", "x", false, Some(100), None),
            ]
        );
    }

    #[test]
    fn omps_word_decides_whether_a_full_window_is_used_up() {
        let plans = plans_of(json!([{"provider": "p", "limits": [
            window("a", 1.0, "warning"),
            window("b", 0.97, "exhausted"),
            window("c", 1.2, "unknown"),
            window("d", 0.996, "unknown"),
        ]}]));
        let got: Vec<_> = plans[0]
            .limits
            .iter()
            .map(|w| (w.used_pct, w.status))
            .collect();
        assert_eq!(
            got,
            [
                (Some(100), UsageWindowStatus::Ok),
                (Some(97), UsageWindowStatus::Exhausted),
                (Some(100), UsageWindowStatus::Exhausted),
                (Some(99), UsageWindowStatus::Ok),
            ]
        );
    }

    #[test]
    fn the_allowance_of_one_codex_model_is_not_the_whole_plan() {
        let mut one = window("7d", 0.9, "ok");
        one["scope"]["tier"] = json!("spark");
        let all = json!([window("7d", 0.1, "ok"), one]);
        let plans = plans_of(json!([{"provider": "openai-codex", "limits": all}]));
        let got: Vec<_> = plans[0]
            .limits
            .iter()
            .map(|w| (w.window.as_str(), w.shared))
            .collect();
        assert_eq!(got, [("7d", true), ("7d:spark", false)]);
    }

    #[test]
    fn no_account_data_leaves_the_parser() {
        let report = |email: &str| {
            json!({
                "provider": "anthropic",
                "notes": ["secret-note"],
                "limits": [window("7d", 0.5, "ok")],
                "metadata": {"email": email, "accountId": "secret-id", "orgName": "secret-org"},
            })
        };
        // One account needs no name at all.
        let one = plans_of(json!([report("ab*")]));
        assert_eq!(one[0].account, None);
        // Several are told apart by the mask; what is not a mask, or is not
        // one of a kind, becomes a number.
        let doc = json!({
            "reports": [report("ab*"), report("ab*"), report("person@example.invalid"), report("cd*7*")],
            "disabledCredentials": [{"cause": "secret-cause"}],
        })
        .to_string();
        let many = parse_omp_usage(doc.as_bytes()).unwrap();
        let names: Vec<_> = many.iter().map(|p| p.account.as_deref().unwrap()).collect();
        assert_eq!(names, ["ab*", "account 2", "account 3", "cd*7*"]);
        let wire = serde_json::to_string(&many).unwrap();
        assert!(!wire.contains("secret") && !wire.contains('@'), "{wire}");
    }

    #[test]
    fn no_accounts_is_an_empty_answer_and_other_text_is_none() {
        assert!(plans_of(json!([])).is_empty());
        for bad in ["", "not json", "[]", "{}", r#"{"reports": {}}"#] {
            assert_eq!(parse_omp_usage(bad.as_bytes()), None, "{bad:?}");
        }
    }

    fn reading(state: UsageLimitsState, pct: Option<f64>) -> UsageLimitsData {
        UsageLimitsData {
            state,
            checked_unix: Some(1),
            providers: pct.map_or_else(Vec::new, |p| {
                plans_of(json!([{"provider": "p", "limits": [window("7d", p, "ok")]}]))
            }),
        }
    }

    /// The clock is tokio's paused one: nothing here waits.
    #[tokio::test(start_paused = true)]
    async fn many_askers_share_one_run_and_the_next_waits_five_minutes() {
        let held = UsageLimits::default();
        let count = AtomicUsize::new(0);
        let runs = &count;
        let run = || async move {
            runs.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(3)).await;
            reading(UsageLimitsState::Ok, Some(0.5))
        };
        let (a, b, c) = tokio::join!(held.shared(run), held.shared(run), held.shared(run));
        assert_eq!(count.load(Ordering::SeqCst), 1, "one run for all three");
        assert!(a == b && b == c);
        tokio::time::advance(MIN_INTERVAL - Duration::from_secs(1)).await;
        held.shared(run).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        tokio::time::advance(Duration::from_secs(1)).await;
        held.shared(run).await;
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_run_keeps_the_last_figures_and_is_not_repeated_at_once() {
        let held = UsageLimits::default();
        let good = held
            .shared(|| async { reading(UsageLimitsState::Ok, Some(0.5)) })
            .await;
        tokio::time::advance(MIN_INTERVAL).await;
        let failed = held
            .shared(|| async { reading(UsageLimitsState::TimedOut, None) })
            .await;
        assert_eq!(failed.state, UsageLimitsState::TimedOut);
        assert_eq!(failed.providers, good.providers);
        let again = held
            .shared(|| async { reading(UsageLimitsState::Ok, None) })
            .await;
        assert_eq!(again, failed, "a failure counts as a run");
    }

    /// A stand-in for omp in `dir`.
    fn omp(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("omp");
        crate::write_script::write_script(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    async fn run(body: &str, limit: Duration) -> UsageLimitsData {
        let dir = tempfile::tempdir().unwrap();
        read(omp(dir.path(), body), exec::pane_env(), limit).await
    }

    #[tokio::test]
    async fn omp_is_run_with_the_fixed_arguments_and_its_answer_read() {
        let got = run(
            r#"[ "$#:$*" = "3:usage --json --redact" ] || exit 9
echo '{"reports":[{"provider":"p","limits":[{"status":"exhausted"}]}]}'"#,
            RUN_TIMEOUT,
        )
        .await;
        assert_eq!(got.state, UsageLimitsState::Ok);
        assert_eq!(got.providers.len(), 1);
        assert!(got.checked_unix.is_some());
    }

    #[tokio::test]
    async fn an_error_exit_and_an_unknown_answer_are_named_apart() {
        let failed = run("echo '{\"reports\":[]}'; exit 1", RUN_TIMEOUT).await;
        assert_eq!(failed.state, UsageLimitsState::Failed);
        let unknown = run("echo 'usage: omp [prompt]'", RUN_TIMEOUT).await;
        assert_eq!(unknown.state, UsageLimitsState::Unreadable);
    }

    #[tokio::test]
    async fn a_run_that_hangs_or_floods_is_ended() {
        // Both programs would go on for far longer than a test may.
        let hung = run("sleep 600", Duration::from_millis(100)).await;
        assert_eq!(hung.state, UsageLimitsState::TimedOut);
        let flood = run("while :; do echo xxxxxxxxxxxxxxxx; done", RUN_TIMEOUT).await;
        assert_eq!(flood.state, UsageLimitsState::Unreadable);
        assert!(flood.providers.is_empty());
    }

    #[tokio::test]
    async fn switched_off_or_without_omp_nothing_is_run() {
        let dir = tempfile::tempdir().unwrap();
        let ran = dir.path().join("ran");
        let bin = omp(dir.path(), &format!("touch '{}'", ran.display()));
        let mut cfg = RunnerConfig::test_config(
            dir.path().join("run"),
            "/bin/true".to_string(),
            PathBuf::from("/dev/null"),
        );
        cfg.omp_bin = Some(bin);
        cfg.usage_limits = false;
        let limits = UsageLimits::default();
        assert_eq!(limits.answer(&cfg).await.state, UsageLimitsState::Off);
        cfg.usage_limits = true;
        cfg.omp_bin = Some(dir.path().join("absent"));
        assert_eq!(
            limits.answer(&cfg).await.state,
            UsageLimitsState::NotInstalled
        );
        assert!(!ran.exists());
    }
}
