//! `kb sessions segment-plan` (v0.46 SEG-B) - the deterministic, LLM-free
//! planner for segmented harness capture.
//!
//! A long omp session is captured today by one `jq -s` slurp of the whole
//! JSONL, which is O(session) in CPU and RSS. Segmented capture instead cuts
//! the session's LEAF CHAIN into an ordered list of parts, each small enough
//! to translate on its own. This verb is the planner: it reads the source
//! once (streaming, one line at a time, never the whole file), keeps a compact
//! per-line index `{offset, len, kind, id, parentId, aux}` (about 64 bytes per
//! entry), resolves the leaf chain, and cuts it.
//!
//! The chain rules mirror the adapter's TRANSLATE jq program
//! (`plugins/kb-memory/hooks/kb-capture-omp.sh`) exactly, and a test runs that
//! very program (sliced out of the shipped script) against every fixture:
//!
//! * non-title entries only; the walk starts at the LAST such entry and goes
//!   backward over file order; the FIRST backward match of the cursor wins; a
//!   null cursor stops matching; the cursor then becomes that entry's parent;
//! * the LAST `reset_boundary` on the chain cuts everything at or before it.
//!
//! Cuts are planned over the live chain, in raw bytes of chain lines, with a
//! target of 16 MiB (`--target-bytes` overrides, for tests):
//!
//! 1. a cut is LEGAL only before a user message TRANSLATE would emit (the
//!    exact jq join predicate, not "has non-empty text"); a tool call never
//!    straddles such a cut, because omp records no user message between a
//!    call and its result - a call still unanswered at a user message was
//!    abandoned (interrupt/abort), so it must not block every later cut;
//! 2. among legal cuts leaving a part of `[target/2, target]` bytes, the LAST
//!    one that follows a compaction wins, else the last legal one;
//! 3. else the first legal cut leaving `(target, 2*target]` bytes;
//! 4. else, once the part exceeds `2*target`, a HARD cut at the first entry
//!    boundary reaching `target`.
//!
//! A cut is only DECIDED once more entries than the rule can look at exist, so
//! a decided (frozen) part never changes when the file grows by appending to
//! the leaf; the open remainder is the live tail. The checkpoint (`--state`)
//! stores the index plus the frozen parts, is validated on every run (size,
//! checksum of the index body, sha of the 4 KiB window before `indexed_bytes`,
//! first-line hash, adapter version) and is rebuilt by streaming the source
//! again when any check fails. Frozen parts are then compared with the freshly
//! computed plan: the first mismatch is reported as a divergence and the stored
//! parts beyond the new part count as orphans (for the adapter to delete
//! through kb's own delete path).
//!
//! Output: one JSON document (`segment-plan/1`, see `docs/cli.md`), or with
//! `--emit <idx>` the raw source lines of one part (header + title slot +
//! the part's chain lines) for the adapter to pipe into TRANSLATE.
//!
//! WAYS-LEFT: with `--keep-left` the cuts are planned over every entry after the
//! last on-chain reset in FILE order, the ones off the leaf chain included, so
//! a go-back across a frozen part leaves that part as it is. `--emit` then puts
//! one line `{"type":"kb-left-behind","left":{"<n>":"<parted after>"|null},
//! "earlier":[ids]}` first: `left` counts the emitted non-title lines from 0, and
//! `earlier` (the last part only) names the messages left behind in the parts
//! before it. When the chain does not reach the first entry nothing is known
//! about the entries beside it and none is kept.
//!
//! The planner is harness-agnostic where free, but the leaf-chain rules are
//! omp's (`id`/`parentId` tree, `reset_boundary`, `compaction`).

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub const PLAN_SCHEMA: &str = "segment-plan/1";
pub(crate) const STATE_MARK: &str = "segment-plan-state";
pub(crate) const STATE_VERSION: u32 = 1;
/// The operator-ruled raw target per part (16 MiB).
pub const DEFAULT_TARGET_BYTES: u64 = 16 * 1024 * 1024;
pub(crate) const WINDOW: u64 = 4096;
const HEADER_LINE_CAP: u64 = 1 << 20;

/// What a source line is, as far as planning cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Session,
    Title,
    /// A user message with non-empty text: the only legal cut point.
    User,
    /// An assistant message; `aux` is a JSON array of its `toolCall` ids.
    Assistant,
    /// A `toolResult` message; `aux` is the JSON string of its `toolCallId`.
    ToolResult,
    Compaction,
    Reset,
    /// A `model_change`; `aux` is the JSON text of its `model`.
    Model,
    /// Anything else; `aux` is the JSON text of an `activeLeafId` that names
    /// another entry (omp's late `model_usage`), else empty.
    Other,
}

impl Kind {
    fn code(self) -> &'static str {
        match self {
            Kind::Session => "S",
            Kind::Title => "T",
            Kind::User => "U",
            Kind::Assistant => "A",
            Kind::ToolResult => "R",
            Kind::Compaction => "C",
            Kind::Reset => "B",
            Kind::Model => "M",
            Kind::Other => "O",
        }
    }

    fn from_code(s: &str) -> Option<Kind> {
        Some(match s {
            "S" => Kind::Session,
            "T" => Kind::Title,
            "U" => Kind::User,
            "A" => Kind::Assistant,
            "R" => Kind::ToolResult,
            "C" => Kind::Compaction,
            "B" => Kind::Reset,
            "M" => Kind::Model,
            "O" => Kind::Other,
            _ => return None,
        })
    }
}

