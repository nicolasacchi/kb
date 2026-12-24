// HUBCORE — browser-local terminal labels, pins and remembered names.
//
// Labels and pins are the runner's (`TermRow.label` / `pinned`). The copies here
// serve a runner that does not report them, and leave for the runner the first
// time a row carries the fields (terminal/termEdits.ts). The remembered names
// never leave this browser. Every store is bounded (MAX_PREFS, oldest-inserted evicted; a
// program title evicts the name entry written longest ago), keyed
// by ids that pass the id grammar, and every storage failure (private mode,
// quota, corrupt JSON) degrades to "no prefs" instead of throwing. Labels and
// names are stored as ordered pair lists because an object would reorder
// integer-like ids and break oldest-first eviction. Every successful write
// raises PREFS_EVENT on the window so open surfaces re-read (useTermPrefs.ts).

import { MAX_TITLE_CHARS, stripTitleNoise, type AutoNameEntry, type RememberedFacts } from "./autoName";
import type { TitleSource } from "./runState";

export type StorageLike = Pick<Storage, "getItem" | "setItem" | "removeItem">;

export const LABELS_KEY = "kb-term-labels";
export const PINS_KEY = "kb-term-pins";
export const NAMES_KEY = "kb-term-names";
/** Window event raised after every successful write of any of the three stores. */
export const PREFS_EVENT = "kb-term-prefs";
export const MAX_LABEL_CHARS = 40;
export const MAX_PREFS = 64;
const MAX_OSC_CHARS = 120;
const MAX_CWD_CHARS = 1024;
const MAX_HARNESS_CHARS = 64;

const ID_RE = /^[a-z0-9][a-z0-9-]{0,31}$/;
// Same grammar as the snooze store's session ids (lib/snooze.ts).
const SID_RE = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/;
// eslint-disable-next-line no-control-regex
const CONTROL_RE = /[\u0000-\u001f\u007f-\u009f]/g;
// eslint-disable-next-line no-control-regex
const HAS_CONTROL_RE = /[\u0000-\u001f\u007f-\u009f]/;

type Pair = [string, string];
type NamePair = [string, AutoNameEntry];

function defaultStore(): StorageLike | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

function readJson(store: StorageLike | null, key: string): unknown {
  if (store === null) return null;
  try {
    const raw = store.getItem(key);
    return raw === null ? null : (JSON.parse(raw) as unknown);
  } catch {
    return null;
  }
}

/** True when the store took the write. */
function writeJson(store: StorageLike | null, key: string, value: readonly unknown[]): boolean {
  if (store === null) return false;
  try {
    if (value.length === 0) store.removeItem(key);
    else store.setItem(key, JSON.stringify(value));
  } catch {
    // quota / private mode: prefs are a convenience, never an error.
    return false;
  }
  if (typeof window !== "undefined") window.dispatchEvent(new Event(PREFS_EVENT));
  return true;
}

const INVISIBLE_RE = /[\u200B-\u200F\u202A-\u202E\u2066-\u2069]/g;

/** Control and invisible characters stripped, trimmed, capped at `max` code points. */
function cleanText(raw: string, max: number): string {
  const stripped = raw.replace(CONTROL_RE, "").replace(INVISIBLE_RE, "").trim();
  return stripped.length <= max ? stripped : Array.from(stripped).slice(0, max).join("").trim();
}

export function cleanLabel(raw: string): string {
  return cleanText(raw, MAX_LABEL_CHARS);
}

function readLabels(store: StorageLike | null): Pair[] {
  const v = readJson(store, LABELS_KEY);
  if (!Array.isArray(v)) return [];
  const seen = new Set<string>();
  const out: Pair[] = [];
  for (const e of v) {
    if (!Array.isArray(e) || e.length !== 2) continue;
    const [id, label] = e as unknown[];
    if (typeof id !== "string" || typeof label !== "string" || !ID_RE.test(id)) continue;
    const clean = cleanLabel(label);
    if (clean === "" || seen.has(id)) continue;
    seen.add(id);
    out.push([id, clean]);
  }
  return out.slice(-MAX_PREFS);
}

function readPins(store: StorageLike | null): string[] {
  const v = readJson(store, PINS_KEY);
  if (!Array.isArray(v)) return [];
  const out: string[] = [];
  for (const id of v) {
    if (typeof id === "string" && ID_RE.test(id) && !out.includes(id)) out.push(id);
  }
  return out.slice(-MAX_PREFS);
}

