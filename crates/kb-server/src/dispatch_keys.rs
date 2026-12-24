//! kbt2 DISP45 (sessctl unit U4.5) -- the keys fallback for a blocked
//! permission dialog.
//!
//! A session bound to a kb-term terminal is `blocked` on a permission dialog
//! and NO hook request exists for it (the hook is off, lost, or the harness
//! has none). The operator taps Allow once or Deny on the Dispatch board and
//! the daemon writes ONE single-use key into the terminal. This module is
//! the pure half: the closed key table, the harness-version seam, the
//! registry facts a tap is compared against and the eligibility order. The
//! routes (`routes::dispatch_keys`) and the one runner call
//! (`DeliveryService::send_answer_key`) sit around it.
//!
//! The table is a `const` slice and only ever holds single-use keys: plain
//! "Yes" by its option INDEX (1) and Esc. It never holds an always-allow,
//! don't-ask-again or auto-mode option, and a harness, version family, tool
//! or dialog kind that is not in it gets no key and a stated reason.

use std::path::{Path, PathBuf};

use kb_core::sessions::live::RequestKind;
use sha2::{Digest, Sha256};

use crate::live_registry::LiveRow;
use crate::terminal::wire::KeyInput;

/// How a table entry names one key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeySpec {
    /// A name from the runner's closed key list (`terminal::keys_allow`).
    Named(&'static str),
}

impl KeySpec {
    /// The runner request body for this key.
    pub(crate) fn input(self) -> KeyInput {
        match self {
            KeySpec::Named(n) => KeyInput::Named {
                named: vec![n.to_string()],
            },
        }
    }
}

/// One row of the closed table: a harness, the version family it applies to,
/// the request kind and the one tool whose dialog was observed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct KeyEntry {
    pub harness: &'static str,
    /// `major.minor` of the harness build the keys were observed on.
    pub family: &'static str,
    pub kind: RequestKind,
    pub tool: &'static str,
    /// The dialog option INDEX the allow key answers: always 1, the plain
    /// "Yes" (option 2 is the persistent variant, 3 switches mode).
    #[allow(dead_code)] // read by the table tests: the index is what they pin
    pub allow_option: u8,
    pub allow: KeySpec,
    pub deny: KeySpec,
    pub allow_label: &'static str,
    pub deny_label: &'static str,
}

/// The whole table. Claude Code 2.1, Bash only: observed on 2.1.336 as
/// `1. Yes / 2. Yes, and always allow access to <dir> from this project /
/// 3. Yes, and switch to auto mode / 4. No`, where `1` answers at once with
/// no Enter and Esc cancels (and interrupts the turn). The option list
/// varies by tool and context, so no other tool is mapped and Deny is Esc,
/// never a number.
///
/// omp has no entry: its approval keys were observed by hand on 19.4 (Ctrl+Q
/// approves once, Esc denies) but never through the daemon's key path, and
/// the daemon has no source for an omp build version. omp answers through
/// its extension; this fallback ships NO omp map (unverified).
pub(crate) const KEY_MAP: &[KeyEntry] = &[KeyEntry {
    harness: "claude",
    family: "2.1",
    kind: RequestKind::Permission,
    tool: "Bash",
    allow_option: 1,
    allow: KeySpec::Named("1"),
    deny: KeySpec::Named("Esc"),
    allow_label: "Allow once",
    deny_label: "Deny",
}];

/// The caption the Deny button carries.
pub(crate) const DENY_CAPTION: &str = "Esc also interrupts the turn.";

/// Why a dialog has no key map, as the operator reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NoMap {
    /// A question or plan dialog (or a blocked row with no typed request).
    Kind,
    /// The session is not bound to a kb-term terminal.
    NoTerm,
    /// No entry for this harness at all.
    Harness(String),
    /// The harness has entries but its version could not be read.
    VersionUnknown(String),
    /// The harness is mapped but not for this version family.
    Family(String, String),
    /// The family is mapped but not for this tool.
    Tool(String),
}

impl NoMap {
    /// The one-line reason shown on the card and in the 422 body.
    pub(crate) fn reason(&self) -> String {
        match self {
            NoMap::Kind => "only permission dialogs have a key map".to_string(),
            NoMap::NoTerm => "the session is not in a kb-term terminal".to_string(),
            NoMap::Harness(h) => format!("no key map for {h}"),
            NoMap::VersionUnknown(h) => format!("harness version unknown ({h})"),
            NoMap::Family(h, f) => format!("no key map for {h} {f}"),
            NoMap::Tool(t) => format!("no key map for the {t} tool"),
        }
    }
}