/// One indexed source line (a line that parsed as a JSON object).
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub offset: u64,
    /// Byte length including the trailing newline (when there is one).
    pub len: u64,
    pub kind: Kind,
    /// JSON text of `.id` (None when null/absent/false, like jq's `// null`).
    pub id: Option<String>,
    pub parent: Option<String>,
    pub aux: String,
}

pub(crate) type Classified = (Kind, Option<String>, Option<String>, String);

pub(crate) fn canon_id(v: Option<&Value>) -> Option<String> {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => None,
        Some(x) => Some(x.to_string()),
    }
}

/// TRANSLATE's user-message predicate, exactly: it emits a user record iff
/// `[$m.content[]? | objects | select(.type == "text") | .text | <tojson for
/// object/array>] | join("\n")` is non-empty. `.[]?` walks an array's
/// elements OR an object's values (a string/number/null yields nothing); jq's
/// `join` renders null as "" and numbers/booleans via tostring. So two empty
/// text parts join to "\n" (emitted) while one empty or null part is "" (not).
fn text_nonempty(content: &Value) -> bool {
    let items: Vec<&Value> = match content {
        Value::Array(a) => a.iter().collect(),
        Value::Object(o) => o.values().collect(),
        _ => return false,
    };
    let joined: Vec<String> = items
        .into_iter()
        .filter_map(Value::as_object)
        .filter(|o| o.get("type").and_then(Value::as_str) == Some("text"))
        .map(|o| match o.get("text") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
        })
        .collect();
    !joined.join("\n").is_empty()
}

/// Classify one parsed line. `None` = not a JSON object (jq would error or
/// drop it; the planner skips it).
fn classify(v: &Value) -> Option<Classified> {
    let obj = v.as_object()?;
    let id = canon_id(obj.get("id"));
    let parent = canon_id(obj.get("parentId"));
    let ty = obj.get("type").and_then(Value::as_str).unwrap_or("");
    let mut aux = String::new();
    let kind = match ty {
        "session" => Kind::Session,
        "title" => Kind::Title,
        "reset_boundary" => Kind::Reset,
        "compaction" => Kind::Compaction,
        "model_change" => {
            aux = obj.get("model").cloned().unwrap_or(Value::Null).to_string();
            Kind::Model
        }
        "message" => {
            let empty = serde_json::Map::new();
            let m = obj
                .get("message")
                .and_then(Value::as_object)
                .unwrap_or(&empty);
            match m.get("role").and_then(Value::as_str) {
                Some("user") => {
                    if m.get("content").is_some_and(text_nonempty) {
                        Kind::User
                    } else {
                        Kind::Other
                    }
                }
                Some("assistant") => {
                    let mut calls: Vec<String> = Vec::new();
                    if let Some(parts) = m.get("content").and_then(Value::as_array) {
                        for p in parts {
                            let Some(o) = p.as_object() else { continue };
                            if o.get("type").and_then(Value::as_str) != Some("toolCall") {
                                continue;
                            }
                            calls.push(match o.get("id") {
                                Some(Value::String(s)) => s.clone(),
                                None | Some(Value::Null) => String::new(),
                                Some(x) => x.to_string(),
                            });
                        }
                    }
                    if !calls.is_empty() {
                        aux = serde_json::to_string(&calls).unwrap_or_default();
                    }
                    Kind::Assistant
                }
                Some("toolResult") => {
                    let id = match m.get("toolCallId") {
                        Some(Value::String(s)) => s.clone(),
                        None | Some(Value::Null) => String::new(),
                        Some(x) => x.to_string(),
                    };
                    aux = Value::String(id).to_string();
                    Kind::ToolResult
                }
                _ => Kind::Other,
            }
        }
        _ => {
            if let Some(leaf) = canon_id(obj.get("activeLeafId")).filter(|l| Some(l) != id.as_ref())
            {
                aux = leaf;
            }
            Kind::Other
        }
    };
    Some((kind, id, parent, aux))
}

fn parse_line(buf: &[u8]) -> Option<Classified> {
    let v: Value = match std::str::from_utf8(buf) {
        Ok(s) => serde_json::from_str(s).ok()?,
        Err(_) => serde_json::from_str(&String::from_utf8_lossy(buf)).ok()?,
    };
    classify(&v)
}

/// Stream `[from, size)` of the source, appending one entry per complete JSON
/// object line. Returns `(end of the last complete line, volatile)` where
/// `volatile` is an unterminated final fragment that parses (jq would read it;
/// it is planned over but never persisted, since its line may still grow).
fn scan(
    f: &mut File,
    from: u64,
    size: u64,
    entries: &mut Vec<Entry>,
) -> Result<(u64, Option<Entry>)> {
    scan_with(f, from, size, entries, parse_line)
}

/// [`scan`] with the line classifier supplied by the harness (CAPSEG: the
/// Claude planner classifies `uuid`/`parentUuid` records, omp its `id`/
/// `parentId` ones; the streaming, the offsets and the volatile-fragment rule
/// are shared).
pub(crate) fn scan_with(
    f: &mut File,
    from: u64,
    size: u64,
    entries: &mut Vec<Entry>,
    parse: fn(&[u8]) -> Option<Classified>,
) -> Result<(u64, Option<Entry>)> {
    if from >= size {
        return Ok((from, None));
    }
    f.seek(SeekFrom::Start(from))?;
    let mut r = BufReader::with_capacity(1 << 20, Read::take(&*f, size - from));
    let mut buf: Vec<u8> = Vec::new();
    let mut pos = from;
    let mut end = from;
    let mut volatile = None;
    loop {
        buf.clear();
        let n = r.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        let complete = buf.last() == Some(&b'\n');
        if let Some((kind, id, parent, aux)) = parse(&buf) {
            let e = Entry {
                offset: pos,
                len: n as u64,
                kind,
                id,
                parent,
                aux,
            };
            if complete {
                entries.push(e);
            } else {
                volatile = Some(e);
            }
        }
        pos += n as u64;
        if complete {
            end = pos;
        }
    }
    Ok((end, volatile))
}