function isNameSource(v: unknown): v is AutoNameEntry["source"] {
  return v === "native" || v === "osc" || v === "derived";
}

/**
 * Facts as they may be stored, or undefined when there is none worth an entry.
 * A cwd is kept byte for byte (its basename is the project) or not at all.
 */
function cleanFacts(cwd: unknown, harness: unknown, started: unknown, sid: unknown): RememberedFacts | undefined {
  const c = typeof cwd === "string" && cwd.length <= MAX_CWD_CHARS && !HAS_CONTROL_RE.test(cwd) ? cwd : "";
  const h = typeof harness === "string" ? cleanText(harness, MAX_HARNESS_CHARS) : "";
  const s = typeof started === "number" && Number.isFinite(started) && started > 0 ? started : 0;
  const bound = typeof sid === "string" && SID_RE.test(sid);
  if (c === "" && h === "" && s === 0 && !bound) return undefined;
  return bound ? { cwd: c, harness: h, started: s, sid } : { cwd: c, harness: h, started: s };
}

type ReportedFacts = Pick<RememberedFacts, "label" | "pinned" | "title" | "titleSid">;

/** The label, pin and program title among the facts, each only when it is one. */
function cleanReported(f: { [K in keyof ReportedFacts]?: unknown }): ReportedFacts {
  const out: ReportedFacts = {};
  if (f.label === null) out.label = null;
  else if (typeof f.label === "string") out.label = cleanLabel(f.label) || null;
  if (typeof f.pinned === "boolean") out.pinned = f.pinned;
  const title = typeof f.title === "string" ? cleanText(f.title, MAX_TITLE_CHARS) : "";
  if (title !== "") {
    out.title = title;
    if (typeof f.titleSid === "string" && SID_RE.test(f.titleSid)) out.titleSid = f.titleSid;
  }
  return out;
}

function readNames(store: StorageLike | null): NamePair[] {
  const v = readJson(store, NAMES_KEY);
  if (!Array.isArray(v)) return [];
  const seen = new Set<string>();
  const out: NamePair[] = [];
  for (const e of v) {
    if (!Array.isArray(e) || e.length !== 2) continue;
    const [id, raw] = e as unknown[];
    if (typeof id !== "string" || !ID_RE.test(id) || seen.has(id)) continue;
    if (typeof raw !== "object" || raw === null) continue;
    const o = raw as Record<string, unknown>;
    if (typeof o.name !== "string" || !isNameSource(o.source)) continue;
    if (typeof o.at !== "number" || !Number.isFinite(o.at)) continue;
    const name = cleanText(o.name, MAX_TITLE_CHARS);
    const osc = typeof o.osc === "string" ? cleanText(o.osc, MAX_OSC_CHARS) : "";
    const f = typeof o.facts === "object" && o.facts !== null ? (o.facts as Record<string, unknown>) : undefined;
    const facts = f === undefined ? undefined : cleanFacts(f.cwd, f.harness, f.started, f.sid);
    if (f !== undefined && facts !== undefined) Object.assign(facts, cleanReported(f));
    if (name === "" && osc === "" && facts === undefined) continue;
    seen.add(id);
    const entry: AutoNameEntry = { name, source: o.source, at: o.at };
    if (facts !== undefined) entry.facts = facts;
    if (name !== "" && typeof o.sid === "string" && SID_RE.test(o.sid)) entry.sid = o.sid;
    if (osc !== "") {
      entry.osc = osc;
      if (typeof o.oscSid === "string" && SID_RE.test(o.oscSid)) entry.oscSid = o.oscSid;
    }
    out.push([id, entry]);
  }
  return out.slice(-MAX_PREFS);
}

// The program title (and its session) last handed to `rememberOscTitle` per
// terminal id, per store: a repeat returns before storage is read. It only
// ever claims "the store needs nothing from this call", so everything that can
// make the store forget an entry also forgets it here: a names write that
// drops the id, a write from another tab, and `__resetOscMemo` beside a manual clear.
let oscMemo = new WeakMap<StorageLike, Map<string, string>>();

/** Tests (and anything else that empties storage behind this module's back) call this with the clear. */
export function __resetOscMemo(): void {
  oscMemo = new WeakMap();
}

if (typeof window !== "undefined") {
  window.addEventListener("storage", (e) => {
    if (e.key === null || e.key === NAMES_KEY) __resetOscMemo();
  });
}

