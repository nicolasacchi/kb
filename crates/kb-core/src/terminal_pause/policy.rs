//! The pause policy: WHEN to pause WHOM, as pure functions.
//!
//! Plain input structs, an injected clock, no registry, no IO, no event bus
//! (the daemon builds [`Facts`] and a [`Sample`] and executes the [`Plan`]).
//! The conjunction is deterministic: it reads enums, counts, bytes and
//! seconds only, never prompt or tool text, so nothing a session says can
//! steer a pause (invariants #4 and #11, PAUSE amendments, README "no
//! in-daemon LLM").
//!
//! Fail closed: every field the daemon cannot establish is the veto's
//! direction. An unknown background count, a missing binding, a Presumed row
//! and an agent-held row are never eligible; silence on an agent holder is
//! never evidence (`derive_state` already says so, and eligibility only
//! reads `Waiting` / `Cold`).

use super::wire::{TermMemoryState, TermPauseVeto};
use crate::config::{PauseMode, TerminalPauseSection};
use crate::sessions::live::LiveState;

/// PSI `full avg10` (percent) from which the state reads `Rising` (an
/// indicator only; it never arms).
pub const RISING_PSI: f64 = 15.0;
/// Swap use (percent) from which the state reads `Rising`.
pub const RISING_SWAP_PCT: f64 = 62.0;
/// Arm condition C: `some avg10` at least this ...
pub const ARM_C_SOME: f64 = 60.0;
/// ... together with `full avg10` at least this.
pub const ARM_C_FULL: f64 = 15.0;
/// Available memory below which a full swap arms, on a machine too small for a
/// quarter of its memory to be more.
pub const ARM_AVAIL_BYTES: u64 = 6 * 1024 * 1024 * 1024;
/// Available memory the calm state needs, in bytes (8 GiB).
pub const RELEASE_AVAIL_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// Policy pauses in one unrelieved streak that trip the brake.
pub const BRAKE_AFTER_PAUSES: u32 = 3;
/// How long after the last pause the host must have relieved, in seconds.
pub const BRAKE_WINDOW_SECS: i64 = 180;
/// How long the brake holds, in seconds.
pub const BRAKE_SECS: i64 = 1800;
/// A terminal younger than this is never paused by the policy, in seconds.
pub const MIN_TERM_AGE_SECS: i64 = 600;
/// After the runner refused a policy pause of a terminal, the policy leaves
/// that terminal alone for this long and tries the others, in seconds.
pub const REFUSAL_COOLDOWN_SECS: i64 = 600;
/// The window the rate cap counts over, in seconds.
pub const RATE_WINDOW_SECS: i64 = 3600;

/// The harnesses the automatic pause may act on: those that report an
/// in-flight background count at every turn end, so "no count" can be told
/// from "nothing in flight". Claude does (its Stop hook), omp does through the
/// BPH-S4 extension (and says when its count is trustworthy, see
/// [`NEEDS_KNOWN_MARKER`]). Codex, grok and opencode report nothing and are
/// pausable by hand only (operator ruling BPH 17.1: claude and omp together).
pub const REPORTS_BACKGROUND: [&str; 2] = ["claude", "omp"];

/// The harnesses whose count is only trusted when the beat also says it is
/// known (`background_known`). omp omits a zero count AND an unknown one, so
/// without the marker an omp session waiting on subagents would read as "none
/// in flight". Claude's Stop beat always carries the task list: absent = 0.
pub const NEEDS_KNOWN_MARKER: [&str; 1] = ["omp"];

/// Whether `harness` reports a background count (see [`REPORTS_BACKGROUND`]).
pub fn reports_background(harness: &str) -> bool {
    REPORTS_BACKGROUND.contains(&harness)
}

/// What the policy knows about a terminal's background work. `pause_auto` is
/// the runner's own per-harness verdict (`None` = the runner did not say, the
/// constant above decides); `known` is the beat's `background_known` marker;
/// `total` is the reported count, absent when none was reported.
pub fn background_for(
    harness: &str,
    pause_auto: Option<bool>,
    known: bool,
    total: Option<u16>,
) -> Background {
    if !reports_background(harness) || pause_auto == Some(false) {
        return Background::Unreported;
    }
    if NEEDS_KNOWN_MARKER.contains(&harness) && !known {
        return Background::Unreported;
    }
    Background::Total(total.unwrap_or(0))
}

/// The resolved `[terminal.pause]` values, in the units the functions use.
#[derive(Debug, Clone, PartialEq)]
pub struct Params {
    pub mode: PauseMode,
    pub idle_secs: i64,
    pub idle_floor_secs: i64,
    pub escalate_secs: i64,
    pub arm_psi: f64,
    pub arm_hold_secs: i64,
    pub arm_swap_pct: f64,
    /// `None`: see [`Sample::memory_low`].
    pub arm_avail_bytes: Option<u64>,
    pub release_psi: f64,
    pub release_swap_pct: f64,
    pub release_hold_secs: i64,
    pub settle_secs: i64,
    pub max_per_hour: usize,
    pub boot_grace_secs: i64,
    pub warn_secs: i64,
    pub stop_grace_secs: i64,
    pub min_gain_bytes: u64,
    pub viewer_quiet_secs: i64,
    pub input_quiet_secs: i64,
    pub resume_immunity_secs: i64,
}

impl Params {
    /// Resolve (and clamp, through the section's accessors) the config.
    pub fn from_section(s: &TerminalPauseSection) -> Self {
        let mib = 1024 * 1024u64;
        Self {
            mode: s.mode(),
            idle_secs: s.idle_secs() as i64,
            idle_floor_secs: s.idle_floor_secs() as i64,
            escalate_secs: s.escalate_secs() as i64,
            arm_psi: s.arm_psi() as f64,
            arm_hold_secs: s.arm_hold_secs() as i64,
            arm_swap_pct: s.arm_swap_pct() as f64,
            arm_avail_bytes: s.arm_avail_mib().map(|m| m * mib),
            release_psi: s.release_psi() as f64,
            release_swap_pct: s.release_swap_pct() as f64,
            release_hold_secs: s.release_hold_secs() as i64,
            settle_secs: s.settle_secs() as i64,
            max_per_hour: s.max_per_hour() as usize,
            boot_grace_secs: s.boot_grace_secs() as i64,
            warn_secs: s.warn_secs() as i64,
            stop_grace_secs: s.stop_grace_secs() as i64,
            min_gain_bytes: s.min_gain_mib() * mib,
            viewer_quiet_secs: s.viewer_quiet_secs() as i64,
            input_quiet_secs: s.input_quiet_secs() as i64,
            resume_immunity_secs: s.resume_immunity_secs() as i64,
        }
    }
}