pub(crate) fn sha_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(crate) fn read_range(f: &mut File, start: u64, len: u64) -> Result<Vec<u8>> {
    f.seek(SeekFrom::Start(start))?;
    let mut v = vec![0u8; len as usize];
    f.read_exact(&mut v)?;
    Ok(v)
}

pub(crate) fn window_sha(f: &mut File, indexed_bytes: u64) -> Result<String> {
    let start = indexed_bytes.saturating_sub(WINDOW);
    Ok(sha_hex(&read_range(f, start, indexed_bytes - start)?))
}

pub(crate) fn first_line_sha(f: &mut File) -> Result<String> {
    f.seek(SeekFrom::Start(0))?;
    let mut r = BufReader::new(Read::take(&*f, HEADER_LINE_CAP));
    let mut buf = Vec::new();
    r.read_until(b'\n', &mut buf)?;
    Ok(sha_hex(&buf))
}

/// The leaf: the last non-title entry, or the entry it names as the current one
/// (`activeLeafId`), when the file has that.
fn leaf_of(entries: &[Entry]) -> Option<usize> {
    let last = entries.iter().rposition(|e| e.kind != Kind::Title)?;
    let e = &entries[last];
    if e.kind != Kind::Other || e.aux.is_empty() {
        return Some(last);
    }
    let named = entries[..last]
        .iter()
        .rposition(|x| x.kind != Kind::Title && x.id.as_deref() == Some(e.aux.as_str()));
    Some(named.unwrap_or(last))
}

/// The leaf chain from its first entry on, before the reset rule cuts it.
fn whole_chain(entries: &[Entry]) -> Vec<usize> {
    let Some(leaf) = leaf_of(entries) else {
        return Vec::new();
    };
    kb_core::sessions::handoff::omp::live_chain_from(
        entries,
        leaf,
        |e| e.id.as_deref(),
        |e| e.parent.as_deref(),
        |e| e.kind == Kind::Title,
        |_| false,
    )
}

/// Where the live part of `chain` starts: after its last reset.
fn after_reset(entries: &[Entry], chain: &[usize]) -> usize {
    chain
        .iter()
        .rposition(|&i| entries[i].kind == Kind::Reset)
        .map_or(0, |p| p + 1)
}

/// The live leaf chain, as indices into `entries` in ascending file order.
/// Exactly the TRANSLATE walk (see the module doc); the walk itself lives in
/// kb-core (`handoff::omp::live_chain_from`) so the handoff reader shares it.
pub fn live_chain(entries: &[Entry]) -> Vec<usize> {
    let mut chain = whole_chain(entries);
    chain.split_off(after_reset(entries, &chain))
}

/// Entries off the leaf chain, by index: the id (JSON text) of the entry their
/// branch parted from, `None` when it started before the first message.
pub type LeftEntries = std::collections::BTreeMap<usize, Option<String>>;

/// Every entry after the last on-chain reset in file order, and which of them
/// are off the chain (WAYS-LEFT). Mirrors `$kept` of TRANSLATE.
fn kept_entries(entries: &[Entry]) -> (Vec<usize>, LeftEntries) {
    let mut chain = whole_chain(entries);
    let cut = after_reset(entries, &chain);
    let header = entries.iter().find(|e| e.kind == Kind::Session);
    let whole = chain.first().is_some_and(|&i| {
        let parent = entries[i].parent.as_deref();
        parent.is_none() || header.is_some_and(|h| h.id.as_deref() == parent)
    });
    let from = if cut == 0 { 0 } else { chain[cut - 1] + 1 };
    let live = chain.split_off(cut);
    if !whole {
        return (live, LeftEntries::new());
    }
    let mut kept = Vec::with_capacity(live.len());
    let mut left = LeftEntries::new();
    let mut next = live.iter().copied().peekable();
    // The left entry just before, and the entry its branch parted from.
    let mut run: Option<(Option<&str>, Option<String>)> = None;
    for (i, e) in entries.iter().enumerate().skip(from) {
        if next.peek() == Some(&i) {
            next.next();
            kept.push(i);
            run = None;
            continue;
        }
        let late = e.kind == Kind::Other && !e.aux.is_empty();
        if matches!(e.kind, Kind::Title | Kind::Session) || late {
            continue;
        }
        let after = match run.take() {
            Some((prev, after)) if prev.is_some() && prev == e.parent.as_deref() => after,
            _ => e.parent.clone(),
        };
        run = Some((e.id.as_deref(), after.clone()));
        kept.push(i);
        left.insert(i, after);
    }
    (kept, left)
}

#[derive(Clone, Debug)]
pub(crate) struct Cut {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) frozen: bool,
    pub(crate) kind: &'static str,
}

fn plan_cuts(entries: &[Entry], live: &[usize], target: u64) -> Vec<Cut> {
    plan_cuts_with(entries, live, target, true)
}

