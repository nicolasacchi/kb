//! BPH-B2 -- the in-memory ring behind `POST/GET /api/client-errors`.
//!
//! The SPA's error sink (`web/src/lib/clientErrorBeacon.ts`) posts a browser
//! failure here so the operator's own daemon hears about a blank page within
//! seconds. Like the live-beat registry this is **memory-only** (invariant
//! #13: rebuilt empty on restart, nothing persisted, never indexed); the one
//! trace beyond RAM is a single tracing line per post.
//!
//! The wire is a CLOSED field set. [`sanitize`] is the single intake: unknown
//! fields are ignored, every kept field is clipped, `path` loses any query or
//! hash, and the free text (`name`, `message`, `stack`, `component_stack`,
//! `path`) goes through the sessions secrets floor
//! ([`kb_core::session_scrub`], the same scrubber GLANCE1's live text uses);
//! a token pattern that survives the scrub drops the WHOLE field.
//!
//! Fields that ride the `spa.error` SSE event (`kind`, `label`, `build_sha`,
//! the fingerprint) are held to a token grammar, so the event can never
//! carry free text (the GLANCE1 habit).

use kb_core::session_scrub::{first_secret_token_kind, scrub_transcript, ScrubOptions};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

/// Ring capacity (newest 200 posts).
pub const RING_CAP: usize = 200;
/// Request body cap, bytes.
pub const BODY_CAP: usize = 4096;
/// Posts per minute per token on the rate-limited sub-router.
pub const POSTS_PER_MIN: u32 = 60;
/// Distinct fingerprints whose counts are remembered (oldest evicted).
const FINGERPRINT_CAP: usize = 512;
const STACK_FRAMES: usize = 10;
const FRAME_CHARS: usize = 300;
const LABEL_CHARS: usize = 64;
const NAME_CHARS: usize = 128;
const MESSAGE_CHARS: usize = 1024;
const PATH_CHARS: usize = 256;
const BUILD_CHARS: usize = 64;
const REDACTED: &str = "[redacted]";

/// The closed `kind` vocabulary (mirrors the SPA's `ClientErrorKind`).
pub const KINDS: [&str; 5] = ["root", "boundary", "window", "unhandledrejection", "boot"];
/// The closed `ua_family` vocabulary; anything else is `other`.
const UA_FAMILIES: [&str; 6] = ["chrome", "firefox", "safari", "edge", "samsung", "other"];

/// One accepted post, post-sanitize.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClientErrorEntry {
    pub fingerprint: String,
    pub kind: String,
    pub label: String,
    pub name: String,
    pub message: String,
    pub stack: String,
    pub component_stack: String,
    pub build_sha: String,
    pub path: String,
    pub ua_family: String,
    pub at_unix: i64,
    /// The fingerprint's running count at the moment of this post.
    pub count: u64,
}

/// The only thing that rides the `spa.error` event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventPayload {
    pub fingerprint: String,
    pub kind: String,
    pub label: String,
    pub build_sha: String,
    pub count: u64,
}

impl EventPayload {
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "fingerprint": self.fingerprint,
            "kind": self.kind,
            "label": self.label,
            "build_sha": self.build_sha,
            "count": self.count,
        })
    }
}

/// Counts since this process booted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SinceBoot {
    pub total: u64,
    pub distinct: u64,
    pub by_kind: std::collections::BTreeMap<String, u64>,
}

#[derive(Default)]
struct Inner {
    ring: VecDeque<ClientErrorEntry>,
    counts: HashMap<String, u64>,
    count_order: VecDeque<String>,
    total: u64,
    distinct: u64,
    by_kind: std::collections::BTreeMap<String, u64>,
}

/// The daemon-wide ring. Cheap `std` mutex, never held across an await.
#[derive(Default)]
pub struct ClientErrorRing {
    inner: Mutex<Inner>,
}

/// A count worth announcing: the first sighting, a few early steps, then
/// every hundredth. Between steps a repeating crash is silent on SSE.
pub fn is_count_step(n: u64) -> bool {
    matches!(n, 1 | 2 | 5 | 10 | 25 | 50) || (n >= 100 && n.is_multiple_of(100))
}

impl ClientErrorRing {
    pub fn new() -> Self {
        Self::default()
    }

