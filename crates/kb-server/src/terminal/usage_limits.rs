//! `GET /api/usage-limits`: how much of each plan signed in on the host is
//! used, and when it resets.
//!
//! Two sources, put together per plan window by [`compose`]:
//!
//! - **omp**, through the runner's `usage_limits` op: every provider the host
//!   has an account of. The runner runs omp at most once in five minutes and
//!   passes on figures only (no address, organisation or error text).
//! - **Claude Code's own status line**, which names two windows of the plan it
//!   runs on with every answer. The status tee sends them on the `status` beat
//!   (`status.rate_limits`), and [`ClaudeWindows`] keeps the last of each.
//!
//! The newer reading of a window wins. A window whose reset time has passed is
//! left out: nobody has said yet how much of the new one is used.
//!
//! The route is terminal tier: [`gate_read`] is the first statement, so token
//! callers are refused and loopback does not bypass; there is no CLI verb. The
//! answer is `no-store`, nothing is written to disk, evented or logged, and
//! nothing reads these figures to choose an agent: they are shown, never
//! scored. A host without omp, a runner that is older or away, and the off
//! switch are a 200 with a closed `reason`, never an error.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Response};
use axum::response::IntoResponse;
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::middleware::Identity;
use crate::routes::terms::no_store;
use crate::state::KbHandles;
use crate::terminal::gate::gate_read;
use crate::terminal::pause::{self, RunnerFail};
use crate::terminal::wire::RunnerRequest;

/// omp's id for the plan Claude Code runs on.
const CLAUDE_PROVIDER: &str = "anthropic";
/// The name of Claude Code's own plan when omp reports several of them:
/// nothing says which of those it is.
const CLAUDE_CODE_ACCOUNT: &str = "Claude Code";

/// Reset times this close (seconds) name the same window.
const SAME_WINDOW_SECS: i64 = 120;
/// How long the highest figure of a window stands against lower ones.
const HIGHEST_STANDS_SECS: i64 = 6 * 3600;

// The answer of `GET /api/usage-limits`. `checked_at` is when omp was last
// asked (null: never). `reason` says why its figures are missing or old; the
// plans that are known all the same are in `plans`. (Plain comments: ts-rs
// would copy doc comments into the generated TS file.)
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UsageLimitsReply {
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub checked_at: Option<i64>,
    #[cfg_attr(
        feature = "ts-export",
        ts(
            type = "\"off\" | \"not-installed\" | \"timed-out\" | \"failed\" | \"unreadable\" | \"runner-too-old\" | \"runner-unreachable\" | null"
        )
    )]
    pub reason: Option<&'static str>,
    pub plans: Vec<UsagePlan>,
}

// One plan: omp's provider id and, only when that provider has several
// accounts, a short masked name.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UsagePlan {
    pub provider: String,
    pub account: Option<String>,
    pub windows: Vec<UsageWindow>,
}

// One window of a plan. `shared` is false for the allowance of one model
// family. `used_pct` is 100 only when all of it is used. Times are unix
// seconds; `fetched_at` is when the figure was read from the provider.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UsageWindow {
    pub window: String,
    pub label: String,
    pub shared: bool,
    pub used_pct: Option<u8>,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub resets_at: Option<i64>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub fetched_at: i64,
    #[cfg_attr(feature = "ts-export", ts(type = "\"omp\" | \"claude-code\""))]
    pub source: &'static str,
    #[cfg_attr(feature = "ts-export", ts(type = "\"ok\" | \"exhausted\""))]
    pub status: &'static str,
}

/// The runner's `usage_limits` data (`kb-term`'s `UsageLimitsData`). Words
/// are kept as text and unknown fields tolerated, so a newer runner stays
/// readable.
#[derive(Debug, Clone, Deserialize)]
struct HostReading {
    state: String,
    #[serde(default)]
    checked_unix: Option<i64>,
    #[serde(default)]
    providers: Vec<HostPlan>,
}