/// [`plan_cuts`] with rule 4 (the HARD cut at an entry boundary) switchable.
/// omp keeps it; the Claude planner (CAPSEG) turns it off, because a hard cut
/// could split a tool call from its result. It takes [`far_cut`] instead, so a
/// long stretch with no legal cut costs one large part, not every cut behind it;
/// the caller decides whether that part still fits the capture cap.
pub(crate) fn plan_cuts_with(
    entries: &[Entry],
    live: &[usize],
    target: u64,
    allow_hard: bool,
) -> Vec<Cut> {
    let n = live.len();
    if n == 0 {
        return Vec::new();
    }
    let t = target.max(1);
    let mut cum: Vec<u64> = Vec::with_capacity(n + 1);
    cum.push(0);
    for &i in live {
        let last = cum[cum.len() - 1];
        cum.push(last + entries[i].len);
    }
    let mut legal = vec![false; n];
    let mut after_comp = vec![false; n];
    let mut seen_comp = false;
    // Legality is "a user message TRANSLATE emits": no pending-call tracking.
    // A call/result pair is never split because omp records no user message
    // between a call and its result (queued steering is parked until the tool
    // batch ends, pi-agent-core `agent-loop.ts`; a run's unpaired tail is
    // re-executed before steering is injected), and a call still unanswered
    // at a user message was abandoned (interrupt/abort) - tracking it as
    // pending would forbid every later cut. The rule reads only the prefix up
    // to the candidate, so a decision never changes when lines are appended.
    for (p, &i) in live.iter().enumerate() {
        match entries[i].kind {
            Kind::User => {
                legal[p] = true;
                after_comp[p] = seen_comp;
                seen_comp = false;
            }
            Kind::Compaction => seen_comp = true,
            _ => {}
        }
    }
    let size = |s: usize, b: usize| cum[b] - cum[s];
    let t2 = t.saturating_mul(2);
    let half = t - t / 2;
    let mut cuts: Vec<Cut> = Vec::new();
    let mut s = 0usize;
    while s < n {
        let total = cum[n] - cum[s];
        let mut chosen: Option<(usize, &'static str)> = None;
        if total > t {
            let mut best_any: Option<usize> = None;
            let mut best_comp: Option<usize> = None;
            let mut b = s + 1;
            while b < n && size(s, b) <= t {
                if legal[b] && size(s, b) >= half {
                    best_any = Some(b);
                    if after_comp[b] {
                        best_comp = Some(b);
                    }
                }
                b += 1;
            }
            if let Some(b) = best_comp {
                chosen = Some((b, "compaction"));
            } else if let Some(b) = best_any {
                chosen = Some((b, "user"));
            } else {
                let mut b = s + 1;
                while b < n && size(s, b) <= t2 {
                    if legal[b] && size(s, b) > t {
                        chosen = Some((b, "user-late"));
                        break;
                    }
                    b += 1;
                }
                if !allow_hard && chosen.is_none() && total > t2 {
                    chosen = far_cut(entries, live, &legal, &cum, s, t);
                }
                if allow_hard && chosen.is_none() && total > t2 {
                    let mut b = s + 1;
                    while b < n && size(s, b) < t {
                        b += 1;
                    }
                    if b < n {
                        chosen = Some((b, "hard"));
                    }
                }
            }
        }
        match chosen {
            Some((b, kind)) => {
                cuts.push(Cut {
                    start: s,
                    end: b,
                    frozen: true,
                    kind,
                });
                s = b;
            }
            None => break,
        }
    }
    if s < n {
        cuts.push(Cut {
            start: s,
            end: n,
            frozen: false,
            kind: "tail",
        });
    }
    cuts
}

/// The largest part a far cut may leave, just under three targets: with the
/// default 16 MiB target that is the 48 MiB capture cap, less room for the
/// header line the adapter puts in front of a continuation part.
pub(crate) fn far_limit(t: u64) -> u64 {
    t.saturating_mul(3) - t / 64
}

/// No cut is legal in `[t/2, 2t]` after `s`: the next legal one if the part it
/// leaves stays within [`far_limit`] (`user-far`), else the last one before
/// `t/2` (`user-early`), which leaves less for the part that holds the long
/// stretch, else the next legal one whatever its size. `None` = not decided yet.
///
/// The answer does not change when lines are appended: the first legal cut past
/// `2t` stays the first, and without one the early cut is taken only once every
/// later cut would be past the limit.
fn far_cut(
    entries: &[Entry],
    live: &[usize],
    legal: &[bool],
    cum: &[u64],
    s: usize,
    t: u64,
) -> Option<(usize, &'static str)> {
    let n = live.len();
    let size = |b: usize| cum[b] - cum[s];
    let limit = far_limit(t);
    let next = (s + 1..n).find(|&b| legal[b] && size(b) > t.saturating_mul(2));
    if next.is_some_and(|b| size(b) <= limit) {
        return next.map(|b| (b, "user-far"));
    }
    if next.is_none() && size(n) <= limit {
        return None;
    }
    // Never a part with no turn in it (the lines before the first prompt).
    let turn = (s..n).find(|&p| legal[p] || entries[live[p]].kind == Kind::Assistant);
    let early = turn.and_then(|first| {
        (first + 1..n)
            .take_while(|&b| size(b) < t - t / 2)
            .filter(|&b| legal[b])
            .last()
    });
    early
        .map(|b| (b, "user-early"))
        .or(next.map(|b| (b, "user-far")))
}

// --- checkpoint ---------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(crate) struct StoredPart {
    pub(crate) idx: u64,
    pub(crate) first_id: String,
    pub(crate) last_id: String,
    pub(crate) n_entries: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Trailer {
    pub(crate) state: String,
    pub(crate) version: u32,
    pub(crate) adapter_ver: String,
    pub(crate) target_bytes: u64,
    pub(crate) size: u64,
    pub(crate) indexed_bytes: u64,
    pub(crate) window_sha: String,
    pub(crate) header_sha: String,
    pub(crate) index_lines: u64,
    pub(crate) index_sha: String,
    pub(crate) part_count: u64,
    pub(crate) parts: Vec<StoredPart>,
}

pub(crate) struct Loaded {
    pub(crate) trailer: Trailer,
    pub(crate) entries: Vec<Entry>,
    pub(crate) body_sha: String,
}

fn tsv_line(e: &Entry) -> String {
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}\n",
        e.offset,
        e.len,
        e.kind.code(),
        e.id.as_deref().unwrap_or(""),
        e.parent.as_deref().unwrap_or(""),
        e.aux
    )
}

