//! The pause vocabulary as the SPA sees it.
//!
//! Every enum is closed on the way out and forward-compatible on the way in:
//! `Deserialize` is spelled by hand (no `#[serde(other)]`), so a newer
//! daemon's word reads as `Unknown` instead of failing a row. Doc comments
//! are plain `//` comments on purpose: ts-rs would copy a `///` comment into
//! the generated TypeScript file.

use serde::{Deserialize, Deserializer, Serialize};

// Why a terminal is not running. The UI branches on this word and nothing
// else; it never derives "paused" from the absence of a holder.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TermEndReason {
    Exited,
    PausedMemory,
    PausedManual,
    OomKill,
    Signal,
    Failed,
    // The machine restarted while the terminal was running.
    HostRestart,
    Unknown,
}

impl TermEndReason {
    // The wire word.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exited => "exited",
            Self::PausedMemory => "paused_memory",
            Self::PausedManual => "paused_manual",
            Self::OomKill => "oom_kill",
            Self::Signal => "signal",
            Self::Failed => "failed",
            Self::HostRestart => "host_restart",
            Self::Unknown => "unknown",
        }
    }

    // Any word; an unknown one reads as `Unknown`.
    pub fn from_wire(s: &str) -> Self {
        match s {
            "exited" => Self::Exited,
            "paused_memory" => Self::PausedMemory,
            "paused_manual" => Self::PausedManual,
            "oom_kill" => Self::OomKill,
            "signal" => Self::Signal,
            "failed" => Self::Failed,
            "host_restart" => Self::HostRestart,
            _ => Self::Unknown,
        }
    }

    // A pause this daemon chose (or the operator asked for).
    pub fn is_pause(self) -> bool {
        matches!(self, Self::PausedMemory | Self::PausedManual)
    }
}

impl<'de> Deserialize<'de> for TermEndReason {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(Self::from_wire(&s))
    }
}

// Who ended it.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TermEndedBy {
    Policy,
    Operator,
    Host,
    SelfExit,
    Unknown,
}

impl TermEndedBy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Policy => "policy",
            Self::Operator => "operator",
            Self::Host => "host",
            Self::SelfExit => "self_exit",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_wire(s: &str) -> Self {
        match s {
            "policy" => Self::Policy,
            "operator" => Self::Operator,
            "host" => Self::Host,
            "self_exit" => Self::SelfExit,
            _ => Self::Unknown,
        }
    }
}

impl<'de> Deserialize<'de> for TermEndedBy {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(Self::from_wire(&s))
    }
}

// Why a resume is not offered.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TermResumeUnavailable {
    NoSid,
    HarnessUnsupported,
    CwdMissing,
    SidUnverified,
    RecordLost,
    // Its session was opened in another terminal since, and runs there.
    AlreadyOpen,
    Unknown,
}

impl TermResumeUnavailable {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoSid => "no_sid",
            Self::HarnessUnsupported => "harness_unsupported",
            Self::CwdMissing => "cwd_missing",
            Self::SidUnverified => "sid_unverified",
            Self::RecordLost => "record_lost",
            Self::AlreadyOpen => "already_open",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_wire(s: &str) -> Self {
        match s {
            "no_sid" => Self::NoSid,
            "harness_unsupported" => Self::HarnessUnsupported,
            "cwd_missing" => Self::CwdMissing,
            "sid_unverified" => Self::SidUnverified,
            "record_lost" => Self::RecordLost,
            "already_open" => Self::AlreadyOpen,
            _ => Self::Unknown,
        }
    }
}

impl<'de> Deserialize<'de> for TermResumeUnavailable {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(Self::from_wire(&s))
    }
}

// The three phases of a pause the row can show.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TermPausePhase {
    // Decided; the warning window is open and Keep still cancels it.
    Planned,
    // The runner is stopping it now.
    Pausing,
    Unknown,
}

impl<'de> Deserialize<'de> for TermPausePhase {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(match s.as_str() {
            "planned" => Self::Planned,
            "pausing" => Self::Pausing,
            _ => Self::Unknown,
        })
    }
}

// The host's memory state as the policy sees it.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TermMemoryState {
    #[default]
    Calm,
    Rising,
    Tight,
}

impl TermMemoryState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Calm => "calm",
            Self::Rising => "rising",
            Self::Tight => "tight",
        }
    }
}

// Why a terminal is not a candidate. One word each; the UI maps them to the
// chip text. `Unknown` is for a newer daemon's word.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TermPauseVeto {
    Shell,
    KeepRunning,
    AlreadyPaused,
    NotObserved,
    Working,
    Blocked,
    NeedsCount,
    BackgroundRunning,
    DispatchInFlight,
    DraftQueued,
    Viewed,
    RecentlyActive,
    NotSaved,
    TooNew,
    RecentlyResumed,
    RecentlyRefused,
    NoResume,
    SmallGain,
    Unknown,
}