#[derive(Debug, Clone, Deserialize)]
struct HostPlan {
    provider: String,
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    fetched_unix: Option<i64>,
    #[serde(default)]
    limits: Vec<HostWindow>,
}

#[derive(Debug, Clone, Deserialize)]
struct HostWindow {
    window: String,
    label: String,
    #[serde(default)]
    shared: bool,
    #[serde(default)]
    used_pct: Option<u8>,
    #[serde(default)]
    resets_unix: Option<i64>,
    status: String,
}

/// The closed wire word for the runner's `state`; `None` when it read omp.
fn reason_of(state: &str) -> Option<&'static str> {
    match state {
        "ok" => None,
        "off" => Some("off"),
        "not-installed" => Some("not-installed"),
        "timed-out" => Some("timed-out"),
        "unreadable" => Some("unreadable"),
        _ => Some("failed"),
    }
}

/// `exhausted` or `ok`, whatever the source calls it.
fn status_word(exhausted: bool) -> &'static str {
    if exhausted {
        "exhausted"
    } else {
        "ok"
    }
}

/// One plan of the runner's answer without the windows that have reset;
/// `None` when that leaves nothing.
fn host_plan(plan: HostPlan, checked: Option<i64>, now: i64) -> Option<UsagePlan> {
    let fetched_at = plan.fetched_unix.or(checked).unwrap_or(now);
    let windows: Vec<UsageWindow> = plan
        .limits
        .into_iter()
        .filter(|w| w.resets_unix.is_none_or(|at| at > now))
        .map(|w| UsageWindow {
            status: status_word(w.status == "exhausted"),
            window: w.window,
            label: w.label,
            shared: w.shared,
            used_pct: w.used_pct.map(|p| p.min(100)),
            resets_at: w.resets_unix,
            fetched_at,
            source: "omp",
        })
        .collect();
    (!windows.is_empty()).then_some(UsagePlan {
        provider: plan.provider,
        account: plan.account,
        windows,
    })
}

/// Put the two sources together. `host` is the runner's reading, or the
/// closed word for why there is none.
fn compose(
    host: Result<HostReading, &'static str>,
    claude: Vec<UsageWindow>,
    now: i64,
) -> UsageLimitsReply {
    let (checked_at, reason, mut plans) = match host {
        Ok(r) => (
            r.checked_unix,
            reason_of(&r.state),
            r.providers
                .into_iter()
                .filter_map(|p| host_plan(p, r.checked_unix, now))
                .collect::<Vec<_>>(),
        ),
        Err(reason) => (None, Some(reason), Vec::new()),
    };
    if !claude.is_empty() {
        let own = |account: Option<&str>, windows| UsagePlan {
            provider: CLAUDE_PROVIDER.to_string(),
            account: account.map(str::to_string),
            windows,
        };
        let same: Vec<usize> = (0..plans.len())
            .filter(|&i| plans[i].provider == CLAUDE_PROVIDER)
            .collect();
        match same[..] {
            [] => plans.insert(0, own(None, claude)),
            [i] => merge_windows(&mut plans[i].windows, claude),
            _ => plans.push(own(Some(CLAUDE_CODE_ACCOUNT), claude)),
        }
    }
    UsageLimitsReply {
        checked_at,
        reason,
        plans,
    }
}

/// Lay the status line's windows over `held`: the later reading of a window
/// wins, and one that only the status line names is added, in front.
fn merge_windows(held: &mut Vec<UsageWindow>, claude: Vec<UsageWindow>) {
    for (at, got) in claude.into_iter().enumerate() {
        match held.iter_mut().find(|w| w.window == got.window) {
            Some(w) if w.fetched_at < got.fetched_at => *w = got,
            Some(_) => {}
            None => held.insert(at.min(held.len()), got),
        }
    }
}

/// One window of Claude Code's plan as the beat and the wire name it.
struct ClaudeWindow {
    key: &'static str,
    window: &'static str,
    label: &'static str,
    /// Its length: a reset time further away than this is not one.
    secs: i64,
}