/// Why a tap or an offer is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Refuse {
    /// The dialog the card showed is gone or changed: 409 `stale-dialog`.
    Stale(&'static str),
    /// A hook request for this session is pending: the hook path wins.
    HookPending,
    /// 422 `no-key-map`.
    NoMap(NoMap),
}

// ---------------------------------------------------------------------------
// The harness-version seam
// ---------------------------------------------------------------------------

/// The seam that names a harness build's version family. Nothing on the live
/// registry carries a version (`LiveRow`, the beat body), so the live
/// implementation reads it from the session's transcript; with no reachable
/// transcript the answer is `None` and the feature stays inert.
pub(crate) trait VersionProbe: Send + Sync {
    /// `major.minor` of the harness `session_id` runs, or `None`.
    fn family(&self, harness: &str, session_id: &str) -> Option<String>;
}

/// `2.1` from `2.1.336` (or `2.1.336-beta`): the first two numeric parts.
pub(crate) fn family_of(version: &str) -> Option<String> {
    let mut parts = version.trim().split('.');
    let major = parts.next()?;
    let minor = parts.next()?;
    parts.next()?;
    let num = |s: &str| !s.is_empty() && s.len() <= 6 && s.bytes().all(|b| b.is_ascii_digit());
    (num(major) && num(minor)).then(|| format!("{major}.{minor}"))
}

/// How much of each end of a transcript the probe reads.
const PROBE_WINDOW: u64 = 256 * 1024;

/// The live probe: Claude's transcript carries `"version":"2.1.336"` on its
/// entries (UNVERIFIED on other harness builds). It looks for
/// `<root>/<project>/<session_id>.jsonl` under `[sessions]
/// live_transcripts_dir`; no root, no file or no parseable version = `None`.
pub(crate) struct TranscriptProbe {
    pub root: Option<PathBuf>,
}

fn plain_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl VersionProbe for TranscriptProbe {
    fn family(&self, harness: &str, session_id: &str) -> Option<String> {
        if harness != "claude" || !plain_token(session_id) {
            return None;
        }
        let root = self.root.as_deref()?;
        let file = find_transcript(root, session_id)?;
        last_version(&file).and_then(|v| family_of(&v))
    }
}

fn find_transcript(root: &Path, session_id: &str) -> Option<PathBuf> {
    let name = format!("{session_id}.jsonl");
    std::fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|e| e.path().join(&name))
        .find(|p| p.is_file())
}

/// The newest `version` string on any line of the file's tail (the last
/// writer is the running build), else on its head.
fn last_version(path: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let scan = |buf: &[u8]| -> Option<String> {
        String::from_utf8_lossy(buf)
            .lines()
            .rev()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .find_map(|v| {
                v.get("version")
                    .and_then(|x| x.as_str())
                    .map(str::to_string)
            })
    };
    let start = len.saturating_sub(PROBE_WINDOW);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut tail = Vec::new();
    f.by_ref().take(PROBE_WINDOW).read_to_end(&mut tail).ok()?;
    if let Some(v) = scan(&tail) {
        return Some(v);
    }
    if start == 0 {
        return None;
    }
    f.seek(SeekFrom::Start(0)).ok()?;
    let mut head = Vec::new();
    f.take(PROBE_WINDOW).read_to_end(&mut head).ok()?;
    scan(&head)
}

// ---------------------------------------------------------------------------
// Registry facts and the compare
// ---------------------------------------------------------------------------

/// What the live registry says about the dialog a session is blocked on, at
/// one instant. Taken at tap time and again right before the key is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DialogFacts {
    pub harness: String,
    pub term: Option<String>,
    pub blocked: bool,
    pub kind: Option<RequestKind>,
    pub tool: Option<String>,
    pub args_sha: String,
    /// The scrubbed one-line summary `args_sha` is of. Never on an audit line.
    pub summary: Option<String>,
    pub blocked_since_unix: Option<i64>,
    /// The secrets scrub changed the summary the card shows: the allow key is
    /// refused then, because the operator does not see the whole request.
    pub redacted: bool,
}