impl TermPauseVeto {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::KeepRunning => "keep_running",
            Self::AlreadyPaused => "already_paused",
            Self::NotObserved => "not_observed",
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::NeedsCount => "needs_count",
            Self::BackgroundRunning => "background_running",
            Self::DispatchInFlight => "dispatch_in_flight",
            Self::DraftQueued => "draft_queued",
            Self::Viewed => "viewed",
            Self::RecentlyActive => "recently_active",
            Self::NotSaved => "not_saved",
            Self::TooNew => "too_new",
            Self::RecentlyResumed => "recently_resumed",
            Self::RecentlyRefused => "recently_refused",
            Self::NoResume => "no_resume",
            Self::SmallGain => "small_gain",
            Self::Unknown => "unknown",
        }
    }
}

// Memory facts of one running terminal, in bytes. `current_bytes` is the one
// figure a row cannot do without (the row carries no `memory` at all when the
// runner could not read it); the others are absent when the host could not
// read them, never zero.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TermMemoryFacts {
    pub current_bytes: u64,
    pub anon_bytes: Option<u64>,
    pub swap_bytes: Option<u64>,
    pub peak_bytes: Option<u64>,
    pub shmem_bytes: Option<u64>,
}

// Memory at the moment a terminal ended; each figure is absent when the host
// could not read it (an unknown is never shown as zero).
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TermDeathMemory {
    pub peak_bytes: Option<u64>,
    pub anon_bytes: Option<u64>,
    pub swap_bytes: Option<u64>,
}

// Whether and how an ended terminal can come back. The session id is an
// identity, never prompt text.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermResume {
    pub available: bool,
    pub unavailable: Option<TermResumeUnavailable>,
    pub harness: String,
    pub cwd: Option<String>,
    pub renderer: Option<String>,
    pub resume_sid: Option<String>,
}

// The facts of an ended or paused terminal.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermEnded {
    pub reason: TermEndReason,
    pub by: TermEndedBy,
    pub at_unix: i64,
    pub exit_status: Option<i32>,
    pub forced: Option<bool>,
    pub memory: Option<TermDeathMemory>,
    pub freed_bytes_est: Option<u64>,
    pub idle_secs: Option<u64>,
    pub capture_flushed: Option<bool>,
    pub dirty_cwd: Option<bool>,
    pub resume: TermResume,
}

// A pause that has been decided but has not finished.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermPausing {
    pub phase: TermPausePhase,
    pub deadline_unix: i64,
    pub by: TermEndedBy,
}

// One row of the "next to pause" queue.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TermPauseCandidate {
    pub id: String,
    pub harness: String,
    pub idle_secs: u64,
    pub anon_bytes: u64,
    pub eligible: bool,
    pub veto: Option<TermPauseVeto>,
}

// One recent act, for the audit list in Settings.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermPauseAct {
    pub at_unix: i64,
    pub term: String,
    pub kind: String,
    pub by: TermEndedBy,
    pub idle_secs: Option<u64>,
    pub freed_bytes_est: Option<u64>,
}

// The terminal the host's killer would stop next, and what it holds, swap
// included.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermAtRisk {
    pub id: String,
    pub bytes: u64,
}

// A terminal that uses most of the memory it may use before the kernel slows it
// down.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermNearLimit {
    pub id: String,
    pub bytes: u64,
    pub limit_bytes: u64,
}

// What one terminal uses of the processor and the disks. Each figure is null
// while it is not known: a rate needs two readings of the runner.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TermLoad {
    pub id: String,
    pub cpu_cores: Option<f64>,
    pub read_bps: Option<u64>,
    pub write_bps: Option<u64>,
    // How much of the last 10 s all of it stood waiting for a disk, in percent.
    pub io_full_avg10: Option<f64>,
}

// What a program that is not a terminal is. `Own` is everything else that runs
// as the runner's user, as one entry.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TermLoadKind {
    Container,
    Service,
    Own,
}

impl TermLoadKind {
    // `None` for a word of a newer runner: there is no way to name it.
    pub fn from_wire(s: &str) -> Option<Self> {
        match s {
            "container" => Some(Self::Container),
            "service" => Some(Self::Service),
            "own" => Some(Self::Own),
            _ => None,
        }
    }
}

// What a program that is not a terminal uses. The name is empty when it has none.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TermLoadOther {
    pub kind: TermLoadKind,
    pub name: String,
    pub cpu_cores: Option<f64>,
    pub read_bps: Option<u64>,
    pub write_bps: Option<u64>,
}

