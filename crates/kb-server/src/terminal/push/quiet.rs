//! Quiet hours: the hours of the day in which a device is told nothing, what is
//! kept for it meanwhile, and the one message at their end.
//!
//! The hours are the operator's and the same for every device; the clock they
//! are read on is the device's own ([`Device::zone`]), summer time included. A
//! device can be left out of them ([`Device::always`]).
//!
//! Nothing here reads a clock, a file or the registry: the moment and the
//! [`Facts`] are given.

use std::collections::{HashMap, HashSet};

use jiff::civil::Date;
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{Span, Timestamp};
use serde::{Deserialize, Serialize};

use super::store::Device;
use super::{Kind, TermPushQuiet, TermPushQuietWrite};

/// Most entries kept for one device; the oldest go.
pub(crate) const MAX_HELD: usize = 200;
/// The message at the end comes at most this late (the daemon was down, or the
/// push service was not reached); after that it is not sent.
pub(super) const LATE_SECS: i64 = 3 * 3600;
/// Most names in that message.
const MAX_NAMES: usize = 3;
const DAY_MINUTES: u16 = 24 * 60;
const STEP_MINUTES: u16 = 15;

impl Default for TermPushQuiet {
    /// Off; the hours are what the page offers first.
    fn default() -> Self {
        TermPushQuiet {
            rev: 0,
            on: false,
            from: 23 * 60,
            to: 7 * 60,
            questions: false,
        }
    }
}

pub(super) fn check(new: &TermPushQuietWrite) -> Result<(), &'static str> {
    let ok = |minutes: u16| minutes < DAY_MINUTES && minutes.is_multiple_of(STEP_MINUTES);
    if !ok(new.from) || !ok(new.to) {
        return Err("`from` and `to` are minutes after midnight, in steps of 15, below 1440");
    }
    if new.from == new.to {
        return Err("`from` and `to` must differ");
    }
    Ok(())
}

/// The name as it is kept, when this daemon knows the zone.
pub(super) fn known_zone(name: Option<String>) -> Option<String> {
    name.filter(|n| TimeZone::get(n).is_ok())
}

// ---------------------------------------------------------------------------
// The hours
// ---------------------------------------------------------------------------

/// The first moment at which the clock shows this time or, when it skips it,
/// the end of the gap.
fn first_at(zone: &TimeZone, day: Date, minutes: u16) -> Option<i64> {
    let (hour, minute) = (minutes / 60, minutes % 60);
    let mut at = day.at(hour.try_into().ok()?, minute.try_into().ok()?, 0, 0);
    // A zone that moved across the date line skipped a whole day.
    for _ in 0..=2 * DAY_MINUTES / STEP_MINUTES {
        let shown = zone.to_ambiguous_timestamp(at);
        if !matches!(shown.offset(), AmbiguousOffset::Gap { .. }) {
            return Some(shown.earlier().ok()?.as_second());
        }
        at = at.checked_add(Span::new().minutes(STEP_MINUTES)).ok()?;
    }
    None
}

/// The end of the hours `now` lies in. They are a span between two moments, not
/// a look at the clock: the hour that comes twice in autumn begins no second one.
fn window_end(zone: &TimeZone, from: u16, to: u16, now_unix: i64) -> Option<i64> {
    let now = Timestamp::from_second(now_unix).ok()?;
    let today = zone.to_datetime(now).date();
    [today.yesterday().ok()?, today]
        .into_iter()
        .find_map(|day| {
            let last = if from < to { day } else { day.tomorrow().ok()? };
            let end = first_at(zone, last, to)?;
            (first_at(zone, day, from)?..end)
                .contains(&now_unix)
                .then_some(end)
        })
}

/// When the quiet hours this device is in end; `None` while it is in none.
pub(super) fn until(rule: &TermPushQuiet, device: &Device, now_unix: i64) -> Option<i64> {
    if !rule.on || device.always {
        return None;
    }
    let zone = device.zone.as_deref().and_then(|z| TimeZone::get(z).ok());
    // Registered before zones were kept: the daemon's own clock.
    let zone = zone.unwrap_or_else(TimeZone::system);
    window_end(&zone, rule.from, rule.to, now_unix)
}