    /// Store `entry` (its `count` is filled here) and say whether the event
    /// bus should hear about it: only on a new fingerprint or a count step.
    pub fn record(&self, mut entry: ClientErrorEntry) -> (ClientErrorEntry, Option<EventPayload>) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let fp = entry.fingerprint.clone();
        let n = {
            let slot = g.counts.entry(fp.clone()).or_insert(0);
            *slot += 1;
            *slot
        };
        if n == 1 {
            g.distinct += 1;
            g.count_order.push_back(fp.clone());
            while g.count_order.len() > FINGERPRINT_CAP {
                if let Some(old) = g.count_order.pop_front() {
                    g.counts.remove(&old);
                }
            }
        }
        g.total += 1;
        *g.by_kind.entry(entry.kind.clone()).or_insert(0) += 1;
        entry.count = n;
        g.ring.push_back(entry.clone());
        while g.ring.len() > RING_CAP {
            g.ring.pop_front();
        }
        let payload = is_count_step(n).then(|| EventPayload {
            fingerprint: entry.fingerprint.clone(),
            kind: entry.kind.clone(),
            label: entry.label.clone(),
            build_sha: entry.build_sha.clone(),
            count: n,
        });
        (entry, payload)
    }

    /// Newest first, plus the since-boot counts.
    pub fn snapshot(&self) -> (Vec<ClientErrorEntry>, SinceBoot) {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let errors = g.ring.iter().rev().cloned().collect();
        let since = SinceBoot {
            total: g.total,
            distinct: g.distinct,
            by_kind: g.by_kind.clone(),
        };
        (errors, since)
    }
}

/// Why a body was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    NotObject,
    BadKind,
}

fn clip_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max).collect();
        t.push_str("...");
        t
    }
}

/// The secrets floor over free text. A token that survives the scrub drops
/// the whole field (never a partial).
pub fn scrub_text(raw: &str) -> String {
    let (scrubbed, _) = scrub_transcript(raw, &ScrubOptions::secrets_only());
    if first_secret_token_kind(&scrubbed).is_some() {
        REDACTED.to_string()
    } else {
        scrubbed
    }
}

/// Token grammar for the fields that ride SSE: `[A-Za-z0-9._:/-]`, clipped.
fn token(raw: &str, max: usize) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '-'))
        .take(max)
        .collect()
}

fn str_field<'a>(obj: &'a serde_json::Map<String, Value>, key: &str) -> &'a str {
    obj.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Keep the first [`STACK_FRAMES`] non-empty lines, each clipped, scrubbed.
fn frames(raw: &str) -> String {
    let kept: Vec<String> = raw
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .take(STACK_FRAMES)
        .map(|l| clip_chars(l, FRAME_CHARS))
        .collect();
    scrub_text(&kept.join("\n"))
}

/// Pathname only: everything from the first `?` or `#` goes. Must be rooted.
fn pathname(raw: &str) -> String {
    let cut = raw.find(['?', '#']).map_or(raw, |i| &raw[..i]);
    if !cut.starts_with('/') {
        return String::new();
    }
    scrub_text(&clip_chars(cut, PATH_CHARS))
}

/// The first real stack frame: V8 prints `Error: msg` first, so a leading
/// line with neither `at ` nor `@` is the header and is skipped.
fn first_frame(stack: &str) -> Option<&str> {
    stack
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("at ") || l.contains('@'))
}

/// Stable id for "the same failure": kind + label + name + first frame (or
/// the message when there is no stack). 12 hex chars of sha256.
pub fn fingerprint(kind: &str, label: &str, name: &str, stack: &str, message: &str) -> String {
    let basis = first_frame(stack).unwrap_or(message);
    let mut h = Sha256::new();
    for part in [kind, label, name, basis] {
        h.update(part.as_bytes());
        h.update([0u8]);
    }
    hex::encode(&h.finalize()[..6])
}