/// Lower-case hex SHA-256 of the request's scrubbed one-line summary: the
/// hash the card sends back. The SPA never computes it.
pub(crate) fn args_sha_of(summary: Option<&str>) -> String {
    hex::encode(Sha256::digest(summary.unwrap_or("").as_bytes()))
}

impl DialogFacts {
    pub(crate) fn from_row(row: &LiveRow) -> Self {
        DialogFacts {
            harness: row.harness.clone(),
            term: row.term.clone(),
            blocked: row.blocked,
            kind: row.request.as_ref().map(|r| r.kind),
            tool: row.request.as_ref().and_then(|r| r.tool.clone()),
            args_sha: args_sha_of(row.request.as_ref().and_then(|r| r.summary.as_deref())),
            summary: row.request.as_ref().and_then(|r| r.summary.clone()),
            blocked_since_unix: row.blocked_since_unix,
            redacted: row.request.as_ref().is_some_and(|r| r.summary_redacted),
        }
    }

    /// Whether `self` and `other` are the same dialog: still blocked, a
    /// permission, same terminal, tool, argument hash and block instant.
    pub(crate) fn same_dialog(&self, other: &DialogFacts) -> bool {
        self.blocked
            && other.blocked
            && self.kind == Some(RequestKind::Permission)
            && other.kind == Some(RequestKind::Permission)
            && self.term.is_some()
            && self.term == other.term
            && self.tool == other.tool
            && self.args_sha == other.args_sha
            && self.redacted == other.redacted
            && self.blocked_since_unix.is_some()
            && self.blocked_since_unix == other.blocked_since_unix
    }
}

/// `harness`'s row in the table for `family`, `kind` and `tool`.
pub(crate) fn lookup(
    harness: &str,
    family: &str,
    kind: RequestKind,
    tool: &str,
) -> Result<&'static KeyEntry, NoMap> {
    if !KEY_MAP.iter().any(|e| e.harness == harness) {
        return Err(NoMap::Harness(harness.to_string()));
    }
    let fam: Vec<&KeyEntry> = KEY_MAP
        .iter()
        .filter(|e| e.harness == harness && e.family == family)
        .collect();
    if fam.is_empty() {
        return Err(NoMap::Family(harness.to_string(), family.to_string()));
    }
    fam.into_iter()
        .find(|e| e.kind == kind && e.tool == tool)
        .ok_or_else(|| NoMap::Tool(tool.to_string()))
}

/// Eligibility, part one: the cheap tests, in order, before any file read
/// or runner call. `hook_pending` is the ledger's answer for this session.
pub(crate) fn precheck(
    facts: Option<&DialogFacts>,
    hook_pending: bool,
) -> Result<DialogFacts, Refuse> {
    let Some(f) = facts else {
        return Err(Refuse::Stale("the session is not live"));
    };
    if !f.blocked {
        return Err(Refuse::Stale("the session is no longer blocked"));
    }
    if f.kind != Some(RequestKind::Permission) {
        return Err(Refuse::NoMap(NoMap::Kind));
    }
    if f.term.is_none() {
        return Err(Refuse::NoMap(NoMap::NoTerm));
    }
    if f.blocked_since_unix.is_none() {
        return Err(Refuse::Stale("the block has no instant"));
    }
    if hook_pending {
        return Err(Refuse::HookPending);
    }
    Ok(f.clone())
}