/// Of the devices that want this kind: those that are told now, and the ids of
/// those for which it is kept, each with the end of its quiet hours. One in its
/// quiet hours is in neither when the kind is not kept.
pub(super) fn split(
    rule: &TermPushQuiet,
    kind: Kind,
    devices: Vec<Device>,
    now_unix: i64,
) -> (Vec<Device>, Vec<(String, i64)>) {
    let rings = kind == Kind::Asks && rule.questions;
    let mut told = Vec::new();
    let mut kept = Vec::new();
    for device in devices.into_iter().filter(|d| kind.wanted_by(d)) {
        match until(rule, &device, now_unix).filter(|_| !rings) {
            Some(end) if kind.is_kept() => kept.push((device.id, end)),
            Some(_) => {}
            None => told.push(device),
        }
    }
    (told, kept)
}

// ---------------------------------------------------------------------------
// What is kept
// ---------------------------------------------------------------------------

/// Something a device was not told. Ids, a kind and a time, never a name or any
/// other text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Held {
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub at_unix: i64,
}

/// Keep one more. Of one terminal only the newest: five turns that ended in it
/// are one terminal that finished, and a question ends with the turn after it.
/// That a session is not saved is said once, that a launch went wrong is not
/// about the turn, and neither is what an agent told: none of them takes the
/// place of another thing, or loses its own.
pub(super) fn keep(held: &mut Vec<Held>, new: Held) {
    let about = |kind: Kind| match kind {
        Kind::Notstarted | Kind::Unsent => 0,
        Kind::Unsaved => 1,
        Kind::Told => 2,
        _ => 3,
    };
    held.retain(|h| match &new.term {
        Some(_) => h.term != new.term || about(h.kind) != about(new.kind),
        None => h.term.is_some() || h.kind != new.kind,
    });
    held.push(new);
    let over = held.len().saturating_sub(MAX_HELD);
    held.drain(..over);
}

/// How a session stands.
#[derive(Debug, Clone, Copy)]
pub(super) struct Stand {
    pub asks: bool,
    /// Its turn is over and it asks nothing.
    pub rests: bool,
}

/// What is known now of the things that were kept.
#[derive(Debug, Default)]
pub(super) struct Facts {
    /// By session. One that is missing did nothing since the daemon started.
    pub sessions: HashMap<String, Stand>,
    /// By session: the operator's last look, in epoch milliseconds.
    pub looks: HashMap<String, i64>,
    /// The terminals that run; `None` when that was not asked or not answered.
    pub running: Option<HashSet<String>>,
    /// The terminals that ended with the machine and can be reopened.
    pub reopen: usize,
    /// A timed launch went wrong and nobody has read that yet.
    pub timer: bool,
}

impl Facts {
    /// Whether it is still news: not answered, not looked at, not over.
    fn holds(&self, held: &Held) -> bool {
        match held.kind {
            Kind::Asks | Kind::Finished | Kind::Limit | Kind::Failed => {}
            Kind::Unsaved | Kind::Told => {}
            Kind::Restarted => return self.reopen > 0,
            Kind::Notstarted | Kind::Unsent => return self.timer,
            // Kept by an earlier daemon.
            Kind::Memory | Kind::Merged => return false,
            Kind::Test | Kind::Quiet | Kind::Unknown => return false,
        }
        if let (Some(running), Some(term)) = (&self.running, &held.term) {
            if !running.contains(term) {
                return false;
            }
        }
        let Some(session) = &held.session else {
            return true;
        };
        if self
            .looks
            .get(session)
            .is_some_and(|look| *look >= held.at_unix * 1000)
        {
            return false;
        }
        match self.sessions.get(session) {
            // What an agent told is news until it was looked at, also while it
            // works on.
            Some(_) if matches!(held.kind, Kind::Unsaved | Kind::Told) => true,
            Some(stand) if held.kind == Kind::Asks => stand.asks,
            Some(stand) => stand.rests,
            None => true,
        }
    }
}

/// What is to be done about what is kept for one device.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// It is quiet there until `until`; `gone` is news no longer.
    Wait { gone: Vec<Held>, until: i64 },
    /// The hours are over and this is still news.
    Tell(Vec<Held>),
    /// Nothing is left, or it is too late to say it.
    Forget,
}

pub(super) fn step(rule: &TermPushQuiet, device: &Device, facts: &Facts, now_unix: i64) -> Step {
    let (left, gone): (Vec<Held>, Vec<Held>) =
        device.held.iter().cloned().partition(|h| facts.holds(h));
    if let Some(until) = until(rule, device, now_unix) {
        return Step::Wait { gone, until };
    }
    let late = device
        .quiet_until
        .is_some_and(|end| now_unix - end >= LATE_SECS);
    if late || left.is_empty() {
        Step::Forget
    } else {
        Step::Tell(left)
    }
}