impl Default for Params {
    fn default() -> Self {
        Self::from_section(&TerminalPauseSection::default())
    }
}

// ---------------------------------------------------------------------------
// Pressure
// ---------------------------------------------------------------------------

/// One reading of host memory. A figure the host could not read is `None`
/// and never stands in for zero.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sample {
    /// `user.slice` PSI `full avg10`, percent (systemd-oomd's own metric).
    pub psi_full_avg10: Option<f64>,
    /// `user.slice` PSI `some avg10`, percent.
    pub psi_some_avg10: Option<f64>,
    pub swap_total_bytes: Option<u64>,
    pub swap_free_bytes: Option<u64>,
    pub mem_available_bytes: Option<u64>,
    pub mem_total_bytes: Option<u64>,
}

impl Sample {
    /// Nothing at all could be read: the policy neither arms nor releases.
    pub fn is_blind(&self) -> bool {
        self.psi_full_avg10.is_none()
            && self.psi_some_avg10.is_none()
            && self.swap_total_bytes.is_none()
            && self.mem_available_bytes.is_none()
    }

    /// Swap used, percent. No swap at all is 0%.
    pub fn swap_pct(&self) -> Option<f64> {
        let total = self.swap_total_bytes?;
        if total == 0 {
            return Some(0.0);
        }
        let free = self.swap_free_bytes?.min(total);
        Some((total - free) as f64 * 100.0 / total as f64)
    }

    /// Arm A: PSI at or above the configured level.
    fn arm_a(&self, p: &Params) -> bool {
        self.psi_full_avg10.is_some_and(|f| f >= p.arm_psi)
    }

    /// Whether little enough memory is available for a full swap to matter.
    /// systemd-oomd stops a terminal when more than its limit (80 or 90
    /// percent) of BOTH is used: on a big machine that is many GiB before the
    /// memory is nearly gone, so without a figure of the operator's a quarter of
    /// it counts, [`ARM_AVAIL_BYTES`] at least. `None`: not known.
    fn memory_low(&self, p: &Params) -> Option<bool> {
        let quarter = || {
            self.mem_total_bytes
                .map_or(0, |t| t / 4)
                .max(ARM_AVAIL_BYTES)
        };
        let level = p.arm_avail_bytes.unwrap_or_else(quarter);
        self.mem_available_bytes.map(|a| a < level)
    }

    /// Arm B: swap high AND memory low (swap alone never arms).
    fn arm_b(&self, p: &Params) -> bool {
        self.swap_pct().is_some_and(|s| s >= p.arm_swap_pct) && self.memory_low(p) == Some(true)
    }

    /// Arm C: a stall is building but is not yet a full one.
    fn arm_c(&self) -> bool {
        match (self.psi_some_avg10, self.psi_full_avg10) {
            (Some(some), Some(full)) => some >= ARM_C_SOME && full >= ARM_C_FULL,
            _ => false,
        }
    }

    /// Any arm condition.
    pub fn armed(&self, p: &Params) -> bool {
        self.arm_a(p) || self.arm_b(p) || self.arm_c()
    }

    /// Armed by swap and memory only (so a pause is worth what the unit
    /// holds in swap too).
    pub fn swap_armed(&self, p: &Params) -> bool {
        self.arm_b(p) && !self.arm_a(p)
    }

    fn rising(&self) -> bool {
        self.psi_full_avg10.is_some_and(|f| f >= RISING_PSI)
            || self.swap_pct().is_some_and(|s| s >= RISING_SWAP_PCT)
    }

    /// Every figure that was read is below its release level (and at least
    /// one was read). Swap that stays full while memory is plentiful does not
    /// count: the kernel leaves there what nobody asks for, for days.
    fn calm(&self, p: &Params) -> bool {
        let mut any = false;
        if let Some(f) = self.psi_full_avg10 {
            any = true;
            if f >= p.release_psi {
                return false;
            }
        }
        if let Some(s) = self.swap_pct() {
            any = true;
            if s >= p.release_swap_pct && self.memory_low(p) != Some(false) {
                return false;
            }
        }
        if let Some(a) = self.mem_available_bytes {
            any = true;
            if a < RELEASE_AVAIL_BYTES {
                return false;
            }
        }
        any
    }
}

/// What the monitor says after one observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observation {
    pub state: TermMemoryState,
    /// The state differs from the previous observation's.
    pub changed: bool,
    pub brake: bool,
    /// The brake engaged on THIS observation.
    pub brake_engaged_now: bool,
}

/// Why the policy may not act now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    Off,
    BootGrace,
    NotTight,
    Settling,
    RateCap,
    Brake,
}

/// The pressure state machine: arm / disarm hysteresis, the settle gap, the
/// escalation clock and the brake. All times are unix seconds passed in.
#[derive(Debug, Clone, Default)]
pub struct Monitor {
    state: TermMemoryState,
    arm_since: Option<i64>,
    calm_since: Option<i64>,
    tight_since: Option<i64>,
    last_act_at: Option<i64>,
    last_pause_at: Option<i64>,
    unrelieved: u32,
    brake_until: i64,
}

