//! `kb sessions segment-plan --harness claude` (CAPSEG) - the planner for
//! segmented capture of a long Claude Code transcript.
//!
//! omp's planner cuts the LEAF CHAIN of an `id`/`parentId` tree and the adapter
//! re-translates each slice. A Claude Code transcript is already the resume
//! format (`claude -r` byte-identical, invariant #11), so the Claude parts are
//! not translations: each part is a BYTE-CONTIGUOUS slice of the source file,
//! `[start_offset, end_offset)`, and the parts concatenate back to the source
//! exactly. Everything not on the `parentUuid` chain (file-history snapshots,
//! `last-prompt`, queue operations, summaries, attachments that are not chained,
//! a rewound branch) rides with the part that holds its file position.
//!
//! What this module adds on top of the shared planner (`sessions_segment_plan`):
//!
//! * the line classifier (`uuid`/`parentUuid`, `compact_boundary`,
//!   `last-prompt`, tool_use / tool_result ids, human prompts),
//! * the live-chain walk (`kb_core::sessions::chain::live_order`'s rules: the
//!   leaf is the last `last-prompt` leaf that resolves, else the last chained
//!   non-sidechain record; `compact_boundary` continues through
//!   `logicalParentUuid`), with one exception on purpose: a boundary whose
//!   `logicalParentUuid` is not in the file continues from the last chained
//!   record before it, where `live_order` stops. Here the chain only decides
//!   where a cut is legal and the parts stay byte-contiguous, so a wrong guess
//!   loses nothing, while stopping would leave all earlier turns uncuttable,
//! * the cut legality: a cut is legal only BEFORE a human user record that is
//!   on the live chain (not a `tool_result` carrier, not `isMeta`, not a
//!   sidechain or compaction-summary record, not a synthetic `<...>` wrapper)
//!   and only when no `tool_use` issued since the previous human prompt is
//!   still waiting for its result. A result closes its call wherever it stands
//!   in the file before the prompt: of several calls made in parallel only one
//!   result is on the chain, the others hang off it. The hard cut of rule 4 is
//!   OFF: a stretch with no legal cut stays in one large part, the plan goes on
//!   at the next legal cut (`far_cut`), and the caller decides whether that part
//!   still fits the capture cap,
//! * the pinned cuts: a frozen part of the checkpoint is kept as it is while its
//!   boundary is still a legal cut, even where today's rules would choose
//!   another one, so a session captured in parts by an older kb goes on from its
//!   last frozen part and no part is landed a second time.
//!
//! Everything else - the 16 MiB target, rules 1-3, the decide-late freezing, the
//! checkpoint (size, index checksum, window hash, first-line hash, adapter
//! version) and the divergence report - is the shared machinery, imported.
//!
//! Output is the same `segment-plan/1` document plus `"harness":"claude"`; with
//! `--emit N` the raw bytes of part N, verbatim (no header: the adapter prepends
//! the continuation header of part N >= 2).

use super::sessions_segment_plan::{
    canon_id, far_limit, first_line_sha, id_value, plan_cuts_with, read_range, read_state,
    scan_with, truthy_str, validate, window_sha, write_state, Classified, Cut, Entry, Kind,
    StoredPart, Trailer, PLAN_SCHEMA, STATE_MARK, STATE_VERSION,
};
use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// How many leading entries are read for the session header facts.
const HEADER_PROBE_ENTRIES: usize = 256;

fn str_of<'a>(o: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    o.get(key).and_then(Value::as_str)
}