const CLAUDE_WINDOWS: [ClaudeWindow; 2] = [
    ClaudeWindow {
        key: "five_hour",
        window: "5h",
        label: "Claude 5 Hour",
        secs: 5 * 3600,
    },
    ClaudeWindow {
        key: "seven_day",
        window: "7d",
        label: "Claude 7 Day",
        secs: 7 * 24 * 3600,
    },
];

/// What a status line said about one window, and when it first said it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    used_pct: u8,
    resets_at: i64,
    at: i64,
}

/// The newest figures of Claude Code's status line, one per window of
/// [`CLAUDE_WINDOWS`]. In memory only: empty after a restart until the next
/// answer of any Claude session.
#[derive(Debug, Default)]
pub(crate) struct ClaudeWindows(Mutex<[Option<Seen>; 2]>);

impl ClaudeWindows {
    /// Take what a `status` beat of Claude Code carries under `rate_limits`.
    /// A window that is missing or out of range is ignored by itself.
    pub(crate) fn note(&self, status: &Value, now: i64) {
        let Some(limits) = status.get("rate_limits") else {
            return;
        };
        let mut held = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for (slot, kind) in held.iter_mut().zip(&CLAUDE_WINDOWS) {
            let Some(got) = limits.get(kind.key).and_then(|w| seen(w, kind.secs, now)) else {
                continue;
            };
            if slot.is_none_or(|old| replaces(&old, &got)) {
                *slot = Some(got);
            }
        }
    }

    /// The windows that have not reset yet, as wire rows.
    fn current(&self, now: i64) -> Vec<UsageWindow> {
        let held = *self.0.lock().unwrap_or_else(|e| e.into_inner());
        held.iter()
            .zip(&CLAUDE_WINDOWS)
            .filter_map(|(slot, kind)| {
                let s = slot.filter(|s| s.resets_at > now)?;
                Some(UsageWindow {
                    window: kind.window.to_string(),
                    label: kind.label.to_string(),
                    shared: true,
                    used_pct: Some(s.used_pct),
                    resets_at: Some(s.resets_at),
                    fetched_at: s.at,
                    source: "claude-code",
                    status: status_word(s.used_pct >= 100),
                })
            })
            .collect()
    }
}

/// One beat window (`{used_pct, resets_at}`), checked.
fn seen(w: &Value, longest: i64, now: i64) -> Option<Seen> {
    let used = w
        .get("used_pct")?
        .as_f64()
        .filter(|n| (0.0..=100.0).contains(n))?;
    let resets_at = w
        .get("resets_at")?
        .as_i64()
        .filter(|at| *at > now && *at <= now + longest + SAME_WINDOW_SECS)?;
    Some(Seen {
        // 100 is kept for "all of it", as in the runner's figures.
        used_pct: if used >= 100.0 {
            100
        } else {
            used.round().min(99.0) as u8
        },
        resets_at,
        at: now,
    })
}

/// Whether `got` takes the place of `old`.
///
/// A status line is drawn again with the numbers of that session's last
/// answer, however old: a session nobody uses would lower the figure a busy
/// one has raised. Within one window the use only grows, so a figure that is
/// not higher is an old one and changes nothing, not even the time. A later
/// window always wins. After [`HIGHEST_STANDS_SECS`] any figure does, because
/// the login may be another one by then.
fn replaces(old: &Seen, got: &Seen) -> bool {
    if old.resets_at <= got.at || got.at - old.at >= HIGHEST_STANDS_SECS {
        return true;
    }
    match got.resets_at - old.resets_at {
        later if later > SAME_WINDOW_SECS => true,
        earlier if earlier < -SAME_WINDOW_SECS => false,
        _ => got.used_pct > old.used_pct,
    }
}