/// Eligibility, part two: the table, once `family` (the version probe's
/// answer, read only after [`precheck`] passed) is known.
pub(crate) fn resolve(
    f: &DialogFacts,
    family: Option<String>,
) -> Result<&'static KeyEntry, Refuse> {
    if !KEY_MAP.iter().any(|e| e.harness == f.harness) {
        return Err(Refuse::NoMap(NoMap::Harness(f.harness.clone())));
    }
    let Some(fam) = family else {
        return Err(Refuse::NoMap(NoMap::VersionUnknown(f.harness.clone())));
    };
    let tool = f.tool.clone().unwrap_or_default();
    lookup(&f.harness, &fam, RequestKind::Permission, &tool).map_err(Refuse::NoMap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::keys_allow::is_named_key;

    fn facts() -> DialogFacts {
        DialogFacts {
            harness: "claude".into(),
            term: Some("t1".into()),
            blocked: true,
            kind: Some(RequestKind::Permission),
            tool: Some("Bash".into()),
            args_sha: args_sha_of(Some("touch /tmp/x")),
            summary: Some("touch /tmp/x".into()),
            blocked_since_unix: Some(100),
            redacted: false,
        }
    }

    #[test]
    fn the_table_holds_single_use_keys_only() {
        assert!(!KEY_MAP.is_empty());
        for e in KEY_MAP {
            // Allow answers option 1 (the plain Yes), never 2 (always allow
            // for the project/directory) or 3 (switch to auto mode).
            assert_eq!(e.allow_option, 1, "{e:?}");
            match e.allow {
                KeySpec::Named(n) => {
                    assert_eq!(n, e.allow_option.to_string(), "{e:?}");
                    assert!(is_named_key(n), "{n} must be on the relay's key list");
                }
            }
            // Deny is Esc: a number is never the deny key because the
            // dialog's "No" index is not fixed.
            assert_eq!(e.deny, KeySpec::Named("Esc"), "{e:?}");
            assert!(is_named_key("Esc"));
            assert_eq!(e.kind, RequestKind::Permission);
        }
    }

    #[test]
    fn never_always_allow() {
        // No key in the table is a digit above 1 (2 = always allow for the
        // project, 3 = auto mode, 4 = No), `y` (a dialog that takes it may
        // mean "always") or a navigation key that would need an Enter.
        for e in KEY_MAP {
            for k in [e.allow, e.deny] {
                let KeySpec::Named(n) = k;
                assert!(
                    n == "1" || n == "Esc",
                    "{n} is not a single-use key ({e:?})"
                );
                for bad in [
                    "2", "3", "4", "5", "6", "7", "8", "9", "y", "n", "Enter", "Tab",
                ] {
                    assert_ne!(n, bad);
                }
            }
        }
    }

    #[test]
    fn only_claude_two_one_bash_has_a_map() {
        assert_eq!(KEY_MAP.len(), 1);
        assert!(lookup("claude", "2.1", RequestKind::Permission, "Bash").is_ok());
        for (h, f, t) in [
            ("claude", "2.1", "Edit"),
            ("claude", "2.1", "Write"),
            ("claude", "2.2", "Bash"),
            ("claude", "1.9", "Bash"),
            ("omp", "19.4", "bash"),
            ("codex", "0.1", "Bash"),
            ("grok", "1.0", "Bash"),
            ("opencode", "1.0", "Bash"),
        ] {
            assert!(
                lookup(h, f, RequestKind::Permission, t).is_err(),
                "{h} {f} {t}"
            );
        }
        // A question or plan dialog is never keyed.
        assert!(lookup("claude", "2.1", RequestKind::Question, "Bash").is_err());
        assert!(lookup("claude", "2.1", RequestKind::Plan, "Bash").is_err());
    }

    #[test]
    fn a_ready_dialog_resolves_its_entry() {
        let f = precheck(Some(&facts()), false).unwrap();
        let e = resolve(&f, Some("2.1".into())).unwrap();
        assert_eq!(
            e.allow.input(),
            KeyInput::Named {
                named: vec!["1".into()]
            }
        );
        assert_eq!(
            e.deny.input(),
            KeyInput::Named {
                named: vec!["Esc".into()]
            }
        );
        assert_eq!(f.blocked_since_unix, Some(100));
    }

    #[test]
    fn each_cheap_refusal_has_its_reason() {
        assert_eq!(
            precheck(None, false).unwrap_err(),
            Refuse::Stale("the session is not live")
        );
        let mut f = facts();
        f.blocked = false;
        assert!(matches!(precheck(Some(&f), false), Err(Refuse::Stale(_))));
        for k in [RequestKind::Question, RequestKind::Plan] {
            let mut f = facts();
            f.kind = Some(k);
            assert_eq!(
                precheck(Some(&f), false).unwrap_err(),
                Refuse::NoMap(NoMap::Kind)
            );
        }
        let mut f = facts();
        f.kind = None;
        assert_eq!(
            precheck(Some(&f), false).unwrap_err(),
            Refuse::NoMap(NoMap::Kind)
        );
        let mut f = facts();
        f.term = None;
        assert_eq!(
            precheck(Some(&f), false).unwrap_err(),
            Refuse::NoMap(NoMap::NoTerm)
        );
        assert_eq!(
            precheck(Some(&facts()), true).unwrap_err(),
            Refuse::HookPending
        );
    }

    #[test]
    fn each_table_refusal_has_its_reason() {
        let mut f = facts();
        f.harness = "codex".into();
        assert_eq!(
            resolve(&f, Some("2.1".into())).unwrap_err(),
            Refuse::NoMap(NoMap::Harness("codex".into()))
        );
        assert_eq!(
            resolve(&facts(), None).unwrap_err(),
            Refuse::NoMap(NoMap::VersionUnknown("claude".into()))
        );
        assert_eq!(
            resolve(&facts(), Some("2.2".into())).unwrap_err(),
            Refuse::NoMap(NoMap::Family("claude".into(), "2.2".into()))
        );
        let mut f = facts();
        f.tool = Some("Edit".into());
        assert_eq!(
            resolve(&f, Some("2.1".into())).unwrap_err(),
            Refuse::NoMap(NoMap::Tool("Edit".into()))
        );
        f.tool = None;
        assert!(resolve(&f, Some("2.1".into())).is_err());
    }

    #[test]
    fn the_reasons_name_what_is_missing() {
        assert_eq!(
            NoMap::Family("omp".into(), "19.4".into()).reason(),
            "no key map for omp 19.4"
        );
        assert!(NoMap::VersionUnknown("claude".into())
            .reason()
            .starts_with("harness version unknown"));
    }

    #[test]
    fn the_same_dialog_compare_catches_every_field() {
        let a = facts();
        assert!(a.same_dialog(&a.clone()));
        let mut b = a.clone();
        b.blocked_since_unix = Some(101);
        assert!(!a.same_dialog(&b));
        let mut b = a.clone();
        b.args_sha = args_sha_of(Some("rm -rf /tmp/y"));
        assert!(!a.same_dialog(&b));
        let mut b = a.clone();
        b.redacted = true;
        assert!(!a.same_dialog(&b));
        let mut b = a.clone();
        b.tool = Some("Edit".into());
        assert!(!a.same_dialog(&b));
        let mut b = a.clone();
        b.blocked = false;
        assert!(!a.same_dialog(&b));
        let mut b = a.clone();
        b.term = Some("t2".into());
        assert!(!a.same_dialog(&b));
        let mut b = a.clone();
        b.kind = Some(RequestKind::Question);
        assert!(!a.same_dialog(&b));
    }

    #[test]
    fn family_is_major_dot_minor_of_a_full_version() {
        assert_eq!(family_of("2.1.336").as_deref(), Some("2.1"));
        assert_eq!(family_of(" 2.1.336-beta ").as_deref(), Some("2.1"));
        assert_eq!(family_of("19.4.11").as_deref(), Some("19.4"));
        for bad in ["", "2", "2.1", "x.y.z", "2..3", "2.1x.3", "1234567.1.1"] {
            assert_eq!(family_of(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_transcript_probe_reads_the_newest_version_and_refuses_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let proj = dir.path().join("-work-proj");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(
            proj.join("sid-1.jsonl"),
            "{\"type\":\"user\",\"version\":\"2.0.9\"}\nnot json\n{\"type\":\"assistant\",\"version\":\"2.1.336\"}\n{\"type\":\"x\"}\n",
        )
        .unwrap();
        let p = TranscriptProbe {
            root: Some(dir.path().to_path_buf()),
        };
        assert_eq!(p.family("claude", "sid-1").as_deref(), Some("2.1"));
        // Another harness, a missing file, a hostile id and no root: None.
        assert_eq!(p.family("omp", "sid-1"), None);
        assert_eq!(p.family("claude", "sid-2"), None);
        assert_eq!(p.family("claude", "../sid-1"), None);
        assert_eq!(
            TranscriptProbe { root: None }.family("claude", "sid-1"),
            None
        );
    }

    #[test]
    fn a_version_beyond_the_tail_window_is_found_in_the_head() {
        let dir = tempfile::tempdir().unwrap();
        let proj = dir.path().join("p");
        std::fs::create_dir_all(&proj).unwrap();
        let mut body = String::from("{\"version\":\"2.1.5\"}\n");
        body.push_str(&format!(
            "{{\"pad\":\"{}\"}}\n",
            "x".repeat(PROBE_WINDOW as usize * 2)
        ));
        std::fs::write(proj.join("big.jsonl"), body).unwrap();
        let p = TranscriptProbe {
            root: Some(dir.path().to_path_buf()),
        };
        assert_eq!(p.family("claude", "big").as_deref(), Some("2.1"));
    }
}