function writeNames(store: StorageLike | null, names: readonly NamePair[]): boolean {
  if (store === null) return false;
  const memo = oscMemo.get(store);
  if (memo !== undefined && memo.size > 0) {
    const kept = new Set(names.map(([id]) => id));
    for (const id of memo.keys()) if (!kept.has(id)) memo.delete(id);
  }
  return writeJson(store, NAMES_KEY, names);
}

export function loadPrefs(store: StorageLike | null = defaultStore()): {
  labels: Record<string, string>;
  pins: Set<string>;
  names: Record<string, AutoNameEntry>;
} {
  try {
    const labels: Record<string, string> = {};
    for (const [id, l] of readLabels(store)) labels[id] = l;
    const names: Record<string, AutoNameEntry> = {};
    for (const [id, n] of readNames(store)) names[id] = n;
    return { labels, pins: new Set(readPins(store)), names };
  } catch {
    return { labels: {}, pins: new Set(), names: {} };
  }
}

/** Set (or, with null/empty, clear) a label. An id outside the grammar is ignored. */
export function setLabel(
  id: string,
  label: string | null,
  store: StorageLike | null = defaultStore(),
): void {
  if (typeof id !== "string" || !ID_RE.test(id)) return;
  const pairs = readLabels(store).filter(([k]) => k !== id);
  const clean = typeof label === "string" ? cleanLabel(label) : "";
  if (clean !== "") pairs.push([id, clean]);
  writeJson(store, LABELS_KEY, pairs.slice(-MAX_PREFS));
}

/** What this browser itself holds for each terminal: a label, a pin, or both. */
export function loadLocalCopies(
  store: StorageLike | null = defaultStore(),
): Map<string, { label?: string; pinned: boolean }> {
  const out = new Map<string, { label?: string; pinned: boolean }>();
  for (const [id, label] of readLabels(store)) out.set(id, { label, pinned: false });
  for (const id of readPins(store)) out.set(id, { ...out.get(id), pinned: true });
  return out;
}

/** Drop this browser's own label and/or pin of a terminal; writes only what it holds. */
export function forgetLocalCopy(
  id: string,
  what: { label: boolean; pinned: boolean },
  store: StorageLike | null = defaultStore(),
): void {
  if (what.label && readLabels(store).some(([k]) => k === id)) setLabel(id, null, store);
  if (what.pinned && readPins(store).includes(id)) togglePin(id, store);
}

/** Toggle a pin; returns the new pinned state (false for an id outside the grammar). */
export function togglePin(id: string, store: StorageLike | null = defaultStore()): boolean {
  if (typeof id !== "string" || !ID_RE.test(id)) return false;
  const pins = readPins(store);
  const had = pins.includes(id);
  const next = had ? pins.filter((p) => p !== id) : [...pins, id].slice(-MAX_PREFS);
  writeJson(store, PINS_KEY, next);
  return !had;
}

/**
 * Remember the title a terminal's program set (OSC 0/2) as the row's `osc`,
 * stamped with the session it was seen under (`sid`; null or absent when not
 * known). A title that differs from the stored one replaces it, session and
 * all. The SAME title only ever gains a session (unknown to known): it is
 * never moved to another session and never unstamped, whatever the caller
 * remembers. The title is stored without its
 * leading status glyph, so a spinner frame is not a change: a repeat of the
 * last title and session returns before storage is read. A title that is
 * empty once cleaned says nothing and is ignored. Past MAX_PREFS the entry
 * written longest ago goes (this call has no row list to tell live from gone).
 */
