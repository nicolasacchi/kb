//! `kb-term load`: who loads this host, on one screen, and as an exit code a
//! script can wait on. The figures are those of the runner's `memory` op
//! ([`crate::runner::load`]); the verdict is the runner's too.

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use crate::runner_client::{resolve_runner_socket, RunnerClient, RunnerClientError};
use crate::wire::{LoadKind, MemoryReport, OtherLoad, Request, TermMemory};

/// The exit code of a busy host. No other verb uses it, so a script never
/// takes a failure for a verdict.
pub const EXIT_BUSY: u8 = 10;

/// Between the two readings: the rates are those of this moment, not of the
/// time since somebody asked last.
const GAP: Duration = Duration::from_millis(500);

/// How many terminals are listed.
const MAX_TERMS: usize = 5;

const MB: f64 = 1024.0 * 1024.0;

/// A terminal that stands waiting for a disk this long (percent of the time)
/// is said to wait, unless it is one of those that keep the disks busy.
const WAITS_FROM: f64 = 20.0;
/// Who keeps the disks busy: at least this much, at least a tenth of the
/// heaviest, and one of the three heaviest.
const CAUSE_FROM_BPS: u64 = 1024 * 1024;

/// Arguments for `kb-term load`.
#[derive(Debug, Clone)]
pub struct LoadArgs {
    /// Print one JSON object instead of the text.
    pub json: bool,
    /// Runner socket path (flag/env override).
    pub runner_sock: Option<String>,
}

/// `kb-term load`. Exit codes: 0 calm; 10 busy; 1 it cannot be told; 3 runner
/// unreachable.
pub async fn run_load(args: LoadArgs) -> u8 {
    let sock = resolve_runner_socket(args.runner_sock.as_deref());
    let (report, rows) = match ask(&sock).await {
        Ok(answer) => answer,
        Err(e @ RunnerClientError::Unreachable(_)) => {
            eprintln!("kb-term: {e}");
            eprintln!(
                "kb-term: the kb-termd user unit may not be running (socket: {})",
                sock.display()
            );
            return 3;
        }
        Err(e) => {
            eprintln!("kb-term: {e}");
            return 1;
        }
    };
    let report = report.filter(|r| r.host.cpu.is_some() || r.host.io.is_some());
    let Some(report) = report else {
        eprintln!(
            "kb-term: the runner does not say how loaded this host is \
             (an older kb-termd, or a kernel without pressure figures)"
        );
        return 1;
    };
    let view = View::of(&report, &rows);
    if args.json {
        println!("{}", view.json());
    } else {
        for line in view.lines() {
            println!("{line}");
        }
    }
    if view.busy() {
        EXIT_BUSY
    } else {
        0
    }
}

/// Two readings and the names of the terminals. The report is `None` when the
/// answer is not one.
async fn ask(sock: &Path) -> Result<(Option<MemoryReport>, Value), RunnerClientError> {
    let mut runner = RunnerClient::connect(sock).await?;
    // A host this verb is asked about may be slow.
    runner.set_timeout(Duration::from_secs(30));
    let request = Request::Memory { detail_ids: None };
    runner.call(&request).await?;
    tokio::time::sleep(GAP).await;
    let report = runner.call(&request).await?;
    // Only for the names, and after the readings: it asks every terminal.
    let rows = runner.call(&Request::List {}).await.unwrap_or_default();
    Ok((serde_json::from_value(report).ok(), rows))
}

struct Term<'a> {
    of: &'a TermMemory,
    name: String,
    waits: bool,
}

impl Term<'_> {
    fn said(&self) -> Vec<String> {
        let mut said = figures(self.of.cpu_cores, self.of.read_bps, self.of.write_bps);
        if self.waits {
            said.push("waits for the disk".to_string());
        }
        said
    }
}

/// What is shown: the heaviest terminals and the heaviest others.
struct View<'a> {
    report: &'a MemoryReport,
    terms: Vec<Term<'a>>,
}

fn bytes(read: Option<u64>, write: Option<u64>) -> u64 {
    read.unwrap_or(0).saturating_add(write.unwrap_or(0))
}

/// A terminal's label, else its title, else what runs in it.
fn name_of(t: &TermMemory, rows: &Value) -> String {
    let row = rows
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["id"] == t.id.as_str()));
    let text = |key: &str| {
        row.and_then(|r| r[key].as_str())
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.chars().take(40).collect::<String>())
    };
    text("label")
        .or_else(|| text("title"))
        .unwrap_or_else(|| t.harness.map_or("terminal", |h| h.as_str()).to_string())
}