/// `GET /api/usage-limits`.
pub async fn get(
    State(state): State<Arc<KbHandles>>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(e) = gate_read(&state, &headers, &identity).await {
        return e;
    }
    let host = match pause::run(&state, &RunnerRequest::UsageLimits {}).await {
        Ok(data) => serde_json::from_value::<HostReading>(data).map_err(|_| "unreadable"),
        Err(RunnerFail::TooOld) => Err("runner-too-old"),
        Err(RunnerFail::Down) => Err("runner-unreachable"),
        Err(RunnerFail::BadReply | RunnerFail::Refused { .. }) => Err("failed"),
    };
    let now = pause::now_unix();
    let claude = state.terminals.claude_windows.current(now);
    no_store(Json(compose(host, claude, now)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_800_000_000;

    fn window(name: &str, pct: u8, fetched_at: i64, source: &'static str) -> UsageWindow {
        UsageWindow {
            window: name.to_string(),
            label: name.to_string(),
            shared: true,
            used_pct: Some(pct),
            resets_at: Some(NOW + 600),
            fetched_at,
            source,
            status: "ok",
        }
    }

    fn reading(plans: Value) -> Result<HostReading, &'static str> {
        let data = json!({"state": "ok", "checked_unix": NOW - 10, "providers": plans});
        Ok(serde_json::from_value(data).unwrap())
    }

    fn row(name: &str, pct: u8, resets: Option<i64>) -> Value {
        json!({"window": name, "label": name, "shared": true, "used_pct": pct,
               "resets_unix": resets, "status": "ok"})
    }

    fn figures(plan: &UsagePlan) -> Vec<(&str, Option<u8>, &str)> {
        plan.windows
            .iter()
            .map(|w| (w.window.as_str(), w.used_pct, w.source))
            .collect()
    }

    /// The runner's own golden is what this side reads.
    #[test]
    fn the_runner_golden_reads_as_a_plan() {
        let golden = include_str!("../../../kb-term/tests/golden/usage_limits_data.json");
        let host: HostReading = serde_json::from_str(golden).unwrap();
        let got = compose(Ok(host), Vec::new(), 1_700_000_200);
        assert_eq!(got.checked_at, Some(1_700_000_100));
        assert_eq!(got.reason, None);
        assert_eq!(got.plans.len(), 1);
        let windows = &got.plans[0].windows;
        assert_eq!(windows[0].used_pct, Some(42));
        assert_eq!(windows[0].fetched_at, 1_700_000_090);
        assert_eq!((windows[1].status, windows[1].shared), ("exhausted", false));
    }

    #[test]
    fn the_newer_reading_of_a_window_wins() {
        let host = reading(json!([
            {"provider": "openai-codex", "fetched_unix": NOW - 60, "limits": [row("7d", 5, None)]},
            {"provider": "anthropic", "fetched_unix": NOW - 60, "limits": [
                row("5h", 10, Some(NOW + 600)), row("7d", 20, Some(NOW + 600)), row("7d:opus", 30, None),
            ]},
        ]));
        let claude = vec![
            window("5h", 11, NOW - 5, "claude-code"),
            window("7d", 19, NOW - 900, "claude-code"),
        ];
        let got = compose(host, claude, NOW);
        assert_eq!(figures(&got.plans[0]), [("7d", Some(5), "omp")]);
        assert_eq!(
            figures(&got.plans[1]),
            [
                ("5h", Some(11), "claude-code"),
                ("7d", Some(20), "omp"),
                ("7d:opus", Some(30), "omp"),
            ]
        );
    }

    #[test]
    fn a_window_only_the_status_line_names_is_added() {
        let host = reading(json!([
            {"provider": "anthropic", "fetched_unix": NOW, "limits": [row("7d", 20, None)]},
        ]));
        let got = compose(host, vec![window("5h", 11, NOW, "claude-code")], NOW);
        assert_eq!(
            figures(&got.plans[0]),
            [("5h", Some(11), "claude-code"), ("7d", Some(20), "omp")]
        );
    }

    #[test]
    fn without_omp_the_status_line_stands_alone_and_the_reason_is_told() {
        let claude = vec![window("5h", 11, NOW, "claude-code")];
        let got = compose(Err("runner-too-old"), claude, NOW);
        assert_eq!(got.reason, Some("runner-too-old"));
        assert_eq!(got.checked_at, None);
        assert_eq!(got.plans.len(), 1);
        assert_eq!(got.plans[0].provider, "anthropic");
        assert_eq!(got.plans[0].account, None);
    }

    #[test]
    fn among_several_claude_accounts_the_status_line_is_nobodys() {
        let host = reading(json!([
            {"provider": "anthropic", "account": "ab*", "limits": [row("7d", 20, None)]},
            {"provider": "anthropic", "account": "cd*", "limits": [row("7d", 90, None)]},
        ]));
        let got = compose(host, vec![window("7d", 50, NOW, "claude-code")], NOW);
        let names: Vec<_> = got.plans.iter().map(|p| p.account.as_deref()).collect();
        assert_eq!(names, [Some("ab*"), Some("cd*"), Some("Claude Code")]);
        assert_eq!(figures(&got.plans[0]), [("7d", Some(20), "omp")]);
    }

    #[test]
    fn a_window_that_has_reset_is_left_out() {
        let host = reading(json!([
            {"provider": "p", "limits": [row("5h", 90, Some(NOW)), row("7d", 20, Some(NOW + 1))]},
            {"provider": "q", "limits": [row("5h", 90, Some(NOW - 1))]},
        ]));
        let got = compose(host, Vec::new(), NOW);
        assert_eq!(got.plans.len(), 1);
        assert_eq!(figures(&got.plans[0]), [("7d", Some(20), "omp")]);
    }

    fn beat(pct: Value, resets_at: Value) -> Value {
        json!({"model": "m", "rate_limits": {"five_hour": {"used_pct": pct, "resets_at": resets_at}}})
    }

    fn five_hours(w: &ClaudeWindows, now: i64) -> Option<(u8, i64)> {
        let rows = w.current(now);
        rows.first().map(|r| (r.used_pct.unwrap(), r.fetched_at))
    }

    #[test]
    fn beat_figures_out_of_range_are_ignored() {
        let w = ClaudeWindows::default();
        for (pct, at) in [
            (json!(-1), json!(NOW + 60)),
            (json!(101), json!(NOW + 60)),
            (json!("40"), json!(NOW + 60)),
            (json!(null), json!(NOW + 60)),
            (json!(40), json!(NOW)),
            (json!(40), json!(NOW + 6 * 3600)),
            (json!(40), json!("soon")),
        ] {
            w.note(&beat(pct.clone(), at.clone()), NOW);
            assert_eq!(five_hours(&w, NOW), None, "{pct} {at}");
        }
        for other in [json!({}), json!([]), json!({"rate_limits": 7})] {
            w.note(&other, NOW);
        }
        assert_eq!(five_hours(&w, NOW), None);
        w.note(&beat(json!(99.7), json!(NOW + 60)), NOW);
        assert_eq!(five_hours(&w, NOW), Some((99, NOW)), "99.7% is not all");
        assert_eq!(five_hours(&w, NOW + 60), None, "it has reset");
    }

    #[test]
    fn an_idle_session_never_lowers_the_figure_of_a_busy_one() {
        let w = ClaudeWindows::default();
        let resets = NOW + 4 * 3600;
        w.note(&beat(json!(60), json!(resets)), NOW);
        w.note(&beat(json!(40), json!(resets)), NOW + 5);
        w.note(&beat(json!(60), json!(resets)), NOW + 10);
        assert_eq!(five_hours(&w, NOW + 10), Some((60, NOW)));
        w.note(&beat(json!(61), json!(resets + 1)), NOW + 20);
        assert_eq!(five_hours(&w, NOW + 20), Some((61, NOW + 20)));
        // The next window starts low.
        let next = resets + 3600;
        w.note(&beat(json!(2), json!(next)), NOW + 3 * 3600);
        assert_eq!(five_hours(&w, NOW + 3 * 3600), Some((2, NOW + 3 * 3600)));
        // And the one before it is over, whatever an old line says.
        w.note(&beat(json!(61), json!(resets)), NOW + 3 * 3600 + 5);
        assert_eq!(
            five_hours(&w, NOW + 3 * 3600 + 5),
            Some((2, NOW + 3 * 3600))
        );
    }
}