export function rememberOscTitle(
  id: string,
  title: string,
  sid?: string | null,
  store: StorageLike | null = defaultStore(),
): void {
  if (store === null || typeof id !== "string" || !ID_RE.test(id) || typeof title !== "string") return;
  const osc = cleanText(stripTitleNoise(title), MAX_OSC_CHARS);
  if (osc === "") return;
  const oscSid = typeof sid === "string" && SID_RE.test(sid) ? sid : undefined;
  const seen = `${oscSid ?? ""}\n${osc}`;
  let memo = oscMemo.get(store);
  if (memo === undefined) {
    memo = new Map();
    oscMemo.set(store, memo);
  }
  if (memo.get(id) === seen) return;

  const names = readNames(store);
  const i = names.findIndex(([k]) => k === id);
  const cur: AutoNameEntry | undefined = names[i]?.[1];
  // An UNCHANGED title is stamped only when its session goes from unknown to known. It is never
  // moved to another session, nor unstamped: after a re-bind the old title is still on the screen
  // until the program sets a new one, and a caller that forgot what it saved (a remounted header)
  // would otherwise name the new session after the old task. A title that differs is the new
  // session's own, and is saved under whatever session it arrived with.
  const write = cur === undefined || cur.osc !== osc || (cur.oscSid === undefined && oscSid !== undefined);
  if (write) {
    const at = Date.now();
    // An existing entry keeps its name, the name's rung and the name's session.
    const entry: AutoNameEntry = cur === undefined ? { name: "", source: "osc", osc, at } : { ...cur, osc, at };
    if (oscSid !== undefined) entry.oscSid = oscSid;
    else delete entry.oscSid;
    if (cur === undefined) names.push([id, entry]);
    else names[i] = [id, entry];
    if (names.length > MAX_PREFS) {
      // Never the entry just written, whatever the clock says.
      let oldest = -1;
      let oldestAt = Infinity;
      names.forEach(([k, n], at) => {
        if (k !== id && n.at < oldestAt) {
          oldest = at;
          oldestAt = n.at;
        }
      });
      if (oldest !== -1) names.splice(oldest, 1);
    }
    // A refused write is not remembered: the next call tries again.
    if (!writeNames(store, names)) return;
  }
  if (!memo.has(id) && memo.size >= MAX_PREFS) {
    const first = memo.keys().next();
    if (!first.done) memo.delete(first.value);
  }
  memo.set(id, seen);
}

/**
 * Remember the automatic name each row carries now (rows named by the native,
 * osc or derived rung; a label, a remembered name or a fallback is not a new
 * fact), stamped with the session the row is bound to (`sid`; null or absent
 * for an unbound row, which also clears an older stamp), so the name is never
 * shown for another session in the same terminal.
 * An entry keeps its program title and its place in the list. At most
 * one storage write per call, and none when nothing changed. Past MAX_PREFS
 * the oldest entry of a row NOT in this call goes first, and a new name that
 * still does not fit is not stored, so the same rows always settle on the same
 * store (a caller that re-runs on PREFS_EVENT cannot loop).
 */
export function rememberNames(
  rows: readonly { id: string; title: string; source: TitleSource; sid?: string | null }[],
  store: StorageLike | null = defaultStore(),
): void {
  if (!rows.some((r) => isNameSource(r.source))) return;
  const cur = readNames(store);
  const index = new Map<string, number>();
  cur.forEach(([id], i) => index.set(id, i));
  const next = cur.slice();
  const inCall = new Set<string>();
  const now = Date.now();
  for (const r of rows) {
    inCall.add(r.id);
    if (!isNameSource(r.source) || typeof r.id !== "string" || !ID_RE.test(r.id)) continue;
    const name = cleanText(r.title, MAX_TITLE_CHARS);
    if (name === "") continue;
    const i = index.get(r.id);
    const old = i === undefined ? undefined : next[i]?.[1];
    const sid = typeof r.sid === "string" && SID_RE.test(r.sid) ? r.sid : undefined;
    if (old !== undefined && old.name === name && old.source === r.source && old.sid === sid) continue;
    const entry: AutoNameEntry = { ...old, name, source: r.source, at: now };
    if (sid !== undefined) entry.sid = sid;
    else delete entry.sid;
    if (i === undefined) {
      index.set(r.id, next.length);
      next.push([r.id, entry]);
    } else {
      next[i] = [r.id, entry];
    }
  }
  commitNames(store, cur, next, inCall);
}

/**
 * Write `next` over `cur` (the list as read), bounded and only when it
 * differs. Past MAX_PREFS the oldest entry of an id NOT `listed` goes first,
 * and an entry that still does not fit is not stored.
 */
function commitNames(
  store: StorageLike | null,
  cur: readonly NamePair[],
  next: readonly NamePair[],
  listed: ReadonlySet<string>,
): void {
  let over = next.length - MAX_PREFS;
  const kept: NamePair[] = [];
  for (const p of next) {
    if (over > 0 && !listed.has(p[0])) over -= 1;
    else if (kept.length < MAX_PREFS) kept.push(p);
  }
  // Untouched entries keep their identity, so this is "did anything change".
  if (kept.length === cur.length && kept.every((p, i) => p === cur[i])) return;
  writeNames(store, kept);
}