impl Monitor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn state(&self) -> TermMemoryState {
        self.state
    }

    /// The brake holds at `now`.
    pub fn brake_active(&self, now: i64) -> bool {
        now < self.brake_until
    }

    /// When the current tight episode began.
    pub fn tight_since(&self) -> Option<i64> {
        self.tight_since
    }

    /// Forget everything (a mode change to off, a runner that went blind).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Feed one sample.
    pub fn observe(&mut self, now: i64, sample: &Sample, p: &Params) -> Observation {
        let was = self.state;
        let mut engaged = false;
        if sample.is_blind() {
            // Not armed, not released: keep the brake clock, drop the rest.
            let brake = self.brake_until;
            self.reset();
            self.brake_until = brake;
        } else {
            let armed = sample.armed(p);
            if armed {
                self.calm_since = None;
                self.arm_since.get_or_insert(now);
            } else {
                self.arm_since = None;
            }
            match self.state {
                TermMemoryState::Tight => {
                    if sample.calm(p) {
                        let since = *self.calm_since.get_or_insert(now);
                        if now - since >= p.release_hold_secs {
                            self.state = TermMemoryState::Calm;
                            self.tight_since = None;
                            self.calm_since = None;
                            self.unrelieved = 0;
                        }
                    } else {
                        self.calm_since = None;
                    }
                    // The brake: pausing is not relieving the pressure.
                    if self.state == TermMemoryState::Tight
                        && self.unrelieved >= BRAKE_AFTER_PAUSES
                        && self
                            .last_pause_at
                            .is_some_and(|t| now - t >= BRAKE_WINDOW_SECS)
                    {
                        self.brake_until = now + BRAKE_SECS;
                        self.unrelieved = 0;
                        engaged = true;
                    }
                }
                TermMemoryState::Calm | TermMemoryState::Rising => {
                    let held = self
                        .arm_since
                        .is_some_and(|since| armed && now - since >= p.arm_hold_secs);
                    if held {
                        self.state = TermMemoryState::Tight;
                        self.tight_since = Some(now);
                        self.arm_since = None;
                        self.unrelieved = 0;
                    } else if sample.rising() {
                        self.state = TermMemoryState::Rising;
                    } else {
                        self.state = TermMemoryState::Calm;
                    }
                }
            }
        }
        Observation {
            state: self.state,
            changed: self.state != was,
            brake: self.brake_active(now),
            brake_engaged_now: engaged,
        }
    }

    /// The idle floor in force: the configured idle time, or the lower floor
    /// once the pressure stayed unrelieved for `escalate_secs`.
    pub fn idle_floor(&self, now: i64, p: &Params) -> i64 {
        match self.tight_since {
            Some(t) if now - t >= p.escalate_secs => p.idle_floor_secs.min(p.idle_secs),
            _ => p.idle_secs,
        }
    }

    /// May the policy act now? `recent_acts` are the unix times of its acts
    /// (pauses, and dry-run would-pauses) in the last [`RATE_WINDOW_SECS`].
    pub fn may_act(
        &self,
        now: i64,
        daemon_started_unix: i64,
        p: &Params,
        recent_acts: &[i64],
    ) -> Result<(), Hold> {
        if p.mode == PauseMode::Off {
            return Err(Hold::Off);
        }
        if now - daemon_started_unix < p.boot_grace_secs {
            return Err(Hold::BootGrace);
        }
        if self.state != TermMemoryState::Tight {
            return Err(Hold::NotTight);
        }
        if self.brake_active(now) {
            return Err(Hold::Brake);
        }
        // Enough pauses for the brake: wait until `observe` has seen relief or
        // engages it.
        if self.unrelieved >= BRAKE_AFTER_PAUSES
            && self
                .last_pause_at
                .is_some_and(|t| now - t < BRAKE_WINDOW_SECS)
        {
            return Err(Hold::Settling);
        }
        if self.last_act_at.is_some_and(|t| now - t < p.settle_secs) {
            return Err(Hold::Settling);
        }
        let in_window = recent_acts
            .iter()
            .filter(|&&t| now - t < RATE_WINDOW_SECS)
            .count();
        if in_window >= p.max_per_hour {
            return Err(Hold::RateCap);
        }
        Ok(())
    }

    /// Record that the policy chose a terminal at `now` (a planned pause or a
    /// dry-run would-pause): starts the settle clock.
    pub fn note_act(&mut self, now: i64) {
        self.last_act_at = Some(now);
    }

    /// Record that a policy pause succeeded at `now`: feeds the brake streak.
    /// A refused pause freed nothing and does not count.
    pub fn note_pause(&mut self, now: i64) {
        self.last_pause_at = Some(now);
        self.unrelieved = self.unrelieved.saturating_add(1);
    }
}

// ---------------------------------------------------------------------------
// Eligibility and ranking
// ---------------------------------------------------------------------------

/// What the harness reported about tasks still in flight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Background {
    /// The harness does not report a count: unknown is ineligible.
    Unreported,
    /// The harness reports counts; this many were in flight (0 = none).
    Total(u16),
}

/// Everything eligibility reads about one terminal. The daemon fills it from
/// the live registry (verified binding only), the runner's facts and its own
/// ledger; this module never looks anything up.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    pub id: String,
    pub harness: String,
    /// A plain shell terminal (no harness): never eligible.
    pub shell: bool,
    /// The registry row is bound to this terminal by a VERIFIED claim.
    pub bound: bool,
    /// The row's confidence is `Observed` (a hook beat; Presumed is never eligible).
    pub observed: bool,
    pub human_holder: bool,
    pub state: LiveState,
    /// Seconds since the last activity of the bound session.
    pub silent_secs: i64,
    /// A blocked beat, or a pending request (ask / permission / plan).
    pub blocked: bool,
    pub background: Background,
    /// A dispatch act to or from this terminal is not finished.
    pub dispatch_in_flight: bool,
    /// A queued draft is waiting on this terminal.
    pub draft_queued: bool,
    /// A viewer or a stream is attached (the runner would refuse the pause).
    pub viewed: bool,
    pub keep_running: bool,
    /// Already paused or being paused.
    pub paused_or_pausing: bool,
    /// Seconds since the terminal started.
    pub age_secs: i64,
    /// Seconds since the last resume, if it was resumed.
    pub since_resume_secs: Option<i64>,
    /// Seconds since the runner refused a policy pause of it, if it did.
    pub since_refusal_secs: Option<i64>,
    /// A capture is proved to hold the last turn: the resume brings all of it.
    pub saved: bool,
    /// The harness has resume args, the sid is verified and the cwd is known.
    pub resume_ok: bool,
    pub anon_bytes: u64,
    pub swap_bytes: u64,
}

/// The verdict for one terminal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Verdict {
    Eligible { gain_bytes: u64, score: f64 },
    Vetoed(TermPauseVeto),
}

impl Verdict {
    pub fn veto(&self) -> Option<TermPauseVeto> {
        match self {
            Verdict::Vetoed(v) => Some(*v),
            Verdict::Eligible { .. } => None,
        }
    }
}