fn flag(o: &Map<String, Value>, key: &str) -> bool {
    o.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// Classify one parsed line. `None` = not a JSON object (the planner skips it;
/// its bytes still belong to the slice that holds its file position).
fn classify_claude(v: &Value) -> Option<Classified> {
    let o = v.as_object()?;
    let ty = str_of(o, "type").unwrap_or("");
    let id = canon_id(o.get("uuid"));
    let parent = canon_id(o.get("parentUuid"));
    let mut aux = Map::new();
    let chain_type = matches!(ty, "user" | "assistant" | "system" | "attachment");
    if chain_type && id.is_some() {
        aux.insert("c".to_string(), json!(1));
    }
    if flag(o, "isSidechain") {
        aux.insert("s".to_string(), json!(1));
    }
    if let Some(ts) = str_of(o, "timestamp") {
        aux.insert("t".to_string(), json!(ts));
    }
    let mut kind = Kind::Other;
    match ty {
        "user" => {
            let content = o
                .get("message")
                .and_then(Value::as_object)
                .and_then(|m| m.get("content"));
            let mut results: Vec<String> = Vec::new();
            let mut first_text: Option<String> = None;
            let mut has_media = false;
            match content {
                Some(Value::String(s)) => first_text = Some(s.clone()),
                Some(Value::Array(blocks)) => {
                    for b in blocks {
                        let Some(bo) = b.as_object() else { continue };
                        match str_of(bo, "type") {
                            Some("tool_result") => {
                                results.push(str_of(bo, "tool_use_id").unwrap_or("").to_string())
                            }
                            Some("text") if first_text.is_none() => {
                                first_text = str_of(bo, "text").map(str::to_string);
                            }
                            Some("image") | Some("document") => has_media = true,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            if !results.is_empty() || o.contains_key("toolUseResult") {
                kind = Kind::ToolResult;
                aux.insert("r".to_string(), json!(results));
            } else {
                let synthetic = first_text
                    .as_deref()
                    .is_some_and(|t| t.trim_start().starts_with('<'));
                let has_content =
                    first_text.as_deref().is_some_and(|t| !t.trim().is_empty()) || has_media;
                let not_human = flag(o, "isMeta")
                    || flag(o, "isSidechain")
                    || flag(o, "isCompactSummary")
                    || flag(o, "isVisibleInTranscriptOnly");
                if !not_human && !synthetic && has_content {
                    kind = Kind::User;
                }
            }
        }
        "assistant" => {
            kind = Kind::Assistant;
            let mut uses: Vec<String> = Vec::new();
            if let Some(blocks) = o
                .get("message")
                .and_then(Value::as_object)
                .and_then(|m| m.get("content"))
                .and_then(Value::as_array)
            {
                for b in blocks {
                    let Some(bo) = b.as_object() else { continue };
                    if str_of(bo, "type") == Some("tool_use") {
                        uses.push(str_of(bo, "id").unwrap_or("").to_string());
                    }
                }
            }
            if !uses.is_empty() {
                aux.insert("u".to_string(), json!(uses));
            }
        }
        "system" => {
            if str_of(o, "subtype") == Some("compact_boundary") {
                kind = Kind::Compaction;
                if let Some(l) = str_of(o, "logicalParentUuid") {
                    aux.insert("g".to_string(), json!(l));
                }
            }
        }
        "last-prompt" => {
            if let Some(l) = str_of(o, "leafUuid") {
                aux.insert("p".to_string(), json!(l));
            }
        }
        _ => {}
    }
    Some((kind, id, parent, Value::Object(aux).to_string()))
}

fn parse_claude_line(buf: &[u8]) -> Option<Classified> {
    let v: Value = match std::str::from_utf8(buf) {
        Ok(s) => serde_json::from_str(s).ok()?,
        Err(_) => serde_json::from_str(&String::from_utf8_lossy(buf)).ok()?,
    };
    classify_claude(&v)
}

/// What the planner keeps per line beyond [`Entry`]'s own fields (decoded from
/// the entry's `aux` JSON).
#[derive(Default)]
struct Meta {
    chain: bool,
    side: bool,
    uses: Vec<String>,
    results: Vec<String>,
    logical: Option<String>,
    leaf: Option<String>,
    ts: Option<String>,
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn meta_of(e: &Entry) -> Meta {
    let v: Value = serde_json::from_str(&e.aux).unwrap_or(Value::Null);
    let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    Meta {
        chain: v.get("c").is_some(),
        side: v.get("s").is_some(),
        uses: strings(&v, "u"),
        results: strings(&v, "r"),
        logical: text("g"),
        leaf: text("p"),
        ts: text("t"),
    }
}

/// The canonical id text an [`Entry`] stores for a plain uuid string.
fn quoted(s: &str) -> String {
    Value::String(s.to_string()).to_string()
}

/// Which entries are on the live `parentUuid` chain. `None` = the transcript
/// carries no resolvable uuid chain (hand-built fixtures, a file with no leaf):
/// every record is then treated as live, never guessed off-chain.
fn live_set(entries: &[Entry], metas: &[Meta]) -> Option<Vec<bool>> {
    let n = entries.len();
    let mut by_uuid: HashMap<&str, usize> = HashMap::new();
    for (i, (e, m)) in entries.iter().zip(metas).enumerate() {
        if let Some(id) = e.id.as_deref().filter(|_| m.chain) {
            by_uuid.insert(id, i);
        }
    }
    if by_uuid.is_empty() {
        return None;
    }
    let from_last_prompt = (0..n)
        .rev()
        .filter_map(|i| metas[i].leaf.as_deref())
        .find_map(|u| by_uuid.get(quoted(u).as_str()).copied());
    let leaf =
        from_last_prompt.or_else(|| (0..n).rev().find(|&i| metas[i].chain && !metas[i].side));
    let leaf_idx = leaf?;
    let mut cur = leaf_idx;
    let mut on = vec![false; n];
    loop {
        if on[cur] {
            break;
        }
        on[cur] = true;
        let next = match entries[cur].parent.as_deref() {
            Some(p) => by_uuid.get(p).copied(),
            None => metas[cur].logical.as_deref().and_then(|u| {
                match by_uuid.get(quoted(u).as_str()).copied() {
                    Some(t) if t <= cur => Some(t),
                    // A boundary naming a record written AFTER it, or one that
                    // is not in the file: the pre-compaction history is what
                    // precedes it in the file.
                    _ => (0..cur).rev().find(|&i| metas[i].chain && !metas[i].side),
                }
            }),
        };
        match next {
            Some(x) => cur = x,
            None => break,
        }
    }
    // Records written AFTER the leaf that continue it (its descendants): the
    // newest stretch when `last-prompt` was written before the newest turns.
    // Only descendants of the leaf, never a sibling branch of an ancestor, so
    // a rewound branch stays off the chain.
    let mut desc: HashSet<usize> = HashSet::new();
    desc.insert(leaf_idx);
    for i in (leaf_idx + 1)..n {
        if !metas[i].chain {
            continue;
        }
        let parent = entries[i]
            .parent
            .as_deref()
            .and_then(|p| by_uuid.get(p).copied());
        if parent.is_some_and(|j| desc.contains(&j)) {
            desc.insert(i);
            on[i] = true;
        }
    }
    Some(on)
}

/// The entries with every human-prompt candidate that is NOT a legal cut
/// demoted to `Kind::Other` (off the live chain, or a live `tool_use` issued
/// since the previous prompt still waiting for its result, which may itself be
/// off the chain: parallel calls). `plan_cuts_with` then
/// sees only legal cut points. Reads the prefix up to a candidate only, so a
/// decision never changes when lines are appended behind it (except through a
/// leaf change, which the divergence check reports).
fn legal_work(entries: &[Entry], metas: &[Meta], on: Option<&[bool]>) -> Vec<Entry> {
    let mut work = entries.to_vec();
    let mut pending: HashSet<String> = HashSet::new();
    for (i, e) in entries.iter().enumerate() {
        let live = match on {
            Some(o) => o[i],
            None => true,
        };
        match e.kind {
            Kind::Assistant if live => pending.extend(metas[i].uses.iter().cloned()),
            Kind::ToolResult => {
                for r in &metas[i].results {
                    pending.remove(r);
                }
            }
            Kind::User => {
                if !(live && pending.is_empty()) {
                    work[i].kind = Kind::Other;
                }
                if live {
                    pending.clear();
                }
            }
            _ => {}
        }
    }
    work
}

/// The stored frozen parts that still stand, as cuts: the longest prefix whose
/// ids and line counts match and whose end is still a legal cut in `work`. A part
/// over [`far_limit`] is planned again each time: it is too large to be
/// landed at the default target, and a leaf that moved back can have made cuts inside it legal.
fn pinned_cuts(entries: &[Entry], work: &[Entry], stored: &[StoredPart], target: u64) -> Vec<Cut> {
    let mut cuts: Vec<Cut> = Vec::new();
    let mut start = 0usize;
    for sp in stored {
        let end = usize::try_from(sp.n_entries)
            .ok()
            .and_then(|len| start.checked_add(len))
            .filter(|&e| e > start && e < work.len() && work[e].kind == Kind::User);
        let Some(end) = end else { break };
        let (first, last) = boundary_ids(&entries[start..end]);
        let size: u64 = work[start..end].iter().map(|e| e.len).sum();
        if first != sp.first_id || last != sp.last_id || size > far_limit(target.max(1)) {
            break;
        }
        cuts.push(Cut {
            start,
            end,
            frozen: true,
            kind: cut_kind(work, start, end, target),
        });
        start = end;
    }
    cuts
}

/// The name `plan_cuts_with` gives the cut that leaves `[start, end)`.
fn cut_kind(work: &[Entry], start: usize, end: usize, target: u64) -> &'static str {
    let t = target.max(1);
    let size: u64 = work[start..end].iter().map(|e| e.len).sum();
    if size > t.saturating_mul(2) {
        "user-far"
    } else if size > t {
        "user-late"
    } else if size < t - t / 2 {
        "user-early"
    } else {
        let mut back = work[..end].iter().rev().map(|e| e.kind);
        match back.find(|k| matches!(k, Kind::User | Kind::Compaction)) {
            Some(Kind::Compaction) => "compaction",
            _ => "user",
        }
    }
}

fn boundary_ids(slice: &[Entry]) -> (String, String) {
    let first = slice.iter().find_map(|e| e.id.clone());
    let last = slice.iter().rev().find_map(|e| e.id.clone());
    (first.unwrap_or_default(), last.unwrap_or_default())
}

#[derive(Clone, Debug)]
pub(crate) struct CPart {
    pub(crate) idx: u64,
    pub(crate) frozen: bool,
    pub(crate) first_id: String,
    pub(crate) last_id: String,
    pub(crate) n_entries: u64,
    pub(crate) start_offset: u64,
    pub(crate) end_offset: u64,
    pub(crate) cut: &'static str,
    pub(crate) reused: bool,
    pub(crate) first_ts: Option<String>,
}

pub(crate) struct ClaudePlan {
    pub(crate) json: Value,
    pub(crate) parts: Vec<CPart>,
}

#[derive(Clone, Debug)]
pub(crate) struct COpts {
    pub(crate) target_bytes: u64,
    pub(crate) adapter_ver: String,
    pub(crate) print_chain: bool,
    pub(crate) write_state: bool,
}

fn first_json_field(f: &mut File, entries: &[Entry], field: &str) -> Option<String> {
    for e in entries.iter().take(HEADER_PROBE_ENTRIES) {
        let Ok(bytes) = read_range(f, e.offset, e.len) else {
            continue;
        };
        let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        if let Some(s) = v.get(field).and_then(truthy_str) {
            return Some(s);
        }
    }
    None
}

pub(crate) fn plan_file_claude(
    source: &Path,
    state_path: &Path,
    opts: &COpts,
) -> Result<ClaudePlan> {
    let mut f = File::open(source).context("open source")?;
    let size = f.metadata()?.len();

    // 1. checkpoint: load, validate, or rebuild (the shared machinery).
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
    let (indexed_end, volatile) = scan_with(&mut f, from, size, &mut entries, parse_claude_line)?;
    let scanned_bytes = size - from;
    let persisted = entries.len();
    let new_lines = persisted - lines_before;
    if let Some(v) = volatile {
        entries.push(v);
    }

    // 2. live set, legal cuts, parts.
    let n = entries.len();
    let metas: Vec<Meta> = entries.iter().map(meta_of).collect();
    let on = live_set(&entries, &metas);
    let work = legal_work(&entries, &metas, on.as_deref());
    let mut cuts = if prev_target == Some(opts.target_bytes) {
        pinned_cuts(&entries, &work, &stored_parts, opts.target_bytes)
    } else {
        Vec::new()
    };
    let open = cuts.last().map_or(0, |c| c.end);
    let positions: Vec<usize> = (open..n).collect();
    cuts.extend(
        plan_cuts_with(&work, &positions, opts.target_bytes, false)
            .into_iter()
            .map(|c| Cut {
                start: c.start + open,
                end: c.end + open,
                ..c
            }),
    );
    let mut parts: Vec<CPart> = Vec::with_capacity(cuts.len());
    for (k, c) in cuts.iter().enumerate() {
        let (first_id, last_id) = boundary_ids(&entries[c.start..c.end]);
        let start_offset = if k == 0 { 0 } else { entries[c.start].offset };
        let end_offset = if c.end >= n {
            size
        } else {
            entries[c.end].offset
        };
        let first_ts = if k == 0 {
            None
        } else {
            (c.start..c.end).find_map(|i| metas[i].ts.clone())
        };
        parts.push(CPart {
            idx: k as u64 + 1,
            frozen: c.frozen,
            first_id,
            last_id,
            n_entries: (c.end - c.start) as u64,
            start_offset,
            end_offset,
            cut: c.kind,
            reused: false,
            first_ts,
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
    let session_id =
        first_json_field(&mut f, &entries, "sessionId").unwrap_or_else(|| "unknown".to_string());
    let cwd = first_json_field(&mut f, &entries, "cwd").unwrap_or_else(|| "unknown".to_string());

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
            json!({
                "idx": p.idx,
                "state": if p.frozen { "frozen" } else { "live" },
                "reused": p.reused,
                "first_id": id_value(&p.first_id),
                "last_id": id_value(&p.last_id),
                "n_entries": p.n_entries,
                "start_offset": p.start_offset,
                "end_offset": p.end_offset,
                "bytes": p.end_offset - p.start_offset,
                "cut": p.cut,
                "first_ts": p.first_ts,
            })
        })
        .collect();
    let live_entries = match &on {
        Some(o) => o.iter().filter(|b| **b).count(),
        None => n,
    };
    let mut doc = json!({
        "schema": PLAN_SCHEMA,
        "harness": "claude",
        "session_id": session_id,
        "cwd": cwd,
        "title": "",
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
            "entries": live_entries,
            "bytes": size,
        },
        "parts": parts_json,
        "divergence": divergence,
        "orphans": orphans,
    });
    if opts.print_chain {
        let ids: Vec<Value> = (0..n)
            .filter(|&i| match &on {
                Some(o) => o[i],
                None => true,
            })
            .filter_map(|i| entries[i].id.as_deref().map(id_value))
            .collect();
        doc["chain_ids"] = Value::Array(ids);
    }
    Ok(ClaudePlan { json: doc, parts })
}

/// Stream the raw bytes of part `idx` (1-based), verbatim.
pub(crate) fn emit_part_claude(
    source: &Path,
    plan: &ClaudePlan,
    idx: usize,
    out: &mut impl Write,
) -> Result<()> {
    if idx == 0 || idx > plan.parts.len() {
        bail!("no part {idx}: the plan has {} part(s)", plan.parts.len());
    }
    let p = &plan.parts[idx - 1];
    let want = p.end_offset - p.start_offset;
    let mut f = File::open(source).context("open source")?;
    f.seek(SeekFrom::Start(p.start_offset))?;
    let copied = std::io::copy(&mut Read::take(&f, want), out)?;
    if copied != want {
        bail!("source ended before part {idx}'s last byte (file rewritten during emit?)");
    }
    out.flush()?;
    Ok(())
}

/// CLI entry for `--harness claude`.
pub(crate) fn run(
    source: &Path,
    state: &Path,
    target_bytes: u64,
    adapter_ver: String,
    emit: Option<usize>,
    print_chain: bool,
    no_write: bool,
) -> Result<()> {
    let opts = COpts {
        target_bytes,
        adapter_ver,
        print_chain,
        write_state: !no_write,
    };
    let plan = plan_file_claude(source, state, &opts)?;
    let mut out = BufWriter::new(kb_core::stdio::stdout());
    match emit {
        Some(idx) => emit_part_claude(source, &plan, idx, &mut out)?,
        None => {
            serde_json::to_writer(&mut out, &plan.json)?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "sessions_segment_plan_claude_tests.rs"]
mod tests;