/// The one message at the end of the quiet hours: how many terminals finished,
/// how many ask, how many can be reopened, and up to three names.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub(super) struct Digest {
    v: u8,
    kind: Kind,
    /// Only when it is about one terminal alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    term: Option<String>,
    finished: usize,
    asks: usize,
    reopen: usize,
    /// How many terminals' sessions are not saved.
    #[serde(skip_serializing_if = "is_zero")]
    unsaved: usize,
    /// How many stopped on a limit or an error.
    #[serde(skip_serializing_if = "is_zero")]
    stopped: usize,
    /// How many have a line for the operator. The page shows it: a text is
    /// never kept.
    #[serde(skip_serializing_if = "is_zero")]
    told: usize,
    /// A timed launch went wrong. The page says which and why.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    timer: bool,
    names: Vec<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Digest {
    pub(super) fn of(left: &[Held], reopen: usize, name: impl Fn(&Held) -> String) -> Self {
        let restarted = left.iter().any(|h| h.kind == Kind::Restarted);
        let timer = left
            .iter()
            .any(|h| matches!(h.kind, Kind::Notstarted | Kind::Unsent));
        let mut terms: Vec<&Held> = left
            .iter()
            .filter(|h| {
                matches!(
                    h.kind,
                    Kind::Asks
                        | Kind::Finished
                        | Kind::Told
                        | Kind::Limit
                        | Kind::Failed
                        | Kind::Unsaved
                )
            })
            .collect();
        // Who asks is named first, then whose session is not saved. A terminal
        // counts once, as the first of these it is: one that told something and
        // then finished has told something.
        let rank = |kind: Kind| match kind {
            Kind::Asks => 0,
            Kind::Unsaved => 1,
            Kind::Limit | Kind::Failed => 2,
            Kind::Told => 3,
            _ => 4,
        };
        terms.sort_by_key(|h| (rank(h.kind), h.at_unix));
        let mut seen = HashSet::new();
        terms.retain(|h| h.term.is_none() || seen.insert(&h.term));
        let of_kind = |kind: Kind| terms.iter().filter(|h| h.kind == kind).count();
        let (asks, unsaved) = (of_kind(Kind::Asks), of_kind(Kind::Unsaved));
        let stopped = of_kind(Kind::Limit) + of_kind(Kind::Failed);
        let told = of_kind(Kind::Told);
        Digest {
            v: 1,
            kind: Kind::Quiet,
            term: match terms.as_slice() {
                [one] if !restarted && !timer => one.term.clone(),
                _ => None,
            },
            finished: terms.len() - asks - unsaved - stopped - told,
            asks,
            unsaved,
            stopped,
            told,
            reopen: if restarted { reopen } else { 0 },
            timer,
            names: terms.iter().take(MAX_NAMES).map(|h| name(h)).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::store::tests::{AUTH, P256DH};
    use super::*;

    const ROME: &str = "Europe/Rome";

    fn at(rfc3339: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(rfc3339)
            .unwrap()
            .timestamp()
    }

    fn night() -> TermPushQuiet {
        TermPushQuiet {
            on: true,
            ..TermPushQuiet::default()
        }
    }

    fn hours(from: (u16, u16), to: (u16, u16)) -> TermPushQuiet {
        TermPushQuiet {
            from: from.0 * 60 + from.1,
            to: to.0 * 60 + to.1,
            ..night()
        }
    }

    fn device(id: &str, zone: Option<&str>) -> Device {
        Device {
            id: id.into(),
            name: "Synthetic phone".into(),
            endpoint: "https://push.example.net/a".into(),
            p256dh: P256DH.into(),
            auth: AUTH.into(),
            finished: true,
            created_unix: 1,
            zone: zone.map(String::from),
            always: false,
            quiet_until: None,
            held: Vec::new(),
        }
    }

    fn held(kind: Kind, n: u8, at_unix: i64) -> Held {
        Held {
            kind,
            term: Some(format!("t{n}")),
            session: Some(format!("s{n}")),
            at_unix,
        }
    }

    fn in_rome(rule: &TermPushQuiet, when: &str) -> Option<i64> {
        until(rule, &device("d", Some(ROME)), at(when))
    }

    #[test]
    fn the_hours_go_over_midnight_and_end_on_the_minute() {
        let end = Some(at("2026-12-26T07:00:00+01:00"));
        for (when, want) in [
            ("2026-12-25T22:59:59+01:00", None),
            ("2026-12-25T23:00:00+01:00", end),
            ("2026-12-26T00:00:00+01:00", end),
            ("2026-12-26T06:59:59+01:00", end),
            ("2026-12-26T07:00:00+01:00", None),
        ] {
            assert_eq!(in_rome(&night(), when), want, "{when}");
        }
        let noon = hours((13, 0), (14, 30));
        let end = Some(at("2026-12-25T14:30:00+01:00"));
        for (when, want) in [
            ("2026-12-25T12:59:59+01:00", None),
            ("2026-12-25T13:00:00+01:00", end),
            ("2026-12-25T14:30:00+01:00", None),
            ("2026-12-26T00:30:00+01:00", None),
        ] {
            assert_eq!(in_rome(&noon, when), want, "{when}");
        }
    }

    #[test]
    fn the_night_of_a_clock_change_ends_at_the_same_hour() {
        // Spring: seven hours long.
        let end = Some(at("2026-03-29T07:00:00+02:00"));
        assert_eq!(in_rome(&night(), "2026-03-28T23:00:00+01:00"), end);
        assert_eq!(in_rome(&night(), "2026-03-29T06:59:59+02:00"), end);
        assert_eq!(in_rome(&night(), "2026-03-29T07:00:00+02:00"), None);
        // Autumn: nine.
        let end = Some(at("2026-10-25T07:00:00+01:00"));
        assert_eq!(in_rome(&night(), "2026-10-24T23:00:00+02:00"), end);
        assert_eq!(in_rome(&night(), "2026-10-25T06:59:59+01:00"), end);
        assert_eq!(in_rome(&night(), "2026-10-25T07:00:00+01:00"), None);
    }

    #[test]
    fn an_end_the_clock_skips_or_shows_twice_is_one_moment() {
        let rule = hours((23, 0), (2, 30));
        // 02:30 does not exist: it ends when the clock goes on, at 03:00.
        assert_eq!(
            in_rome(&rule, "2026-03-29T01:59:00+01:00"),
            Some(at("2026-03-29T03:00:00+02:00"))
        );
        assert_eq!(in_rome(&rule, "2026-03-29T03:00:00+02:00"), None);
        // 02:30 comes twice: it ends at the first, and 02:15 is not quiet again.
        assert_eq!(
            in_rome(&rule, "2026-10-25T02:15:00+02:00"),
            Some(at("2026-10-25T02:30:00+02:00"))
        );
        assert_eq!(in_rome(&rule, "2026-10-25T02:15:00+01:00"), None);
    }

    #[test]
    fn each_device_has_the_night_of_its_own_zone() {
        let devices = || {
            vec![
                device("d_rome", Some(ROME)),
                device("d_york", Some("America/New_York")),
            ]
        };
        let ids = |told: &[Device]| told.iter().map(|d| d.id.clone()).collect::<Vec<_>>();
        let (told, kept) = split(
            &night(),
            Kind::Finished,
            devices(),
            at("2026-12-25T03:00:00+01:00"),
        );
        assert_eq!(ids(&told), ["d_york"]);
        let end = at("2026-12-25T07:00:00+01:00");
        assert_eq!(kept, [("d_rome".to_string(), end)]);
        let (told, kept) = split(
            &night(),
            Kind::Finished,
            devices(),
            at("2026-12-25T07:00:00+01:00"),
        );
        assert_eq!(ids(&told), ["d_rome"]);
        let end = at("2026-12-25T07:00:00-05:00");
        assert_eq!(kept, [("d_york".to_string(), end)]);
    }

    /// An entry of before, or a zone this daemon does not know.
    #[test]
    fn without_a_zone_the_daemons_clock_counts() {
        assert_eq!(known_zone(Some("Synthetic/Nowhere".into())), None);
        assert_eq!(known_zone(Some(ROME.into())).as_deref(), Some(ROME));
        let day = at("2026-12-25T00:00:00Z");
        for zone in [None, Some("Synthetic/Nowhere")] {
            // Wherever the test runs: eight of the twenty-four hours.
            let quiet = (0..96_i64)
                .filter(|n| until(&night(), &device("d", zone), day + n * 900).is_some())
                .count();
            assert_eq!(quiet, 32);
        }
    }

    #[test]
    fn who_is_told_at_night() {
        let when = at("2026-12-25T03:00:00+01:00");
        let phone = || device("d", Some(ROME));
        let told = |rule: &TermPushQuiet, kind: Kind, device: Device| {
            let (told, kept) = split(rule, kind, vec![device], when);
            assert!(told.len() + kept.len() <= 1);
            (told.len(), kept.len())
        };
        assert_eq!(told(&night(), Kind::Asks, phone()), (0, 1));
        assert_eq!(told(&night(), Kind::Finished, phone()), (0, 1));
        assert_eq!(told(&night(), Kind::Told, phone()), (0, 1));
        // Never set: off.
        let off = TermPushQuiet::default();
        assert_eq!(told(&off, Kind::Asks, phone()), (1, 0));
        let always = Device {
            always: true,
            ..phone()
        };
        assert_eq!(told(&night(), Kind::Finished, always), (1, 0));
        let questions = TermPushQuiet {
            questions: true,
            ..night()
        };
        assert_eq!(told(&questions, Kind::Asks, phone()), (1, 0));
        assert_eq!(told(&questions, Kind::Finished, phone()), (0, 1));
        assert_eq!(told(&questions, Kind::Told, phone()), (0, 1));
        // By the morning these are no news: they are not kept, and take the place
        // of nothing that is.
        for kind in [Kind::Memory, Kind::Merged] {
            assert_eq!(told(&night(), kind, phone()), (0, 0), "{kind:?}");
            assert_eq!(told(&off, kind, phone()), (1, 0), "{kind:?}");
            let always = Device {
                always: true,
                ..phone()
            };
            assert_eq!(told(&night(), kind, always), (1, 0), "{kind:?}");
        }
        // What it would not have been told by day is not kept either.
        let asks_only = Device {
            finished: false,
            ..phone()
        };
        assert_eq!(told(&night(), Kind::Finished, asks_only.clone()), (0, 0));
        // What an agent told goes to every device.
        assert_eq!(told(&night(), Kind::Told, asks_only), (0, 1));
    }

    #[test]
    fn of_one_terminal_the_newest_is_kept_and_the_list_is_bounded() {
        let mut list = Vec::new();
        keep(&mut list, held(Kind::Asks, 1, 10));
        keep(&mut list, held(Kind::Finished, 2, 11));
        keep(&mut list, held(Kind::Finished, 1, 12));
        let restarted = |at_unix| Held {
            kind: Kind::Restarted,
            term: None,
            session: None,
            at_unix,
        };
        keep(&mut list, restarted(13));
        keep(&mut list, restarted(14));
        assert_eq!(
            list,
            [
                held(Kind::Finished, 2, 11),
                held(Kind::Finished, 1, 12),
                restarted(14),
            ]
        );
        for n in 0..300_i64 {
            let one = Held {
                term: Some(format!("other-{n}")),
                ..held(Kind::Finished, 0, n)
            };
            keep(&mut list, one);
        }
        assert_eq!(list.len(), MAX_HELD);
        assert_eq!(list[0].term.as_deref(), Some("other-100"));
    }

    #[test]
    fn what_is_not_about_the_turn_is_kept_beside_it() {
        let kept = |kinds: &[Kind]| {
            let mut list = Vec::new();
            for (kind, at) in kinds.iter().zip(100..) {
                keep(&mut list, held(*kind, 1, at));
            }
            list
        };
        let kinds = |list: &[Held]| list.iter().map(|h| h.kind).collect::<Vec<_>>();
        for turn in [Kind::Asks, Kind::Finished, Kind::Limit, Kind::Failed] {
            for other in [Kind::Unsaved, Kind::Notstarted, Kind::Unsent] {
                assert_eq!(kinds(&kept(&[turn, other])), [turn, other]);
                assert_eq!(kinds(&kept(&[other, turn])), [other, turn]);
            }
        }
        assert_eq!(
            kinds(&kept(&[Kind::Notstarted, Kind::Unsent])),
            [Kind::Unsent]
        );

        // In the morning the terminal counts once, and is named once.
        let morning = |list: Vec<Held>, stand| {
            let facts = Facts {
                sessions: stands(&[("s1", stand)]),
                ..Facts::default()
            };
            let when = at("2026-12-25T07:00:00+01:00");
            let Step::Tell(left) = step(&night(), &after_a_night(list), &facts, when) else {
                panic!("something is left");
            };
            let digest = Digest::of(&left, 0, |_| "Task".to_string());
            assert_eq!(digest.names, ["Task"]);
            assert_eq!(digest.term.as_deref(), Some("t1"));
            (digest.asks, digest.unsaved, digest.finished)
        };
        let asked = || kept(&[Kind::Asks, Kind::Unsaved]);
        assert_eq!(morning(asked(), STAND_ASKS), (1, 0, 0));
        assert_eq!(morning(asked(), STAND_WORKS), (0, 1, 0), "answered");
        let finished = kept(&[Kind::Unsaved, Kind::Finished]);
        assert_eq!(morning(finished, STAND_RESTS), (0, 1, 0));
    }

    #[test]
    fn what_an_agent_told_waits_for_the_morning_and_is_counted() {
        // Its turn ended after it, and it told two things: the page has the last.
        let mut list = Vec::new();
        for (kind, n, at) in [
            (Kind::Told, 1, 100),
            (Kind::Told, 1, 110),
            (Kind::Finished, 1, 120),
            (Kind::Told, 2, 100),
            (Kind::Limit, 2, 120),
            (Kind::Told, 3, 100),
            (Kind::Finished, 4, 100),
        ] {
            keep(&mut list, held(kind, n, at));
        }
        assert_eq!(list.len(), 6);
        assert!(!list.contains(&held(Kind::Told, 1, 100)));

        // Neither its work nor its rest makes it no news, a look does.
        let news = held(Kind::Told, 1, 110);
        for stand in [STAND_WORKS, STAND_RESTS, STAND_ASKS] {
            let looked = |ms: i64| Facts {
                sessions: stands(&[("s1", stand)]),
                looks: [("s1".to_string(), ms)].into(),
                ..Facts::default()
            };
            assert!(looked(109_999).holds(&news));
            assert!(!looked(110_000).holds(&news));
        }

        let digest = Digest::of(&list, 0, |h| h.term.clone().unwrap());
        assert_eq!(
            serde_json::to_value(&digest).unwrap(),
            serde_json::json!({
                "v": 1, "kind": "quiet", "finished": 1, "asks": 0, "reopen": 0,
                "stopped": 1, "told": 2, "names": ["t2", "t3", "t1"],
            })
        );
    }

    const STAND_ASKS: Stand = Stand {
        asks: true,
        rests: false,
    };
    const STAND_RESTS: Stand = Stand {
        asks: false,
        rests: true,
    };
    const STAND_WORKS: Stand = Stand {
        asks: false,
        rests: false,
    };

    fn stands(list: &[(&str, Stand)]) -> HashMap<String, Stand> {
        list.iter().map(|(s, k)| (s.to_string(), *k)).collect()
    }

    /// A phone in Rome with what a night brought it.
    fn after_a_night(held: Vec<Held>) -> Device {
        Device {
            held,
            quiet_until: Some(at("2026-12-25T07:00:00+01:00")),
            ..device("d", Some(ROME))
        }
    }

    #[test]
    fn in_the_morning_only_what_is_still_news_is_told() {
        let device = after_a_night(vec![
            held(Kind::Asks, 1, 100),     // still asks
            held(Kind::Asks, 2, 100),     // answered
            held(Kind::Finished, 3, 100), // not looked at since
            held(Kind::Finished, 4, 100), // looked at
            held(Kind::Finished, 5, 100), // works again
            held(Kind::Finished, 6, 100), // its terminal is closed
            held(Kind::Finished, 7, 100), // nothing heard since a restart of the daemon
        ]);
        let facts = Facts {
            sessions: stands(&[
                ("s1", STAND_ASKS),
                ("s2", STAND_WORKS),
                ("s3", STAND_RESTS),
                ("s4", STAND_RESTS),
                ("s5", STAND_WORKS),
            ]),
            looks: [("s3".to_string(), 99_999), ("s4".to_string(), 100_000)].into(),
            running: Some([1, 2, 3, 4, 5, 7].map(|n| format!("t{n}")).into()),
            reopen: 0,
            timer: false,
        };
        let left = vec![
            held(Kind::Asks, 1, 100),
            held(Kind::Finished, 3, 100),
            held(Kind::Finished, 7, 100),
        ];
        let morning = at("2026-12-25T07:00:30+01:00");
        assert_eq!(
            step(&night(), &device, &facts, morning),
            Step::Tell(left.clone())
        );
        // While it is quiet what is over goes already: a restart of the daemon
        // would lose that it is.
        let early = at("2026-12-25T06:00:00+01:00");
        let Step::Wait { gone, until } = step(&night(), &device, &facts, early) else {
            panic!("it is quiet");
        };
        assert_eq!(gone.len(), 4);
        assert_eq!(Some(until), device.quiet_until);

        let name = |h: &Held| format!("Task {}", h.term.as_deref().unwrap());
        let message = Digest::of(&left, 0, name);
        assert_eq!(
            serde_json::to_value(&message).unwrap(),
            serde_json::json!({
                "v": 1, "kind": "quiet", "finished": 2, "asks": 1, "reopen": 0,
                "names": ["Task t1", "Task t3", "Task t7"],
            })
        );
    }

    #[test]
    fn nothing_left_is_no_message() {
        let device = after_a_night(vec![held(Kind::Asks, 1, 100)]);
        let facts = Facts {
            sessions: stands(&[("s1", STAND_WORKS)]),
            ..Facts::default()
        };
        let morning = at("2026-12-25T07:00:00+01:00");
        assert_eq!(step(&night(), &device, &facts, morning), Step::Forget);
    }

    #[test]
    fn a_message_about_one_terminal_names_it_and_a_restart_is_counted_apart() {
        let name = |_: &Held| "Task".to_string();
        let one = [held(Kind::Finished, 1, 100)];
        assert_eq!(Digest::of(&one, 0, name).term.as_deref(), Some("t1"));
        let restarted = Held {
            kind: Kind::Restarted,
            term: None,
            session: None,
            at_unix: 1,
        };
        let both = [one[0].clone(), restarted];
        let message = Digest::of(&both, 6, name);
        assert_eq!(
            (message.term, message.finished, message.reopen),
            (None, 1, 6)
        );
        // So is a timed launch that went wrong, until somebody has read it.
        let timed = Held {
            kind: Kind::Notstarted,
            ..both[1].clone()
        };
        let with_timer = [one[0].clone(), timed.clone()];
        let message = Digest::of(&with_timer, 0, name);
        assert_eq!((message.term, message.timer), (None, true));
        let unread = |timer| Facts {
            timer,
            ..Facts::default()
        };
        assert!(unread(true).holds(&timed) && !unread(false).holds(&timed));
        let failed = [
            one[0].clone(),
            held(Kind::Limit, 2, 100),
            held(Kind::Failed, 3, 100),
        ];
        let message = Digest::of(&failed, 0, name);
        assert_eq!((message.finished, message.stopped), (1, 2));
        let many: Vec<Held> = (0..5).map(|n| held(Kind::Finished, n, 1)).collect();
        assert_eq!(Digest::of(&many, 0, name).names.len(), 3);
    }

    #[test]
    fn a_daemon_that_was_down_tells_it_later_but_not_three_hours_later() {
        let device = after_a_night(vec![held(Kind::Finished, 1, 100)]);
        let told = |when: &str| step(&night(), &device, &Facts::default(), at(when));
        let tell = Step::Tell(device.held.clone());
        assert_eq!(told("2026-12-25T09:59:59+01:00"), tell);
        assert_eq!(told("2026-12-25T10:00:00+01:00"), Step::Forget);
        // Back in the next night: it waits for that one's end.
        assert_eq!(
            told("2026-12-25T23:30:00+01:00"),
            Step::Wait {
                gone: Vec::new(),
                until: at("2026-12-26T07:00:00+01:00"),
            }
        );
    }

    #[test]
    fn quiet_hours_turned_off_in_the_night_end_at_once() {
        let device = after_a_night(vec![held(Kind::Finished, 1, 100)]);
        let when = at("2026-12-25T03:00:00+01:00");
        let off = TermPushQuiet::default();
        assert!(matches!(
            step(&off, &device, &Facts::default(), when),
            Step::Tell(_)
        ));
    }

    #[test]
    fn hours_that_are_none_are_refused() {
        let write = |from, to| TermPushQuietWrite {
            on: true,
            from,
            to,
            questions: false,
        };
        assert!(check(&write(1425, 0)).is_ok());
        for (from, to) in [(1440, 0), (0, 1440), (10, 60), (60, 70), (60, 60)] {
            assert!(check(&write(from, to)).is_err(), "{from} {to}");
        }
    }
}