/// The eligibility conjunction (design 3.2), first failing item wins. The
/// order is the order the operator would explain it in.
pub fn evaluate(f: &Facts, p: &Params, idle_floor_secs: i64, swap_armed: bool) -> Verdict {
    use TermPauseVeto as V;
    if f.shell {
        return Verdict::Vetoed(V::Shell);
    }
    if f.keep_running {
        return Verdict::Vetoed(V::KeepRunning);
    }
    if f.paused_or_pausing {
        return Verdict::Vetoed(V::AlreadyPaused);
    }
    if !f.bound || !f.observed {
        return Verdict::Vetoed(V::NotObserved);
    }
    // An agent holder is working; silence on it is never evidence.
    if !f.human_holder || !matches!(f.state, LiveState::Waiting | LiveState::Cold) {
        return Verdict::Vetoed(V::Working);
    }
    if f.blocked {
        return Verdict::Vetoed(V::Blocked);
    }
    match f.background {
        Background::Unreported => return Verdict::Vetoed(V::NeedsCount),
        Background::Total(n) if n > 0 => return Verdict::Vetoed(V::BackgroundRunning),
        Background::Total(_) => {}
    }
    if f.dispatch_in_flight {
        return Verdict::Vetoed(V::DispatchInFlight);
    }
    if f.draft_queued {
        return Verdict::Vetoed(V::DraftQueued);
    }
    if f.viewed {
        return Verdict::Vetoed(V::Viewed);
    }
    if f.silent_secs < idle_floor_secs {
        return Verdict::Vetoed(V::RecentlyActive);
    }
    // It is started again from its file: what is not in there would be gone.
    if !f.saved {
        return Verdict::Vetoed(V::NotSaved);
    }
    if f.age_secs < MIN_TERM_AGE_SECS {
        return Verdict::Vetoed(V::TooNew);
    }
    if f.since_resume_secs
        .is_some_and(|s| s < p.resume_immunity_secs)
    {
        return Verdict::Vetoed(V::RecentlyResumed);
    }
    if f.since_refusal_secs
        .is_some_and(|s| s < REFUSAL_COOLDOWN_SECS)
    {
        return Verdict::Vetoed(V::RecentlyRefused);
    }
    if !f.resume_ok {
        return Verdict::Vetoed(V::NoResume);
    }
    let gain = if swap_armed {
        f.anon_bytes.saturating_add(f.swap_bytes)
    } else {
        f.anon_bytes
    };
    if gain < p.min_gain_bytes {
        return Verdict::Vetoed(V::SmallGain);
    }
    let idle_minutes = f.silent_secs.max(0) as f64 / 60.0;
    Verdict::Eligible {
        gain_bytes: gain,
        score: gain as f64 * (1.0 + idle_minutes).ln(),
    }
}

/// One terminal with its verdict, in queue order.
#[derive(Debug, Clone, PartialEq)]
pub struct Ranked {
    pub id: String,
    pub harness: String,
    pub silent_secs: i64,
    pub anon_bytes: u64,
    pub verdict: Verdict,
}

/// Evaluate and order: eligible ones by score (ties: longer silence, then
/// id), then the vetoed ones by id. The same list feeds the pick and the
/// "next to pause" queue the operator sees.
pub fn rank(facts: &[Facts], p: &Params, idle_floor_secs: i64, swap_armed: bool) -> Vec<Ranked> {
    let mut out: Vec<Ranked> = facts
        .iter()
        .map(|f| Ranked {
            id: f.id.clone(),
            harness: f.harness.clone(),
            silent_secs: f.silent_secs,
            anon_bytes: f.anon_bytes,
            verdict: evaluate(f, p, idle_floor_secs, swap_armed),
        })
        .collect();
    out.sort_by(|a, b| {
        let score = |r: &Ranked| match r.verdict {
            Verdict::Eligible { score, .. } => Some(score),
            Verdict::Vetoed(_) => None,
        };
        match (score(a), score(b)) {
            (Some(x), Some(y)) => y
                .partial_cmp(&x)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.silent_secs.cmp(&a.silent_secs))
                .then_with(|| a.id.cmp(&b.id)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.id.cmp(&b.id),
        }
    });
    out
}

// ---------------------------------------------------------------------------
// The plan
// ---------------------------------------------------------------------------

/// What one tick decides.
#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    /// The policy may not act (see [`Hold`]).
    Hold(Hold),
    /// It may act and nothing is eligible: say so once, never touch a
    /// working session.
    NothingIdle,
    /// Pause this one.
    Pause {
        id: String,
        gain_bytes: u64,
        idle_secs: i64,
    },
}