// How loaded the host is and who loads it. The two verdicts are the runner's:
// they have a memory, so nobody else decides them from the figures.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TermHostLoad {
    pub cpu_avg10: Option<f64>,
    pub io_avg10: Option<f64>,
    pub cpu_busy: bool,
    pub io_busy: bool,
    pub terms: Vec<TermLoad>,
    pub others: Vec<TermLoadOther>,
}

// `GET /api/terms/memory`.
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TermMemoryView {
    pub mode: String,
    pub notify: bool,
    pub state: TermMemoryState,
    pub brake: bool,
    pub nothing_idle: bool,
    pub psi_full_avg10: Option<f64>,
    pub swap_pct: Option<u64>,
    pub mem_available_bytes: Option<u64>,
    pub mem_total_bytes: Option<u64>,
    pub sessions: u64,
    pub candidates: Vec<TermPauseCandidate>,
    pub last_acts: Vec<TermPauseAct>,
    pub would_pause_7d: u64,
    // Only while memory is tight.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub at_risk: Option<TermAtRisk>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<Vec<TermNearLimit>>", optional))]
    pub near_limit: Vec<TermNearLimit>,
    // Absent when the runner does not report it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub load: Option<TermHostLoad>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_words_read_as_unknown_and_never_fail_a_row() {
        let r: TermEndReason = serde_json::from_str("\"abducted\"").unwrap();
        assert_eq!(r, TermEndReason::Unknown);
        let b: TermEndedBy = serde_json::from_str("\"somebody\"").unwrap();
        assert_eq!(b, TermEndedBy::Unknown);
        let u: TermResumeUnavailable = serde_json::from_str("\"later\"").unwrap();
        assert_eq!(u, TermResumeUnavailable::Unknown);
        let p: TermPausePhase = serde_json::from_str("\"x\"").unwrap();
        assert_eq!(p, TermPausePhase::Unknown);
    }

    #[test]
    fn every_known_word_round_trips() {
        for r in [
            TermEndReason::Exited,
            TermEndReason::PausedMemory,
            TermEndReason::PausedManual,
            TermEndReason::OomKill,
            TermEndReason::Signal,
            TermEndReason::Failed,
            TermEndReason::HostRestart,
            TermEndReason::Unknown,
        ] {
            let s = serde_json::to_string(&r).unwrap();
            assert_eq!(s, format!("\"{}\"", r.as_str()));
            assert_eq!(serde_json::from_str::<TermEndReason>(&s).unwrap(), r);
        }
        for b in [
            TermEndedBy::Policy,
            TermEndedBy::Operator,
            TermEndedBy::Host,
            TermEndedBy::SelfExit,
            TermEndedBy::Unknown,
        ] {
            let s = serde_json::to_string(&b).unwrap();
            assert_eq!(s, format!("\"{}\"", b.as_str()));
            assert_eq!(serde_json::from_str::<TermEndedBy>(&s).unwrap(), b);
        }
        for u in [
            TermResumeUnavailable::NoSid,
            TermResumeUnavailable::HarnessUnsupported,
            TermResumeUnavailable::CwdMissing,
            TermResumeUnavailable::SidUnverified,
            TermResumeUnavailable::RecordLost,
            TermResumeUnavailable::AlreadyOpen,
            TermResumeUnavailable::Unknown,
        ] {
            let s = serde_json::to_string(&u).unwrap();
            assert_eq!(s, format!("\"{}\"", u.as_str()));
        }
    }

    #[test]
    fn only_the_two_pause_reasons_are_pauses() {
        assert!(TermEndReason::PausedMemory.is_pause());
        assert!(TermEndReason::PausedManual.is_pause());
        assert!(!TermEndReason::OomKill.is_pause());
        assert!(!TermEndReason::Exited.is_pause());
        assert!(!TermEndReason::HostRestart.is_pause());
        assert!(!TermEndReason::Unknown.is_pause());
    }

    #[test]
    fn veto_words_are_the_serde_words() {
        for v in [
            TermPauseVeto::Shell,
            TermPauseVeto::KeepRunning,
            TermPauseVeto::AlreadyPaused,
            TermPauseVeto::NotObserved,
            TermPauseVeto::Working,
            TermPauseVeto::Blocked,
            TermPauseVeto::NeedsCount,
            TermPauseVeto::BackgroundRunning,
            TermPauseVeto::DispatchInFlight,
            TermPauseVeto::DraftQueued,
            TermPauseVeto::Viewed,
            TermPauseVeto::RecentlyActive,
            TermPauseVeto::NotSaved,
            TermPauseVeto::TooNew,
            TermPauseVeto::RecentlyResumed,
            TermPauseVeto::RecentlyRefused,
            TermPauseVeto::NoResume,
            TermPauseVeto::SmallGain,
            TermPauseVeto::Unknown,
        ] {
            assert_eq!(
                serde_json::to_string(&v).unwrap(),
                format!("\"{}\"", v.as_str())
            );
        }
    }
}