/// The ONE intake. Unknown fields are ignored; `at_unix`/`count` are set by
/// the caller/ring.
pub fn sanitize(body: &Value, now_unix: i64) -> Result<ClientErrorEntry, Refusal> {
    let obj = body.as_object().ok_or(Refusal::NotObject)?;
    let kind = str_field(obj, "kind");
    if !KINDS.contains(&kind) {
        return Err(Refusal::BadKind);
    }
    let label = token(str_field(obj, "label"), LABEL_CHARS);
    let name = scrub_text(&clip_chars(str_field(obj, "name"), NAME_CHARS));
    let message = scrub_text(&clip_chars(str_field(obj, "message"), MESSAGE_CHARS));
    let stack = frames(str_field(obj, "stack"));
    let component_stack = frames(str_field(obj, "component_stack"));
    let build = token(str_field(obj, "build_sha"), BUILD_CHARS);
    let ua = str_field(obj, "ua_family").to_ascii_lowercase();
    let ua_family = if UA_FAMILIES.contains(&ua.as_str()) {
        ua
    } else {
        "other".to_string()
    };
    let fp = fingerprint(kind, &label, &name, &stack, &message);
    Ok(ClientErrorEntry {
        fingerprint: fp,
        kind: kind.to_string(),
        label,
        name,
        message,
        stack,
        component_stack,
        build_sha: if build.is_empty() {
            "unknown".into()
        } else {
            build
        },
        path: pathname(str_field(obj, "path")),
        ua_family,
        at_unix: now_unix,
        count: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A token shape the secrets floor catches (assembled so the source
    /// carries no literal credential).
    const SENTINEL: &str = concat!("ghp_", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");

    fn entry(kind: &str, label: &str, message: &str) -> ClientErrorEntry {
        sanitize(
            &json!({"kind": kind, "label": label, "message": message}),
            1,
        )
        .unwrap()
    }

    #[test]
    fn closed_field_set_ignores_unknown_and_refuses_bad_kind() {
        let e = sanitize(
            &json!({"kind":"root","label":"shell","evil":"x","cookie":"y","message":"m"}),
            5,
        )
        .unwrap();
        let wire = serde_json::to_string(&e).unwrap();
        assert!(!wire.contains("evil") && !wire.contains("cookie"), "{wire}");
        assert_eq!(sanitize(&json!({"kind":"nope"}), 5), Err(Refusal::BadKind));
        assert_eq!(sanitize(&json!([1]), 5), Err(Refusal::NotObject));
    }

    #[test]
    fn path_loses_query_and_hash_and_must_be_rooted() {
        let p = |raw: &str| {
            sanitize(&json!({"kind":"root","path":raw}), 1)
                .unwrap()
                .path
        };
        assert_eq!(p("/search?q=secret#frag"), "/search");
        assert_eq!(p("/a/b#x"), "/a/b");
        assert_eq!(p("https://evil.example/x"), "");
    }

    #[test]
    fn scrub_applies_to_message_stack_and_drops_the_whole_field() {
        let e = sanitize(
            &json!({"kind":"window","message":format!("boom {SENTINEL}"),
                    "stack":format!("Error: x\n    at f ({SENTINEL})")}),
            1,
        )
        .unwrap();
        let wire = serde_json::to_string(&e).unwrap();
        assert!(!wire.contains(SENTINEL), "{wire}");
    }

    #[test]
    fn stack_keeps_top_ten_frames() {
        let stack: String = (0..30)
            .map(|i| format!("    at f{i} (a.js:{i}:1)\n"))
            .collect();
        let e = sanitize(&json!({"kind":"root","stack":stack}), 1).unwrap();
        assert_eq!(e.stack.lines().count(), STACK_FRAMES);
    }

    #[test]
    fn sse_fields_are_token_grammar() {
        let e = sanitize(
            &json!({"kind":"boundary","label":"he ader<script>","build_sha":"ab c;12"}),
            1,
        )
        .unwrap();
        assert_eq!(e.label, "headerscript");
        assert_eq!(e.build_sha, "abc12");
    }

    #[test]
    fn fingerprint_is_stable_and_uses_first_frame_else_message() {
        let a = fingerprint(
            "root",
            "shell",
            "TypeError",
            "TypeError: a\n    at f (x.js:1:2)",
            "a",
        );
        let b = fingerprint(
            "root",
            "shell",
            "TypeError",
            "TypeError: b\n    at f (x.js:1:2)",
            "b",
        );
        assert_eq!(a, b, "same first frame, different message");
        let c = fingerprint("root", "shell", "TypeError", "", "a");
        let d = fingerprint("root", "shell", "TypeError", "", "b");
        assert_ne!(c, d, "no stack: the message decides");
        assert_eq!(a.len(), 12);
    }

    #[test]
    fn ring_is_bounded_and_newest_first() {
        let ring = ClientErrorRing::new();
        for i in 0..(RING_CAP + 25) {
            ring.record(entry("root", "shell", &format!("m{i}")));
        }
        let (errors, since) = ring.snapshot();
        assert_eq!(errors.len(), RING_CAP);
        assert_eq!(errors[0].message, format!("m{}", RING_CAP + 24));
        assert_eq!(since.total, (RING_CAP + 25) as u64);
        assert_eq!(since.by_kind["root"], (RING_CAP + 25) as u64);
    }

    #[test]
    fn event_fires_once_per_new_fingerprint_and_on_count_steps_only() {
        let ring = ClientErrorRing::new();
        let mut fired = Vec::new();
        for _ in 0..12 {
            let (_, ev) = ring.record(entry("root", "shell", "same"));
            fired.push(ev.map(|e| e.count));
        }
        let steps: Vec<u64> = fired.into_iter().flatten().collect();
        assert_eq!(steps, vec![1, 2, 5, 10]);
        let (_, ev) = ring.record(entry("root", "shell", "different"));
        assert_eq!(ev.unwrap().count, 1, "a new fingerprint fires at once");
    }

    #[test]
    fn event_payload_carries_only_the_five_keys() {
        let ring = ClientErrorRing::new();
        let (_, ev) = ring.record(entry("window", "w", "free text here"));
        let v = ev.unwrap().to_json();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["build_sha", "count", "fingerprint", "kind", "label"]);
        assert!(!v.to_string().contains("free text"));
    }
}