/**
 * Remember the last known facts of the terminals in a successful list read.
 * `rows` is the WHOLE list: a fact a row does not carry now ("" or 0: the row
 * stopped answering) keeps the stored one, and the facts of an id that is not
 * in the list are forgotten. The session is the exception, because a terminal
 * can lose its session while it answers: a `sid` that is given is taken as it
 * is ("" clears the stored one), and only an absent `sid` keeps it.
 * The label and the pin a row does not carry keep the stored ones; the program
 * title is taken as it is given with its session.
 * An entry keeps its name and program title. At
 * most one storage write per call, and none when nothing changed; the same
 * bound as `rememberNames`.
 */
export function rememberFacts(
  rows: readonly ({ id: string } & RememberedFacts)[],
  store: StorageLike | null = defaultStore(),
): void {
  const cur = readNames(store);
  const listed = new Set<string>();
  for (const r of rows) listed.add(r.id);
  const now = Date.now();
  const next: NamePair[] = [];
  const index = new Map<string, number>();
  for (const p of cur) {
    const [id, entry] = p;
    if (entry.facts === undefined || listed.has(id)) {
      index.set(id, next.length);
      next.push(p);
    } else if (entry.name !== "" || entry.osc !== undefined) {
      // The terminal left the list: its facts go, its name stays for `prunePrefs` to decide.
      const rest: AutoNameEntry = { ...entry };
      delete rest.facts;
      next.push([id, rest]);
    }
  }
  for (const r of rows) {
    if (typeof r.id !== "string" || !ID_RE.test(r.id)) continue;
    const got = cleanFacts(r.cwd, r.harness, r.started, r.sid);
    if (got === undefined) continue;
    const i = index.get(r.id);
    const old = i === undefined ? undefined : next[i]?.[1];
    const had = old?.facts;
    const facts: RememberedFacts = {
      cwd: got.cwd || had?.cwd || "",
      harness: got.harness || had?.harness || "",
      started: got.started || had?.started || 0,
    };
    const sid = r.sid === undefined ? had?.sid : got.sid;
    if (sid !== undefined) facts.sid = sid;
    const label = r.label === undefined ? had?.label : r.label;
    Object.assign(facts, cleanReported({ label, pinned: r.pinned ?? had?.pinned, title: r.title, titleSid: r.titleSid }));
    if (
      had !== undefined &&
      had.cwd === facts.cwd &&
      had.harness === facts.harness &&
      had.started === facts.started &&
      had.sid === facts.sid &&
      had.label === facts.label &&
      had.pinned === facts.pinned &&
      had.title === facts.title &&
      had.titleSid === facts.titleSid
    ) {
      continue;
    }
    if (i === undefined || old === undefined) {
      index.set(r.id, next.length);
      next.push([r.id, { name: "", source: "derived", facts, at: now }]);
    } else {
      next[i] = [r.id, { ...old, facts, at: now }];
    }
  }
  commitNames(store, cur, next, listed);
}

/** The remembered facts by terminal id (empty when storage is unavailable or holds none). */
export function loadTermFacts(store: StorageLike | null = defaultStore()): Map<string, RememberedFacts> {
  const out = new Map<string, RememberedFacts>();
  for (const [id, entry] of readNames(store)) if (entry.facts !== undefined) out.set(id, entry.facts);
  return out;
}

/**
 * Drop every label, pin and remembered name whose id is not in `liveIds`; writes only what
 * changed. It prunes literally: callers must invoke it only after a SUCCESSFUL
 * list load (`isError` false), never from a failed or empty-because-failed
 * fetch, or one network blip would erase every label.
 */
export function prunePrefs(
  liveIds: readonly string[],
  store: StorageLike | null = defaultStore(),
): void {
  const live = new Set(liveIds);
  const labels = readLabels(store);
  const keptLabels = labels.filter(([id]) => live.has(id));
  if (keptLabels.length !== labels.length) writeJson(store, LABELS_KEY, keptLabels);
  const pins = readPins(store);
  const keptPins = pins.filter((id) => live.has(id));
  if (keptPins.length !== pins.length) writeJson(store, PINS_KEY, keptPins);
  const names = readNames(store);
  const keptNames = names.filter(([id]) => live.has(id));
  if (keptNames.length !== names.length) writeNames(store, keptNames);
}