fn parse_tsv(line: &str) -> std::result::Result<Entry, String> {
    let mut it = line.splitn(6, '\t');
    let mut field = |name: &str| {
        it.next()
            .map(str::to_string)
            .ok_or_else(|| format!("state line lacks {name}"))
    };
    let offset = field("offset")?
        .parse::<u64>()
        .map_err(|_| "state offset not a number".to_string())?;
    let len = field("len")?
        .parse::<u64>()
        .map_err(|_| "state len not a number".to_string())?;
    let code = field("kind")?;
    let kind = Kind::from_code(&code).ok_or_else(|| "state kind unknown".to_string())?;
    let id = field("id")?;
    let parent = field("parent")?;
    let aux = field("aux")?;
    Ok(Entry {
        offset,
        len,
        kind,
        id: if id.is_empty() { None } else { Some(id) },
        parent: if parent.is_empty() {
            None
        } else {
            Some(parent)
        },
        aux,
    })
}

pub(crate) fn read_state(path: &Path) -> std::result::Result<Option<Loaded>, String> {
    let f = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("state unreadable: {e}")),
    };
    let mut r = BufReader::with_capacity(1 << 20, f);
    let mut hasher = Sha256::new();
    let mut entries: Vec<Entry> = Vec::new();
    let mut buf: Vec<u8> = Vec::new();
    let mut trailer: Option<Trailer> = None;
    loop {
        buf.clear();
        let n = r
            .read_until(b'\n', &mut buf)
            .map_err(|e| format!("state unreadable: {e}"))?;
        if n == 0 {
            break;
        }
        if trailer.is_some() {
            return Err("state has data after its trailer".to_string());
        }
        if buf[0] == b'{' {
            let t: Trailer =
                serde_json::from_slice(&buf).map_err(|e| format!("state trailer: {e}"))?;
            trailer = Some(t);
            continue;
        }
        if buf.last() != Some(&b'\n') {
            return Err("state truncated".to_string());
        }
        hasher.update(&buf);
        let line = std::str::from_utf8(&buf[..buf.len() - 1])
            .map_err(|_| "state line not utf-8".to_string())?;
        entries.push(parse_tsv(line)?);
    }
    let trailer = trailer.ok_or_else(|| "state has no trailer".to_string())?;
    if trailer.state != STATE_MARK {
        return Err("state is not a segment-plan checkpoint".to_string());
    }
    Ok(Some(Loaded {
        trailer,
        entries,
        body_sha: hex::encode(hasher.finalize()),
    }))
}

pub(crate) fn validate(
    f: &mut File,
    size: u64,
    loaded: &Loaded,
    adapter_ver: &str,
) -> std::result::Result<(), String> {
    let t = &loaded.trailer;
    if t.version != STATE_VERSION {
        return Err("state version changed".to_string());
    }
    if t.adapter_ver != adapter_ver {
        return Err("adapter_ver changed".to_string());
    }
    if size < t.indexed_bytes {
        return Err("source is smaller than indexed_bytes".to_string());
    }
    if t.index_lines != loaded.entries.len() as u64 || t.index_sha != loaded.body_sha {
        return Err("index body does not match its checksum".to_string());
    }
    if let Some(last) = loaded.entries.last() {
        if last.offset + last.len > t.indexed_bytes {
            return Err("index runs past indexed_bytes".to_string());
        }
    }
    if t.indexed_bytes > 0 {
        let w = window_sha(f, t.indexed_bytes).map_err(|e| format!("window read: {e}"))?;
        if w != t.window_sha {
            return Err("window hash mismatch (source rewritten before indexed_bytes)".to_string());
        }
        let h = first_line_sha(f).map_err(|e| format!("header read: {e}"))?;
        if h != t.header_sha {
            return Err("header line changed".to_string());
        }
    }
    Ok(())
}

pub(crate) fn write_state(path: &Path, entries: &[Entry], mut trailer: Trailer) -> Result<()> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        }
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "state".to_string());
    let tmp = path.with_file_name(format!("{name}.tmp{}", std::process::id()));
    {
        let mut w = BufWriter::new(
            File::create(&tmp).with_context(|| format!("create {}", tmp.display()))?,
        );
        let mut hasher = Sha256::new();
        for e in entries {
            let line = tsv_line(e);
            hasher.update(line.as_bytes());
            w.write_all(line.as_bytes())?;
        }
        trailer.index_lines = entries.len() as u64;
        trailer.index_sha = hex::encode(hasher.finalize());
        w.write_all(serde_json::to_string(&trailer)?.as_bytes())?;
        w.write_all(b"\n")?;
        w.flush()?;
    }
    std::fs::rename(&tmp, path).with_context(|| format!("rename {}", tmp.display()))?;
    Ok(())
}

// --- the plan -----------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Opts {
    pub target_bytes: u64,
    pub adapter_ver: String,
    pub print_chain: bool,
    pub write_state: bool,
    /// Plan over the entries off the leaf chain too (WAYS-LEFT).
    pub keep_left: bool,
}