/// The tick's decision, plus the queue that produced it.
pub fn plan(
    monitor: &Monitor,
    now: i64,
    daemon_started_unix: i64,
    p: &Params,
    recent_acts: &[i64],
    sample: &Sample,
    facts: &[Facts],
) -> (Plan, Vec<Ranked>) {
    let floor = monitor.idle_floor(now, p);
    let ranked = rank(facts, p, floor, sample.swap_armed(p));
    if let Err(h) = monitor.may_act(now, daemon_started_unix, p, recent_acts) {
        return (Plan::Hold(h), ranked);
    }
    let pick = match ranked.first() {
        Some(Ranked {
            id,
            silent_secs,
            verdict: Verdict::Eligible { gain_bytes, .. },
            ..
        }) => Some((id.clone(), *gain_bytes, *silent_secs)),
        _ => None,
    };
    match pick {
        Some((id, gain_bytes, idle_secs)) => (
            Plan::Pause {
                id,
                gain_bytes,
                idle_secs,
            },
            ranked,
        ),
        None => (Plan::NothingIdle, ranked),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * 1024 * 1024;

    fn p() -> Params {
        Params {
            mode: PauseMode::On,
            ..Params::default()
        }
    }

    fn tight_sample() -> Sample {
        Sample {
            psi_full_avg10: Some(45.0),
            psi_some_avg10: Some(50.0),
            swap_total_bytes: Some(32 * GIB),
            swap_free_bytes: Some(20 * GIB),
            mem_available_bytes: Some(2 * GIB),
            mem_total_bytes: None,
        }
    }

    fn calm_sample() -> Sample {
        Sample {
            psi_full_avg10: Some(1.0),
            psi_some_avg10: Some(2.0),
            swap_total_bytes: Some(32 * GIB),
            swap_free_bytes: Some(28 * GIB),
            mem_available_bytes: Some(20 * GIB),
            mem_total_bytes: None,
        }
    }

    fn facts(id: &str) -> Facts {
        Facts {
            id: id.to_string(),
            harness: "claude".to_string(),
            shell: false,
            bound: true,
            observed: true,
            human_holder: true,
            state: LiveState::Waiting,
            silent_secs: 3600,
            blocked: false,
            background: Background::Total(0),
            dispatch_in_flight: false,
            draft_queued: false,
            viewed: false,
            keep_running: false,
            paused_or_pausing: false,
            age_secs: 7200,
            since_resume_secs: None,
            since_refusal_secs: None,
            saved: true,
            resume_ok: true,
            anon_bytes: 4 * GIB,
            swap_bytes: 0,
        }
    }

    // ---- Sample ----------------------------------------------------------

    #[test]
    fn swap_alone_never_arms_and_no_swap_is_zero_percent() {
        let params = p();
        let swap_only = Sample {
            swap_total_bytes: Some(32 * GIB),
            swap_free_bytes: Some(4 * GIB),
            mem_available_bytes: Some(20 * GIB),
            ..Sample::default()
        };
        assert!(!swap_only.armed(&params), "swap high but memory plentiful");
        let both = Sample {
            mem_available_bytes: Some(2 * GIB),
            ..swap_only
        };
        assert!(both.armed(&params));
        assert!(both.swap_armed(&params));
        assert!(!both.calm(&params));
        assert!(swap_only.calm(&params), "a full swap alone is no pressure");
        let none = Sample {
            swap_total_bytes: Some(0),
            ..Sample::default()
        };
        assert_eq!(none.swap_pct(), Some(0.0));
        assert_eq!(Sample::default().swap_pct(), None);
    }

    /// The figures of a kill by systemd-oomd (2026-12-25): 53.8 of 67.2 GB of
    /// memory and 27.6 of 34.3 GB of swap in use, over 80% of both.
    #[test]
    fn it_arms_before_the_hosts_killer_acts_on_a_big_machine() {
        let killed = Sample {
            swap_total_bytes: Some(34_325_131_264),
            swap_free_bytes: Some(34_325_131_264 - 27_572_035_584),
            mem_available_bytes: Some(67_191_824_384 - 53_761_073_152),
            mem_total_bytes: Some(67_191_824_384),
            ..Sample::default()
        };
        assert!(killed.swap_armed(&p()));
        // The operator's own figure stands.
        let own = Params {
            arm_avail_bytes: Some(6 * GIB),
            ..p()
        };
        assert!(!killed.armed(&own));
        let small = Sample {
            mem_available_bytes: Some(5 * GIB),
            mem_total_bytes: Some(16 * GIB),
            ..killed
        };
        assert!(small.armed(&p()), "6 GiB at least");
    }

    #[test]
    fn each_arm_condition_arms_on_its_own() {
        let params = p();
        let a = Sample {
            psi_full_avg10: Some(30.0),
            ..Sample::default()
        };
        assert!(a.armed(&params) && !a.swap_armed(&params));
        let below = Sample {
            psi_full_avg10: Some(29.9),
            ..Sample::default()
        };
        assert!(!below.armed(&params));
        let c = Sample {
            psi_some_avg10: Some(60.0),
            psi_full_avg10: Some(15.0),
            ..Sample::default()
        };
        assert!(c.armed(&params));
        let c_missing_full = Sample {
            psi_some_avg10: Some(90.0),
            ..Sample::default()
        };
        assert!(!c_missing_full.armed(&params), "unknown full never arms");
    }

    #[test]
    fn a_blind_sample_is_blind_and_never_calm() {
        let params = p();
        assert!(Sample::default().is_blind());
        assert!(!Sample::default().calm(&params));
        assert!(calm_sample().calm(&params));
        let one_high = Sample {
            mem_available_bytes: Some(4 * GIB),
            ..calm_sample()
        };
        assert!(!one_high.calm(&params), "memory under 8 GiB is not calm");
    }

    // ---- Monitor ---------------------------------------------------------

    #[test]
    fn arming_needs_the_hold_time_and_a_blip_resets_it() {
        let params = p();
        let mut m = Monitor::new();
        assert_eq!(
            m.observe(0, &tight_sample(), &params).state,
            TermMemoryState::Rising
        );
        assert_eq!(
            m.observe(10, &tight_sample(), &params).state,
            TermMemoryState::Rising
        );
        // A calm sample breaks the hold.
        assert_eq!(
            m.observe(12, &calm_sample(), &params).state,
            TermMemoryState::Calm
        );
        assert_eq!(
            m.observe(20, &tight_sample(), &params).state,
            TermMemoryState::Rising
        );
        assert_eq!(
            m.observe(34, &tight_sample(), &params).state,
            TermMemoryState::Rising
        );
        let o = m.observe(35, &tight_sample(), &params);
        assert_eq!(o.state, TermMemoryState::Tight);
        assert!(o.changed);
        assert_eq!(m.tight_since(), Some(35));
    }

    #[test]
    fn disarming_needs_the_release_hold_and_is_sticky_in_between() {
        let params = p();
        let mut m = Monitor::new();
        m.observe(0, &tight_sample(), &params);
        m.observe(15, &tight_sample(), &params);
        assert_eq!(m.state(), TermMemoryState::Tight);
        // Middling pressure: not armed, not calm: still tight.
        let middling = Sample {
            psi_full_avg10: Some(20.0),
            ..calm_sample()
        };
        assert_eq!(
            m.observe(30, &middling, &params).state,
            TermMemoryState::Tight
        );
        assert_eq!(
            m.observe(40, &calm_sample(), &params).state,
            TermMemoryState::Tight
        );
        assert_eq!(
            m.observe(99, &calm_sample(), &params).state,
            TermMemoryState::Tight
        );
        let o = m.observe(100, &calm_sample(), &params);
        assert_eq!(o.state, TermMemoryState::Calm);
        assert!(o.changed);
        assert_eq!(m.tight_since(), None);
    }

    #[test]
    fn a_blind_sample_resets_the_state_but_keeps_the_brake() {
        let params = p();
        let mut m = Monitor::new();
        m.observe(0, &tight_sample(), &params);
        m.observe(15, &tight_sample(), &params);
        m.note_pause(20);
        m.note_pause(70);
        m.note_pause(120);
        let o = m.observe(300, &tight_sample(), &params);
        assert!(o.brake_engaged_now);
        let blind = m.observe(301, &Sample::default(), &params);
        assert_eq!(blind.state, TermMemoryState::Calm);
        assert!(blind.brake, "the brake clock survives a blind sample");
    }

    #[test]
    fn the_brake_engages_after_three_unrelieved_pauses_and_holds_thirty_minutes() {
        let params = p();
        let mut m = Monitor::new();
        m.observe(0, &tight_sample(), &params);
        m.observe(15, &tight_sample(), &params);
        m.note_pause(100);
        m.note_pause(150);
        m.note_pause(200);
        // Inside the 180 s window: no brake yet.
        assert!(!m.observe(300, &tight_sample(), &params).brake_engaged_now);
        let o = m.observe(380, &tight_sample(), &params);
        assert!(o.brake_engaged_now && o.brake);
        let long_ago = -10_000;
        assert_eq!(
            m.may_act(381, long_ago, &params, &[]).unwrap_err(),
            Hold::Brake
        );
        assert_eq!(
            m.may_act(380 + BRAKE_SECS - 1, long_ago, &params, &[])
                .unwrap_err(),
            Hold::Brake
        );
        assert!(m.may_act(380 + BRAKE_SECS, long_ago, &params, &[]).is_ok());
    }

    #[test]
    fn an_act_that_paused_nothing_never_feeds_the_brake() {
        let params = p();
        let mut m = Monitor::new();
        m.observe(0, &tight_sample(), &params);
        m.observe(15, &tight_sample(), &params);
        for t in [100, 150, 200, 250] {
            m.note_act(t);
        }
        assert!(!m.observe(600, &tight_sample(), &params).brake_engaged_now);
    }

    #[test]
    fn may_act_orders_its_holds() {
        let mut params = p();
        let mut m = Monitor::new();
        m.observe(0, &tight_sample(), &params);
        m.observe(15, &tight_sample(), &params);
        assert_eq!(m.may_act(1000, 0, &params, &[]), Ok(()));
        // Boot grace comes before everything but off.
        assert_eq!(m.may_act(100, 0, &params, &[]), Err(Hold::BootGrace));
        params.mode = PauseMode::Off;
        assert_eq!(m.may_act(1000, 0, &params, &[]), Err(Hold::Off));
        params.mode = PauseMode::DryRun;
        assert_eq!(
            m.may_act(1000, 0, &params, &[]),
            Ok(()),
            "dry run decides too"
        );
        // Not tight.
        let calm = Monitor::new();
        assert_eq!(calm.may_act(1000, 0, &params, &[]), Err(Hold::NotTight));
        // Settle.
        m.note_act(1000);
        assert_eq!(m.may_act(1030, 0, &params, &[]), Err(Hold::Settling));
        assert_eq!(m.may_act(1045, 0, &params, &[]), Ok(()));
    }

    #[test]
    fn the_rate_cap_counts_a_rolling_hour() {
        let params = p();
        let mut m = Monitor::new();
        m.observe(0, &tight_sample(), &params);
        m.observe(15, &tight_sample(), &params);
        let now = 10_000;
        let six: Vec<i64> = (0..6).map(|i| now - 100 - i * 500).collect();
        assert_eq!(m.may_act(now, 0, &params, &six), Err(Hold::RateCap));
        let five_and_an_old_one: Vec<i64> = vec![
            now - 100,
            now - 600,
            now - 1100,
            now - 1600,
            now - 2100,
            now - RATE_WINDOW_SECS - 1,
        ];
        assert_eq!(m.may_act(now, 0, &params, &five_and_an_old_one), Ok(()));
    }

    #[test]
    fn escalation_lowers_the_idle_floor_after_unrelieved_pressure() {
        let params = p();
        let mut m = Monitor::new();
        m.observe(0, &tight_sample(), &params);
        m.observe(15, &tight_sample(), &params);
        assert_eq!(m.idle_floor(15 + 299, &params), 1800);
        assert_eq!(m.idle_floor(15 + 300, &params), 600);
        let calm = Monitor::new();
        assert_eq!(calm.idle_floor(99_999, &params), 1800);
    }

    // ---- eligibility: one case per veto ----------------------------------

    fn veto_of(f: &Facts) -> Option<TermPauseVeto> {
        evaluate(f, &p(), 1800, false).veto()
    }

    #[test]
    fn a_plain_idle_claude_terminal_is_eligible() {
        let v = evaluate(&facts("a"), &p(), 1800, false);
        assert!(matches!(v, Verdict::Eligible { gain_bytes, .. } if gain_bytes == 4 * GIB));
    }

    #[test]
    fn every_veto_has_a_case() {
        use TermPauseVeto as V;
        let mut f = facts("a");
        f.shell = true;
        assert_eq!(veto_of(&f), Some(V::Shell));

        let mut f = facts("a");
        f.keep_running = true;
        assert_eq!(veto_of(&f), Some(V::KeepRunning));

        let mut f = facts("a");
        f.paused_or_pausing = true;
        assert_eq!(veto_of(&f), Some(V::AlreadyPaused));

        let mut f = facts("a");
        f.bound = false;
        assert_eq!(veto_of(&f), Some(V::NotObserved), "no verified binding");

        let mut f = facts("a");
        f.observed = false;
        assert_eq!(veto_of(&f), Some(V::NotObserved), "a Presumed row");

        let mut f = facts("a");
        f.human_holder = false;
        f.state = LiveState::Stalled;
        assert_eq!(veto_of(&f), Some(V::Working), "an agent holder, stalled");

        let mut f = facts("a");
        f.human_holder = false;
        f.state = LiveState::PresumedEnded;
        assert_eq!(
            veto_of(&f),
            Some(V::Working),
            "silence on an agent is no evidence"
        );

        let mut f = facts("a");
        f.state = LiveState::Working;
        assert_eq!(veto_of(&f), Some(V::Working));

        let mut f = facts("a");
        f.state = LiveState::Finished;
        assert_eq!(veto_of(&f), Some(V::Working));

        let mut f = facts("a");
        f.blocked = true;
        assert_eq!(veto_of(&f), Some(V::Blocked));

        let mut f = facts("a");
        f.background = Background::Unreported;
        assert_eq!(veto_of(&f), Some(V::NeedsCount));

        let mut f = facts("a");
        f.background = Background::Total(1);
        assert_eq!(veto_of(&f), Some(V::BackgroundRunning));

        let mut f = facts("a");
        f.dispatch_in_flight = true;
        assert_eq!(veto_of(&f), Some(V::DispatchInFlight));

        let mut f = facts("a");
        f.draft_queued = true;
        assert_eq!(veto_of(&f), Some(V::DraftQueued));

        let mut f = facts("a");
        f.viewed = true;
        assert_eq!(veto_of(&f), Some(V::Viewed));

        let mut f = facts("a");
        f.silent_secs = 1799;
        assert_eq!(veto_of(&f), Some(V::RecentlyActive));

        let mut f = facts("a");
        f.saved = false;
        assert_eq!(veto_of(&f), Some(V::NotSaved));

        let mut f = facts("a");
        f.age_secs = MIN_TERM_AGE_SECS - 1;
        assert_eq!(veto_of(&f), Some(V::TooNew));

        let mut f = facts("a");
        f.since_resume_secs = Some(3599);
        assert_eq!(veto_of(&f), Some(V::RecentlyResumed));

        let mut f = facts("a");
        f.since_refusal_secs = Some(REFUSAL_COOLDOWN_SECS - 1);
        assert_eq!(veto_of(&f), Some(V::RecentlyRefused));
        f.since_refusal_secs = Some(REFUSAL_COOLDOWN_SECS);
        assert_eq!(veto_of(&f), None, "eligible again after the cool-down");

        let mut f = facts("a");
        f.resume_ok = false;
        assert_eq!(veto_of(&f), Some(V::NoResume));

        let mut f = facts("a");
        f.anon_bytes = 100 * 1024 * 1024;
        assert_eq!(veto_of(&f), Some(V::SmallGain));
    }

    #[test]
    fn the_idle_boundary_and_the_immunity_boundary_are_inclusive() {
        let mut f = facts("a");
        f.silent_secs = 1800;
        assert!(veto_of(&f).is_none());
        f.since_resume_secs = Some(3600);
        assert!(veto_of(&f).is_none());
        f.age_secs = MIN_TERM_AGE_SECS;
        assert!(veto_of(&f).is_none());
    }

    #[test]
    fn cold_is_as_eligible_as_waiting() {
        let mut f = facts("a");
        f.state = LiveState::Cold;
        assert!(veto_of(&f).is_none());
    }

    #[test]
    fn only_claude_and_omp_are_automatic() {
        let set: std::collections::BTreeSet<&str> = crate::sessions::HARNESSES
            .iter()
            .copied()
            .filter(|h| reports_background(h))
            .collect();
        assert_eq!(
            set,
            ["claude", "omp"].into_iter().collect(),
            "operator ruling: claude and omp together, the rest by hand"
        );
        for h in ["codex", "grok", "opencode", "kimi", "shell", ""] {
            assert!(!reports_background(h), "{h}");
        }
    }

    #[test]
    fn background_gating_table() {
        // claude: absent = zero in flight.
        assert_eq!(
            background_for("claude", Some(true), false, None),
            Background::Total(0)
        );
        assert_eq!(
            background_for("claude", None, false, Some(2)),
            Background::Total(2)
        );
        // omp: only a count the beat vouched for.
        assert_eq!(
            background_for("omp", Some(true), true, None),
            Background::Total(0),
            "omp known zero is eligible"
        );
        assert_eq!(
            background_for("omp", Some(true), true, Some(4)),
            Background::Total(4),
            "omp known four is vetoed downstream"
        );
        assert_eq!(
            background_for("omp", Some(true), false, None),
            Background::Unreported,
            "omp unknown is never eligible"
        );
        assert_eq!(
            background_for("omp", Some(true), false, Some(4)),
            Background::Unreported
        );
        // the runner's own word wins when it says no.
        assert_eq!(
            background_for("claude", Some(false), true, None),
            Background::Unreported
        );
        // everything else: manual only.
        for h in ["codex", "grok", "opencode"] {
            assert_eq!(
                background_for(h, Some(true), true, Some(0)),
                Background::Unreported,
                "{h}"
            );
        }
    }

    #[test]
    fn swap_armed_counts_swap_toward_the_gain() {
        let mut f = facts("a");
        f.anon_bytes = 100 * 1024 * 1024;
        f.swap_bytes = 2 * GIB;
        assert_eq!(
            evaluate(&f, &p(), 1800, false).veto(),
            Some(TermPauseVeto::SmallGain)
        );
        assert!(evaluate(&f, &p(), 1800, true).veto().is_none());
    }

    // ---- ranking ----------------------------------------------------------

    #[test]
    fn ranking_prefers_big_and_long_idle_and_puts_vetoed_last() {
        let mut big = facts("big");
        big.anon_bytes = 12 * GIB;
        big.silent_secs = 2000;
        let mut old = facts("old");
        old.anon_bytes = 4 * GIB;
        old.silent_secs = 50_000;
        let mut small = facts("small");
        small.anon_bytes = GIB;
        let mut pinned = facts("pinned");
        pinned.keep_running = true;
        pinned.anon_bytes = 40 * GIB;
        let r = rank(&[pinned, small, old, big], &p(), 1800, false);
        let ids: Vec<&str> = r.iter().map(|x| x.id.as_str()).collect();
        // big: 12 GiB * ln(34.3) ~ 42.4; old: 4 GiB * ln(834.3) ~ 26.9
        assert_eq!(ids, vec!["big", "old", "small", "pinned"]);
        assert_eq!(r[3].verdict.veto(), Some(TermPauseVeto::KeepRunning));
    }

    #[test]
    fn ties_break_on_longer_silence_then_id() {
        let mut a = facts("b");
        a.silent_secs = 4000;
        let mut b = facts("a");
        b.silent_secs = 4000;
        let r = rank(&[a.clone(), b.clone()], &p(), 1800, false);
        assert_eq!(r[0].id, "a");
        let mut c = facts("z");
        c.anon_bytes = a.anon_bytes;
        c.silent_secs = 4000;
        // Same inputs, so same score; id decides.
        let r = rank(&[c, a], &p(), 1800, false);
        assert_eq!(r[0].id, "b");
    }

    // ---- plan -------------------------------------------------------------

    fn tight_monitor(params: &Params) -> Monitor {
        let mut m = Monitor::new();
        m.observe(0, &tight_sample(), params);
        m.observe(15, &tight_sample(), params);
        assert_eq!(m.state(), TermMemoryState::Tight);
        m
    }

    #[test]
    fn plan_picks_the_best_eligible_and_names_it() {
        let params = p();
        let m = tight_monitor(&params);
        let mut big = facts("big");
        big.anon_bytes = 9 * GIB;
        let (plan, ranked) = plan(
            &m,
            1000,
            0,
            &params,
            &[],
            &tight_sample(),
            &[facts("a"), big],
        );
        assert_eq!(ranked.len(), 2);
        match plan {
            Plan::Pause {
                id,
                gain_bytes,
                idle_secs,
            } => {
                assert_eq!(id, "big");
                assert_eq!(gain_bytes, 9 * GIB);
                assert_eq!(idle_secs, 3600);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn plan_says_nothing_idle_and_never_picks_a_vetoed_one() {
        let params = p();
        let m = tight_monitor(&params);
        let mut working = facts("w");
        working.human_holder = false;
        working.state = LiveState::Working;
        let (plan_out, _) = plan(&m, 1000, 0, &params, &[], &tight_sample(), &[working]);
        assert_eq!(plan_out, Plan::NothingIdle);
        let (empty, _) = plan(&m, 1000, 0, &params, &[], &tight_sample(), &[]);
        assert_eq!(empty, Plan::NothingIdle);
    }

    #[test]
    fn plan_holds_while_the_policy_may_not_act_but_still_ranks() {
        let params = p();
        let m = tight_monitor(&params);
        let (plan_out, ranked) = plan(&m, 100, 0, &params, &[], &tight_sample(), &[facts("a")]);
        assert_eq!(plan_out, Plan::Hold(Hold::BootGrace));
        assert_eq!(ranked.len(), 1, "the queue is shown even while holding");
    }

    /// Runs the daemon's tick order (observe, plan, settle clock, result row)
    /// over one hour of constant pressure. The runner refuses every id in
    /// `refuse`; any other terminal is paused. A plan takes 25 s to finish.
    /// Returns the planned `(second, id)` pairs and when the brake engaged.
    fn an_hour_of_pressure(refuse: &[&str]) -> (Vec<(i64, String)>, Option<i64>) {
        use crate::terminal_pause::ledger::{Folded, Kind, Phase, Row};
        use crate::terminal_pause::wire::TermEndedBy;
        let params = Params {
            max_per_hour: 60,
            ..p()
        };
        let long_ago = -10_000;
        let mut m = Monitor::new();
        let mut ledger = Folded::default();
        let mut open: Option<(i64, String)> = None;
        let mut plans = Vec::new();
        let mut braked = None;
        for now in (0..RATE_WINDOW_SECS).step_by(5) {
            if let Some((_, id)) = open.take_if(|(due, _)| *due <= now) {
                let kind = if refuse.contains(&id.as_str()) {
                    Kind::PauseFailed
                } else {
                    m.note_pause(now);
                    Kind::Pause
                };
                let mut row = Row::new(kind, &id, now);
                row.by = Some(TermEndedBy::Policy);
                ledger.apply(&row);
            }
            if m.observe(now, &tight_sample(), &params).brake_engaged_now {
                braked.get_or_insert(now);
            }
            let all: Vec<Facts> = (0..12u64)
                .map(|i| {
                    let mut f = facts(&format!("t{i:02}"));
                    // t00 always has the best score.
                    f.anon_bytes = (20 - i) * GIB;
                    let rec = ledger.get(&f.id);
                    f.paused_or_pausing = rec.is_some_and(|r| r.phase != Phase::Live);
                    f.since_refusal_secs = rec.and_then(|r| r.refused_at).map(|at| now - at);
                    f
                })
                .collect();
            let recent = ledger.recent_policy_acts(now, RATE_WINDOW_SECS);
            if let (Plan::Pause { id, .. }, None) = (
                plan(&m, now, long_ago, &params, &recent, &tight_sample(), &all).0,
                &open,
            ) {
                m.note_act(now);
                plans.push((now, id.clone()));
                open = Some((now + 25, id));
            }
        }
        (plans, braked)
    }

    #[test]
    fn three_unrelieved_pauses_then_the_brake_and_no_fourth_pause() {
        let (plans, braked) = an_hour_of_pressure(&[]);
        let braked = braked.expect("the brake engages");
        let before: Vec<&str> = plans
            .iter()
            .filter(|(at, _)| *at <= braked)
            .map(|(_, id)| id.as_str())
            .collect();
        assert_eq!(before, ["t00", "t01", "t02"], "{plans:?}");
        // The third pause finished 25 s after it was planned.
        assert_eq!(braked, plans[2].0 + 25 + BRAKE_WINDOW_SECS);
        assert!(plans[3..].iter().all(|(at, _)| *at >= braked + BRAKE_SECS));
    }

    #[test]
    fn a_refused_terminal_does_not_keep_the_others_from_being_paused() {
        let (plans, braked) = an_hour_of_pressure(&["t00"]);
        let first: Vec<&str> = plans.iter().take(4).map(|(_, id)| id.as_str()).collect();
        assert_eq!(first, ["t00", "t01", "t02", "t03"], "{plans:?}");
        // The refusal freed nothing: three real pauses follow before the brake.
        assert!(braked.is_some_and(|at| at > plans[3].0));
        let tries: Vec<i64> = plans
            .iter()
            .filter(|(_, id)| id == "t00")
            .map(|(at, _)| *at)
            .collect();
        assert!(
            tries
                .windows(2)
                .all(|w| w[1] - w[0] >= REFUSAL_COOLDOWN_SECS),
            "{tries:?}"
        );
    }

    #[test]
    fn refusals_alone_never_engage_the_brake() {
        let all: Vec<String> = (0..12).map(|i| format!("t{i:02}")).collect();
        let refuse: Vec<&str> = all.iter().map(String::as_str).collect();
        let (plans, braked) = an_hour_of_pressure(&refuse);
        assert_eq!(braked, None);
        let tried: std::collections::BTreeSet<&str> =
            plans.iter().map(|(_, id)| id.as_str()).collect();
        assert_eq!(tried.len(), 12, "every terminal gets its try: {plans:?}");
    }

    #[test]
    fn escalation_in_a_plan_after_boot_grace() {
        let params = p();
        let mut m = Monitor::new();
        m.observe(1000, &tight_sample(), &params);
        m.observe(1015, &tight_sample(), &params);
        let mut f = facts("a");
        f.silent_secs = 900;
        let (not_yet, _) = plan(
            &m,
            1015 + 299,
            0,
            &params,
            &[],
            &tight_sample(),
            &[f.clone()],
        );
        assert_eq!(not_yet, Plan::NothingIdle);
        let (escalated, _) = plan(&m, 1015 + 300, 0, &params, &[], &tight_sample(), &[f]);
        assert!(matches!(escalated, Plan::Pause { .. }), "{escalated:?}");
    }

    #[test]
    fn dry_run_plans_like_on() {
        let mut params = p();
        params.mode = PauseMode::DryRun;
        let m = tight_monitor(&params);
        let (plan_out, _) = plan(&m, 1000, 0, &params, &[], &tight_sample(), &[facts("a")]);
        assert!(matches!(plan_out, Plan::Pause { .. }));
    }

    #[test]
    fn mode_off_holds_everything() {
        let mut params = p();
        params.mode = PauseMode::Off;
        let m = tight_monitor(&params);
        let (plan_out, _) = plan(&m, 1000, 0, &params, &[], &tight_sample(), &[facts("a")]);
        assert_eq!(plan_out, Plan::Hold(Hold::Off));
    }
}