impl<'a> View<'a> {
    fn of(report: &'a MemoryReport, rows: &Value) -> View<'a> {
        // The smallest amount that still makes one a cause.
        let mut disks: Vec<u64> = report
            .terms
            .iter()
            .map(|t| bytes(t.read_bps, t.write_bps))
            .chain(
                report
                    .others
                    .iter()
                    .map(|other| bytes(other.read_bps, other.write_bps)),
            )
            .collect();
        disks.sort_unstable_by_key(|amount| std::cmp::Reverse(*amount));
        let cause_from = CAUSE_FROM_BPS
            .max(disks.first().map_or(0, |most| most / 10))
            .max(disks.get(2).copied().unwrap_or(0));

        let all_disk: f64 = report
            .terms
            .iter()
            .map(|t| bytes(t.read_bps, t.write_bps) as f64)
            .sum();
        let all_cores: f64 = report.terms.iter().filter_map(|t| t.cpu_cores).sum();
        let share = |part: f64, all: f64| if all > 0.0 { part / all } else { 0.0 };
        let weight = |t: &TermMemory| {
            let disk = bytes(t.read_bps, t.write_bps) as f64;
            share(disk, all_disk).max(share(t.cpu_cores.unwrap_or(0.0), all_cores))
        };
        let mut terms: Vec<Term<'a>> = report
            .terms
            .iter()
            .map(|t| Term {
                of: t,
                name: name_of(t, rows),
                waits: t.io_full_avg10.is_some_and(|w| w >= WAITS_FROM)
                    && bytes(t.read_bps, t.write_bps) < cause_from,
            })
            .filter(|t| !t.said().is_empty())
            .collect();
        terms.sort_by(|a, b| {
            weight(b.of)
                .total_cmp(&weight(a.of))
                .then_with(|| a.of.id.cmp(&b.of.id))
        });
        terms.truncate(MAX_TERMS);
        View { report, terms }
    }

    fn busy(&self) -> bool {
        self.report.host.cpu_busy || self.report.host.io_busy
    }

    fn json(&self) -> Value {
        let host = &self.report.host;
        let terms: Vec<Value> = self
            .terms
            .iter()
            .map(|t| {
                json!({
                    "id": t.of.id,
                    "name": t.name,
                    "harness": t.of.harness,
                    "cpu_cores": t.of.cpu_cores,
                    "read_bps": t.of.read_bps,
                    "write_bps": t.of.write_bps,
                    "waits_for_disk": t.waits,
                })
            })
            .collect();
        json!({
            "busy": self.busy(),
            "cpu_busy": host.cpu_busy,
            "io_busy": host.io_busy,
            "pressure": {
                "cpu": host.cpu.map(|p| p.some_avg10),
                "io": host.io.map(|p| p.some_avg10),
                "memory": host.system.map(|p| p.some_avg10),
            },
            "terms": terms,
            "others": self.report.others,
        })
    }

    fn lines(&self) -> Vec<String> {
        let host = &self.report.host;
        let verdict = match (host.io_busy, host.cpu_busy) {
            (true, true) => "The disks and the processor are busy. Start heavy work later.",
            (true, false) => "The disks are busy. Start heavy work later.",
            (false, true) => "The processor is busy. Start heavy work later.",
            (false, false) => "The machine is calm. Heavy work can start.",
        };
        let waited: Vec<String> = [
            ("the processor", host.cpu),
            ("a disk", host.io),
            ("memory", host.system),
        ]
        .into_iter()
        .filter_map(|(what, psi)| Some(format!("for {what} {:.0}%", psi?.some_avg10)))
        .collect();
        let mut out = vec![
            verdict.to_string(),
            format!("Waiting in the last 10 s: {}.", waited.join(", ")),
        ];
        if !self.terms.is_empty() {
            out.push("Terminals:".to_string());
        }
        for t in &self.terms {
            let said = t.said().join(", ");
            out.push(format!("  {} ({}): {said}", t.name, t.of.id));
        }
        let others: Vec<String> = self.report.others.iter().filter_map(other_line).collect();
        if !others.is_empty() {
            out.push("Others:".to_string());
            out.extend(others);
        }
        out
    }
}

fn other_line(o: &OtherLoad) -> Option<String> {
    let said = figures(o.cpu_cores, o.read_bps, o.write_bps);
    let name = match (o.kind, o.name.as_str()) {
        (LoadKind::Container, "") => "a container".to_string(),
        (LoadKind::Container, name) => format!("a container ({name})"),
        (LoadKind::Service, name) => format!("the service {name}"),
        (LoadKind::Own, _) => "other programs of yours".to_string(),
        (LoadKind::Unknown, "") => "another program".to_string(),
        (LoadKind::Unknown, name) => name.to_string(),
    };
    (!said.is_empty()).then(|| format!("  {name}: {}", said.join(", ")))
}

/// The figures worth a word; what is next to nothing is left out.
fn figures(cores: Option<f64>, read: Option<u64>, write: Option<u64>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(cores) = cores.filter(|c| *c >= 0.05) {
        let n = two_figures(cores);
        let unit = if n == "1" { "core" } else { "cores" };
        out.push(format!("{n} {unit}"));
    }
    for (verb, bps) in [("reads", read), ("writes", write)] {
        let mb = bps.unwrap_or(0) as f64 / MB;
        if mb >= 1024.0 {
            out.push(format!("{verb} {} GB/s", two_figures(mb / 1024.0)));
        } else if mb >= 0.1 {
            out.push(format!("{verb} {} MB/s", two_figures(mb)));
        }
    }
    out
}

/// A positive number rounded to two figures: 124 is "120", 1.84 is "1.8".
fn two_figures(v: f64) -> String {
    let digits = v.log10().floor() as i32;
    let step = 10f64.powi(digits - 1);
    let decimals = usize::try_from(1 - digits).unwrap_or(0);
    let text = format!("{:.decimals$}", (v / step).round() * step);
    if text.contains('.') {
        let text = text.trim_end_matches('0').trim_end_matches('.');
        return text.to_string();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(name: &str) -> MemoryReport {
        let doc: Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/runner-pause-v1.json"))
                .unwrap();
        let cases = doc["cases"].as_array().unwrap();
        let case = cases.iter().find(|c| c["name"] == name).unwrap();
        serde_json::from_value(case["json"]["data"].clone()).unwrap()
    }

    #[test]
    fn a_figure_has_two_digits_and_a_small_one_is_left_out() {
        for (v, want) in [
            (0.054, "0.054"),
            (0.3, "0.3"),
            (1.0, "1"),
            (1.84, "1.8"),
            (9.96, "10"),
            (45.4, "45"),
            (124.0, "120"),
            (1000.0, "1000"),
        ] {
            assert_eq!(two_figures(v), want);
        }
        let mb = |n: u64| Some(n * 1024 * 1024);
        assert_eq!(
            figures(Some(1.0), mb(45), mb(3000)),
            ["1 core", "reads 45 MB/s", "writes 2.9 GB/s"]
        );
        assert!(figures(Some(0.01), Some(4096), None).is_empty());
        assert!(figures(None, None, None).is_empty());
    }

    #[test]
    fn the_screen_says_the_verdict_who_it_is_and_who_waits() {
        let report = report("memory_reply_with_load");
        let rows = json!([{"id": "abcd1234", "label": "Import job", "title": "x"}]);
        let view = View::of(&report, &rows);
        assert!(view.busy());
        let want = [
            "The disks are busy. Start heavy work later.",
            "Waiting in the last 10 s: for the processor 22%, for a disk 55%, for memory 3%.",
            "Terminals:",
            "  Import job (abcd1234): 1.8 cores, reads 45 MB/s, writes 2 MB/s",
            "  omp (feed0002): waits for the disk",
            "Others:",
            "  a container (postgres): 0.4 cores, reads 12 MB/s",
            "  other programs of yours: 0.25 cores, writes 1 MB/s",
        ];
        assert_eq!(view.lines(), want);
        let json = view.json();
        assert_eq!(json["busy"], true);
        assert_eq!(json["pressure"]["io"], 55.0);
        assert_eq!(json["terms"][0]["waits_for_disk"], false);
        assert_eq!(json["terms"][1]["waits_for_disk"], true);
        assert_eq!(json["others"][0]["name"], "postgres");
    }

    /// The one that keeps the disk busy also stands waiting for it: that is no
    /// news about it.
    #[test]
    fn a_cause_does_not_wait_and_five_terminals_are_enough() {
        let mut report = report("memory_reply_with_load");
        report.terms[0].io_full_avg10 = Some(90.0);
        let one = report.terms[0].clone();
        for i in 0..6u64 {
            let mut t = one.clone();
            t.id = format!("more000{i}");
            t.read_bps = Some((i + 1) * 1024 * 1024);
            t.write_bps = None;
            report.terms.push(t);
        }
        let view = View::of(&report, &Value::Null);
        assert_eq!(view.terms.len(), MAX_TERMS);
        assert_eq!(view.terms[0].of.id, "abcd1234");
        assert_eq!(view.terms[0].name, "claude");
        assert!(!view.terms[0].waits);
        assert!(view.terms.iter().any(|t| t.waits));
    }
}