#[derive(Clone, Debug)]
pub struct Part {
    pub idx: u64,
    pub frozen: bool,
    pub first_id: String,
    pub last_id: String,
    pub n_entries: u64,
    pub start_offset: u64,
    pub end_offset: u64,
    pub bytes: u64,
    pub cut: &'static str,
    pub reused: bool,
    /// Positions in `PlanResult::kept`: `[lo, hi)`.
    pub lo: usize,
    pub hi: usize,
    /// The default model for records of this part: the last `model_change` on
    /// the live chain at or before the part's first entry, else `"omp"`
    /// (TRANSLATE's `$dmodel` fallback). Unlike the document-level `dmodel`
    /// (the LAST model_change anywhere) it cannot change when later lines are
    /// appended, so a frozen part keeps the value it was translated with.
    pub dmodel: Value,
}

pub struct PlanResult {
    pub json: Value,
    pub entries: Vec<Entry>,
    /// The live chain. `kept` is what the parts are cut from; only the tests
    /// compare the two.
    #[cfg_attr(not(test), allow(dead_code))]
    pub live: Vec<usize>,
    /// What the parts hold: the live chain, or with `keep_left` every entry
    /// after the last on-chain reset.
    pub kept: Vec<usize>,
    /// The entries of `kept` that are off the live chain.
    pub left: LeftEntries,
    pub keep_left: bool,
    pub parts: Vec<Part>,
}

pub(crate) fn id_value(id: &str) -> Value {
    serde_json::from_str(id).unwrap_or_else(|_| Value::String(id.to_string()))
}

pub(crate) fn truthy_str(v: &Value) -> Option<String> {
    match v {
        Value::Null | Value::Bool(false) => None,
        Value::String(s) if s.is_empty() => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

/// TRANSLATE's `$dmodel` over `kept[..=upto]`: jq's `last // "omp"` over the
/// live `model_change` models - the LAST one, falling back to `"omp"` when there
/// is none or that last one is null/false (earlier ones are not consulted).
fn dmodel_upto(entries: &[Entry], kept: &[usize], left: &LeftEntries, upto: usize) -> Value {
    kept.iter()
        .take(upto.saturating_add(1))
        .rev()
        .filter(|&i| !left.contains_key(i))
        .map(|&i| &entries[i])
        .find(|e| e.kind == Kind::Model)
        .and_then(|e| serde_json::from_str::<Value>(&e.aux).ok())
        .filter(|v| !matches!(v, Value::Null | Value::Bool(false)))
        .unwrap_or_else(|| Value::String("omp".to_string()))
}

fn read_entry_json(f: &mut File, e: &Entry) -> Option<Value> {
    let bytes = read_range(f, e.offset, e.len).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn plan_file(source: &Path, state_path: &Path, opts: &Opts) -> Result<PlanResult> {
    let mut f = File::open(source).with_context(|| format!("open source {}", source.display()))?;
    let size = f.metadata()?.len();

    // 1. checkpoint: load, validate, or rebuild.
    let mut status = "absent";
    let mut reason: Option<String> = None;
    let mut entries: Vec<Entry> = Vec::new();
    let mut from: u64 = 0;
    let mut stored_parts: Vec<StoredPart> = Vec::new();
    let mut prev_part_count: u64 = 0;
    let mut prev_target: Option<u64> = None;
    match read_state(state_path) {
        Ok(None) => {}
        Err(why) => {
            status = "rebuilt";
            reason = Some(why);
        }
        Ok(Some(loaded)) => {
            stored_parts = loaded.trailer.parts.clone();
            prev_part_count = loaded.trailer.part_count;
            prev_target = Some(loaded.trailer.target_bytes);
            match validate(&mut f, size, &loaded, &opts.adapter_ver) {
                Ok(()) => {
                    status = "valid";
                    from = loaded.trailer.indexed_bytes;
                    entries = loaded.entries;
                }
                Err(why) => {
                    status = "rebuilt";
                    reason = Some(why);
                }
            }
        }
    }
    let lines_before = entries.len();
    let (indexed_end, volatile) = scan(&mut f, from, size, &mut entries)?;
    let scanned_bytes = size - from;
    let persisted = entries.len();
    let new_lines = persisted - lines_before;
    if let Some(v) = volatile {
        entries.push(v);
    }

    // 2. chain + cuts.
    let live = live_chain(&entries);
    let (kept, left) = if opts.keep_left {
        kept_entries(&entries)
    } else {
        (live.clone(), LeftEntries::new())
    };
    let cuts = plan_cuts(&entries, &kept, opts.target_bytes);
    let mut cum_bytes: Vec<u64> = Vec::with_capacity(kept.len() + 1);
    cum_bytes.push(0);
    for &i in &kept {
        let last = cum_bytes[cum_bytes.len() - 1];
        cum_bytes.push(last + entries[i].len);
    }
    let mut parts: Vec<Part> = Vec::with_capacity(cuts.len());
    for (k, c) in cuts.iter().enumerate() {
        let first = &entries[kept[c.start]];
        let last = &entries[kept[c.end - 1]];
        parts.push(Part {
            idx: k as u64 + 1,
            frozen: c.frozen,
            first_id: first.id.clone().unwrap_or_default(),
            last_id: last.id.clone().unwrap_or_default(),
            n_entries: (c.end - c.start) as u64,
            start_offset: first.offset,
            end_offset: last.offset + last.len,
            bytes: cum_bytes[c.end] - cum_bytes[c.start],
            cut: c.kind,
            reused: false,
            lo: c.start,
            hi: c.end,
            dmodel: dmodel_upto(&entries, &kept, &left, c.start),
        });
    }

    // 3. divergence: stored frozen parts vs the fresh plan.
    let mut divergence = Value::Null;
    let mut mismatch: Option<usize> = None;
    for (k, sp) in stored_parts.iter().enumerate() {
        let same = parts.get(k).is_some_and(|p| {
            p.frozen
                && p.first_id == sp.first_id
                && p.last_id == sp.last_id
                && p.n_entries == sp.n_entries
        });
        if same {
            parts[k].reused = true;
        } else if mismatch.is_none() {
            mismatch = Some(k);
        }
    }
    if let Some(k) = mismatch {
        // Everything from the first mismatch on is re-planned: a later part
        // that happens to match was cut from a different prefix.
        for p in parts.iter_mut().skip(k) {
            p.reused = false;
        }
        let why = if prev_target.is_some_and(|t| t != opts.target_bytes) {
            "target_bytes changed".to_string()
        } else if parts.len() <= k {
            "part no longer exists on the chain".to_string()
        } else {
            "frozen boundary is no longer on the chain".to_string()
        };
        divergence = json!({
            "first_mismatch_part": k as u64 + 1,
            "reason": why,
            "stored_last_id": id_value(&stored_parts[k].last_id),
        });
    }
    let orphans: Vec<u64> = ((parts.len() as u64 + 1)..=prev_part_count).collect();

    // 4. header facts.
    let hdr_entry = entries.iter().find(|e| e.kind == Kind::Session);
    let hdr_json = hdr_entry.and_then(|e| read_entry_json(&mut f, e));
    let hdr_id = hdr_json
        .as_ref()
        .and_then(|v| v.get("id"))
        .and_then(truthy_str);
    let es0_id = entries
        .iter()
        .find(|e| e.kind != Kind::Title)
        .and_then(|e| e.id.as_deref())
        .map(|s| match id_value(s) {
            Value::String(x) => x,
            other => other.to_string(),
        });
    let session_id = hdr_id.or(es0_id).unwrap_or_else(|| "unknown".to_string());
    let cwd = hdr_json
        .as_ref()
        .and_then(|v| v.get("cwd"))
        .and_then(truthy_str)
        .unwrap_or_else(|| "unknown".to_string());
    let title = entries
        .iter()
        .find(|e| e.kind == Kind::Title)
        .and_then(|e| read_entry_json(&mut f, e))
        .and_then(|v| v.get("title").and_then(Value::as_str).map(str::to_string))
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let dmodel = dmodel_upto(&entries, &kept, &left, kept.len().saturating_sub(1));

    // 5. persist the checkpoint (derived data: safe to lose).
    let new_stored: Vec<StoredPart> = parts
        .iter()
        .filter(|p| p.frozen)
        .map(|p| StoredPart {
            idx: p.idx,
            first_id: p.first_id.clone(),
            last_id: p.last_id.clone(),
            n_entries: p.n_entries,
        })
        .collect();
    let dirty = status != "valid"
        || new_lines > 0
        || indexed_end != from
        || new_stored != stored_parts
        || parts.len() as u64 != prev_part_count
        || prev_target != Some(opts.target_bytes);
    if opts.write_state && dirty {
        let trailer = Trailer {
            state: STATE_MARK.to_string(),
            version: STATE_VERSION,
            adapter_ver: opts.adapter_ver.clone(),
            target_bytes: opts.target_bytes,
            size,
            indexed_bytes: indexed_end,
            window_sha: if indexed_end > 0 {
                window_sha(&mut f, indexed_end)?
            } else {
                String::new()
            },
            header_sha: if indexed_end > 0 {
                first_line_sha(&mut f)?
            } else {
                String::new()
            },
            index_lines: 0,
            index_sha: String::new(),
            part_count: parts.len() as u64,
            parts: new_stored,
        };
        write_state(state_path, &entries[..persisted], trailer)?;
    }

    // 6. the document.
    let parts_json: Vec<Value> = parts
        .iter()
        .map(|p| {
            let state = if p.frozen { "frozen" } else { "live" };
            json!({
                "idx": p.idx,
                "state": state,
                "reused": p.reused,
                "first_id": id_value(&p.first_id),
                "last_id": id_value(&p.last_id),
                "n_entries": p.n_entries,
                "start_offset": p.start_offset,
                "end_offset": p.end_offset,
                "bytes": p.bytes,
                "cut": p.cut,
                "dmodel": p.dmodel,
            })
        })
        .collect();
    let mut doc = json!({
        "schema": PLAN_SCHEMA,
        "session_id": session_id,
        "cwd": cwd,
        "title": title,
        "dmodel": dmodel,
        "target_bytes": opts.target_bytes,
        "adapter_ver": opts.adapter_ver,
        "source": {
            "size": size,
            "indexed_bytes": indexed_end,
            "lines_indexed": persisted,
        },
        "checkpoint": {
            "status": status,
            "reason": reason,
            "scanned_bytes": scanned_bytes,
        },
        "chain": {
            "entries": live.len(),
            "bytes": live.iter().map(|&i| entries[i].len).sum::<u64>(),
        },
        "parts": parts_json,
        "divergence": divergence,
        "orphans": orphans,
    });
    if opts.keep_left {
        doc["chain"]["left_behind"] = json!(left.len());
    }
    if opts.print_chain {
        let ids: Vec<Value> = live
            .iter()
            .map(|&i| entries[i].id.as_deref().map_or(Value::Null, id_value))
            .collect();
        doc["chain_ids"] = Value::Array(ids);
    }
    Ok(PlanResult {
        json: doc,
        entries,
        live,
        kept,
        left,
        keep_left: opts.keep_left,
        parts,
    })
}

fn write_line(out: &mut impl Write, bytes: &[u8]) -> Result<()> {
    out.write_all(bytes)?;
    if bytes.last() != Some(&b'\n') {
        out.write_all(b"\n")?;
    }
    Ok(())
}

/// The first line of an emitted part with `keep_left` (see the module doc).
/// `lead` is how many non-title lines are written before the part's own.
fn left_line(res: &PlanResult, idx: usize, lead: usize) -> Value {
    let part = &res.parts[idx - 1];
    let mut left = serde_json::Map::new();
    for (n, i) in res.kept[part.lo..part.hi].iter().enumerate() {
        if let Some(after) = res.left.get(i) {
            let after = after.as_deref().map_or(Value::Null, id_value);
            left.insert((lead + n).to_string(), after);
        }
    }
    let mut line = json!({"type": "kb-left-behind", "left": left});
    // A message is left somewhere: the last part says which of those before it
    // are, also when none is (the person went back to a branch they had left).
    let message = |i: &usize| {
        matches!(
            res.entries[*i].kind,
            Kind::User | Kind::Assistant | Kind::ToolResult | Kind::Compaction
        )
    };
    if idx > 1 && idx == res.parts.len() && res.left.keys().any(message) {
        let earlier: Vec<Value> = res.kept[..part.lo]
            .iter()
            .filter(|&i| res.left.contains_key(i) && message(i))
            .filter_map(|&i| res.entries[i].id.as_deref().map(id_value))
            .collect();
        line["earlier"] = Value::Array(earlier);
    }
    line
}

/// Stream the raw source lines of part `idx` (1-based): the session header and
/// the title slot first (unless they are part of the chain), then the part's
/// chain lines in file order. Feeding this to TRANSLATE yields the part's
/// translation.
pub fn emit_part(source: &Path, res: &PlanResult, idx: usize, out: &mut impl Write) -> Result<()> {
    if idx == 0 || idx > res.parts.len() {
        bail!("no part {idx}: the plan has {} part(s)", res.parts.len());
    }
    let part = &res.parts[idx - 1];
    let wanted: Vec<u64> = res.kept[part.lo..part.hi]
        .iter()
        .map(|&i| res.entries[i].offset)
        .collect();
    let mut f = File::open(source).with_context(|| format!("open {}", source.display()))?;
    let mut lead: Vec<&Entry> = Vec::new();
    for kind in [Kind::Session, Kind::Title] {
        if let Some(e) = res.entries.iter().find(|e| e.kind == kind) {
            if wanted.binary_search(&e.offset).is_err() {
                lead.push(e);
            }
        }
    }
    lead.sort_by_key(|e| e.offset);
    if res.keep_left {
        let before = lead.iter().filter(|e| e.kind != Kind::Title).count();
        write_line(out, left_line(res, idx, before).to_string().as_bytes())?;
    }
    for e in lead {
        let bytes = read_range(&mut f, e.offset, e.len)?;
        write_line(out, &bytes)?;
    }
    f.seek(SeekFrom::Start(part.start_offset))?;
    let mut r =
        BufReader::with_capacity(1 << 20, Read::take(&f, part.end_offset - part.start_offset));
    let mut buf: Vec<u8> = Vec::new();
    let mut pos = part.start_offset;
    let mut wi = 0usize;
    while wi < wanted.len() {
        buf.clear();
        let n = r.read_until(b'\n', &mut buf)?;
        if n == 0 {
            bail!("source ended before part {idx}'s last chain line (file rewritten during emit?)");
        }
        if wanted[wi] == pos {
            write_line(out, &buf)?;
            wi += 1;
        }
        pos += n as u64;
    }
    out.flush()?;
    Ok(())
}

/// CLI entry. Without `--emit` prints the plan JSON; with it, one part's lines.
#[allow(clippy::too_many_arguments)]
pub fn run(
    source: PathBuf,
    state: PathBuf,
    target_bytes: Option<u64>,
    adapter_ver: String,
    emit: Option<usize>,
    print_chain: bool,
    no_write: bool,
    keep_left: bool,
    harness: &str,
) -> Result<()> {
    let claude = match harness {
        "omp" => false,
        "claude" => true,
        other => bail!("--harness must be omp or claude, got {other:?}"),
    };
    let target = match target_bytes {
        Some(t) => t,
        None => match std::env::var("KB_CAPTURE_SEGMENT_BYTES") {
            Ok(s) if !s.trim().is_empty() => s
                .trim()
                .parse::<u64>()
                .map_err(|_| anyhow!("KB_CAPTURE_SEGMENT_BYTES is not a number: {s}"))?,
            _ => DEFAULT_TARGET_BYTES,
        },
    };
    if target == 0 {
        bail!("--target-bytes must be at least 1");
    }
    if claude && keep_left {
        bail!("--keep-left is for omp sessions: a Claude session file has its left messages in it");
    }
    if claude {
        return super::sessions_segment_plan_claude::run(
            &source,
            &state,
            target,
            adapter_ver,
            emit,
            print_chain,
            no_write,
        );
    }
    let opts = Opts {
        target_bytes: target,
        adapter_ver,
        print_chain,
        write_state: !no_write,
        keep_left,
    };
    let res = plan_file(&source, &state, &opts)?;
    let mut out = BufWriter::new(kb_core::stdio::stdout());
    match emit {
        Some(idx) => emit_part(&source, &res, idx, &mut out)?,
        None => {
            serde_json::to_writer(&mut out, &res.json)?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "sessions_segment_plan_tests.rs"]
mod tests;
